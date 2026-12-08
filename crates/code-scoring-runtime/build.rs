use std::{env, path::Path, process::Command};

#[expect(
    clippy::expect_used,
    reason = "RATCHET: pre-existing violation grandfathered by the strict lint ratchet; fix and remove"
)]
fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    if env::var("TARGET").as_deref() != Ok("aarch64-apple-darwin") {
        return;
    }

    // Metal availability checks call __isPlatformVersionAtLeast. Rust links
    // with -nodefaultlibs, so Clang does not add its runtime automatically.
    println!("cargo:rerun-if-env-changed=DEVELOPER_DIR");
    println!("cargo:rerun-if-env-changed=TOOLCHAINS");
    let output = Command::new("xcrun")
        .args(["clang", "-print-resource-dir"])
        .output()
        .expect("failed to locate the Apple Clang runtime with xcrun");
    assert!(
        output.status.success(),
        "xcrun clang -print-resource-dir failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let resource_dir = String::from_utf8(output.stdout).expect("invalid Clang resource directory");
    let runtime_dir = Path::new(resource_dir.trim()).join("lib/darwin");
    let runtime = runtime_dir.join("libclang_rt.osx.a");
    assert!(
        runtime.is_file(),
        "Apple Clang runtime missing at {}",
        runtime.display()
    );
    println!("cargo:rerun-if-changed={}", runtime.display());
    println!("cargo:rustc-link-search=native={}", runtime_dir.display());
    println!("cargo:rustc-link-lib=static:-bundle=clang_rt.osx");
}
