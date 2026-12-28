fn main() {
    println!("cargo:rerun-if-changed=../../assets/icon/icon.ico");
    #[cfg(windows)]
    {
        let mut res = winresource::WindowsResource::new();
        res.set_icon("../../assets/icon/icon.ico");
        res.set("ProductName", "Aeri Liquid Glass Setup");
        res.set("FileDescription", "Aeri Liquid Glass Installer");
        res.set("ProductVersion", "10.0.6");
        res.set("FileVersion", "10.0.6.0");
        res.set("LegalCopyright", "GPL-3.0-only — byteWizard-zero");
        let _ = res.compile();
    }
}
