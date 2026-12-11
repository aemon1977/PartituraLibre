//! MuseScore Studio como editor externo OPCIONAL (editor.py). Nunca se instala en el sistema: se usa una copia
//! portable dentro de runtime/musescore o una instalación que ya exista.
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::Mutex;
use std::sync::atomic::AtomicBool;
use std::time::{Duration, Instant};

use crate::descargas::{self, ErrorDescarga};
use crate::{config, rutas};

pub const VERSION: &str = "4.7.5";
pub const LICENCIA: &str = "MuseScore Studio es software libre (GPL v3) de MuseScore Ltd.; se descarga de su página oficial de GitHub.";

/// Un componente descargable: URL, tamaño aproximado en MB y suma sha256.
pub struct Paquete {
    pub url: &'static str,
    pub mb: u32,
    pub sha256: &'static str,
}

#[cfg(windows)]
pub const PORTABLE: Paquete = Paquete {
    url: "https://github.com/musescore/MuseScore/releases/download/v4.7.5/MuseScore-Studio-4.7.5.260831071-x86_64.paf.exe",
    mb: 139, sha256: "1f482f572edac911bf61a8fd2e7844b1a010c05b1a1bf611955c57c2c40eb4fa",
};
#[cfg(not(windows))]
pub const PORTABLE: Paquete = Paquete {
    url: "https://github.com/musescore/MuseScore/releases/download/v4.7.5/MuseScore-Studio-4.7.5.260831071-x86_64.AppImage",
    mb: 195, sha256: "a31b2da2dbcc2191bcc98beb7be5c15f2f517bedb3444def96fe3088b74d3a1e",
};

pub fn carpeta() -> PathBuf { rutas::runtime().join("musescore") }

static PROCESOS: Mutex<Vec<Child>> = Mutex::new(Vec::new());

/// De dónde sale el MuseScore que se usa.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Origen { Portable, Elegido, Sistema }
impl Origen {
    pub fn como_str(self) -> &'static str {
        match self { Self::Portable => "portable", Self::Elegido => "elegido", Self::Sistema => "sistema" }
    }
}

/// Todos los archivos bajo `dir` (recursivo, ordenados) que cumplen `ok(nombre en minúsculas)`.
pub fn buscar_archivos(dir: &Path, ok: &dyn Fn(&str) -> bool) -> Vec<PathBuf> {
    let mut v = Vec::new();
    let mut pend = vec![dir.to_path_buf()];
    while let Some(d) = pend.pop() {
        for e in std::fs::read_dir(&d).into_iter().flatten().flatten() {
            let p = e.path();
            if p.is_dir() {
                pend.push(p);
            } else if ok(&e.file_name().to_string_lossy().to_lowercase()) {
                v.push(p);
            }
        }
    }
    v.sort();
    v
}

fn portable() -> Option<PathBuf> {
    if rutas::WINDOWS {
        let c = carpeta();
        let p = |f: &dyn Fn(&str) -> bool| buscar_archivos(&c, f).into_iter().next();
        return p(&|n| n.starts_with("musescore") && n.ends_with("portable.exe")).or_else(|| p(&|n| n == "musescore4.exe"));
    }
    Some(carpeta().join("squashfs-root").join("AppRun")).filter(|r| r.is_file())
}

fn en_path(nombre: &str) -> Option<PathBuf> {
    std::env::split_paths(&std::env::var_os("PATH")?).flat_map(|d| {
        let sufijo = if rutas::WINDOWS { ".exe" } else { "" };
        [d.join(nombre), d.join(format!("{nombre}{sufijo}"))]
    }).find(|p| p.is_file())
}

/// (ruta, origen) del MuseScore disponible, o None.
pub fn buscar() -> Option<(PathBuf, Origen)> {
    if let Some(p) = portable() {
        return Some((p, Origen::Portable));
    }
    if let Some(e) = config::cargar().get("musescore").and_then(|v| v.as_str()).map(PathBuf::from).filter(|p| p.is_file()) {
        return Some((e, Origen::Elegido));
    }
    for n in ["mscore4portable", "musescore4", "mscore4", "MuseScore4", "musescore", "mscore", "musescore3", "mscore3"] {
        if let Some(r) = en_path(n) {
            return Some((r, Origen::Sistema));
        }
    }
    if rutas::WINDOWS {
        for var in ["ProgramFiles", "ProgramFiles(x86)"] {
            let Some(base) = std::env::var_os(var).map(PathBuf::from) else { continue };
            for d in std::fs::read_dir(&base).into_iter().flatten().flatten() {
                if d.file_name().to_string_lossy().starts_with("MuseScore")
                    && let Some(r) = buscar_archivos(&d.path().join("bin"), &|n| n.starts_with("musescore") && n.ends_with(".exe")).into_iter().next()
                {
                    return Some((r, Origen::Sistema));
                }
            }
        }
    }
    None
}

