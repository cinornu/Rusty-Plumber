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
fn main() {
    println!("cargo:rerun-if-changed=LICENSE");
    println!("cargo:rerun-if-changed=assets");
    println!("cargo:rerun-if-changed=i18n");
    windows_icon();
    println!("cargo:rerun-if-changed=ui");
    let builder = cxx_qt_build::CxxQtBuilder::new()
        .include_prefix("rp")
        .crate_include_root(Some("ui".into()))
        .qt_module("Gui")
        .qt_module("Widgets")
        .qt_module("Concurrent")
        .qt_module("OpenGL")
        .qt_module("OpenGLWidgets")
        .qrc("assets/app.qrc")
        .file("src/main.rs")
        .cpp_file("ui/app.cpp");
    let builder = if std::env::var("CARGO_CFG_TARGET_ENV").as_deref() == Ok("msvc") {
        unsafe {
            builder.cc_builder(|cc| {
                cc.flag("/utf-8");
                cc.flag("/EHsc");
            })
        }
    } else {
        builder
    };
    builder.build();
}
