use std::{env, path::PathBuf, process::Command};

fn main() {
    println!("cargo:rerun-if-changed=details.rc");
    let output = PathBuf::from(env::var_os("OUT_DIR").unwrap()).join("details.res");
    let status = Command::new("rc.exe")
        .args(["/nologo", "/fo"])
        .arg(&output)
        .arg("details.rc")
        .status()
        .expect("Windows SDK resource compiler not found. Run build-engine.ps1");
    assert!(status.success(), "Could not compile details.rc");
    println!("cargo:rustc-link-arg={}", output.display());
}
