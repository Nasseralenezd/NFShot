fn main() {
    // Embed the app icon and version info into nfshot.exe.
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        let mut res = winresource::WindowsResource::new();
        res.set_icon("assets/icon.ico");
        res.set("ProductName", "NFShot");
        res.set("FileDescription", "NFShot");
        res.set("CompanyName", "NFShot");
        res.set("LegalCopyright", "NFShot");
        res.compile().expect("failed to embed Windows resources");
    }
    println!("cargo:rerun-if-changed=assets/icon.ico");
}
