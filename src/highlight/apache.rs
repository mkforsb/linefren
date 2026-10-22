//! Apache / nginx access logs (Common and Combined Log Format) and Apache
//! error logs.

use super::log::{highlight_log, level_or};
use super::{Highlighter, Spans};
use crate::style::theme;
use crate::text::Span;
use regex::Regex;
use std::sync::LazyLock;

pub struct Apache;

static ACCESS: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r#"^(\S+) (\S+) (\S+) (\[)([^\]]+)(\]) (")(?:([A-Z]+) (\S+)(?: (HTTP/[\d.]+))?|[^"]*)(") (\d{3}) (\d+|-)(?: ("[^"]*") ("[^"]*"))?"#,
    )
    .expect("valid regex")
});

static ERROR: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"^\[([^\]]+)\] \[(?:([\w-]+):)?(\w+)\] \[pid (\d+)(?::tid (\d+))?\](?: \[client ([^\]]+)\])?(?: (AH\d+):)?",
    )
    .expect("valid regex")
});

impl Highlighter for Apache {
    fn name(&self) -> &str {
        "apache"
    }

    fn description(&self) -> &str {
        "Apache/nginx access logs (common & combined) and Apache error logs"
    }

    fn detect(&self, text: &str) -> bool {
        ACCESS.is_match(text) || ERROR.is_match(text)
    }

    fn highlight(&self, text: &str) -> Result<Vec<Span>, String> {
        let mut spans = Spans::new();
        let rest = if let Some(caps) = ACCESS.captures(text) {
            let user = if &caps[3] == "-" {
                theme::PUNCT
            } else {
                theme::VALUE
            };
            let status = theme::http_status(&caps[12]);
            spans.add_groups(
                &caps,
                0,
                &[
                    Some(theme::ADDRESS),
                    Some(theme::PUNCT),
                    Some(user),
                    Some(theme::PUNCT),
                    Some(theme::TIMESTAMP),
                    Some(theme::PUNCT),
                    Some(theme::PUNCT),
                    Some(theme::KEYWORD),
                    Some(theme::PATH),
                    Some(theme::LABEL),
                    Some(theme::PUNCT),
                    Some(status),
                    Some(theme::NUMBER),
                    Some(theme::URL),
                    Some(theme::STRING),
                ],
            );
            caps.get(0).map_or(0, |m| m.end())
        } else if let Some(caps) = ERROR.captures(text) {
            let level = level_or(&caps[3], theme::INFO);
            spans.add_groups(
                &caps,
                0,
                &[
                    Some(theme::TIMESTAMP),
                    Some(theme::LABEL),
                    Some(level),
                    Some(theme::NUMBER),
                    Some(theme::NUMBER),
                    Some(theme::ADDRESS),
                    Some(theme::ID),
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
    fn highlights_combined_log() {
        let line = r#"127.0.0.1 - frank [10/Oct/2000:13:55:36 -0700] "GET /a.gif HTTP/1.0" 404 2326 "http://ex.com/" "Mozilla/4.08" 0.003"#;
        assert!(Apache.detect(line));
        assert_eq!(
            hl(&Apache, line),
            r#"[127.0.0.1|address] [-|punct] [frank|value] [[|punct][10/Oct/2000:13:55:36 -0700|timestamp][]|punct] ["|punct][GET|keyword] [/a.gif|path] [HTTP/1.0|label]["|punct] [404|warn] [2326|number] ["http://ex.com/"|url] ["Mozilla/4.08"|string] [0.003|number]"#
        );
    }

    #[test]
    fn highlights_common_log_with_odd_request() {
        let line = r#"::1 - - [x] "-" 500 -"#;
        assert!(Apache.detect(line));
        assert_eq!(
            hl(&Apache, line),
            r#"[::1|address] [-|punct] [-|punct] [[|punct][x|timestamp][]|punct] ["|punct]-["|punct] [500|error] [-|number]"#
        );
    }

    #[test]
    fn highlights_error_log() {
        let line = "[Wed Oct 11 14:32:52.123 2000] [core:error] [pid 35708:tid 4328636416] [client 72.15.99.187:5000] AH00128: File does not exist: /usr/htdocs/favicon.ico";
        assert!(Apache.detect(line));
        assert_eq!(
            hl(&Apache, line),
            "[[Wed Oct 11 14:32:52.123 2000|timestamp]] [[core|label]:[error|error]] [pid [35708|number]:tid [4328636416|number]] [client [72.15.99.187:5000|address]] [AH00128|id]: File does not exist: [/usr/htdocs/favicon.ico|path]"
        );
        assert_eq!(
            hl(&Apache, "[t] [mpm:loud] [pid 1] hi"),
            "[[t|timestamp]] [[mpm|label]:[loud|info]] [pid [1|number]] hi"
        );
    }

    #[test]
    fn falls_back_to_log() {
        assert!(!Apache.detect("ERROR nope"));
        assert_eq!(hl(&Apache, "ERROR nope"), "[ERROR|error] nope");
    }
}
