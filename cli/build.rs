fn main() {
    // The vendor SDK ships as a dynamic library, and our prebuilt macOS
    // dylibs sit next to the binary (target/release, or wherever the three
    // distribution files land together). Bake @executable_path into the
    // rpath so the loader finds them without DYLD_LIBRARY_PATH.
    if std::env::var("TARGET")
        .map(|target| target.contains("apple"))
        .unwrap_or(false)
    {
        println!("cargo:rustc-link-arg-bins=-Wl,-rpath,@executable_path");
    }
}
