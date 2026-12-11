//! Revisión del contenido de la carpeta del programa y desinstalación (limpieza.py).
use std::io;
use std::path::{Path, PathBuf};

use crate::rutas;

pub fn descripcion(nombre: &str) -> &'static str {
    match nombre {
        "app" => "código del programa", "runtime" => "Python, paquetes, MuseScore y Audiveris portables",
        "models" => "modelos de IA", "data" => "grabaciones, partituras y letras", "config" => "preferencias",
        "logs" => "diagnósticos", "temp" => "temporales", _ => "",
    }
}

pub fn tamano(carpeta: &Path) -> u64 {
    let mut total = 0;
    for e in std::fs::read_dir(carpeta).into_iter().flatten().flatten() {
        let Ok(t) = e.file_type() else { continue };
        if t.is_dir() { total += tamano(&e.path()); } else if let Ok(m) = e.path().symlink_metadata() { total += m.len(); }
    }
    total
}

/// [(nombre, descripción, bytes)] de lo que hay en la carpeta del programa.
pub fn contenido() -> Vec<(String, &'static str, u64)> {
    let mut v: Vec<_> = std::fs::read_dir(rutas::raiz()).into_iter().flatten().flatten().filter(|e| e.file_name() != ".git").map(|e| {
        let n = e.file_name().to_string_lossy().into_owned();
        let p = e.path();
        let b = if p.is_dir() { tamano(&p) } else { e.metadata().map(|m| m.len()).unwrap_or(0) };
        (n.clone(), descripcion(&n), b)
    }).collect();
    v.sort();
    v
}

pub fn vaciar_temporales() -> io::Result<()> {
    let _ = std::fs::remove_dir_all(rutas::temp());
    std::fs::create_dir_all(rutas::temp())
}

/// Salvaguarda: solo se borra una carpeta que sea inequívocamente la de Partitura Libre (lleva su lanzador o su
/// ejecutable) y que no sea la personal ni una raíz.
pub fn es_carpeta_del_programa(carpeta: &Path) -> bool {
    let Ok(c) = carpeta.canonicalize() else { return false };
    let home = std::env::var_os("HOME").or_else(|| std::env::var_os("USERPROFILE")).and_then(|h| PathBuf::from(h).canonicalize().ok());
    c.components().count() >= 3 && Some(&c) != home.as_ref()
        && ["iniciar-linux.sh", "iniciar-windows.bat", "PartituraLibre.exe", "PartituraLibre"].iter().any(|f| c.join(f).is_file())
}

/// Lanza un proceso independiente que borra la carpeta cuando la app se cierre. La app debe salir justo después.
pub fn desinstalar() -> io::Result<()> {
    use std::process::Command;
    #[cfg(not(windows))]
    use std::process::Stdio;
    let raiz = rutas::raiz();
    if !es_carpeta_del_programa(&raiz) {
        return Err(io::Error::other(format!("Por seguridad no se borra {}: no parece la carpeta de Partitura Libre.", raiz.display())));
    }
    let padre = raiz.parent().unwrap_or(Path::new("/")).to_path_buf();
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        // Sin probar (solo Linux aquí). DETACHED_PROCESS | CREATE_NO_WINDOW; raw_arg conserva las comillas de la ruta.
        Command::new("cmd").raw_arg(format!("/s /c \"ping -n 4 127.0.0.1 >nul & rmdir /s /q \"{}\"\"", raiz.display()))
            .current_dir(padre).creation_flags(0x0000_0008 | 0x0800_0000).spawn()?;
    }
    #[cfg(not(windows))]
    {
        use std::os::unix::process::CommandExt;
        Command::new("/bin/sh").args(["-c", "sleep 2; rm -rf -- \"$1\"", "sh"]).arg(&raiz).current_dir(padre).process_group(0)
            .stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).spawn()?;
    }
    Ok(())
}
