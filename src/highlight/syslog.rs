//! Syslog: classic BSD (RFC 3164) style lines as found in /var/log/syslog,
//! journalctl's short-iso output and RFC 5424 lines.

use super::log::highlight_log;
use super::{Highlighter, Spans};
use crate::style::theme;
use crate::text::Span;
use regex::Regex;
use std::sync::LazyLock;

pub struct Syslog;

static BSD: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"^(<\d+>)?((?:Jan|Feb|Mar|Apr|May|Jun|Jul|Aug|Sep|Oct|Nov|Dec) [ \d]\d \d{2}:\d{2}:\d{2}|\d{4}-\d{2}-\d{2}T\d{2}:\d{2}:\d{2}(?:\.\d+)?(?:Z|[+-]\d{2}:?\d{2})) (\S+) ([^\s:\[]+)(?:(\[)(\d+)(\]))?(:)",
    )
    .expect("valid regex")
});

static RFC5424: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^(<\d+>)(\d) (\S+) (\S+) (\S+) (\S+) (\S+) (-|\[.*?\])").expect("valid regex")
});

impl Highlighter for Syslog {
    fn name(&self) -> &str {
        "syslog"
    }

    fn description(&self) -> &str {
        "Syslog lines (RFC 3164, RFC 5424 and journalctl short/short-iso)"
    }

    fn detect(&self, text: &str) -> bool {
        BSD.is_match(text) || RFC5424.is_match(text)
    }

    fn highlight(&self, text: &str) -> Result<Vec<Span>, String> {
        let mut spans = Spans::new();
        let rest = if let Some(caps) = RFC5424.captures(text) {
            spans.add_groups(
                &caps,
                0,
                &[
                    Some(theme::PUNCT),
                    Some(theme::PUNCT),
                    Some(theme::TIMESTAMP),
                    Some(theme::ADDRESS),
                    Some(theme::FUNCTION),
                    Some(theme::NUMBER),
                    Some(theme::ID),
                    Some(theme::LABEL),
                ],
            );
            caps.get(0).map_or(0, |m| m.end())
        } else if let Some(caps) = BSD.captures(text) {
            spans.add_groups(
                &caps,
                0,
                &[
                    Some(theme::PUNCT),
                    Some(theme::TIMESTAMP),
                    Some(theme::ADDRESS),
                    Some(theme::FUNCTION),
                    Some(theme::PUNCT),
                    Some(theme::NUMBER),
                    Some(theme::PUNCT),
                    Some(theme::PUNCT),
                ],
            );
            caps.get(0).map_or(0, |m| m.end())
        } else {
            0
        };
        highlight_log(&text[rest..], rest, &mut spans);
        Ok(spans.into_vec())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::highlight::tests::hl;

    #[test]
    fn highlights_bsd_syslog() {
        let line = "Oct  1 22:14:15 mymachine su[230]: 'su root' failed for lonvick on /dev/pts/8";
        assert!(Syslog.detect(line));
        assert_eq!(
            hl(&Syslog, line),
            "[Oct  1 22:14:15|timestamp] [mymachine|address] [su|function][[|punct][230|number][]|punct][:|punct] ['su root'|string] failed for lonvick on [/dev/pts/8|path]"
        );
        assert_eq!(
            hl(
                &Syslog,
                "<34>2024-01-02T03:04:05.123+01:00 host kernel: oops"
            ),
            "[<34>|punct][2024-01-02T03:04:05.123+01:00|timestamp] [host|address] [kernel|function][:|punct] oops"
        );
    }

    #[test]
    fn highlights_rfc5424() {
        let line = "<165>1 2003-10-11T22:14:15.003Z mymachine.example.com evntslog - ID47 [exampleSDID@32473 iut=\"3\"] An application event";
        assert!(Syslog.detect(line));
        assert_eq!(
            hl(&Syslog, line),
            "[<165>|punct][1|punct] [2003-10-11T22:14:15.003Z|timestamp] [mymachine.example.com|address] [evntslog|function] [-|number] [ID47|id] [[exampleSDID@32473 iut=\"3\"]|label] An application event"
        );
    }

    #[test]
    fn falls_back_to_log() {
        assert!(!Syslog.detect("hello"));
        assert_eq!(hl(&Syslog, "WARN x"), "[WARN|warn] x");
    }
}
