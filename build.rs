// Gives Lumilite.exe its icon and version details (the icon is also the window's: resource id 1).
fn main() {
    println!("cargo:rerun-if-changed=assets/icon/lumilite.ico");
    #[cfg(windows)]
    {
        let mut res = winresource::WindowsResource::new();
        if std::path::Path::new("assets/icon/lumilite.ico").exists() {
            res.set_icon_with_id("assets/icon/lumilite.ico", "1");
        }
        res.set("ProductName", "Lumilite");
        res.set("FileDescription", "Lumilite");
        res.set("CompanyName", "Chewyb27");
        res.set("LegalCopyright", "MIT License");
        if let Err(e) = res.compile() {
            println!("cargo:warning=no Windows resources: {e}");
        }
    }
}
