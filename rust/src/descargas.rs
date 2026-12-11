//! Descargas con progreso, cancelación y verificación (descargas.py). Solo se usan tras una acción del usuario.
use std::fmt;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use sha2::{Digest, Sha256};

const AGENTE: &str = "PartituraLibre/1.0";

#[derive(Debug)]
pub enum ErrorDescarga {
    Cancelada,
    Dañada(String),
    Io(std::io::Error),
    Red(String),
}
impl fmt::Display for ErrorDescarga {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        match self {
            Self::Cancelada => write!(f, "Descarga cancelada"),
            Self::Dañada(n) => write!(f, "La descarga de {n} llegó dañada (suma de verificación incorrecta). Reinténtalo."),
            Self::Io(e) => write!(f, "{e}"),
            Self::Red(e) => write!(f, "{e}"),
        }
    }
}
impl std::error::Error for ErrorDescarga {}
impl From<std::io::Error> for ErrorDescarga { fn from(e: std::io::Error) -> Self { Self::Io(e) } }
impl From<ureq::Error> for ErrorDescarga { fn from(e: ureq::Error) -> Self { Self::Red(e.to_string()) } }

// ponytail: sin límite de tiempo para el cuerpo (Python usaba 60 s por operación de socket); añadir un
// timeout de inactividad si se observan descargas colgadas.
fn agente() -> ureq::Agent {
    ureq::Agent::config_builder().user_agent(AGENTE).timeout_connect(Some(Duration::from_secs(30)))
        .timeout_recv_response(Some(Duration::from_secs(60))).build().into()
}

pub fn leer_json(url: &str) -> Result<serde_json::Value, ErrorDescarga> {
    let mut r = agente().get(url).call()?;
    let texto = r.body_mut().with_config().limit(32 << 20).read_to_string()?;
    serde_json::from_str(&texto).map_err(|e| ErrorDescarga::Red(e.to_string()))
}

/// Baja `url` a `destino` pasando por destino.parcial. `progreso(bytes_hechos, bytes_total)` (total 0 si se desconoce).
pub fn descargar(url: &str, destino: &Path, mut progreso: Option<&mut dyn FnMut(u64, u64)>, cancelar: Option<&AtomicBool>,
                 sha256: Option<&str>) -> Result<PathBuf, ErrorDescarga> {
    if let Some(p) = destino.parent() { std::fs::create_dir_all(p)?; }
    let mut nombre = destino.file_name().unwrap_or_default().to_os_string();
    nombre.push(".parcial");
    let parcial = destino.with_file_name(nombre);
    let r = (|| {
        let mut resp = agente().get(url).call()?;
        let total = resp.body().content_length().unwrap_or(0);
        let mut lector = resp.body_mut().with_config().limit(u64::MAX).reader();
        let mut f = std::fs::File::create(&parcial)?;
        let (mut h, mut hecho, mut buf) = (Sha256::new(), 0u64, vec![0u8; 1 << 18]);
        loop {
            if cancelar.is_some_and(|c| c.load(Ordering::Relaxed)) {
                return Err(ErrorDescarga::Cancelada);
            }
            let n = lector.read(&mut buf)?;
            if n == 0 { break; }
            f.write_all(&buf[..n])?;
            h.update(&buf[..n]);
            hecho += n as u64;
            if let Some(p) = progreso.as_mut() { p(hecho, total); }
        }
        f.flush()?;
        drop(f);
        let suma: String = h.finalize().iter().map(|b| format!("{b:02x}")).collect();
        if sha256.is_some_and(|s| !s.eq_ignore_ascii_case(&suma)) {
            return Err(ErrorDescarga::Dañada(destino.file_name().unwrap_or_default().to_string_lossy().into_owned()));
        }
        std::fs::rename(&parcial, destino)?;
        Ok(destino.to_path_buf())
    })();
    let _ = std::fs::remove_file(&parcial);
    r
}
