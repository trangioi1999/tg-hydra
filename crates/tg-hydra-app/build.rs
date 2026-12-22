//! The icon and name Windows shows for the program.
fn main() {
    println!("cargo:rerun-if-changed=assets/icon.ico");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        let mut resource = winresource::WindowsResource::new();
        resource
            .set_icon("assets/icon.ico")
            .set("ProductName", "TG Hydra")
            .set("FileDescription", "TG Hydra");
        if let Err(e) = resource.compile() {
            println!("cargo:warning=no Windows icon: {e}");
        }
    }
}
