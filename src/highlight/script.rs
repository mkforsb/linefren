//! Highlighters written as Rhai scripts.
//!
//! A script must define `fn highlight(text)` returning an array of spans.
//! A span is either a map `#{ start: 0, end: 5, style: "bold red" }` or an
//! array `[0, 5, "bold red"]`; offsets are character indices (like Rhai's
//! own string functions) with an exclusive end. Styles are style specs or
//! theme classes (`"key"`, `"error"`, ...). Optionally the script can define
//! `fn detect(text)` returning `true` to take part in `auto` detection and
//! `fn description()` for the picker.
//!
//! Helpers available to scripts:
//! - `span(start, end, style)`: builds a span map
//! - `regex_spans(text, pattern, style)`: a span per match
//! - `regex_captures(text, pattern, [style1, style2, ...])`: a span per
//!   capture group of every match (`()` or `""` skips a group)
//! - `regex_match(text, pattern)`: whether the pattern matches
//! - `level_style(word)`: the theme class for a log level word, or `""`
//! - `builtin(name, text)`: the spans of a built-in highlighter

use super::{Highlighter, Registry};
use crate::style::{Style, theme};
use crate::text::{Span, sanitize};
use regex::Regex;
use rhai::{
    AST, Array, CallFnOptions, Dynamic, Engine, EvalAltResult, ImmutableString, Map, Scope,
};
use std::cell::RefCell;
use std::collections::HashMap;
use std::path::Path;
use std::rc::Rc;

type RhaiResult<T> = Result<T, Box<EvalAltResult>>;

/// A highlighter backed by a compiled Rhai script.
pub struct ScriptHighlighter {
    name: String,
    description: String,
    engine: Engine,
    ast: AST,
    scope: RefCell<Scope<'static>>,
    has_detect: bool,
    styles: RefCell<HashMap<String, Style>>,
}

#[derive(Default)]
struct RegexCache(HashMap<String, Regex>);

impl RegexCache {
    fn get(&mut self, pattern: &str) -> RhaiResult<Regex> {
        if let Some(re) = self.0.get(pattern) {
            return Ok(re.clone());
        }
        let re = Regex::new(pattern).map_err(|e| format!("bad regex '{pattern}': {e}"))?;
        self.0.insert(pattern.to_string(), re.clone());
        Ok(re)
    }
}

/// Maps byte offsets of `text` to character offsets.
fn char_index(text: &str, byte: usize) -> i64 {
    text[..byte].chars().count() as i64
}

fn span_map(start: i64, end: i64, style: Dynamic) -> Map {
    let mut map = Map::new();
    map.insert("start".into(), start.into());
    map.insert("end".into(), end.into());
    map.insert("style".into(), style);
    map
}

fn new_engine() -> Engine {
    let mut engine = Engine::new();
    engine.set_max_operations(2_000_000);
    engine.set_max_call_levels(64);
    engine.set_max_string_size(10 * 1024 * 1024);
    engine.set_max_array_size(1_000_000);
    engine.register_type_with_name::<Style>("Style");

    let cache = Rc::new(RefCell::new(RegexCache::default()));

    engine.register_fn("span", |start: i64, end: i64, style: Dynamic| {
        span_map(start, end, style)
    });

    let c = cache.clone();
    engine.register_fn(
        "regex_spans",
        move |text: ImmutableString, pattern: &str, style: Dynamic| -> RhaiResult<Array> {
            let re = c.borrow_mut().get(pattern)?;
            Ok(re
                .find_iter(&text)
                .map(|m| {
                    span_map(
                        char_index(&text, m.start()),
                        char_index(&text, m.end()),
                        style.clone(),
                    )
                    .into()
                })
                .collect())
        },
    );

    let c = cache.clone();
    engine.register_fn(
        "regex_captures",
        move |text: ImmutableString, pattern: &str, styles: Array| -> RhaiResult<Array> {
            let re = c.borrow_mut().get(pattern)?;
            let mut out = Array::new();
            for caps in re.captures_iter(&text) {
                for (i, style) in styles.iter().enumerate() {
                    let skip = style.is_unit()
                        || style
                            .clone()
                            .into_immutable_string()
                            .is_ok_and(|s| s.is_empty());
                    if let (false, Some(m)) = (skip, caps.get(i + 1)) {
                        let (start, end) =
                            (char_index(&text, m.start()), char_index(&text, m.end()));
                        out.push(span_map(start, end, style.clone()).into());
                    }
                }
            }
            Ok(out)
        },
    );

    let c = cache;
    engine.register_fn(
        "regex_match",
        move |text: &str, pattern: &str| -> RhaiResult<bool> {
            Ok(c.borrow_mut().get(pattern)?.is_match(text))
        },
    );

    engine.register_fn("level_style", |word: &str| -> ImmutableString {
        theme::level(word)
            .and_then(|s| theme::CLASSES.iter().find(|(_, c)| *c == s))
            .map_or("", |(name, _)| name)
            .into()
    });

    engine.register_fn(
        "builtin",
        |name: &str, text: ImmutableString| -> RhaiResult<Array> {
            let registry = Registry::builtin();
            let index = registry
                .index_of(name)
                .ok_or_else(|| format!("no built-in highlighter named '{name}'"))?;
            let highlighted = registry.highlight(index, &sanitize(&text));
            Ok(highlighted
                .spans
                .into_iter()
                .map(|s| {
                    span_map(
                        char_index(&text, s.start),
                        char_index(&text, s.end),
                        Dynamic::from(s.style),
                    )
                    .into()
                })
                .collect())
        },
    );

    engine
}

