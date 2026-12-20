pub const NONE: u8 = 0;
pub const WARN: u8 = 1;
pub const ERROR: u8 = 2;
pub const CRITICAL: u8 = 3;

pub const DEFAULT_WARN: &str = "CAUTION, WARN, WARNING, 주의, 경고";
pub const DEFAULT_ERROR: &str = "ERROR, FAILED, 오류, 실패";
pub const DEFAULT_CRITICAL: &str = "CRITICAL, FATAL, 심각, 치명적";
pub const DEFAULT_WARN_COLOR: &str = "#f0c674";
pub const DEFAULT_ERROR_COLOR: &str = "#ff8182";
pub const DEFAULT_CRITICAL_COLOR: &str = "#ff5572";

const MAX_KEYWORDS: usize = 64;
const MAX_KEYWORD_BYTES: usize = 64;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HighlightRules {
    pub enabled: bool,
    warn: Vec<String>,
    error: Vec<String>,
    critical: Vec<String>,
}

impl Default for HighlightRules {
    fn default() -> Self {
        Self::new(true, DEFAULT_WARN, DEFAULT_ERROR, DEFAULT_CRITICAL)
    }
}

fn parse_keywords(raw: &str) -> Vec<String> {
    let mut list = Vec::new();
    for part in raw.split(',') {
        let trimmed = part.trim();
        if trimmed.is_empty() || trimmed.len() > MAX_KEYWORD_BYTES {
            continue;
        }
        let folded = trimmed.to_ascii_lowercase();
        if !list.contains(&folded) {
            list.push(folded);
            if list.len() == MAX_KEYWORDS {
                break;
            }
        }
    }
    list
}

impl HighlightRules {
    pub fn new(enabled: bool, warn: &str, error: &str, critical: &str) -> Self {
        Self {
            enabled,
            warn: parse_keywords(warn),
            error: parse_keywords(error),
            critical: parse_keywords(critical),
        }
    }

    pub fn is_empty(&self) -> bool {
        self.warn.is_empty() && self.error.is_empty() && self.critical.is_empty()
    }
}

pub fn is_valid_hex_color(value: &str) -> bool {
    let bytes = value.as_bytes();
    bytes.len() == 7 && bytes[0] == b'#' && bytes[1..].iter().all(|b| b.is_ascii_hexdigit())
}

pub fn valid_keyword_list(raw: &str) -> bool {
    if raw.len() > 1024 {
        return false;
    }
    let mut seen = Vec::new();
    for part in raw.split(',') {
        let trimmed = part.trim();
        if trimmed.is_empty() {
            continue;
        }
        if trimmed.len() > MAX_KEYWORD_BYTES {
            return false;
        }
        let folded = trimmed.to_ascii_lowercase();
        if !seen.contains(&folded) {
            seen.push(folded);
            if seen.len() > MAX_KEYWORDS {
                return false;
            }
        }
    }
    true
}

