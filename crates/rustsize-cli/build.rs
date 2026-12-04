fn main() {
    println!("cargo:rerun-if-changed=../../assets/rustsize.ico");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }
    let manifest = std::env::var("CARGO_MANIFEST_DIR").expect("cargo sets CARGO_MANIFEST_DIR");
    let icon = std::path::Path::new(&manifest).join("../../assets/rustsize.ico");
    let mut resource = winresource::WindowsResource::new();
    resource
        .set_icon(icon.to_str().expect("icon path is valid UTF-8"))
        .set("ProductName", "RustSize")
        .set("FileDescription", "RustSize disk-space analyzer");
    resource.compile().expect("embed Windows icon resource");
}
