//! Incrusta el icono en el .exe de Windows. En otros sistemas no hace nada.

fn main() {
    println!("cargo:rerun-if-changed=src/resources/warprust.ico");
    #[cfg(windows)]
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        let mut res = winresource::WindowsResource::new();
        res.set_icon("src/resources/warprust.ico");
        // Sin el SDK de Windows (rc.exe) se compila igual, solo sin icono.
        if let Err(e) = res.compile() {
            println!("cargo:warning=no se pudo incrustar el icono: {e}");
        }
    }
}