fn is_word_char(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

fn boundary_ok(text: &str, start: usize, end: usize, ascii_keyword: bool) -> bool {
    let prev_ok = text[..start]
        .chars()
        .next_back()
        .is_none_or(|c| !is_word_char(c));
    if !prev_ok {
        return false;
    }
    let next = text[end..].chars().next();
    if ascii_keyword {
        next.is_none_or(|c| !is_word_char(c))
    } else {
        next.is_none_or(|c| !c.is_ascii_alphanumeric() && c != '_')
    }
}

/// Match highlight keywords against a rendered terminal row string.
/// Returns `(max_severity, spans)` where each span is `(byte_start, byte_end, severity)`
/// in `text`, sorted and non-overlapping. Higher severity wins on overlap.
pub fn match_line(text: &str, rules: &HighlightRules) -> (u8, Vec<(usize, usize, u8)>) {
    if !rules.enabled || text.is_empty() || rules.is_empty() {
        return (NONE, Vec::new());
    }
    // ASCII-only lowercasing preserves exact UTF-8 byte lengths and char boundaries.
    let folded = text.to_ascii_lowercase();
    let mut occupied = vec![false; text.len()];
    let mut spans: Vec<(usize, usize, u8)> = Vec::new();
    for (severity, keywords) in [
        (CRITICAL, &rules.critical),
        (ERROR, &rules.error),
        (WARN, &rules.warn),
    ] {
        if keywords.is_empty() {
            continue;
        }
        let mut level_cands: Vec<(usize, usize)> = Vec::new();
        for kw in keywords {
            let ascii_kw = kw.is_ascii();
            let mut offset = 0;
            while let Some(pos) = folded[offset..].find(kw.as_str()) {
                let start = offset + pos;
                let end = start + kw.len();
                if boundary_ok(text, start, end, ascii_kw)
                    && !occupied[start..end].iter().any(|&b| b)
                {
                    level_cands.push((start, end));
                }
                offset = start + folded[start..].chars().next().map_or(1, char::len_utf8);
            }
        }
        level_cands
            .sort_unstable_by(|a, b| a.0.cmp(&b.0).then_with(|| (b.1 - b.0).cmp(&(a.1 - a.0))));
        for (start, end) in level_cands {
            if !occupied[start..end].iter().any(|&b| b) {
                occupied[start..end].fill(true);
                spans.push((start, end, severity));
            }
        }
    }
    if spans.is_empty() {
        return (NONE, Vec::new());
    }
    spans.sort_unstable_by_key(|s| s.0);
    let max_severity = spans.iter().map(|s| s.2).max().unwrap_or(NONE);
    (max_severity, spans)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_rules_match_t09_and_word_boundaries() {
        let rules = HighlightRules::default();
        let line = "warning [ERROR] (CAUTION) warningsample my_warning preERROR";
        let (max, spans) = match_line(line, &rules);
        assert_eq!(max, ERROR);
        let matched: Vec<(&str, u8)> = spans
            .iter()
            .map(|&(s, e, lvl)| (&line[s..e], lvl))
            .collect();
        assert_eq!(
            matched,
            vec![("warning", WARN), ("ERROR", ERROR), ("CAUTION", WARN)]
        );
    }

    #[test]
    fn korean_keywords_respect_word_start_and_utf8_boundaries() {
        let rules = HighlightRules::default();
        let line = "[경고] 오류 발생, 실패했습니다, 무경고, 심각: 중단";
        let (max, spans) = match_line(line, &rules);
        assert_eq!(max, CRITICAL);
        let matched: Vec<(&str, u8)> = spans
            .iter()
            .map(|&(s, e, lvl)| (&line[s..e], lvl))
            .collect();
        assert_eq!(
            matched,
            vec![
                ("경고", WARN),
                ("오류", ERROR),
                ("실패", ERROR),
                ("심각", CRITICAL),
            ]
        );
    }

    #[test]
    fn severity_precedence_and_disabled_rules() {
        let rules = HighlightRules::new(true, "fatal, warn", "error", "fatal");
        let line = "warn fatal error";
        let (max, spans) = match_line(line, &rules);
        assert_eq!(max, CRITICAL);
        assert_eq!(
            spans,
            vec![(0, 4, WARN), (5, 10, CRITICAL), (11, 16, ERROR)]
        );

        let off = HighlightRules::new(false, DEFAULT_WARN, DEFAULT_ERROR, DEFAULT_CRITICAL);
        assert_eq!(match_line("ERROR CRITICAL warning", &off), (NONE, vec![]));
    }

    #[test]
    fn hex_color_validation() {
        assert!(is_valid_hex_color("#f0c674"));
        assert!(is_valid_hex_color("#FF8182"));
        assert!(!is_valid_hex_color("f0c674"));
        assert!(!is_valid_hex_color("#fff"));
        assert!(!is_valid_hex_color("#gggggg"));
    }

    #[test]
    fn keyword_list_validation_matches_parser_limits() {
        assert!(valid_keyword_list(DEFAULT_WARN));
        assert!(valid_keyword_list(&"a".repeat(64)));
        assert!(!valid_keyword_list(&"a".repeat(65)));
        assert!(!valid_keyword_list(&"가".repeat(22)));
        let exact_64 = (0..64)
            .map(|i| format!("k{i}"))
            .collect::<Vec<_>>()
            .join(", ");
        assert!(valid_keyword_list(&exact_64));
        let over_64 = (0..65)
            .map(|i| format!("k{i}"))
            .collect::<Vec<_>>()
            .join(", ");
        assert!(!valid_keyword_list(&over_64));
    }

    #[test]
    fn repeated_symbol_keyword_stays_linear() {
        let rules = HighlightRules::new(true, ".", "", "");
        let huge = ".".repeat(500 * 250);
        let (max, spans) = match_line(&huge, &rules);
        assert_eq!(max, WARN);
        assert_eq!(spans.len(), 500 * 250);
    }
}
