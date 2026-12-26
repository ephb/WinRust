fn main() {
    // The DLLs in this exe's import table are searched in System32 only (0x800 = LOAD_LIBRARY_SEARCH_SYSTEM32), not in
    // the folder the exe is started from: it runs with administrator rights, and Windows loads those before `main`,
    // where `secure::system_dlls_only()` cannot reach yet. An MSVC linker flag.
    if std::env::var("CARGO_CFG_TARGET_ENV").as_deref() == Ok("msvc") {
        println!("cargo:rustc-link-arg=/DEPENDENTLOADFLAG:0x800");
    }
    println!("cargo:rerun-if-changed=app.rc");
    println!("cargo:rerun-if-changed=app.ico");
    println!("cargo:rerun-if-changed=app.manifest");
    // иконка + версия + манифест (Common Controls v6) одним ресурсом
    embed_resource::compile("app.rc", embed_resource::NONE).manifest_required().unwrap();
}
