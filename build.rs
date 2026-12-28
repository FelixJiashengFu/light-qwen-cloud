#[path = "src/mark.rs"]
mod mark;
fn main() {
    println!("cargo:rerun-if-changed=src/mark.rs");
    println!("cargo:rerun-if-changed=build.rs");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }
    let mut icons = ico::IconDir::new(ico::ResourceType::Icon);
    for n in [16, 24, 32, 48, 64, 96, 128, 256] {
        let image = ico::IconImage::from_rgba_data(n, n, mark::rgba(n));
        icons.add_entry(ico::IconDirEntry::encode(&image).unwrap());
    }
    let path = std::path::PathBuf::from(std::env::var_os("OUT_DIR").unwrap()).join("qwen.ico");
    icons.write(std::fs::File::create(&path).unwrap()).unwrap();
    let mut resource = winresource::WindowsResource::new();
    resource
        .set_icon(path.to_str().unwrap())
        .set("FileDescription", "Light QwenCloud")
        .set("ProductName", "Light QwenCloud")
        .set("CompanyName", "Jiasheng Fu")
        .set("LegalCopyright", "Copyright 2026 Jiasheng Fu");
    resource.compile().expect("Windows SDK resource compiler");
}
