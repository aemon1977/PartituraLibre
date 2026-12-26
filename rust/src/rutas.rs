//! Rutas del paquete portable (rutas.py). Todo cuelga de la carpeta del programa: la del ejecutable, o la de la
//! variable de entorno `PARTITURA_LIBRE_RAIZ` (para pruebas). Se lee en cada llamada, sin caché.
use std::collections::HashMap;
use std::io;
use std::path::{Component, Path, PathBuf};

pub const WINDOWS: bool = cfg!(windows);
/// Cómo se abre el programa: el ejecutable compilado en Windows, el guion en Linux.
pub const LANZADOR: &str = if WINDOWS { "PartituraLibre.exe" } else { "./iniciar-linux.sh" };

const RESERVADOS: [&str; 22] = [
    "CON", "PRN", "AUX", "NUL", "COM1", "COM2", "COM3", "COM4", "COM5", "COM6", "COM7", "COM8", "COM9", "LPT1", "LPT2", "LPT3",
    "LPT4", "LPT5", "LPT6", "LPT7", "LPT8", "LPT9",
];

pub fn raiz() -> PathBuf {
    if let Some(r) = std::env::var_os("PARTITURA_LIBRE_RAIZ").filter(|r| !r.is_empty()) {
        return PathBuf::from(r);
    }
    std::env::current_exe().ok().and_then(|e| e.parent().map(Path::to_path_buf)).unwrap_or_else(|| PathBuf::from("."))
}
pub fn app() -> PathBuf { raiz().join("app") }
pub fn runtime() -> PathBuf { raiz().join("runtime") }
pub fn modelos() -> PathBuf { raiz().join("models") }
pub fn datos() -> PathBuf { raiz().join("data") }
pub fn proyectos() -> PathBuf { datos().join("proyectos") }
pub fn config() -> PathBuf { raiz().join("config") }
pub fn logs() -> PathBuf { raiz().join("logs") }
pub fn temp() -> PathBuf { raiz().join("temp") }

pub fn crear_carpetas() -> io::Result<()> {
    for c in [runtime(), modelos(), proyectos(), config(), logs(), temp()] {
        std::fs::create_dir_all(c)?;
    }
    Ok(())
}

/// Equivalente de `Path.resolve()` sin exigir que exista: resuelve el tramo existente y añade el resto.
fn resolver(p: &Path) -> PathBuf {
    if let Ok(c) = p.canonicalize() {
        return c;
    }
    let abs = if p.is_absolute() { p.to_path_buf() } else { std::env::current_dir().unwrap_or_default().join(p) };
    let mut limpio = PathBuf::new();
    for c in abs.components() {
        match c {
            Component::ParentDir => { limpio.pop(); }
            Component::CurDir => {}
            c => limpio.push(c),
        }
    }
    match (limpio.parent(), limpio.file_name()) {
        (Some(padre), Some(nombre)) if padre != limpio => resolver(padre).join(nombre),
        _ => limpio,
    }
}

/// True si `ruta` está dentro de `base`.
pub fn dentro_de(ruta: &Path, base: &Path) -> bool {
    resolver(ruta).starts_with(resolver(base))
}

/// Nombre de archivo válido en Windows y Linux; conserva tildes, eñes y espacios.
pub fn nombre_seguro(nombre: &str, defecto: &str) -> String {
    let sustituido: String = nombre.chars().map(|c| if "<>:\"/\\|?*".contains(c) || (c as u32) < 0x20 { '_' } else { c }).collect();
    let recorta = |s: &str| s.trim_matches(|c| c == ' ' || c == '.').to_string();
    let n = recorta(&sustituido);
    let n = recorta(&n.chars().take(80).collect::<String>());
    let primero = n.to_uppercase();
    let primero = primero.split('.').next().unwrap_or("");
    if n.is_empty() || RESERVADOS.contains(&primero) {
        return if n.is_empty() { defecto.to_string() } else { format!("{defecto}-{n}").trim_matches('-').to_string() };
    }
    n
}

/// Ruta que aún no existe: nombre.ext, nombre-2.ext… `tambien` son otras extensiones que deben quedar libres.
pub fn ruta_unica(carpeta: &Path, nombre: &str, ext: &str, tambien: &[&str]) -> PathBuf {
    let base = nombre_seguro(nombre, "sin-titulo");
    let mut n = 1;
    loop {
        let b = if n == 1 { base.clone() } else { format!("{base}-{n}") };
        if !std::iter::once(&ext).chain(tambien).any(|e| carpeta.join(format!("{b}{e}")).exists()) {
            return carpeta.join(format!("{b}{ext}"));
        }
        n += 1;
    }
}

