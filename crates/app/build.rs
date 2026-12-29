// Embeds the app icon and version info into cairn's .exe (Windows only).
fn main() {
    println!("cargo:rerun-if-changed=assets/cairn.ico");
    println!("cargo:rerun-if-changed=build.rs");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        let mut res = winresource::WindowsResource::new();
        res.set_icon("assets/cairn.ico");
        res.set("ProductName", "Cairn");
        res.set("FileDescription", "Cairn code editor");
        res.set("CompanyName", "Cairn");
        if let Err(e) = res.compile() {
            // A missing resource compiler must not stop the build; the app just gets no icon.
            println!("cargo:warning=could not embed the icon: {e}");
        }
    }
}
