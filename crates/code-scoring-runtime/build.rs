use std::{env, path::Path, process::Command};

fn main() -> Result<(), String> {
    println!("cargo:rerun-if-changed=build.rs");
    if env::var("TARGET").as_deref() != Ok("aarch64-apple-darwin") {
        return Ok(());
    }

    println!("cargo:rerun-if-env-changed=DEVELOPER_DIR");
    println!("cargo:rerun-if-env-changed=TOOLCHAINS");

    let output = Command::new("xcrun")
        .args(["clang", "-print-resource-dir"])
        .output()
        .map_err(|err| format!("failed to locate the Apple Clang runtime with xcrun: {err}"))?;
    if !output.status.success() {
        return Err(format!(
            "xcrun clang -print-resource-dir failed: {}",
            String::from_utf8_lossy(&output.stderr)
        ));
    }

    let resource_dir = String::from_utf8(output.stdout)
        .map_err(|err| format!("invalid Clang resource directory: {err}"))?;
    let runtime_dir = Path::new(resource_dir.trim()).join("lib/darwin");
    let runtime = runtime_dir.join("libclang_rt.osx.a");
    if !runtime.is_file() {
        return Err(format!(
            "Apple Clang runtime missing at {}",
            runtime.display()
        ));
    }

    println!("cargo:rerun-if-changed={}", runtime.display());
    println!("cargo:rustc-link-search=native={}", runtime_dir.display());
    println!("cargo:rustc-link-lib=static:-bundle=clang_rt.osx");
    Ok(())
}
