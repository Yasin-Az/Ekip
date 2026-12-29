fn main() {
    println!("cargo:rerun-if-changed=../../assets/icon.ico");
    println!("cargo:rerun-if-changed=../../assets/icon.png");

    if std::env::var_os("CARGO_CFG_WINDOWS").is_some() {
        let mut res = winresource::WindowsResource::new();
        res.set_icon("../../assets/icon.ico")
            .set("ProductName", "Ekip")
            .set("FileDescription", "Ekip — Private P2P Voice & Text Chat")
            .set("ProductVersion", "2.0.1")
            .set("FileVersion", "2.0.1.0")
            .set_version_info(winresource::VersionInfo::FILEVERSION, 0x0002_0000_0001_0000)
            .set_version_info(
                winresource::VersionInfo::PRODUCTVERSION,
                0x0002_0000_0001_0000,
            );
        if let Err(err) = res.compile() {
            panic!("winresource failed: {err}");
        }
    }
}
