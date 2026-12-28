use serde::{Deserialize, Serialize};
use std::{
    io::{self, Read, Write},
    path::Path,
};

const MAX_SETTINGS_BYTES: u64 = 512 * 1024;
const MAX_APP_VERSION_BYTES: usize = 32;
const MAX_LANGUAGE_BYTES: usize = 16;
const MAX_FONT_BYTES: usize = 256;
const MAX_SHORTCUT_BYTES: usize = 64;
const DEFAULT_MONO_FONT: &str = "Yeomil Mono";

fn legacy_app_version() -> String {
    String::new()
}

#[derive(Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct Settings {
    schema: u32,
    #[serde(default = "legacy_app_version")]
    app_version: String,
    complete: bool,
    language: String,
    gpu: bool,
    fps: u32,
    font: String,
    fallback_font: String,
    record_history: bool,
    workspace_mode: u8,
    history_lines: u32,
    archive_mib: u32,
    memory_warning_mib: u32,
    lock_minutes: u32,
    welcome_art: String,
    welcome_image: String,
    show_image: bool,
    size: i32,
    light: bool,
    right: i32,
    extended_controls: bool,
    copy: String,
    paste: String,
    recover_output: bool,
    highlight_enabled: bool,
    highlight_preserve_colors: bool,
    highlight_warn: String,
    highlight_error: String,
    highlight_critical: String,
    highlight_warn_color: String,
    highlight_error_color: String,
    highlight_critical_color: String,
    log_enabled: bool,
    log_dir: String,
    log_buffer_mib: u32,
    log_flush_secs: u32,
    ai_api_enabled: bool,
    ai_mcp_applied: bool,
    ai_mcp_server_key: String,
    ai_mcp_local_destination: bool,
    ai_mcp_client_name: String,
    update_mode: u8,
    last_update_check: i64,
    last_update_attempt: i64,
}
impl Default for Settings {
    fn default() -> Self {
        Self {
            schema: 1,
            app_version: env!("CARGO_PKG_VERSION").into(),
            complete: false,
            language: "ko".into(),
            gpu: false,
            fps: crate::default_fps(),
            font: String::new(),
            fallback_font: String::new(),
            record_history: true,
            workspace_mode: 0,
            history_lines: 2048,
            archive_mib: 4,
            memory_warning_mib: 1024,
            lock_minutes: 0,
            welcome_art: String::new(),
            welcome_image: String::new(),
            show_image: false,
            size: 10,
            light: false,
            right: 0,
            extended_controls: false,
            copy: "Ctrl+Shift+C".into(),
            paste: "Ctrl+Shift+V".into(),
            recover_output: false,
            highlight_enabled: true,
            highlight_preserve_colors: false,
            highlight_warn: crate::highlight::DEFAULT_WARN.into(),
            highlight_error: crate::highlight::DEFAULT_ERROR.into(),
            highlight_critical: crate::highlight::DEFAULT_CRITICAL.into(),
            highlight_warn_color: crate::highlight::DEFAULT_WARN_COLOR.into(),
            highlight_error_color: crate::highlight::DEFAULT_ERROR_COLOR.into(),
            highlight_critical_color: crate::highlight::DEFAULT_CRITICAL_COLOR.into(),
            log_enabled: false,
            log_dir: String::new(),
            log_buffer_mib: crate::logger::DEFAULT_BUFFER_MIB,
            log_flush_secs: crate::logger::DEFAULT_FLUSH_SECS,
            ai_api_enabled: false,
            ai_mcp_applied: false,
            ai_mcp_server_key: "rusty-plumber".into(),
            ai_mcp_local_destination: false,
            ai_mcp_client_name: String::new(),
            update_mode: 1,
            last_update_check: 0,
            last_update_attempt: 0,
        }
    }
}
pub fn parse_art(text: &str) -> io::Result<Vec<crate::ffi::ArtSpan>> {
    use crate::ffi::ArtSpan;
    let invalid = || io::Error::other("Invalid welcome art");
    if text.len() > 65536 {
        return Err(invalid());
    }
    let (mut fg, mut bg, mut bold) = (256, 257, false);
    let mut spans: Vec<ArtSpan> = Vec::new();
    let mut chars = text.chars();
    while let Some(c) = chars.next() {
        if c == '\x1b' {
            let rest = chars.as_str().strip_prefix('[').ok_or_else(invalid)?;
            let (codes, rest) = rest.split_once('m').ok_or_else(invalid)?;
            if codes.len() > 64 || !codes.bytes().all(|b| b.is_ascii_digit() || b == b';') {
                return Err(invalid());
            }
            let mut codes = codes.split(';').map(|s| {
                if s.is_empty() {
                    Some(0)
                } else {
                    s.parse::<u8>().ok().map(u32::from)
                }
            });
            while let Some(code) = codes.next() {
                let code = code.ok_or_else(invalid)?;
                match code {
                    0 => (fg, bg, bold) = (256, 257, false),
                    1 | 22 => bold = code == 1,
                    30..=37 => fg = code - 30,
                    90..=97 => fg = code - 90 + 8,
                    39 => fg = 256,
                    40..=47 => bg = code - 40,
                    100..=107 => bg = code - 100 + 8,
                    49 => bg = 257,
                    38 | 48 => {
                        let mut next = || codes.next().flatten().ok_or_else(invalid);
                        let color = match next()? {
                            5 => next()?,
                            2 => 0xff000000 | (next()? << 16) | (next()? << 8) | next()?,
                            _ => return Err(invalid()),
                        };
                        if code == 38 { fg = color } else { bg = color }
                    }
                    _ => return Err(invalid()),
                }
            }
            chars = rest.chars();
            continue;
        }
        if c == '$' {
            match chars.clone().next() {
                Some(n @ '1'..='9') => {
                    chars.next();
                    fg = n as u32 - '0' as u32;
                    continue;
                }
                Some('$') => {
                    chars.next();
                }
                _ => {}
            }
        }
        if c.is_control() && !matches!(c, '\n' | '\t') {
            return Err(invalid());
        }
        if spans
            .last()
            .is_none_or(|s| (s.fg, s.bg, s.bold) != (fg, bg, bold))
        {
            spans.push(ArtSpan {
                text: String::new(),
                fg,
                bg,
                bold,
            });
        }
        spans.last_mut().unwrap().text.push(c);
    }
    Ok(spans)
}

