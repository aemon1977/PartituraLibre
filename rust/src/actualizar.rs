//! Actualizaciones desde GitHub (actualizar.py).
//!
//! QUÉ CAMBIA AL PASAR A UN BINARIO. En Python se descargaba un paquete (.zip/.tar.gz) con `app/`, se extraía en
//! `runtime/actualizacion` y, en el arranque siguiente, el lanzador sustituía `app/` (la anterior quedaba en
//! `app.anterior`) y renovaba README, LICENSE, docs y el lanzador. Con un binario ya no hay `app/` que reemplazar:
//!   * El asset de la release es el propio ejecutable (`PartituraLibre-<versión>-linux-x64` o
//!     `PartituraLibre-<versión>-windows11-x64.exe`), con su `digest` sha256 de GitHub. No hay archivos que extraer
//!     (ni crates de zip/tar), y por tanto tampoco la comprobación de rutas peligrosas del archivo.
//!   * `preparar` lo descarga a `runtime/actualizacion/` verificando el sha256; el número de versión va en el nombre.
//!   * `aplicar` (al arrancar, antes de abrir nada) renombra el ejecutable actual a `<exe>.anterior` y coloca el
//!     nuevo en su sitio: en Linux se puede renombrar un ejecutable en uso; en Windows también (no se puede
//!     borrar, pero sí renombrar). Si falla, deja todo como estaba. `reiniciar` abre el nuevo.
//!   * `deshacer` intercambia de nuevo con `.anterior`. `runtime/`, `models/`, `data/`, `config/` y `logs/` no se tocan.
//!   * La versión es `CARGO_PKG_VERSION` y no se puede comprobar el contenido descargado más que con el sha256 (Python
//!     leía `__version__` del paquete extraído).
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;

use crate::{descargas, rutas};

pub const CREADOR: &str = "aemon1977";
pub const REPO: &str = "aemon1977/PartituraLibre";
pub const WEB: &str = "https://github.com/aemon1977/PartituraLibre";
pub const API: &str = "https://api.github.com/repos/aemon1977/PartituraLibre/releases/latest";
pub const SUFIJO: &str = if rutas::WINDOWS { "-windows11-x64.exe" } else { "-linux-x64" };
pub const VERSION: &str = env!("CARGO_PKG_VERSION");

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Info {
    pub version: String,
    pub nueva: bool,
    pub notas: String,
    pub pagina: String,
    pub url: String,
    pub sha256: String,
    pub mb: f64,
}

/// "v1.10.2" -> [1, 10, 2], para comparar versiones.
pub fn numero(version: &str) -> Vec<u64> {
    regex::Regex::new(r"\d+").unwrap().find_iter(version).take(3).filter_map(|m| m.as_str().parse().ok()).collect()
}

fn dir_pendiente() -> PathBuf { rutas::runtime().join("actualizacion") }
fn nombre_paquete(v: &str) -> String { format!("PartituraLibre-{v}{SUFIJO}") }

/// Datos de la última versión publicada. Error si no hay conexión o aún no hay ninguna versión publicada.
pub fn consultar() -> Result<Info, descargas::ErrorDescarga> {
    Ok(info_de(&descargas::leer_json(API)?))
}

pub fn info_de(d: &serde_json::Value) -> Info {
    let version = d["tag_name"].as_str().unwrap_or("").trim_start_matches('v').to_string();
    let paquete = d["assets"].as_array().and_then(|a| a.iter().find(|x| x["name"] == nombre_paquete(&version).as_str()));
    Info {
        nueva: paquete.is_some() && numero(&version) > numero(VERSION),
        notas: d["body"].as_str().unwrap_or("").trim().to_string(),
        pagina: d["html_url"].as_str().unwrap_or(WEB).to_string(),
        url: paquete.and_then(|p| p["browser_download_url"].as_str()).unwrap_or("").to_string(),
        sha256: paquete.and_then(|p| p["digest"].as_str()).unwrap_or("").trim_start_matches("sha256:").to_string(),
        mb: paquete.and_then(|p| p["size"].as_f64()).map_or(0.0, |s| (s / (1u64 << 20) as f64 * 10.0).round() / 10.0),
        version,
    }
}

