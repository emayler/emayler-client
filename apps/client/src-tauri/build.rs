use std::{env, path::PathBuf, process::Command};

fn main() {
    println!("cargo:rerun-if-changed=src/MacControls.swift");
    println!("cargo:rustc-check-cfg=cfg(apple_intelligence)");
    println!("cargo:rerun-if-changed=src/ai/AppleIntelligence.swift");
    if env::var("TARGET").as_deref() == Ok("aarch64-apple-darwin") {
        let sdk = Command::new("xcrun")
            .arg("--show-sdk-version")
            .output()
            .expect("macOS SDK");
        if String::from_utf8_lossy(&sdk.stdout)
            .split('.')
            .next()
            .and_then(|v| v.parse::<u32>().ok())
            .unwrap_or_default()
            >= 26
        {
            let out = PathBuf::from(env::var_os("OUT_DIR").unwrap());
            let status = Command::new("xcrun")
                .args([
                    "swiftc",
                    "-parse-as-library",
                    "-emit-library",
                    "-static",
                    "-O",
                    "-target",
                    "arm64-apple-macosx11.0",
                    "src/ai/AppleIntelligence.swift",
                    "src/MacControls.swift",
                    "-o",
                ])
                .arg(out.join("libEmaylApple.a"))
                .status()
                .expect("Swift compiler");
            assert!(
                status.success(),
                "Could not compile Apple Intelligence integration"
            );
            println!("cargo:rustc-cfg=apple_intelligence");
            println!("cargo:rustc-link-search=native={}", out.display());
            println!("cargo:rustc-link-lib=static=EmaylApple");
            let swift = Command::new("xcrun")
                .args(["-f", "swiftc"])
                .output()
                .unwrap();
            let toolchain = PathBuf::from(String::from_utf8_lossy(&swift.stdout).trim());
            println!(
                "cargo:rustc-link-search=native={}",
                toolchain
                    .parent()
                    .unwrap()
                    .join("../lib/swift/macosx")
                    .display()
            );
            let sdk_path = Command::new("xcrun")
                .arg("--show-sdk-path")
                .output()
                .unwrap();
            println!(
                "cargo:rustc-link-search=native={}/usr/lib/swift",
                String::from_utf8_lossy(&sdk_path.stdout).trim()
            );
            println!("cargo:rustc-link-arg=-Wl,-weak_framework,FoundationModels");
            println!("cargo:rustc-link-arg=-Wl,-rpath,/usr/lib/swift");
        } else {
            println!("cargo:warning=Apple Intelligence requires macOS SDK 26 or newer");
        }
    }
    tauri_build::build()
}