fn valid_mcp_server_key(key: &str) -> bool {
    !key.is_empty()
        && key.len() <= 64
        && key
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
}

fn valid_mcp_client_name(name: &str) -> bool {
    name.chars().count() <= 64 && !name.chars().any(|c| c.is_control())
}

impl Settings {
    fn validate(&self) -> io::Result<()> {
        if self.schema != 1
            || !(2048..=8192).contains(&self.history_lines)
            || !(4..=16).contains(&self.archive_mib)
            || !(64..=65536).contains(&self.memory_warning_mib)
            || self.workspace_mode > 3
            || self.update_mode > 2
            || self.last_update_check < 0
            || self.last_update_attempt < 0
            || self.lock_minutes > 1440
            || parse_art(&self.welcome_art).is_err()
            || self.welcome_image.len() > 384 * 1024
            || !matches!(self.fps, 30 | 60 | 120)
            || !(6..=48).contains(&self.size)
            || !(0..=3).contains(&self.right)
            || (self.recover_output && (!self.record_history || self.workspace_mode == 0))
            || !crate::highlight::valid_keyword_list(&self.highlight_warn)
            || !crate::highlight::valid_keyword_list(&self.highlight_error)
            || !crate::highlight::valid_keyword_list(&self.highlight_critical)
            || !crate::highlight::is_valid_hex_color(&self.highlight_warn_color)
            || !crate::highlight::is_valid_hex_color(&self.highlight_error_color)
            || !crate::highlight::is_valid_hex_color(&self.highlight_critical_color)
            || !crate::logger::valid_log_dir(&self.log_dir)
            || !crate::logger::valid_buffer_mib(self.log_buffer_mib)
            || !crate::logger::valid_flush_secs(self.log_flush_secs)
            || !valid_mcp_server_key(&self.ai_mcp_server_key)
            || !valid_mcp_client_name(&self.ai_mcp_client_name)
            || self.app_version.len() > MAX_APP_VERSION_BYTES
            || self.app_version.chars().any(|c| c.is_control())
            || self.language.len() > MAX_LANGUAGE_BYTES
            || self.font.len() > MAX_FONT_BYTES
            || self.fallback_font.len() > MAX_FONT_BYTES
            || self.copy.len() > MAX_SHORTCUT_BYTES
            || self.paste.len() > MAX_SHORTCUT_BYTES
        {
            return Err(io::Error::other("Invalid settings or unsupported version"));
        }
        Ok(())
    }
}
fn write_settings_file(path: &Path, s: &Settings) -> io::Result<()> {
    let parent = path.parent().unwrap();
    crate::paths::ensure_directory(parent)?;
    crate::paths::check_entry(path)?;
    let mut tmp = tempfile::NamedTempFile::new_in(parent)?;
    tmp.write_all(toml::to_string(s).map_err(io::Error::other)?.as_bytes())?;
    tmp.as_file().sync_all()?;
    tmp.persist(path)?;
    Ok(())
}

