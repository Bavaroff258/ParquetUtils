fn main() {
    println!("cargo:rerun-if-changed=assets/app_icon.ico");
    #[cfg(target_os = "windows")]
    if std::env::var_os("CARGO_CFG_WINDOWS").is_some() {
        let mut res = winresource::WindowsResource::new();
        res.set_icon("assets/app_icon.ico");
        res.compile()
            .expect("failed to embed Windows icon resource");
    }
}
