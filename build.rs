fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    let is = |key: &str, value: &str| std::env::var(key).is_ok_and(|found| found == value);
    // 32-bit functions are decorated inside the object files, while the export
    // list has their plain names, which is what Total Commander looks for. The
    // linker matches the two either way; the option says that this is intended.
    if is("CARGO_CFG_TARGET_ARCH", "x86") && is("CARGO_CFG_TARGET_ENV", "gnu") {
        println!("cargo:rustc-cdylib-link-arg=-Wl,--enable-stdcall-fixup");
    }
}