pub fn load_settings(root: String) -> io::Result<String> {
    let path = crate::paths::settings_read_path(Path::new(&root));
    crate::paths::check_directory(path.parent().unwrap())?;
    crate::paths::check_entry(&path)?;
    let (mut s, from_disk): (Settings, bool) = match std::fs::File::open(&path) {
        Ok(file) => {
            if !file.metadata()?.is_file() {
                return Err(io::Error::other("Invalid settings file"));
            }
            let mut bytes = Vec::new();
            file.take(MAX_SETTINGS_BYTES + 1).read_to_end(&mut bytes)?;
            if bytes.len() as u64 > MAX_SETTINGS_BYTES {
                return Err(io::Error::other("Settings file exceeds size limit"));
            }
            let text = String::from_utf8(bytes)
                .map_err(|_| io::Error::other("Invalid UTF-8 in settings"))?;
            (
                toml::from_str(&text).map_err(|_| io::Error::other("Invalid TOML"))?,
                true,
            )
        }
        Err(e) if e.kind() == io::ErrorKind::NotFound => (Settings::default(), false),
        Err(e) => return Err(e),
    };
    s.validate()?;
    if from_disk && (s.app_version.is_empty() || s.app_version == "0.1.0") {
        s.font = DEFAULT_MONO_FONT.into();
        s.app_version = env!("CARGO_PKG_VERSION").into();
        let _ = write_settings_file(&path, &s);
    }
    Ok(serde_json::to_string(&s)?)
}
pub fn store_settings(root: String, data: String) -> io::Result<()> {
    let mut s: Settings = serde_json::from_str(&data)?;
    if s.app_version.is_empty() {
        s.app_version = env!("CARGO_PKG_VERSION").into();
    }
    s.validate()?;
    let path = crate::paths::settings_write_path(Path::new(&root));
    write_settings_file(&path, &s)
}
#[test]
fn defaults_and_roundtrip() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().to_str().unwrap().to_owned();
    let mut s: Settings = serde_json::from_str(&load_settings(path.clone()).unwrap()).unwrap();
    assert!(!s.gpu && !s.complete && s.fps == 60);
    assert_eq!(s.size, 10);
    assert!(s.font.is_empty());
    assert_eq!(s.language, "ko");
    assert!(!s.recover_output && !s.extended_controls);
    s.recover_output = true;
    assert!(s.validate().is_err());
    s.recover_output = false;
    std::fs::write(dir.path().join("settings.toml"), "schema = 1\nsize = 12\n").unwrap();
    let old: Settings = serde_json::from_str(&load_settings(path.clone()).unwrap()).unwrap();
    assert_eq!(old.size, 12);
    assert!(old.fallback_font.is_empty());
    assert_eq!(old.lock_minutes, 0);
    assert!(old.record_history);
    assert!(old.welcome_image.is_empty());
    assert!(!old.show_image);
    assert_eq!(old.workspace_mode, 0);
    assert!(!old.recover_output && !old.extended_controls);
    s.workspace_mode = 4;
    assert!(s.validate().is_err());
    s.workspace_mode = 3;
    s.record_history = false;
    s.recover_output = true;
    assert!(s.validate().is_err());
    s.recover_output = false;
    assert_eq!((old.history_lines, old.archive_mib), (2048, 4));
    assert_eq!(old.memory_warning_mib, 1024);
    s.history_lines = 8193;
    assert!(s.validate().is_err());
    s.history_lines = 8192;
    s.archive_mib = 17;
    assert!(s.validate().is_err());
    s.archive_mib = 16;
    s.memory_warning_mib = 63;
    assert!(s.validate().is_err());
    s.memory_warning_mib = 65537;
    assert!(s.validate().is_err());
    s.memory_warning_mib = 2048;
    s.welcome_image = "x".repeat(384 * 1024 + 1);
    assert!(s.validate().is_err());
    s.welcome_image = String::new();
    assert!(s.validate().is_ok());
    s.welcome_image = "iVBORw0KGgo=".into();
    s.show_image = true;
    s.welcome_art = "  /\\  한글\n  \x1b[38;2;217;79;112m~~\x1b[0m".into();
    s.fallback_font = "Test fallback".into();
    s.language = "en".into();
    s.size = 11;
    s.fps = 120;
    s.extended_controls = true;
    s.complete = true;
    let data = serde_json::to_string(&s).unwrap();
    store_settings(path.clone(), data.clone()).unwrap();
    assert_eq!(load_settings(path.clone()).unwrap(), data);
    s.record_history = true;
    s.recover_output = true;
    assert!(s.validate().is_ok());
    let data = serde_json::to_string(&s).unwrap();
    store_settings(path.clone(), data.clone()).unwrap();
    assert_eq!(load_settings(path).unwrap(), data);
}

