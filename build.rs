fn main() {
    println!("cargo:rerun-if-changed=assets/juniper.ico");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        winresource::WindowsResource::new()
            .set_icon("assets/juniper.ico")
            .compile()
            .expect("Windows icon resource");
    }
}
