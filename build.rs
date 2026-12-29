fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    if std::env::var("CARGO_CFG_TARGET_ENV").as_deref() == Ok("msvc") {
        // Imported DLLs load from System32 only (LOAD_LIBRARY_SEARCH_SYSTEM32), so one planted
        // beside kmm.exe is not picked up by an elevated session.
        println!("cargo:rustc-link-arg-bins=/DEPENDENTLOADFLAG:0x800");
    }
}