/// Crea y devuelve una carpeta nueva; nunca reutiliza una existente.
pub fn carpeta_unica(carpeta: &Path, nombre: &str) -> io::Result<PathBuf> {
    loop {
        let r = ruta_unica(carpeta, nombre, "", &[]);
        if let Some(p) = r.parent() { std::fs::create_dir_all(p)?; }
        match std::fs::create_dir(&r) {
            Ok(()) => return Ok(r),
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(e),
        }
    }
}

/// Intérprete Python 3.11 del paquete, o None si aún no se ha preparado.
pub fn python_portable() -> Option<PathBuf> {
    let mut v: Vec<PathBuf> = std::fs::read_dir(runtime().join("python")).ok()?.flatten().map(|e| e.path())
        .filter(|p| p.file_name().is_some_and(|n| n.to_string_lossy().starts_with("cpython-3.11")))
        .map(|p| if WINDOWS { p.join("python.exe") } else { p.join("bin/python3.11") })
        .filter(|p| p.is_file()).collect();
    v.sort();
    v.into_iter().next()
}

pub fn sitio(conjunto: &str) -> PathBuf { runtime().join(format!("site-{conjunto}")) }

/// Variables para un proceso hijo Python: solo paquetes del paquete portable, cachés y temporales en la carpeta
/// del programa. Mismo contenido que `rutas.entorno`.
pub fn entorno(conjunto: &str, aislar_perfil: bool) -> HashMap<String, String> {
    let mut e: HashMap<String, String> = std::env::vars().collect();
    for k in ["PYTHONHOME", "PYTHONSTARTUP", "VIRTUAL_ENV", "PYTHONUSERBASE"] {
        e.remove(k);
    }
    let s = |p: PathBuf| p.to_string_lossy().into_owned();
    let sep = if WINDOWS { ";" } else { ":" };
    let temp = s(temp());
    for (k, v) in [
        ("PYTHONPATH", format!("{}{sep}{}", s(app()), s(sitio(conjunto)))),
        ("PYTHONNOUSERSITE", "1".into()),
        ("PYTHONUTF8", "1".into()),
        ("PYTHONUNBUFFERED", "1".into()),
        ("PARTITURA_LIBRE_CONJUNTO", conjunto.into()),
        ("HF_HOME", s(modelos().join("hf"))),
        ("HF_HUB_DISABLE_TELEMETRY", "1".into()),
        ("HF_HUB_OFFLINE", "1".into()), // los modelos los descarga la app, nunca una biblioteca por su cuenta
        ("NUMBA_CACHE_DIR", s(temp_sub("numba"))),
        ("MPLCONFIGDIR", s(temp_sub("mpl"))),
        ("XDG_CACHE_HOME", s(temp_sub("cache"))),
        ("TMPDIR", temp.clone()), ("TEMP", temp.clone()), ("TMP", temp),
    ] {
        e.insert(k.into(), v);
    }
    let cfg = std::env::var_os("XDG_CONFIG_HOME").map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".config"))).unwrap_or_default();
    if !WINDOWS && !cfg.join("pulse").join("cookie").exists() {
        e.insert("PULSE_COOKIE".into(), s(config().join("pulse-cookie")));
    }
    if aislar_perfil {
        e.insert("XDG_CONFIG_HOME".into(), s(config().join("xdg")));
        e.insert("XDG_DATA_HOME".into(), s(datos().join("xdg")));
    }
    e
}

fn temp_sub(n: &str) -> PathBuf { temp().join(n) }

pub fn uv_entorno() -> HashMap<String, String> {
    let mut e: HashMap<String, String> = std::env::vars().collect();
    let r = runtime();
    for (k, v) in [
        ("UV_CACHE_DIR", r.join("uv-cache")), ("UV_PYTHON_INSTALL_DIR", r.join("python")),
        ("UV_PYTHON_PREFERENCE", "only-managed".into()), ("UV_NO_CONFIG", "1".into()), ("UV_LINK_MODE", "copy".into()),
    ] {
        e.insert(k.into(), v.to_string_lossy().into_owned());
    }
    e
}

/// Cómo lanzar un motor (`notas`, `voz` o `separar`): el propio PartituraLibre con `--motor <motor>`, para que una
/// actualización, que solo cambia ese ejecutable, los cambie todos. Fuera de él (las pruebas), el binario hermano.
pub fn motor(que: &str) -> (PathBuf, Vec<String>) {
    let exe = std::env::current_exe().unwrap_or_default();
    if exe.file_stem().is_some_and(|s| s == "PartituraLibre") {
        return (exe, vec!["--motor".into(), que.into()]);
    }
    let dir = exe.parent().map(Path::to_path_buf).unwrap_or_default();
    let nombre = format!("{que}{}", std::env::consts::EXE_SUFFIX);
    // `cargo test` deja los binarios un nivel más arriba (target/release/deps/…)
    let programa = [dir.join(&nombre), dir.join("..").join(&nombre)].into_iter().find(|p| p.is_file()).unwrap_or_else(|| dir.join(&nombre));
    (programa, vec![])
}
