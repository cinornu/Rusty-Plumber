use aho_corasick::{AhoCorasick, AhoCorasickBuilder, MatchKind};
use std::sync::Arc;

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

#[derive(Clone, Debug)]
struct CompiledMatcher {
    ac: AhoCorasick,
    meta: Vec<(u8, bool)>, // (severity, is_ascii)
}

#[derive(Clone, Debug)]
pub struct HighlightRules {
    pub enabled: bool,
    warn: Vec<String>,
    error: Vec<String>,
    critical: Vec<String>,
    compiled: Option<Arc<CompiledMatcher>>,
}

impl PartialEq for HighlightRules {
    fn eq(&self, other: &Self) -> bool {
        self.enabled == other.enabled
            && self.warn == other.warn
            && self.error == other.error
            && self.critical == other.critical
    }
}

impl Eq for HighlightRules {}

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

fn compile_matcher(
    critical: &[String],
    error: &[String],
    warn: &[String],
) -> Option<Arc<CompiledMatcher>> {
    let total = critical.len() + error.len() + warn.len();
    if total == 0 {
        return None;
    }
    let mut patterns: Vec<&str> = Vec::with_capacity(total);
    let mut meta: Vec<(u8, bool)> = Vec::with_capacity(total);
    for (severity, list) in [(CRITICAL, critical), (ERROR, error), (WARN, warn)] {
        for kw in list {
            patterns.push(kw.as_str());
            meta.push((severity, kw.is_ascii()));
        }
    }
    let ac = AhoCorasickBuilder::new()
        .ascii_case_insensitive(true)
        .match_kind(MatchKind::Standard)
        .build(&patterns)
        .ok()?;
    Some(Arc::new(CompiledMatcher { ac, meta }))
}

impl HighlightRules {
    pub fn new(enabled: bool, warn: &str, error: &str, critical: &str) -> Self {
        let warn = parse_keywords(warn);
        let error = parse_keywords(error);
        let critical = parse_keywords(critical);
        let compiled = if enabled {
            compile_matcher(&critical, &error, &warn)
        } else {
            None
        };
        Self {
            enabled,
            warn,
            error,
            critical,
            compiled,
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

pub const MAX_LINE_BYTES: usize = 256 * 1024;

/// Match highlight keywords against a rendered terminal row string.
/// Returns `(max_severity, spans)` where each span is `(byte_start, byte_end, severity)`
/// in `text`, sorted and non-overlapping. Higher severity wins on overlap.
pub fn match_line(text: &str, rules: &HighlightRules) -> (u8, Vec<(usize, usize, u8)>) {
    let Some(compiled) = rules.compiled.as_deref() else {
        return (NONE, Vec::new());
    };
    if !rules.enabled || text.is_empty() {
        return (NONE, Vec::new());
    }
    let text = if text.len() > MAX_LINE_BYTES {
        &text[..text.floor_char_boundary(MAX_LINE_BYTES)]
    } else {
        text
    };
    let mut masks: [Vec<u64>; 3] = [Vec::new(), Vec::new(), Vec::new()];
    let mut any = false;
    for m in compiled.ac.find_overlapping_iter(text) {
        let start = m.start();
        let end = m.end();
        let len = end - start;
        if len == 0
            || len > MAX_KEYWORD_BYTES
            || !text.is_char_boundary(start)
            || !text.is_char_boundary(end)
        {
            continue;
        }
        let (severity, ascii_kw) = compiled.meta[m.pattern().as_usize()];
        if boundary_ok(text, start, end, ascii_kw) {
            let bucket = &mut masks[(severity - 1) as usize];
            if bucket.is_empty() {
                bucket.resize(text.len(), 0);
            }
            bucket[start] |= 1u64 << (len - 1);
            any = true;
        }
    }
    if !any {
        return (NONE, Vec::new());
    }
    let mut occupied = vec![false; text.len()];
    let mut by_level: [Vec<(usize, usize, u8)>; 3] = [Vec::new(), Vec::new(), Vec::new()];
    let mut max_severity = NONE;
    for severity in [CRITICAL, ERROR, WARN] {
        let bucket = &masks[(severity - 1) as usize];
        if bucket.is_empty() {
            continue;
        }
        let out = &mut by_level[(severity - 1) as usize];
        for (start, &mask) in bucket.iter().enumerate() {
            let mut bits = mask;
            while bits != 0 {
                let bit = 63 - bits.leading_zeros();
                let len = (bit + 1) as usize;
                bits &= !(1u64 << bit);
                let end = start + len;
                if !occupied[start..end].iter().any(|&b| b) {
                    occupied[start..end].fill(true);
                    out.push((start, end, severity));
                    max_severity = max_severity.max(severity);
                    break;
                }
            }
        }
    }
    let total = by_level[0].len() + by_level[1].len() + by_level[2].len();
    if total == 0 {
        return (NONE, Vec::new());
    }
    // Linear 3-way merge of already start-sorted non-overlapping severity spans (O(N), no sort).
    let mut spans = Vec::with_capacity(total);
    let mut idx = [0usize; 3];
    while spans.len() < total {
        let mut best_lvl = 0usize;
        let mut best_start = usize::MAX;
        for lvl in 0..3 {
            if let Some(&(s, _, _)) = by_level[lvl].get(idx[lvl])
                && s < best_start
            {
                best_start = s;
                best_lvl = lvl;
            }
        }
        spans.push(by_level[best_lvl][idx[best_lvl]]);
        idx[best_lvl] += 1;
    }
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

        // Worst-case overlapping repeated symbol lists across all 3 severities stay O(N) memory.
        let list = (1..=40)
            .map(|n| ".".repeat(n))
            .collect::<Vec<_>>()
            .join(",");
        let dense = HighlightRules::new(true, &list, &list, &list);
        let (dmax, dspans) = match_line(&huge, &dense);
        assert_eq!(dmax, CRITICAL);
        assert_eq!(dspans.len(), (500 * 250) / 40);
    }

    #[test]
    fn shorter_lower_severity_candidate_survives_when_longer_overlaps_higher() {
        let rules = HighlightRules::new(true, ".., .", "", "!!");
        let line = ".!!";
        let (max, spans) = match_line(line, &rules);
        assert_eq!(max, CRITICAL);
        assert_eq!(spans, vec![(0, 1, WARN), (1, 3, CRITICAL)]);

        let rules2 = HighlightRules::new(true, "..!, .", "", "!");
        let (max2, spans2) = match_line("..!", &rules2);
        assert_eq!(max2, CRITICAL);
        assert_eq!(spans2, vec![(0, 1, WARN), (1, 2, WARN), (2, 3, CRITICAL)]);
    }

    #[test]
    fn bulk_highlight_throughput_handles_normal_and_matched_lines() {
        let rules = HighlightRules::default();
        let plain = "2026-12-23T00:00:00Z INFO worker-01 processed request id=987654321 ok\n";
        let alert = "2026-12-23T00:00:00Z [WARN] disk latency high; ERROR retry 실패\n";
        let mut hits = 0usize;
        for i in 0..5_000 {
            let line = if i % 20 == 0 { alert } else { plain };
            let (sev, spans) = match_line(line, &rules);
            if i % 20 == 0 {
                assert_eq!(sev, ERROR);
                assert_eq!(spans.len(), 3);
                hits += spans.len();
            } else {
                assert_eq!(sev, NONE);
                assert!(spans.is_empty());
            }
        }
        assert_eq!(hits, 250 * 3);
    }
}
