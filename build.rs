use std::path::Path;
use std::process::Command;

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    let var = |key: &str| std::env::var(key).unwrap_or_default();
    if var("CARGO_CFG_TARGET_ENV") != "gnu" {
        return;
    }
    let (arch, file) = match var("CARGO_CFG_TARGET_ARCH").as_str() {
        "x86" => ("i686", "TCRamzesDjvuViewer.wlx"),
        _ => ("x86_64", "TCRamzesDjvuViewer.wlx64"),
    };
    // 32-bit functions are decorated inside the object files, while the export
    // list has their plain names, which is what Total Commander looks for. The
    // linker matches the two either way; the option says that this is intended.
    if arch == "i686" {
        println!("cargo:rustc-cdylib-link-arg=-Wl,--enable-stdcall-fixup");
    }

    // The version that Windows shows in the properties of the file. The catalog
    // of plugins, totalcmd.net, refuses a DLL without it.
    let version = var("CARGO_PKG_VERSION");
    let numbers = ["MAJOR", "MINOR", "PATCH"]
        .map(|part| var(&format!("CARGO_PKG_VERSION_{part}")))
        .join(",");
    let script = format!(
        r#"1 VERSIONINFO
FILEVERSION {numbers},0
PRODUCTVERSION {numbers},0
FILEFLAGSMASK 0x3f
FILEOS 0x40004
FILETYPE 2
{{
    BLOCK "StringFileInfo"
    {{
        BLOCK "040904b0"
        {{
            VALUE "CompanyName", "Roman Piminov"
            VALUE "FileDescription", "TC Ramzes Djvu Viewer"
            VALUE "FileVersion", "{version}"
            VALUE "InternalName", "TCRamzesDjvuViewer"
            VALUE "LegalCopyright", "Copyright (c) 2026 Roman Piminov"
            VALUE "OriginalFilename", "{file}"
            VALUE "ProductName", "TC Ramzes Djvu Viewer"
            VALUE "ProductVersion", "{version}"
        }}
    }}
    BLOCK "VarFileInfo"
    {{
        VALUE "Translation", 0x409, 1200
    }}
}}
"#
    );
    let out = var("OUT_DIR");
    let (source, object) = (
        Path::new(&out).join("version.rc"),
        Path::new(&out).join("version.o"),
    );
    std::fs::write(&source, script).expect("cannot write version.rc");
    let windres = format!("{arch}-w64-mingw32-windres");
    let mut command = Command::new(&windres);
    // It looks for a compiler under the plain name, which may be missing.
    println!("cargo:rerun-if-env-changed=RUSTC_LINKER");
    if let Ok(compiler) = std::env::var("RUSTC_LINKER") {
        command.arg(format!("--preprocessor={compiler}"));
        command.args(["-E", "-xc", "-DRC_INVOKED"].map(|arg| format!("--preprocessor-arg={arg}")));
    }
    let status = command
        .arg(&source)
        .arg(&object)
        .status()
        .unwrap_or_else(|error| panic!("cannot run {windres}: {error}"));
    assert!(status.success(), "{windres} failed");
    println!("cargo:rustc-cdylib-link-arg={}", object.display());
}
