use serde::{Deserialize, Serialize};
use std::{
    io::{self, Write},
    path::Path,
};

#[derive(Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct Settings {
    schema: u32,
    complete: bool,
    language: String,
    gpu: bool,
    fps: u32,
    font: String,
    fallback_font: String,
    size: i32,
    light: bool,
    right: i32,
    copy: String,
    paste: String,
}
impl Default for Settings {
    fn default() -> Self {
        Self {
            schema: 1,
            complete: false,
            language: "ko".into(),
            gpu: false,
            fps: crate::default_fps(),
            font: "D2Coding".into(),
            fallback_font: String::new(),
            size: 10,
            light: false,
            right: 0,
            copy: "Ctrl+Shift+C".into(),
            paste: "Ctrl+Shift+V".into(),
        }
    }
}
impl Settings {
    fn validate(&self) -> io::Result<()> {
        if self.schema != 1
            || !matches!(self.fps, 30 | 60 | 120)
            || !(6..=48).contains(&self.size)
            || !(0..=3).contains(&self.right)
        {
            return Err(io::Error::other("Invalid settings or unsupported version"));
        }
        Ok(())
    }
}
pub fn load_settings(root: String) -> io::Result<String> {
    let s: Settings = match std::fs::read_to_string(Path::new(&root).join("settings.toml")) {
        Ok(t) => toml::from_str(&t).map_err(|_| io::Error::other("Invalid TOML"))?,
        Err(e) if e.kind() == io::ErrorKind::NotFound => Settings::default(),
        Err(e) => return Err(e),
    };
    s.validate()?;
    Ok(serde_json::to_string(&s)?)
}
pub fn store_settings(root: String, data: String) -> io::Result<()> {
    let s: Settings = serde_json::from_str(&data)?;
    s.validate()?;
    std::fs::create_dir_all(&root)?;
    let mut tmp = tempfile::NamedTempFile::new_in(&root)?;
    tmp.write_all(toml::to_string(&s).map_err(io::Error::other)?.as_bytes())?;
    tmp.as_file().sync_all()?;
    tmp.persist(Path::new(&root).join("settings.toml"))?;
    Ok(())
}
#[test]
fn defaults_and_roundtrip() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().to_str().unwrap().to_owned();
    let mut s: Settings = serde_json::from_str(&load_settings(path.clone()).unwrap()).unwrap();
    assert!(!s.gpu && !s.complete && s.fps == 60);
    assert_eq!(s.size, 10);
    assert_eq!(s.font, "D2Coding");
    assert_eq!(s.language, "ko");
    std::fs::write(dir.path().join("settings.toml"), "schema = 1\nsize = 12\n").unwrap();
    let old: Settings = serde_json::from_str(&load_settings(path.clone()).unwrap()).unwrap();
    assert_eq!(old.size, 12);
    assert!(old.fallback_font.is_empty());
    s.fallback_font = "Test fallback".into();
    s.language = "en".into();
    s.size = 11;
    s.fps = 120;
    s.complete = true;
    let data = serde_json::to_string(&s).unwrap();
    store_settings(path.clone(), data.clone()).unwrap();
    assert_eq!(load_settings(path).unwrap(), data);
}