/// Entorno para lanzar MuseScore: None (el del proceso) si es una instalación existente, que se usa tal cual.
pub fn entorno(origen: Origen) -> Option<HashMap<String, String>> {
    if origen != Origen::Portable {
        return None;
    }
    let mut e: HashMap<String, String> = std::env::vars().collect();
    let casa = rutas::datos().join("musescore");
    let _ = std::fs::create_dir_all(&casa);
    if !rutas::WINDOWS {
        // MuseScore crea ~/Documents/MuseScore4 y su configuración: con HOME y XDG dentro de la carpeta del
        // programa, todo eso queda aquí. Su AppImage solo trae bien el modo X11 (xcb).
        let s = |p: PathBuf| p.to_string_lossy().into_owned();
        if let Some(h) = std::env::var_os("HOME") {
            e.entry("XAUTHORITY".into()).or_insert_with(|| s(PathBuf::from(h).join(".Xauthority")));
        }
        for (k, v) in [("HOME", s(casa.clone())), ("XDG_CONFIG_HOME", s(rutas::config().join("musescore"))),
                       ("XDG_DATA_HOME", s(casa.join("datos"))), ("XDG_CACHE_HOME", s(rutas::temp().join("cache"))),
                       ("QT_QPA_PLATFORM", "xcb".into())] {
            e.insert(k.into(), v);
        }
    }
    e.remove("PYTHONPATH");
    Some(e)
}

/// Abre MuseScore (con una partitura o vacío). Devuelve false si no hay editor.
pub fn abrir(archivo: Option<&Path>) -> std::io::Result<bool> {
    let Some((exe, origen)) = buscar() else { return Ok(false) };
    let mut c = Command::new(exe);
    c.args(archivo).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
    if let Some(e) = entorno(origen) {
        c.env_clear().envs(e);
    }
    #[cfg(unix)]
    std::os::unix::process::CommandExt::process_group(&mut c, 0);
    PROCESOS.lock().unwrap().push(c.spawn()?);
    Ok(true)
}

/// Cierra los editores que abrió esta aplicación, sin tocar otras instancias del usuario.
pub fn cerrar() {
    let procesos: Vec<Child> = std::mem::take(&mut *PROCESOS.lock().unwrap());
    for mut p in procesos {
        if p.try_wait().is_ok_and(|s| s.is_some()) {
            continue;
        }
        #[cfg(unix)]
        unsafe { libc::kill(-(p.id() as i32), libc::SIGTERM); }
        #[cfg(not(unix))]
        let _ = p.kill();
        if !esperar(&mut p, Duration::from_secs(3)) {
            #[cfg(unix)]
            unsafe { libc::kill(-(p.id() as i32), libc::SIGKILL); }
            let _ = p.kill();
            esperar(&mut p, Duration::from_secs(2));
        }
    }
}

