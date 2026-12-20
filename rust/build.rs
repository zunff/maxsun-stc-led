fn main() {
    println!("cargo:rerun-if-changed=assets/stc-led.ico");
    if std::env::var("CARGO_CFG_TARGET_OS").unwrap_or_default() == "windows" {
        let mut res = winresource::WindowsResource::new();
        res.set_icon("assets/stc-led.ico");
        res.set(
            "FileDescription",
            "stc-led - Maxsun STC ARGB LED Controller",
        );
        res.set("CompanyName", "zunff");
        res.compile()
            .expect("failed to compile Windows icon resource");
    }
}