#[test]
fn highlight_settings_validation_and_roundtrip() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().to_str().unwrap().to_owned();
    let defaults: Settings = serde_json::from_str(&load_settings(path.clone()).unwrap()).unwrap();
    assert!(defaults.highlight_enabled);
    assert!(!defaults.highlight_preserve_colors);
    assert_eq!(
        defaults.highlight_warn,
        "CAUTION, WARN, WARNING, 주의, 경고"
    );
    assert_eq!(defaults.highlight_error, "ERROR, FAILED, 오류, 실패");
    assert_eq!(defaults.highlight_critical, "CRITICAL, FATAL, 심각, 치명적");
    assert_eq!(defaults.highlight_warn_color, "#f0c674");
    assert_eq!(defaults.highlight_error_color, "#ff8182");
    assert_eq!(defaults.highlight_critical_color, "#ff5572");
    assert!(defaults.validate().is_ok());
    std::fs::write(
        dir.path().join("settings.toml"),
        "schema = 1\nlanguage = \"en\"\nsize = 11\n",
    )
    .unwrap();
    let legacy: Settings = serde_json::from_str(&load_settings(path.clone()).unwrap()).unwrap();
    assert_eq!(legacy.language, "en");
    assert_eq!(legacy.size, 11);
    assert!(legacy.highlight_enabled);
    assert!(!legacy.highlight_preserve_colors);
    assert_eq!(legacy.highlight_warn, defaults.highlight_warn);
    assert_eq!(legacy.highlight_error, defaults.highlight_error);
    assert_eq!(legacy.highlight_critical, defaults.highlight_critical);
    assert_eq!(legacy.highlight_warn_color, defaults.highlight_warn_color);
    assert_eq!(legacy.highlight_error_color, defaults.highlight_error_color);
    assert_eq!(
        legacy.highlight_critical_color,
        defaults.highlight_critical_color
    );
    for bad_list in [
        "a".repeat(65),
        "가".repeat(22),
        (0..65)
            .map(|i| format!("kw{i}"))
            .collect::<Vec<_>>()
            .join(", "),
        "a, ".repeat(342),
    ] {
        for field in ["warn", "error", "critical"] {
            let mut bad = Settings::default();
            match field {
                "warn" => bad.highlight_warn = bad_list.clone(),
                "error" => bad.highlight_error = bad_list.clone(),
                _ => bad.highlight_critical = bad_list.clone(),
            }
            assert!(bad.validate().is_err());
        }
    }
    for invalid in ["", "f0c674", "#fff", "#gggggg", "#f0c67g", "#f0c6744"] {
        for field in ["warn", "error", "critical"] {
            let mut bad = Settings::default();
            match field {
                "warn" => bad.highlight_warn_color = invalid.into(),
                "error" => bad.highlight_error_color = invalid.into(),
                _ => bad.highlight_critical_color = invalid.into(),
            }
            assert!(bad.validate().is_err());
        }
    }
    let mut s = Settings::default();
    s.highlight_enabled = true;
    s.highlight_preserve_colors = true;
    s.highlight_warn = "CAUTION, 주의, 경고, 위험".into();
    s.highlight_error = "ERROR, FAILED, 오류, 실패, 장애".into();
    s.highlight_critical = "CRITICAL, FATAL, 심각, 치명적, 파손".into();
    s.highlight_warn_color = "#ABCDEF".into();
    s.highlight_error_color = "#123abc".into();
    s.highlight_critical_color = "#00ff00".into();
    assert!(s.validate().is_ok());
    let data = serde_json::to_string(&s).unwrap();
    store_settings(path.clone(), data.clone()).unwrap();
    assert_eq!(load_settings(path.clone()).unwrap(), data);
    let reloaded: Settings = serde_json::from_str(&load_settings(path.clone()).unwrap()).unwrap();
    assert!(reloaded.highlight_enabled);
    assert!(reloaded.highlight_preserve_colors);
    assert_eq!(reloaded.highlight_warn, s.highlight_warn);
    assert_eq!(reloaded.highlight_error, s.highlight_error);
    assert_eq!(reloaded.highlight_critical, s.highlight_critical);
    assert_eq!(reloaded.highlight_warn_color, "#ABCDEF");
    assert_eq!(reloaded.highlight_error_color, "#123abc");
    assert_eq!(reloaded.highlight_critical_color, "#00ff00");
    s.highlight_enabled = false;
    let data = serde_json::to_string(&s).unwrap();
    store_settings(path.clone(), data.clone()).unwrap();
    assert_eq!(load_settings(path).unwrap(), data);
}

