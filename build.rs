fn main() {
    println!("cargo:rerun-if-changed=assets/deckiyo.ico");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        let mut rc = winresource::WindowsResource::new();
        rc.set_icon("assets/deckiyo.ico")
            .set("FileDescription", "Deckiyo")
            .set("ProductName", "Deckiyo");
        rc.compile().expect("Windows SDK resource compiler");
    }
}
