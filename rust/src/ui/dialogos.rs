//! Diálogos nativos de abrir y guardar (rfd). Bloquean el hilo que los llama: se invocan desde un callback de Slint.
use std::path::PathBuf;

/// «Abrir…»: un archivo; `filtros` = (nombre, extensiones sin punto).
pub fn abrir_archivo(titulo: &str, carpeta: Option<&std::path::Path>, filtros: &[(&str, &[&str])]) -> Option<PathBuf> {
    let mut d = rfd::FileDialog::new().set_title(titulo);
    if let Some(c) = carpeta {
        d = d.set_directory(c);
    }
    for (nombre, ext) in filtros {
        d = d.add_filter(*nombre, ext);
    }
    d.pick_file()
}

/// «Guardar como…»: devuelve la ruta elegida (el usuario confirma el reemplazo en el propio diálogo).
pub fn guardar_archivo(titulo: &str, nombre: &str, carpeta: Option<&std::path::Path>, filtros: &[(&str, &[&str])]) -> Option<PathBuf> {
    let mut d = rfd::FileDialog::new().set_title(titulo).set_file_name(nombre);
    if let Some(c) = carpeta {
        d = d.set_directory(c);
    }
    for (nombre, ext) in filtros {
        d = d.add_filter(*nombre, ext);
    }
    d.save_file()
}

/// «Elegir carpeta…» (tema.elegir_carpeta).
pub fn elegir_carpeta(titulo: &str, inicio: Option<&std::path::Path>) -> Option<PathBuf> {
    let mut d = rfd::FileDialog::new().set_title(titulo);
    if let Some(c) = inicio {
        d = d.set_directory(c);
    }
    d.pick_folder()
}

/// Abre un archivo, una carpeta o una dirección con la aplicación predeterminada (tema.abrir_en_sistema).
pub fn abrir_en_sistema(ruta: &str) {
    use std::process::{Command, Stdio};
    let (programa, args): (&str, Vec<&str>) = if cfg!(windows) {
        ("explorer", vec![ruta])
    } else if cfg!(target_os = "macos") {
        ("open", vec![ruta])
    } else {
        ("xdg-open", vec![ruta])
    };
    let _ = Command::new(programa).args(args).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).spawn();
}
