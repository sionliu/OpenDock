//! Embed the Windows resources (icon + version info) into the executable.

fn main() {
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }
    let mut res = winresource::WindowsResource::new();
    res.set_icon("rocket.ico");
    res.set("FileDescription", "OpenDock");
    res.set("ProductName", "OpenDock");
    if let (Ok(v), Ok(author)) = (
        std::env::var("CARGO_PKG_VERSION"),
        std::env::var("CARGO_PKG_AUTHORS"),
    ) {
        res.set("FileVersion", &v);
        res.set("ProductVersion", &v);
        res.set("LegalCopyright", &author);
    }
    res.compile().expect("failed to compile Windows resources");
}
