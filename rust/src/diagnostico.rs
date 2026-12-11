//! Diagnóstico del programa (diagnostico.py). Sin grabaciones ni datos personales en el informe.
//!
//! Diferencias con Python: ya no hay runtime Python, «conjuntos» de paquetes, editor ni lector que comprobar
//! (eran comprobaciones del paquete portable); se comprueban el sistema, el audio (cpal), los modelos de
//! `models/`, el espacio y la escritura en las carpetas del programa.
use std::io;
use std::path::{Path, PathBuf};

use crate::{audio, rutas};

pub const OK: &str = "OK";
pub const AVISO: &str = "AVISO";
pub const ERROR: &str = "ERROR";

/// (comprobación, estado, detalle)
pub type Resultado = (String, &'static str, String);

fn anonimo(t: &str) -> String {
    let mut t = t.replace(&rutas::raiz().to_string_lossy().into_owned(), "<carpeta del programa>");
    if let Some(h) = std::env::var_os("HOME").or_else(|| std::env::var_os("USERPROFILE")) {
        t = t.replace(&h.to_string_lossy().into_owned(), "~");
    }
    t
}

fn so() -> String {
    let rel = std::fs::read_to_string("/proc/sys/kernel/osrelease").map(|s| s.trim().to_string()).unwrap_or_default();
    format!("{} {rel}", std::env::consts::OS).trim().to_string()
}

fn espacio_libre_gb(ruta: &Path) -> Option<f64> {
    #[cfg(unix)]
    {
        let c = std::ffi::CString::new(ruta.to_string_lossy().as_bytes()).ok()?;
        let mut s: libc::statvfs = unsafe { std::mem::zeroed() };
        (unsafe { libc::statvfs(c.as_ptr(), &mut s) } == 0).then(|| s.f_bavail as f64 * s.f_frsize as f64 / (1u64 << 30) as f64)
    }
    #[cfg(not(unix))]
    {
        let _ = ruta; // ponytail: sin consulta de espacio en Windows (haría falta GetDiskFreeSpaceExW)
        None
    }
}

/// Lista de comprobaciones. `probar_micro`: abre un instante el micrófono para ver que se puede.
pub fn comprobar(probar_micro: bool) -> Vec<Resultado> {
    let mut r: Vec<Resultado> = vec![("Sistema".into(), OK, format!("{} · Partitura Libre {}", so(), env!("CARGO_PKG_VERSION")))];

    match audio::microfonos() {
        Ok(micros) => {
            let lista = micros.iter().map(|m| format!("{}{}", m.nombre, if m.predeterminado { " (predeterminado)" } else { "" })).collect::<Vec<_>>().join("; ");
            let vacio = micros.is_empty();
            r.push(("Micrófonos".into(), if vacio { AVISO } else { OK },
                    if vacio { "No hay ninguna entrada de audio. Conecta un micrófono y pulsa «Actualizar».".into() } else { lista }));
            let reales: Vec<_> = micros.iter().filter(|m| !m.sistema).collect();
            let elegido = reales.first().copied().or(micros.first());
            if let (Some(m), true) = (elegido, probar_micro) {
                let mut g = audio::Grabadora::new(None, m.id.clone(), m.fuente.clone());
                match g.iniciar() {
                    Ok(()) => { r.push(("Acceso al micrófono".into(), OK, format!("se abre «{}» a {} Hz", m.nombre, g.sr))); g.detener(); }
                    Err(e) => r.push(("Acceso al micrófono".into(), ERROR, e.to_string())),
                }
            }
        }
        Err(e) => r.push(("Sistema de audio".into(), ERROR, e.to_string())),
    }

    let modelos: Vec<String> = std::fs::read_dir(rutas::modelos()).into_iter().flatten().flatten()
        .filter(|e| e.path().is_dir()).map(|e| e.file_name().to_string_lossy().into_owned()).collect();
    r.push(("Modelos".into(), if modelos.is_empty() { AVISO } else { OK },
            if modelos.is_empty() { "Ninguno descargado. Descarga uno en Letras o en Ajustes.".into() } else { modelos.join(", ") }));

    if let Some(libre) = espacio_libre_gb(&rutas::raiz()) {
        r.push(("Espacio libre".into(), if libre > 2.0 { OK } else { AVISO }, format!("{libre:.1} GB en la unidad del programa")));
    }
    for c in [rutas::datos(), rutas::config(), rutas::logs(), rutas::temp(), rutas::modelos()] {
        let prueba = || -> io::Result<()> {
            std::fs::create_dir_all(&c)?;
            std::fs::write(c.join(".prueba"), "")?;
            std::fs::remove_file(c.join(".prueba"))
        };
        if let Err(e) = prueba() {
            r.push((format!("Escritura en {}/", c.file_name().unwrap_or_default().to_string_lossy()), ERROR,
                    format!("{e}. Copia el programa a una carpeta donde puedas escribir.")));
        }
    }
    r.into_iter().map(|(n, e, d)| (n, e, anonimo(&d))).collect()
}

pub fn informe(resultados: &[Resultado]) -> String {
    resultados.iter().map(|(n, e, d)| format!("[{e:5}] {n}: {d}\n")).collect()
}

pub fn guardar(resultados: &[Resultado]) -> io::Result<PathBuf> {
    std::fs::create_dir_all(rutas::logs())?;
    let ruta = rutas::logs().join(format!("diagnostico-{}.txt", chrono::Local::now().format("%Y%m%d-%H%M%S")));
    std::fs::write(&ruta, informe(resultados))?;
    Ok(ruta)
}
