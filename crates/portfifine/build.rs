//! Embeds the app icon and version information in the Windows executable.
fn main() {
    println!("cargo:rerun-if-changed=../../assets/portfifine.ico");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        let mut res = winresource::WindowsResource::new();
        res.set_icon("../../assets/portfifine.ico")
            .set("ProductName", "Portfifine")
            .set("FileDescription", "Portfifine - nucleo do deck (bandeja)")
            .set("CompanyName", "WendrilXX");
        res.compile().expect("embedding the Windows icon (needs the Windows SDK rc.exe)");
    }
}