#[test]
fn persistent_log_settings_defaults_and_bounds() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().to_str().unwrap().to_owned();
    let defaults: Settings = serde_json::from_str(&load_settings(path.clone()).unwrap()).unwrap();
    assert!(!defaults.log_enabled);
    assert!(defaults.log_dir.is_empty());
    assert_eq!(defaults.log_buffer_mib, 1);
    assert_eq!(defaults.log_flush_secs, 10);

    let mut bad = Settings::default();
    bad.log_buffer_mib = 0;
    assert!(bad.validate().is_err());
    bad.log_buffer_mib = 33;
    assert!(bad.validate().is_err());
    bad.log_buffer_mib = 16;
    bad.log_flush_secs = 4;
    assert!(bad.validate().is_err());
    bad.log_flush_secs = 601;
    assert!(bad.validate().is_err());
    bad.log_flush_secs = 0;
    assert!(bad.validate().is_ok());
    bad.log_dir = "bad\0path".into();
    assert!(bad.validate().is_err());
    bad.log_dir = "custom/logs".into();
    bad.log_enabled = true;
    bad.log_flush_secs = 60;
    let data = serde_json::to_string(&bad).unwrap();
    store_settings(path.clone(), data.clone()).unwrap();
    assert_eq!(load_settings(path).unwrap(), data);
}

#[test]
fn ai_api_settings_default_off_and_roundtrip() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().to_str().unwrap().to_owned();
    let mut s: Settings = serde_json::from_str(&load_settings(path.clone()).unwrap()).unwrap();
    assert!(!s.ai_api_enabled);
    assert!(!s.ai_mcp_applied);
    assert_eq!(s.ai_mcp_server_key, "rusty-plumber");
    assert!(!s.ai_mcp_local_destination);
    assert!(s.ai_mcp_client_name.is_empty());
    s.ai_api_enabled = true;
    s.ai_mcp_applied = true;
    s.ai_mcp_server_key = "rp-local.1".into();
    s.ai_mcp_local_destination = true;
    s.ai_mcp_client_name = "OpenClaw".into();
    store_settings(path.clone(), serde_json::to_string(&s).unwrap()).unwrap();
    let loaded: Settings = serde_json::from_str(&load_settings(path).unwrap()).unwrap();
    assert!(loaded.ai_api_enabled);
    assert!(loaded.ai_mcp_applied);
    assert_eq!(loaded.ai_mcp_server_key, "rp-local.1");
    assert!(loaded.ai_mcp_local_destination);
    assert_eq!(loaded.ai_mcp_client_name, "OpenClaw");

    for bad_key in ["", "bad key", "a/b", &"x".repeat(65)] {
        let mut bad = Settings::default();
        bad.ai_mcp_server_key = bad_key.into();
        assert!(bad.validate().is_err());
    }
    for bad_client in ["line\nbreak", &"c".repeat(65)] {
        let mut bad = Settings::default();
        bad.ai_mcp_client_name = bad_client.into();
        assert!(bad.validate().is_err());
    }
}

#[test]
fn welcome_art_only_interprets_color_sequences() {
    let spans = parse_art("  \x1b[38;2;217;79;112m⢀⡴\x1b[0m\n$3+$$1\x1b[48;5;202;1;91mA").unwrap();
    assert_eq!(spans.len(), 5);
    assert_eq!(spans[1].fg, 0xffd94f70);
    assert_eq!(spans[2].fg, 256);
    assert_eq!(spans[3].text, "+$1");
    assert_eq!((spans[4].fg, spans[4].bg, spans[4].bold), (9, 202, true));
    for invalid in [
        "\x1b[2J",
        "\x1b]52;c;test\u{7}",
        "\x1b[38;2;999;0;0m",
        "\x1b[38;5m",
        "\x1b[31",
        "\u{9b}31m",
    ] {
        assert!(parse_art(invalid).is_err());
    }
}

