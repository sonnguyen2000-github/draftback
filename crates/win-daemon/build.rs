fn main() {
    #[cfg(target_os = "windows")]
    {
        let mut res = winresource::WindowsResource::new();
        res.set_icon("../app/icons/icon.ico");
        res.set("ProductName", "Draftback");
        res.set("FileDescription", "Draftback Background Daemon");
        res.set("CompanyName", "Draftback");
        res.set("LegalCopyright", "MIT License");
        res.compile().expect("failed to compile Windows resources");
    }
}
