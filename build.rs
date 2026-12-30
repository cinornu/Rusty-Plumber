fn windows_icon() {
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows")
        || std::env::var("CARGO_CFG_TARGET_ENV").as_deref() != Ok("msvc")
    {
        return;
    }
    let output = std::path::PathBuf::from(std::env::var_os("OUT_DIR").unwrap()).join("app.res");
    let status = std::process::Command::new("rc.exe")
        .current_dir("assets")
        .args(["/nologo", "/fo"])
        .arg(&output)
        .arg("app.rc")
        .status()
        .expect("Start an MSVC developer shell with Windows SDK rc.exe on PATH");
    assert!(status.success(), "Failed to compile Windows icon");
    println!("cargo:rustc-link-arg={}", output.display());
    let manifest = std::path::absolute("assets/app.manifest").unwrap();
    println!("cargo:rustc-link-arg=/MANIFEST:EMBED");
    println!("cargo:rustc-link-arg=/MANIFESTINPUT:{}", manifest.display());
    println!("cargo:rustc-link-lib=user32");
    println!("cargo:rustc-link-lib=wtsapi32");
    println!("cargo:rustc-link-lib=ole32");
    println!("cargo:rustc-link-lib=uuid");
}
fn xml_escape_path(path: &std::path::Path) -> String {
    let mut escaped = String::new();
    for ch in path.to_string_lossy().chars() {
        match ch {
            '&' => escaped.push_str("&amp;"),
            '<' => escaped.push_str("&lt;"),
            '>' => escaped.push_str("&gt;"),
            '"' => escaped.push_str("&quot;"),
            '\'' => escaped.push_str("&apos;"),
            _ => escaped.push(ch),
        }
    }
    escaped
}
fn is_static_qt(qmake: &std::path::Path) -> bool {
    let archdata = match std::process::Command::new(qmake)
        .args(["-query", "QT_INSTALL_ARCHDATA"])
        .output()
    {
        Ok(output) if output.status.success() => {
            String::from_utf8_lossy(&output.stdout).trim().to_owned()
        }
        _ => return false,
    };
    if archdata.is_empty() {
        return false;
    }
    let qconfig = std::path::Path::new(&archdata)
        .join("mkspecs")
        .join("qconfig.pri");
    println!("cargo:rerun-if-changed={}", qconfig.display());
    let text = match std::fs::read_to_string(&qconfig) {
        Ok(content) => content,
        Err(_) => return false,
    };
    let mut logical_lines = Vec::new();
    let mut current = String::new();
    for raw in text.lines() {
        let line = raw.trim_end_matches('\r');
        if let Some(prefix) = line.strip_suffix('\\') {
            current.push_str(prefix);
            current.push(' ');
        } else {
            current.push_str(line);
            logical_lines.push(std::mem::take(&mut current));
        }
    }
    if !current.is_empty() {
        logical_lines.push(current);
    }
    let mut is_static = false;
    let mut is_shared = false;
    for line in logical_lines {
        let no_comment = line.split('#').next().unwrap_or("").trim();
        let Some(rest) = no_comment.strip_prefix("QT_CONFIG") else {
            continue;
        };
        if rest.starts_with(|c: char| c.is_ascii_alphanumeric() || c == '_' || c == '.') {
            continue;
        }
        let rest = rest.trim_start();
        let (op, rhs) = if let Some(v) = rest.strip_prefix("+=") {
            ("+=", v)
        } else if let Some(v) = rest.strip_prefix("-=") {
            ("-=", v)
        } else if let Some(v) = rest.strip_prefix('=') {
            ("=", v)
        } else {
            continue;
        };
        if op == "=" {
            is_static = false;
            is_shared = false;
        }
        let enable = op != "-=";
        for token in rhs.split_whitespace() {
            if token == "static" {
                is_static = enable;
            } else if token == "shared" {
                is_shared = enable;
            }
        }
    }
    is_static && !is_shared
}
fn static_qt_i18n_qrc() -> Option<std::path::PathBuf> {
    let qmake = match std::env::var("QMAKE") {
        Ok(value) if !value.trim().is_empty() => std::path::PathBuf::from(value),
        _ => return None,
    };
    if !is_static_qt(&qmake) {
        return None;
    }
    let translations_dir = match std::env::var("RP_QT_TRANSLATIONS_DIR") {
        Ok(value) if !value.trim().is_empty() => std::path::PathBuf::from(value),
        _ => std::process::Command::new(&qmake)
            .args(["-query", "QT_INSTALL_TRANSLATIONS"])
            .output()
            .ok()
            .filter(|output| output.status.success())
            .map(|output| std::path::PathBuf::from(String::from_utf8_lossy(&output.stdout).trim()))
            .unwrap_or_default(),
    };
    let qm = translations_dir.join("qtbase_ko.qm");
    if !translations_dir.as_os_str().is_empty() {
        println!("cargo:rerun-if-changed={}", qm.display());
    }
    if !qm.is_file() {
        if std::env::var("RP_REQUIRE_QT_I18N").as_deref() == Ok("1") {
            panic!(
                "RP_REQUIRE_QT_I18N=1 but qtbase_ko.qm was not found in {} (set RP_QT_TRANSLATIONS_DIR)",
                translations_dir.display()
            );
        }
        println!(
            "cargo:warning=Static Qt build: qtbase_ko.qm not found (set RP_QT_TRANSLATIONS_DIR to embed Qt Korean translations)"
        );
        return None;
    }
    let absolute = std::path::absolute(&qm).unwrap();
    println!("cargo:rerun-if-changed={}", absolute.display());
    let qrc_path = std::path::Path::new(&std::env::var_os("OUT_DIR").unwrap()).join("qt_i18n.qrc");
    let qrc_body = format!(
        "<RCC>\n  <qresource prefix=\"/qt-i18n\">\n    <file alias=\"qtbase_ko.qm\" compression-algorithm=\"zlib\" compress=\"8\" threshold=\"1\">{}</file>\n  </qresource>\n</RCC>\n",
        xml_escape_path(&absolute)
    );
    if std::fs::read_to_string(&qrc_path).ok().as_deref() != Some(qrc_body.as_str()) {
        std::fs::write(&qrc_path, qrc_body).unwrap();
    }
    Some(qrc_path)
}
fn main() {
    let self_test = std::env::var_os("CARGO_FEATURE_SELF_TEST").is_some();
    if self_test {
        // CXX-Qt 0.10 compares feature names literally; Cargo replaces hyphens with underscores.
        // SAFETY: This runs before starting any threads in the build script.
        unsafe { std::env::set_var("CARGO_FEATURE_SELF-TEST", "1") };
    }
    println!("cargo:rerun-if-env-changed=QMAKE");
    println!("cargo:rerun-if-env-changed=RP_QT_TRANSLATIONS_DIR");
    println!("cargo:rerun-if-env-changed=RP_REQUIRE_QT_I18N");
    println!("cargo:rerun-if-changed=LICENSE");
    println!("cargo:rerun-if-changed=assets");
    println!("cargo:rerun-if-changed=i18n");
    windows_icon();
    println!("cargo:rerun-if-changed=ui");
    let mut builder = cxx_qt_build::CxxQtBuilder::new()
        .include_prefix("rp")
        .crate_include_root(Some("ui".into()))
        .qt_module("Gui")
        .qt_module("Widgets")
        .qt_module("OpenGL")
        .qt_module("OpenGLWidgets")
        .qrc("assets/app.qrc")
        .file("src/main.rs")
        .cpp_file("ui/app.cpp");
    if let Some(qrc) = static_qt_i18n_qrc() {
        builder = builder.qrc(qrc);
    }
    let static_crt = std::env::var("CARGO_CFG_TARGET_FEATURE")
        .map(|f| f.split(',').any(|t| t.trim() == "crt-static"))
        .unwrap_or(false);
    let msvc = std::env::var("CARGO_CFG_TARGET_ENV").as_deref() == Ok("msvc");
    unsafe {
        builder.cc_builder(move |cc| {
            if self_test {
                cc.define("RP_SELF_TEST", Some("1"));
            }
            if msvc {
                cc.flag("/utf-8");
                cc.flag("/EHsc");
                if static_crt {
                    cc.static_crt(true);
                }
            } else if !self_test && cc.get_compiler().is_like_gnu() {
                // Generated CXX Vec constructors initialize `this` through a Rust FFI call.
                cc.flag("-Wno-maybe-uninitialized");
            }
        })
    }
    .build();
}
