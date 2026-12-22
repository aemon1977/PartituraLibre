fn main() {
    slint_build::compile("src/ui/principal.slint").expect("compilar la interfaz Slint");
    // Icono original de Partitura Libre dentro de los .exe de Windows (Explorador, barra de tareas, accesos directos).
    // El .rc se genera con la ruta absoluta del .ico para no depender de la carpeta desde la que se compile.
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        let ico = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../herramientas/windows/PartituraLibre.ico");
        println!("cargo:rerun-if-changed={}", ico.display());
        assert!(ico.is_file(), "falta {}", ico.display());
        let rc = std::path::Path::new(&std::env::var("OUT_DIR").unwrap()).join("icono.rc");
        std::fs::write(&rc, format!("1 ICON \"{}\"\n", ico.display().to_string().replace('\\', "\\\\"))).unwrap();
        embed_resource::compile(&rc, embed_resource::NONE).manifest_required().expect("poner el icono en el .exe");
    }
}
