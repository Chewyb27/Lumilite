// Gives Lumilite.exe its icon and version details (the icon is also the window's: resource id 1).
//
// The version block has to be complete: Windows Defender's machine-learning classifier scores an exe
// with a missing OriginalFilename or missing version numbers much like unsigned malware (builds were
// flagged as Trojan:Win32/Bearfoos.A!ml, a false positive). Every standard field is filled in here;
// code signing is the other half of the fix, but it isn't set up yet (a SignPath CI step was removed
// when its GitHub action disappeared).
fn main() {
    println!("cargo:rerun-if-changed=assets/icon/lumilite.ico");
    #[cfg(windows)]
    {
        let mut res = winresource::WindowsResource::new();
        if std::path::Path::new("assets/icon/lumilite.ico").exists() {
            res.set_icon_with_id("assets/icon/lumilite.ico", "1");
        }
        let version = env!("CARGO_PKG_VERSION");
        let n: Vec<u64> = version.split('.').map(|p| p.parse().unwrap_or(0)).collect();
        let num = (n.first().copied().unwrap_or(0) << 48)
            | (n.get(1).copied().unwrap_or(0) << 32)
            | (n.get(2).copied().unwrap_or(0) << 16);
        res.set_version_info(winresource::VersionInfo::FILEVERSION, num);
        res.set_version_info(winresource::VersionInfo::PRODUCTVERSION, num);
        res.set("ProductName", "Lumilite");
        res.set("FileDescription", "Lumilite");
        res.set("CompanyName", "Chewyb27");
        res.set("LegalCopyright", "MIT License");
        res.set("LegalTrademarks", "MIT License");
        res.set("OriginalFilename", "Lumilite.exe");
        res.set("InternalName", "Lumilite");
        res.set("FileVersion", version);
        res.set("ProductVersion", version);
        if let Err(e) = res.compile() {
            println!("cargo:warning=no Windows resources: {e}");
        }
    }
}
