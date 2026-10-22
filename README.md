# linefren
[demo.webm](https://github.com/user-attachments/assets/39c80d41-6209-4672-91d3-c61dfc70b120)

A friend for reading unfriendly backtraces and logs, line by line.

linefren shows you one log line at a time (or a few), highlighted, right where
your cursor is. It doesn't take over the screen: like `docker build`, it
redraws a small frame in place and leaves the last frame in your scrollback
when you quit.

```
 linefren  app.log  line 8/19  ◆ auto:json  ⇢ jq .
  8 │ {
    │   "ts": "2024-05-01T12:00:06Z",
    │   "level": "error",
    │   "msg": "query failed",
    │   "err": "connection refused",
    │   "retry_in_ms": 250
    │ }
 j/k line  Space/b page  g/G top/end  / search  p highlighter  H help  q quit
```

## Features

- Reads files, standard input and endless streams: `linefren app.log`,
  `cat app.log | linefren`, `tail -f app.log | linefren`.
- One line at a time by default; `-n N` shows N at a time.
- Arrow, Vim and `less` style keys, with counts (`5j`, `42g`), search
  (`/`, `?`, `n`, `N`) and following a growing input (`G`/`F`).
- `--pipe CMD` runs each line through a shell command (`jq .`, `grep`, `sed`, ...)
  and shows (and highlights) the output. Commands run in parallel, and only as
  far ahead as you're reading.
- `--skip-empty` hides lines that are empty, or whose piped output is.
- Highlighters for generic logs, JSON, logfmt, Apache/nginx, syslog, stack
  traces (Rust, Python, Java, JS, Go) and quoted strings, plus `auto`, which
  picks one per line, and `ansi`, which keeps colors the input already has.
- Pick the highlighter with `-H NAME`, or switch at runtime with the picker
  (`p`, with live preview) or `Tab`.
- Write your own highlighters as [Rhai](https://rhai.rs) scripts.
- When stdout isn't a terminal, linefren prints instead, so
  `linefren -p 'jq -c .user' -s app.log > users.jsonl` works too.

## Installing

```sh
cargo install --path .
```

## Usage

```sh
linefren app.log                              # one line at a time
linefren -n 5 app.log                         # five lines at a time
tail -f app.log | linefren                    # follow a growing log
linefren --follow app.log                     # start at the end
linefren --pipe 'jq .' app.log                # pretty-print each JSON line
linefren -p 'grep -i error' --skip-empty app.log   # just the errors
linefren -H apache access.log                 # pick a highlighter
linefren --rhai my.rhai app.log               # bring your own highlighter
linefren --list-highlighters                  # see them all, with samples
```

| Option | |
|---|---|
| `-n, --lines N` | Lines to show at a time (default 1) |
| `-p, --pipe CMD` | Pipe each line through `sh -c CMD`; `$LINEFREN_LINE` holds the line number |
| `-s, --skip-empty` | Skip empty lines, or lines whose `--pipe` output is empty |
| `-H, --highlighter NAME` | Highlighter to use (default `auto`, or `$LINEFREN_HIGHLIGHTER`) |
| `-r, --rhai FILE` | Load a Rhai highlighter (repeatable) |
| `-l, --list-highlighters` | List highlighters and exit |
| `-S, --chop` | Chop long lines instead of wrapping (scroll with `h`/`l`) |
| `-N, --no-numbers` | Hide line numbers |
| `-f, --follow` | Start at the end and follow new input |
| `--print` | Print instead of viewing (the default when stdout isn't a terminal) |
| `--color WHEN` | `auto`, `always` or `never` (`NO_COLOR` is respected) |
| `-j, --jobs N` | Parallel `--pipe` commands |

A `--pipe` command that prints nothing on stdout but complains on stderr shows
the complaint in red, or is skipped with `--skip-empty`, so
`--pipe 'jq .' --skip-empty` shows only the lines that are JSON.

## Keys

| Keys | |
|---|---|
| `j` `↓` `Enter` | next line (prefix a count: `5j`) |
| `k` `↑` | previous line |
| `Space` `f` `PgDn` / `b` `PgUp` | next / previous page |
| `d` / `u` | half a page down / up |
| `g` `Home` | first line; `42g` goes to line 42 |
| `G` `End` `F` | last line, and keep following a streaming input |
| `h` `←` / `l` `→` / `0` | scroll sideways (with `w` off) / back to the start |
| `/` `?` | search forward / backward (regex; case-insensitive unless it has capitals) |
| `n` / `N` | next / previous match |
| `p` | highlighter picker (`↑↓` to preview, `Enter` to apply, `Esc` to cancel) |
| `Tab` / `Shift-Tab` | next / previous highlighter |
| `+` / `-` | more / fewer lines at a time |
| `w` | toggle wrapping |
| `#` | toggle line numbers |
| `o` | toggle between original lines and `--pipe` output |
| `Esc` | clear search highlighting |
| `H` `F1` | help |
| `q` `Ctrl-C` | quit |

## Highlighters

| Name | For |
|---|---|
| `auto` | Picks per line: your Rhai highlighters first, then `json`, `logfmt`, `apache`, `syslog`, `backtrace`, falling back to `log` |
| `log` | Generic logs: levels, timestamps, strings, numbers, IPs, URLs, UUIDs, `key=value`, embedded JSON |
| `json` | JSON, also pretty-printed or truncated |
| `logfmt` | `key=value` lines |
| `apache` (`nginx`, `clf`) | Access logs (common and combined format) and Apache error logs |
| `syslog` | RFC 3164, RFC 5424 and `journalctl` output |
| `backtrace` | Stack traces from Rust, Python, Java/JVM, JavaScript and Go |
| `strings` | Quoted `"strings"`, `'strings'` and `` `strings` `` |
| `ansi` | Keeps the input's own colors (e.g. from `--pipe 'grep --color=always x'`) |
| `none` | Nothing |

### Rhai highlighters

Scripts in `~/.config/linefren/highlighters/*.rhai` (or under `$XDG_CONFIG_HOME`,
or `$LINEFREN_CONFIG_DIR/highlighters`) are loaded automatically; `--rhai FILE`
loads one explicitly. A highlighter is named after its file and defines
`highlight(text)`, which returns spans:

```rhai
//! Makes request ids and user mentions stand out

fn highlight(text) {
    let spans = regex_spans(text, "\\breq-[0-9a-f]+\\b", "bold black on yellow");
    spans += regex_spans(text, "@\\w+", "magenta");
    // Spans can also be made by hand: [start, end, style] or a map.
    let todo = text.index_of("TODO");
    if todo >= 0 {
        spans.push([todo, todo + 4, "reverse"]);
        spans.push(#{ start: 0, end: todo, style: "dim" });
    }
    spans
}

// Optional: claim lines for `auto`.
fn detect(text) { text.starts_with("req-") }
```

The first comment line (or a `description()` function) is what the picker
shows. Offsets count characters, the end is exclusive, and earlier spans win
where spans overlap. Styles are words like `bold`, `dim`, `italic`, `underline`,
`reverse`, colors (`red`, `bright_blue`, `#ff8800`, `208`), `on <color>` for
backgrounds, or theme classes: `key`, `string`, `number`, `literal`, `punct`,
`timestamp`, `error`, `warn`, `info`, `debug`, `trace`, `address`, `url`,
`path`, `function`, `keyword`, `label`, `id`, `value`, `dim`.

Helpers:

| Function | |
|---|---|
| `span(start, end, style)` | a span |
| `regex_spans(text, pattern, style)` | a span per match |
| `regex_captures(text, pattern, [style, ...])` | a span per capture group (`""` skips one) |
| `regex_match(text, pattern)` | whether it matches |
| `level_style(word)` | the theme class for a log level word (`"error"`, `"warn"`, ...) or `""` |
| `builtin(name, text)` | spans from a built-in highlighter |

See [`examples/highlighters`](examples/highlighters) for a Kubernetes klog
highlighter that joins `auto` detection and reuses the built-in `log`
highlighter for messages. Try it with
`linefren --rhai examples/highlighters/klog.rhai examples/sample.log`.

## How it draws

linefren never switches to the alternate screen. Each frame is drawn from the
cursor's line downwards. The next frame moves the cursor back up over the
previous one (`ESC[nA`) and walks down it, leaving unchanged rows alone and
erasing and rewriting only the rows that differ, so a spinner tick rewrites
just the header. Nothing is blanked first, so there's no flicker even on
terminals that ignore the synchronized-update sequences each frame is wrapped
in. After a resize, which may rewrap the screen, the frame is cleared
(`ESC[J`) and drawn in full. Frames are
capped below the terminal height, rows never exceed its width, and the header
and footer bars are filled with "erase line" rather than padding spaces. When
you quit, the last frame (minus the key hints) stays put. Keys are read from
`/dev/tty`, so this works with piped input too.

## Development

```sh
cargo test                  # unit, CLI and pseudo-terminal end-to-end tests
cargo cov                   # coverage (cargo-llvm-cov), fails below 95% of lines
cargo cov-html              # browsable coverage report
```

The end-to-end tests run the real binary in a pseudo terminal and check the
screen through a vt100 emulator. The coverage alias counts those runs of the
binary as well as the unit tests, so the number reflects what actually gets
exercised. At the time of writing: 99.2% of lines, 99.2% of regions and 99.0%
of functions. What's left is mostly error handling for `sh` failing to start
and the Windows shell branch. If you switch toolchains (say, to nightly for
`--branch`), run `cargo llvm-cov clean` first; leftover profiles from another
toolchain skew the report.

## License

MIT