impl ScriptHighlighter {
    /// Loads a highlighter from a `.rhai` file, named after the file stem.
    pub fn load(path: &Path) -> Result<ScriptHighlighter, String> {
        let source = std::fs::read_to_string(path)
            .map_err(|e| format!("cannot read {}: {e}", path.display()))?;
        let name = path
            .file_stem()
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_else(|| "script".into());
        ScriptHighlighter::from_source(&name, &source)
            .map_err(|e| format!("{}: {e}", path.display()))
    }

    /// Compiles a highlighter from Rhai source code.
    pub fn from_source(name: &str, source: &str) -> Result<ScriptHighlighter, String> {
        let engine = new_engine();
        let ast = engine.compile(source).map_err(|e| e.to_string())?;
        let has = |f: &str, arity: usize| {
            ast.iter_functions()
                .any(|m| m.name == f && m.params.len() == arity)
        };
        if !has("highlight", 1) {
            return Err("script must define fn highlight(text)".into());
        }
        let has_detect = has("detect", 1);
        let has_description = has("description", 0);
        let mut scope = Scope::new();
        engine
            .run_ast_with_scope(&mut scope, &ast)
            .map_err(|e| e.to_string())?;

        let mut highlighter = ScriptHighlighter {
            name: name.to_string(),
            description: String::new(),
            engine,
            ast,
            scope: RefCell::new(scope),
            has_detect,
            styles: RefCell::new(HashMap::new()),
        };
        highlighter.description = if has_description {
            let value = highlighter.call("description", ())?;
            value
                .into_immutable_string()
                .map_err(|t| format!("description() must return a string, got {t}"))?
                .to_string()
        } else {
            source
                .lines()
                .map(str::trim)
                .filter_map(|l| l.strip_prefix("//"))
                .map(|l| l.trim_start_matches(['/', '!']).trim().to_string())
                .find(|l| !l.is_empty())
                .unwrap_or_else(|| format!("Rhai script '{name}'"))
        };
        Ok(highlighter)
    }

    fn call(&self, f: &str, args: impl rhai::FuncArgs) -> Result<Dynamic, String> {
        let options = CallFnOptions::new().eval_ast(false);
        self.engine
            .call_fn_with_options(options, &mut self.scope.borrow_mut(), &self.ast, f, args)
            .map_err(|e| format!("{}: {e}", self.name))
    }

    fn style(&self, value: &Dynamic) -> Result<Style, String> {
        if let Some(style) = value.clone().try_cast::<Style>() {
            return Ok(style);
        }
        let spec = value
            .clone()
            .into_immutable_string()
            .map_err(|t| format!("{}: style must be a string, got {t}", self.name))?;
        if let Some(style) = self.styles.borrow().get(spec.as_str()) {
            return Ok(*style);
        }
        let style = Style::parse(&spec).map_err(|e| format!("{}: {e}", self.name))?;
        self.styles.borrow_mut().insert(spec.to_string(), style);
        Ok(style)
    }

