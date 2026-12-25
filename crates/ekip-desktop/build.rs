fn main() {
    println!("cargo:rerun-if-changed=../../assets/icon.ico");
    println!("cargo:rerun-if-changed=../../assets/icon.png");

    if std::env::var_os("CARGO_CFG_WINDOWS").is_some() {
        let mut res = winresource::WindowsResource::new();
        res.set_icon("../../assets/icon.ico")
            .set("ProductName", "Ekip")
            .set("FileDescription", "Ekip — Private P2P Voice & Text Chat")
            .set("ProductVersion", "1.9.0")
            .set("FileVersion", "1.9.0.0")
            .set_version_info(winresource::VersionInfo::FILEVERSION, 0x0001_0009_0000_0000)
            .set_version_info(
                winresource::VersionInfo::PRODUCTVERSION,
                0x0001_0009_0000_0000,
            );
        if let Err(err) = res.compile() {
            panic!("winresource failed: {err}");
        }
    }
}