#[test]
fn update_settings_default_validate_and_roundtrip() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().to_str().unwrap().to_owned();
    let mut s: Settings = serde_json::from_str(&load_settings(root.clone()).unwrap()).unwrap();
    assert_eq!(
        (s.update_mode, s.last_update_check, s.last_update_attempt),
        (1, 0, 0)
    );
    for mode in 0..=2 {
        s.update_mode = mode;
        s.last_update_check = 1_800_000_000 + i64::from(mode);
        s.last_update_attempt = 1_800_000_100 + i64::from(mode);
        store_settings(root.clone(), serde_json::to_string(&s).unwrap()).unwrap();
        let loaded: Settings = serde_json::from_str(&load_settings(root.clone()).unwrap()).unwrap();
        assert_eq!(
            (
                loaded.update_mode,
                loaded.last_update_check,
                loaded.last_update_attempt
            ),
            (mode, s.last_update_check, s.last_update_attempt)
        );
    }
    s.update_mode = 3;
    assert!(store_settings(root.clone(), serde_json::to_string(&s).unwrap()).is_err());
    s.update_mode = 1;
    s.last_update_check = -1;
    assert!(store_settings(root.clone(), serde_json::to_string(&s).unwrap()).is_err());
    s.last_update_check = 0;
    s.last_update_attempt = -1;
    assert!(store_settings(root, serde_json::to_string(&s).unwrap()).is_err());
}

#[test]
fn audit3_o2_m11_settings_size_and_string_field_bounds() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().to_str().unwrap().to_owned();
    let oversized = format!("schema = 1\nfont = \"{}\"\n", "a".repeat(600 * 1024));
    std::fs::write(dir.path().join("settings.toml"), oversized).unwrap();
    assert!(load_settings(root).is_err());

    let mut bad_lang = Settings::default();
    bad_lang.language = "a".repeat(17);
    assert!(bad_lang.validate().is_err());

    let mut bad_font = Settings::default();
    bad_font.font = "f".repeat(257);
    assert!(bad_font.validate().is_err());

    let mut bad_copy = Settings::default();
    bad_copy.copy = "c".repeat(65);
    assert!(bad_copy.validate().is_err());

    let mut bad_ver = Settings::default();
    bad_ver.app_version = "v".repeat(33);
    assert!(bad_ver.validate().is_err());
    bad_ver.app_version = "0.1.1\n".into();
    assert!(bad_ver.validate().is_err());
}

#[test]
fn migrates_v0_1_0_font_to_yeomil_once_and_preserves_newer_choice() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().to_str().unwrap().to_owned();
    let settings_path = dir.path().join("settings.toml");

    // v0.1.0 settings.toml had no app_version field and persisted the old default font.
    std::fs::write(
        &settings_path,
        "schema = 1\ncomplete = true\nfont = \"Cascadia Mono\"\n",
    )
    .unwrap();
    let migrated: Settings = serde_json::from_str(&load_settings(root.clone()).unwrap()).unwrap();
    assert_eq!(migrated.font, DEFAULT_MONO_FONT);
    assert_eq!(migrated.app_version, env!("CARGO_PKG_VERSION"));
    let persisted = std::fs::read_to_string(&settings_path).unwrap();
    assert!(persisted.contains("font = \"Yeomil Mono\""));
    assert!(persisted.contains(&format!("app_version = \"{}\"", env!("CARGO_PKG_VERSION"))));

    // After migration, changing font in 0.1.1+ must be preserved on reload.
    let mut custom = migrated;
    custom.font = "D2Coding".into();
    store_settings(root.clone(), serde_json::to_string(&custom).unwrap()).unwrap();
    let reloaded: Settings = serde_json::from_str(&load_settings(root.clone()).unwrap()).unwrap();
    assert_eq!(reloaded.font, "D2Coding");
    assert_eq!(reloaded.app_version, env!("CARGO_PKG_VERSION"));

    // Explicit app_version = "0.1.0" also migrates to Yeomil Mono.
    std::fs::write(
        &settings_path,
        "schema = 1\napp_version = \"0.1.0\"\ncomplete = true\nfont = \"Consolas\"\n",
    )
    .unwrap();
    let explicit: Settings = serde_json::from_str(&load_settings(root).unwrap()).unwrap();
    assert_eq!(explicit.font, DEFAULT_MONO_FONT);
    assert_eq!(explicit.app_version, env!("CARGO_PKG_VERSION"));
}
