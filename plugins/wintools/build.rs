fn main() {
    // The DLLs in this exe's import table are searched in System32 only (0x800 = LOAD_LIBRARY_SEARCH_SYSTEM32), not in
    // the folder the exe is started from: it can restart itself as administrator and stands in for regedit and the
    // management consoles, and Windows loads those DLLs before `main`, where `secure::system_dlls_only()` cannot
    // reach yet. An MSVC linker flag.
    if std::env::var("CARGO_CFG_TARGET_ENV").as_deref() == Ok("msvc") {
        println!("cargo:rustc-link-arg=/DEPENDENTLOADFLAG:0x800");
    }
    println!("cargo:rerun-if-changed=app.rc");
    println!("cargo:rerun-if-changed=app.manifest");
    println!("cargo:rerun-if-changed=icons");
    embed_resource::compile("app.rc", embed_resource::NONE).manifest_required().unwrap();
    // Optional graphics DLLs, absent on some WinPE and Server Core images: loaded on first use so the other tools still start.
    // mfplay.dll is not linked at all: player.rs looks up MFPCreateMediaPlayer when the player opens.
    for dll in ["d2d1", "dwrite"] {
        println!("cargo:rustc-link-arg=/DELAYLOAD:{dll}.dll");
    }
    println!("cargo:rustc-link-arg=delayimp.lib");
}