    fn convert(&self, text: &str, value: Dynamic) -> Result<Vec<Span>, String> {
        let items = value
            .try_cast::<Array>()
            .ok_or_else(|| format!("{}: highlight() must return an array", self.name))?;
        let mut offsets: Vec<usize> = text.char_indices().map(|(i, _)| i).collect();
        offsets.push(text.len());
        let byte = |i: i64| offsets[(i.max(0) as usize).min(offsets.len() - 1)];

        let mut spans = Vec::with_capacity(items.len());
        for item in items {
            let (start, end, style) = if item.is_map() {
                let map = item.cast::<Map>();
                let get = |k: &str| map.get(k).cloned().unwrap_or(Dynamic::UNIT);
                (get("start"), get("end"), get("style"))
            } else if item.is_array() {
                let mut arr = item.cast::<Array>().into_iter();
                let mut next = || arr.next().unwrap_or(Dynamic::UNIT);
                (next(), next(), next())
            } else {
                return Err(format!(
                    "{}: a span must be a map or an array, got {}",
                    self.name,
                    item.type_name()
                ));
            };
            let int = |d: Dynamic, what: &str| {
                d.as_int()
                    .map_err(|t| format!("{}: span {what} must be an integer, got {t}", self.name))
            };
            let (start, end) = (int(start, "start")?, int(end, "end")?);
            spans.push(Span::new(byte(start), byte(end), self.style(&style)?));
        }
        Ok(spans)
    }
}

impl std::fmt::Debug for ScriptHighlighter {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ScriptHighlighter")
            .field("name", &self.name)
            .finish_non_exhaustive()
    }
}

impl Highlighter for ScriptHighlighter {
    fn name(&self) -> &str {
        &self.name
    }

    fn description(&self) -> &str {
        &self.description
    }

    fn detect(&self, text: &str) -> bool {
        self.has_detect
            && self
                .call("detect", (text.to_string(),))
                .is_ok_and(|v| v.as_bool().unwrap_or(false))
    }

    fn is_user(&self) -> bool {
        true
    }

    fn highlight(&self, text: &str) -> Result<Vec<Span>, String> {
        let value = self.call("highlight", (text.to_string(),))?;
        self.convert(text, value)
    }
}