fn esperar(p: &mut Child, limite: Duration) -> bool {
    let fin = Instant::now() + limite;
    while Instant::now() < fin {
        if p.try_wait().is_ok_and(|s| s.is_some()) {
            return true;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    false
}

fn fallo(m: &str) -> ErrorDescarga { ErrorDescarga::Io(std::io::Error::other(m.to_string())) }

/// Descarga MuseScore dentro de runtime/musescore (acción explícita del usuario).
pub fn instalar_portable(progreso: Option<&mut dyn FnMut(u64, u64)>, cancelar: Option<&AtomicBool>) -> Result<(), ErrorDescarga> {
    let carpeta = carpeta();
    std::fs::create_dir_all(&carpeta)?;
    let archivo = carpeta.join(PORTABLE.url.rsplit('/').next().unwrap());
    descargas::descargar(PORTABLE.url, &archivo, progreso, cancelar, Some(PORTABLE.sha256))?;
    let ok = extraer(&archivo, &carpeta);
    let _ = std::fs::remove_file(&archivo);
    if !ok? || portable().is_none() {
        return Err(fallo("No se pudo descomprimir MuseScore dentro de la carpeta del programa."));
    }
    Ok(())
}

#[cfg(windows)]
fn extraer(archivo: &Path, carpeta: &Path) -> Result<bool, ErrorDescarga> {
    use std::os::windows::process::CommandExt;
    // Instalador de PortableApps: solo descomprime en la carpeta indicada, sin registro ni permisos. No tiene modo
    // silencioso: sin el idioma en el entorno pregunta cuál usar, y después muestra su asistente. Se le da el
    // idioma y se avanza el asistente solo.
    let mut c = Command::new(archivo);
    c.envs([("PortableApps.comLocaleID", "1034"), ("PortableApps.comLanguageCode", "es"),
            ("PortableApps.comLocaleCode2", "es"), ("PortableApps.comLocaleName", "SPANISH")])
        .raw_arg(format!("/DESTINATION=\"{}\\\" /AUTOCLOSE=true", carpeta.display()));
    let mut h = c.spawn()?;
    Ok(avanzar_asistente(&mut h, Duration::from_secs(900))?.success())
}

#[cfg(not(windows))]
fn extraer(archivo: &Path, carpeta: &Path) -> Result<bool, ErrorDescarga> {
    use std::os::unix::fs::PermissionsExt;
    let mut permisos = std::fs::metadata(archivo)?.permissions();
    permisos.set_mode(permisos.mode() | 0o100);
    std::fs::set_permissions(archivo, permisos)?;
    let _ = std::fs::remove_dir_all(carpeta.join("squashfs-root"));
    // Se extrae en vez de montarse: así no depende de FUSE del sistema.
    let s = Command::new(archivo).arg("--appimage-extract").current_dir(carpeta).stdout(Stdio::null()).stderr(Stdio::null())
        .status()?;
    Ok(s.success())
}

/// Pulsa el botón principal (Siguiente, Instalar, Terminar: el 1 en los instaladores NSIS) de las ventanas de
/// `proceso` hasta que termina. Se manda como orden a la ventana, así funciona aunque no esté en primer plano.
/// Sin probar: solo había Linux al portarlo.
#[cfg(windows)]
fn avanzar_asistente(proceso: &mut Child, limite: Duration) -> std::io::Result<std::process::ExitStatus> {
    use windows_sys::Win32::Foundation::{HWND, LPARAM};
    use windows_sys::Win32::UI::WindowsAndMessaging::{EnumWindows, GetDlgItem, GetWindowThreadProcessId,
                                                      IsWindowVisible, PostMessageW, WM_COMMAND};
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::IsWindowEnabled;
    struct Datos { pid: u32, ventanas: Vec<HWND> }
    unsafe extern "system" fn ver(h: HWND, l: LPARAM) -> i32 {
        let d = unsafe { &mut *(l as *mut Datos) };
        let mut pid = 0u32;
        unsafe { GetWindowThreadProcessId(h, &mut pid) };
        if pid == d.pid && unsafe { IsWindowVisible(h) } != 0 {
            d.ventanas.push(h);
        }
        1
    }
    let mut d = Datos { pid: proceso.id(), ventanas: Vec::new() };
    let fin = Instant::now() + limite;
    loop {
        if let Some(s) = proceso.try_wait()? {
            return Ok(s);
        }
        if Instant::now() > fin {
            let _ = proceso.kill();
            return Err(std::io::Error::other("El instalador de MuseScore no terminó."));
        }
        d.ventanas.clear();
        unsafe { EnumWindows(Some(ver), &mut d as *mut Datos as LPARAM) };
        for &h in &d.ventanas {
            unsafe {
                let boton = GetDlgItem(h, 1);
                if !boton.is_null() && IsWindowEnabled(boton) != 0 {
                    PostMessageW(h, WM_COMMAND, 1, boton as LPARAM); // WM_COMMAND, IDOK, BN_CLICKED: como pulsarlo
                }
            }
        }
        std::thread::sleep(Duration::from_millis(500));
    }
}

pub fn quitar_portable() {
    let _ = std::fs::remove_dir_all(carpeta());
}
