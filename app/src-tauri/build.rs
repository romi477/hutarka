use std::path::Path;
use std::process::Command;

fn main() {
    build_recorder();
    tauri_build::build()
}

/// Compiles the meeting recorder (`app/native/yogurt-audio`) into the sidecar
/// Tauri bundles (`bundle.externalBin`). A failed compile is a build bug.
fn build_recorder() {
    let source = Path::new("../native/yogurt-audio/main.swift");
    let plist = Path::new("../native/yogurt-audio/Info.plist");
    let out = Path::new("binaries/yogurt-audio-aarch64-apple-darwin");
    println!("cargo:rerun-if-changed={}", source.display());
    println!("cargo:rerun-if-changed={}", plist.display());
    let modified = |p: &Path| p.metadata().and_then(|m| m.modified()).ok();
    if let (Some(built), Some(src), Some(pl)) = (modified(out), modified(source), modified(plist))
        && built >= src
        && built >= pl
    {
        return;
    }
    std::fs::create_dir_all("binaries").expect("cannot create app/src-tauri/binaries");
    let output = Command::new("xcrun")
        .args(["swiftc", "-O", "-target", "arm64-apple-macos14.4"])
        .arg(source)
        .arg("-o")
        .arg(out)
        .args(["-Xlinker", "-sectcreate", "-Xlinker", "__TEXT"])
        .args(["-Xlinker", "__info_plist", "-Xlinker"])
        .arg(plist)
        .output()
        .expect("cannot run xcrun swiftc: install the Command Line Tools (xcode-select --install)");
    if !output.status.success() {
        panic!(
            "swiftc failed on {}:\n{}",
            source.display(),
            String::from_utf8_lossy(&output.stderr)
        );
    }
}
