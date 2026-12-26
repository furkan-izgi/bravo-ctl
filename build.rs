fn main() {
    slint_build::compile("ui/app.slint").expect("Failed to compile Slint UI");

    #[cfg(target_os = "windows")]
    {
        if std::path::Path::new("assets/icon.ico").exists() {
            let mut res = winresource::WindowsResource::new();
            res.set_icon("assets/icon.ico");
            res.set("ProductName", "BravoCtl");
            res.set("FileDescription", "MSI Bravo 17 A4DDR Fan & Hardware Controller");
            res.set("OriginalFilename", "bravo-ctl.exe");
            let _ = res.compile();
        }
    }
}
