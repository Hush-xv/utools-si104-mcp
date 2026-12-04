fn main() {
    println!("cargo:rerun-if-env-changed=SI104_SDK_DIR");
    let manifest_dir = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let bundled = match std::env::var("TARGET").unwrap().as_str() {
        "x86_64-pc-windows-msvc" => Some(manifest_dir.join("../runtime/windows-x64/lib")),
        "x86_64-unknown-linux-gnu" => Some(manifest_dir.join("../runtime/linux-x64/lib")),
        "aarch64-apple-darwin" => Some(manifest_dir.join("../../runtime/macos-arm64")),
        _ => None,
    };
    let path = std::env::var_os("SI104_SDK_DIR")
        .map(std::path::PathBuf::from)
        .or_else(|| bundled.filter(|p| p.is_dir()));
    if let Some(path) = path {
        let path = path
            .canonicalize()
            .expect("SI104_SDK_DIR must be an existing library directory");
        println!("cargo:rustc-link-search=native={}", path.display());
    }
    println!("cargo:rustc-link-lib=dylib=si104_sdk");
}
