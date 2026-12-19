fn main() {
    println!("cargo:rerun-if-changed=assets/pilot.ico");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        let mut rc = winresource::WindowsResource::new();
        rc.set_icon("assets/pilot.ico")
            .set("FileDescription", "PilotDeck")
            .set("ProductName", "PilotDeck");
        rc.compile().expect("Windows SDK resource compiler");
    }
}
