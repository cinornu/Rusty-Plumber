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
// Use the target C library's constants and signal ABI without adding a Rust dependency.
const UNIX_CRASH: &str = r#"
#include <atomic>
#include <cerrno>
#include <fcntl.h>
#include <signal.h>
#include <sys/stat.h>
#include <unistd.h>

extern "C" int rp_crash_dir(int parent, const char *name, int log_dir) {
    if (parent < 0) parent = AT_FDCWD;
    auto flags = O_RDONLY | O_DIRECTORY | O_NOFOLLOW | O_CLOEXEC;
    int fd = openat(parent, name, flags);
    if (fd < 0 && errno == ENOENT) {
        if (mkdirat(parent, name, log_dir ? 0700 : 0777) < 0 && errno != EEXIST)
            return -1;
        fd = openat(parent, name, flags);
    }
    if (fd < 0 || !log_dir) return fd;
    struct stat st;
    if (fstat(fd, &st) == 0 && st.st_uid == geteuid() && fchmod(fd, 0700) == 0)
        return fd;
    close(fd);
    errno = EACCES;
    return -1;
}

extern "C" int rp_crash_file(int dir, const char *name) {
    const int fd = openat(dir, name, O_WRONLY | O_CREAT | O_EXCL | O_NOFOLLOW | O_CLOEXEC, 0600);
    if (fd < 0) return -1;
    if (fchmod(fd, 0600) == 0) return fd;
    const int error = errno;
    close(fd);
    errno = error;
    return -1;
}

static_assert(ATOMIC_INT_LOCK_FREE == 2, "crash directory fd must be lock-free");
static std::atomic<int> log_fd{-1};
static const char *signal_file;

static void crash_signal(int sig) {
    const int dir = log_fd.load(std::memory_order_acquire);
    if (dir >= 0) {
        const int fd = rp_crash_file(dir, signal_file);
        if (fd >= 0) {
            const char report[] = "=== Rusty Plumber Crash Report ===\nversion: " RP_CRASH_VERSION
                                  "\nkind: unix-signal\nsignal: ";
            (void)!write(fd, report, sizeof(report) - 1);
#define RP_WRITE_SIGNAL(label) (void)!write(fd, #label "\n", sizeof(#label))
            switch (sig) {
                case SIGSEGV: RP_WRITE_SIGNAL(SIGSEGV); break;
                case SIGABRT: RP_WRITE_SIGNAL(SIGABRT); break;
                case SIGILL: RP_WRITE_SIGNAL(SIGILL); break;
                case SIGFPE: RP_WRITE_SIGNAL(SIGFPE); break;
                case SIGBUS: RP_WRITE_SIGNAL(SIGBUS); break;
            }
#undef RP_WRITE_SIGNAL
            close(fd);
        }
    }
    (void)raise(sig);
}

extern "C" void rp_crash_signals(int dir, const char *name) {
    signal_file = name;
    log_fd.store(dir, std::memory_order_release);
    struct sigaction action {};
    sigemptyset(&action.sa_mask);
    action.sa_handler = crash_signal;
    action.sa_flags = SA_RESETHAND;
    const int signals[] = {SIGSEGV, SIGABRT, SIGILL, SIGFPE, SIGBUS};
    for (int sig : signals) sigaction(sig, &action, nullptr);
}
"#;

fn main() {
    println!("cargo:rerun-if-env-changed=RP_APP_VERSION");
    let version =
        std::env::var("RP_APP_VERSION").unwrap_or_else(|_| env!("CARGO_PKG_VERSION").to_owned());
    let version = version.strip_prefix('v').unwrap_or(&version);
    assert!(
        !version.is_empty()
            && version
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b".-+".contains(&b))
    );
    println!("cargo:rustc-env=RP_APP_VERSION={version}");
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
    if std::env::var("CARGO_CFG_TARGET_FAMILY")
        .is_ok_and(|f| f.split(',').any(|family| family == "unix"))
    {
        let source = std::path::PathBuf::from(std::env::var_os("OUT_DIR").unwrap())
            .join("rp_unix_crash.cpp");
        std::fs::write(
            &source,
            format!("#define RP_CRASH_VERSION \"{version}\"\n{UNIX_CRASH}"),
        )
        .expect("write Unix crash support");
        builder = builder.cpp_file(source);
    }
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