/// Loads every `*.rhai` file in `dir`, sorted by name. A missing directory
/// yields nothing; broken scripts are reported as errors.
pub fn load_dir(dir: &Path) -> Vec<Result<ScriptHighlighter, String>> {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return vec![];
    };
    let mut paths: Vec<_> = entries
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| p.extension().is_some_and(|e| e == "rhai"))
        .collect();
    paths.sort();
    paths.iter().map(|p| ScriptHighlighter::load(p)).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::highlight::tests::show;

    fn script(src: &str) -> ScriptHighlighter {
        ScriptHighlighter::from_source("test", src).unwrap()
    }

    fn run(src: &str, text: &str) -> String {
        show(text, &script(src).highlight(text).unwrap())
    }

    fn err(src: &str, text: &str) -> String {
        script(src).highlight(text).unwrap_err()
    }

    #[test]
    fn spans_as_maps_and_arrays() {
        let src = r#"fn highlight(t) { [ #{start: 0, end: 2, style: "error"}, [3, 5, "key"], span(6, 7, "bold") ] }"#;
        assert_eq!(
            run(src, "ab cd e"),
            format!("[ab|error] [cd|key] [e|{:?}]", Style::new().bold())
        );
    }

    #[test]
    fn offsets_are_characters_and_clamped() {
        let src = r#"fn highlight(t) { [[1, 3, "key"], [-5, 1, "error"], [4, 99, "string"]] }"#;
        assert_eq!(run(src, "äöüß¡x"), "[ä|error][öü|key]ß[¡x|string]");
    }

    #[test]
    fn regex_helpers() {
        let src = r#"
            fn highlight(t) {
                let s = regex_spans(t, "\\d+", "number");
                s += regex_captures(t, "(\\w+)=(\\w+)", ["key", ""]);
                s += regex_captures(t, "(x)(y)", [(), "error"]);
                s
            }
        "#;
        assert_eq!(
            run(src, "a=1 ü=b xy"),
            "[a|key]=[1|number] [ü|key]=b x[y|error]"
        );
        assert!(
            err(r#"fn highlight(t) { regex_spans(t, "(", "key") }"#, "x").contains("bad regex")
        );
        assert!(
            err(r#"fn highlight(t) { regex_captures(t, "(", []) }"#, "x").contains("bad regex")
        );
    }

    #[test]
    fn detect_and_description() {
        let h = script(
            r#"
            const MARK = "!!";
            fn description() { "Shouty lines" }
            fn detect(t) { regex_match(t, "^!!") }
            fn highlight(t) { [] }
        "#,
        );
        assert_eq!(h.name(), "test");
        assert_eq!(h.description(), "Shouty lines");
        assert!(h.detect("!! hi"));
        assert!(!h.detect("hi"));
        assert!(h.is_user());
        let no_detect = script("fn highlight(t) { [] }");
        assert!(!no_detect.detect("anything"));
        assert_eq!(no_detect.description(), "Rhai script 'test'");
        let bad_detect = script(r#"fn detect(t) { regex_match(t, "(") } fn highlight(t) { [] }"#);
        assert!(!bad_detect.detect("x"));
    }

    #[test]
    fn description_from_comment() {
        let h = script("//! My fancy highlighter\nfn highlight(t) { [] }");
        assert_eq!(h.description(), "My fancy highlighter");
        let h = script("//\n// second\nfn highlight(t) { [] }");
        assert_eq!(h.description(), "second");
    }

    #[test]
    fn level_style_and_builtin() {
        let src = r#"
            fn highlight(t) {
                let out = [];
                let lvl = level_style("ERROR");
                if lvl != "" { out.push([0, 5, lvl]); }
                if level_style("nope") == "" { out += builtin("json", t.sub_string(6)).map(|s| { s.start += 6; s.end += 6; s }); }
                out
            }
        "#;
        assert_eq!(
            run(src, r#"ERROR {"é":1}"#),
            r#"[ERROR|error] [{|punct]["é"|key][:|punct][1|number][}|punct]"#
        );
        assert!(err(r#"fn highlight(t) { builtin("nope", t) }"#, "x").contains("no built-in"));
    }

    #[test]
    fn reports_bad_results() {
        assert!(err("fn highlight(t) { 42 }", "x").contains("must return an array"));
        assert!(err("fn highlight(t) { [42] }", "x").contains("map or an array"));
        assert!(
            err(r#"fn highlight(t) { [["a", 1, "key"]] }"#, "x")
                .contains("start must be an integer")
        );
        assert!(
            err(r#"fn highlight(t) { [[0, (), "key"]] }"#, "x").contains("end must be an integer")
        );
        assert!(err("fn highlight(t) { [[0, 1, 5]] }", "x").contains("style must be a string"));
        assert!(err(r#"fn highlight(t) { [[0, 1, "blurple"]] }"#, "x").contains("blurple"));
        assert!(err("fn highlight(t) { throw \"nope\" }", "x").contains("nope"));
        assert!(err("fn highlight(t) { loop {} }", "x").contains("test:"));
    }

    #[test]
    fn caches_styles() {
        let h = script(r#"fn highlight(t) { [[0, 1, "red"], [1, 2, "red"]] }"#);
        let spans = h.highlight("ab").unwrap();
        assert_eq!(spans[0].style, spans[1].style);
        assert_eq!(h.styles.borrow().len(), 1);
    }

    #[test]
    fn rejects_bad_scripts() {
        assert!(
            ScriptHighlighter::from_source("x", "fn nope() {}")
                .unwrap_err()
                .contains("fn highlight")
        );
        assert!(ScriptHighlighter::from_source("x", "fn highlight(t) {").is_err());
        assert!(ScriptHighlighter::from_source("x", "throw 1; fn highlight(t) { [] }").is_err());
        assert!(
            ScriptHighlighter::from_source("x", "fn description() { 1 } fn highlight(t) { [] }")
                .is_err()
        );
    }

    #[test]
    fn loads_files_and_dirs() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("b.rhai"), "fn highlight(t) { [] }").unwrap();
        std::fs::write(dir.path().join("a.rhai"), "fn highlight(t) {").unwrap();
        std::fs::write(dir.path().join("notes.txt"), "ignored").unwrap();
        let loaded = load_dir(dir.path());
        assert_eq!(loaded.len(), 2);
        assert!(loaded[0].as_ref().is_err_and(|e| e.contains("a.rhai")));
        assert_eq!(loaded[1].as_ref().unwrap().name(), "b");
        assert!(load_dir(&dir.path().join("missing")).is_empty());
        assert!(
            ScriptHighlighter::load(&dir.path().join("missing.rhai"))
                .unwrap_err()
                .contains("cannot read")
        );
    }
}
