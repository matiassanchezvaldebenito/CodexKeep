use std::{env, fs, path::PathBuf, process::Command};

fn compile(name: &str, source: PathBuf) -> PathBuf {
    let output = PathBuf::from(env::var_os("OUT_DIR").unwrap()).join(format!("{name}.res"));
    let status = Command::new("rc.exe")
        .args(["/nologo", "/fo"])
        .arg(&output)
        .arg(source)
        .status()
        .expect("Windows SDK resource compiler not found. Run build-engine.ps1");
    assert!(status.success(), "Could not compile {name}.rc");
    output
}

fn main() {
    println!("cargo:rerun-if-changed=details.rc");
    println!("cargo:rerun-if-changed=Cargo.toml");
    let dialogs = compile("details", "details.rc".into());
    println!("cargo:rustc-link-arg={}", dialogs.display());

    // Windows stores four 16-bit numbers. Keep any SemVer suffix in the
    // string table, whose translation is Spanish with Unicode code page 1200.
    let version = env!("CARGO_PKG_VERSION");
    let [major, minor, patch] = [
        env!("CARGO_PKG_VERSION_MAJOR"),
        env!("CARGO_PKG_VERSION_MINOR"),
        env!("CARGO_PKG_VERSION_PATCH"),
    ]
    .map(|n| n.parse::<u16>().expect("Version component exceeds 65535"));
    let file_version = if version.contains(['-', '+']) {
        version.to_owned()
    } else {
        format!("{version}.0")
    };
    let source = PathBuf::from(env::var_os("OUT_DIR").unwrap()).join("version.rc");
    fs::write(
        &source,
        format!(
            r#"#pragma code_page(65001)
LANGUAGE 10, 3
1 VERSIONINFO
FILEVERSION {major},{minor},{patch},0
PRODUCTVERSION {major},{minor},{patch},0
FILEOS 0x00040004L
FILETYPE 1
BEGIN
    BLOCK "StringFileInfo"
    BEGIN
        BLOCK "0C0A04B0"
        BEGIN
            VALUE "FileDescription", "CodexKeep\0"
            VALUE "FileVersion", "{file_version}\0"
            VALUE "InternalName", "CodexKeep\0"
            VALUE "OriginalFilename", "CodexKeep.exe\0"
            VALUE "ProductName", "CodexKeep\0"
            VALUE "ProductVersion", "{version}\0"
        END
    END
    BLOCK "VarFileInfo"
    BEGIN
        VALUE "Translation", 0x0C0A, 1200
    END
END
"#
        ),
    )
    .expect("Could not write version.rc");
    let info = compile("version", source);
    // Keep the application identity off the synthetic App Server example.
    println!("cargo:rustc-link-arg-bin=native-pilot={}", info.display());
}
