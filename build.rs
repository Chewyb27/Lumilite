// Gives Lumi-Nite.exe its icon and version details (the icon is also the window's: resource id 1).
fn main() {
    println!("cargo:rerun-if-changed=assets/icon/lumi-nite.ico");
    #[cfg(windows)]
    {
        let mut res = winresource::WindowsResource::new();
        if std::path::Path::new("assets/icon/lumi-nite.ico").exists() {
            res.set_icon_with_id("assets/icon/lumi-nite.ico", "1");
        }
        res.set("ProductName", "Lumi-Nite");
        res.set("FileDescription", "Lumi-Nite");
        res.set("CompanyName", "Chewyb27");
        res.set("LegalCopyright", "MIT License");
        if let Err(e) = res.compile() {
            println!("cargo:warning=no Windows resources: {e}");
        }
    }
}