/// Descarga y comprueba la versión nueva y la deja lista para el próximo arranque.
pub fn preparar(info: &Info, progreso: Option<&mut dyn FnMut(u64, u64)>, cancelar: Option<&AtomicBool>) -> Result<(), descargas::ErrorDescarga> {
    let _ = std::fs::remove_dir_all(dir_pendiente());
    let destino = dir_pendiente().join(nombre_paquete(&info.version));
    descargas::descargar(&info.url, &destino, progreso, cancelar, Some(&info.sha256).filter(|s| !s.is_empty()).map(String::as_str))?;
    Ok(())
}

/// Versión ya descargada que espera al próximo arranque, o "".
pub fn pendiente() -> String {
    pendiente_en(&dir_pendiente()).map(|(v, _)| v).unwrap_or_default()
}

fn pendiente_en(dir: &Path) -> Option<(String, PathBuf)> {
    std::fs::read_dir(dir).ok()?.flatten().filter_map(|e| {
        let n = e.file_name().to_string_lossy().into_owned();
        let v = n.strip_prefix("PartituraLibre-")?.strip_suffix(SUFIJO)?.to_string();
        (numero(&v) > numero(VERSION)).then(|| (v, e.path()))
    }).max_by_key(|(v, _)| numero(v))
}

fn anterior_de(exe: &Path) -> PathBuf {
    let mut n = exe.file_name().unwrap_or_default().to_os_string();
    n.push(".anterior");
    exe.with_file_name(n)
}

/// Lo llama el programa al arrancar. Sustituye el ejecutable por la versión preparada y devuelve su número
/// ("" si no había nada que aplicar). El ejecutable anterior queda en `<exe>.anterior`.
pub fn aplicar() -> io::Result<String> {
    aplicar_en(&std::env::current_exe()?, &dir_pendiente())
}

pub fn aplicar_en(exe: &Path, dir: &Path) -> io::Result<String> {
    let Some((version, nuevo)) = pendiente_en(dir) else {
        let _ = std::fs::remove_dir_all(dir);
        return Ok(String::new());
    };
    let anterior = anterior_de(exe);
    let _ = std::fs::remove_file(&anterior);
    std::fs::rename(exe, &anterior)?;
    let puesto = std::fs::copy(&nuevo, exe).map(|_| ()).and_then(|()| {
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(exe, std::fs::Permissions::from_mode(0o755))?;
        }
        Ok(())
    });
    if let Err(e) = puesto {
        let _ = std::fs::remove_file(exe);
        std::fs::rename(&anterior, exe)?; // no se pudo colocar el nuevo: se deja todo como estaba
        return Err(e);
    }
    let _ = std::fs::remove_dir_all(dir);
    Ok(version)
}

/// Vuelve a la versión anterior a la última actualización. Devuelve true si había copia.
pub fn deshacer() -> io::Result<bool> {
    deshacer_en(&std::env::current_exe()?)
}

pub fn deshacer_en(exe: &Path) -> io::Result<bool> {
    let anterior = anterior_de(exe);
    if !anterior.is_file() {
        return Ok(false);
    }
    let descartada = exe.with_extension("descartada");
    let _ = std::fs::remove_file(&descartada);
    std::fs::rename(exe, &descartada)?;
    std::fs::rename(&anterior, exe)?;
    let _ = std::fs::remove_file(descartada);
    Ok(true)
}

/// Abre de nuevo el programa (que habrá aplicado la actualización). La app debe cerrarse después.
pub fn reiniciar() -> io::Result<()> { abrir(&std::env::current_exe()?) }

/// Abre `exe` aparte. Tras `aplicar`, `current_exe` puede dar el `.anterior` (Linux sigue al archivo renombrado).
pub fn abrir(exe: &Path) -> io::Result<()> {
    use std::process::{Command, Stdio};
    let mut c = Command::new(exe);
    c.current_dir(rutas::raiz()).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        c.creation_flags(0x0000_0008); // sin probar: solo Linux aquí
    }
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        c.process_group(0);
    }
    c.spawn().map(|_| ())
}
