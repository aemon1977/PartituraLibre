//! Lector de partituras (lector.py): toca una partitura (PDF, imagen, MusicXML, MXL, MIDI o MuseScore) con el
//! instrumento elegido, solo las notas (la letra se quita), para comprobar de oído que está bien escrita.
//!
//! PDF o imagen -> Audiveris (reconocimiento óptico de partituras) -> MXL
//! partitura    -> MuseScore -> MusicXML -> instrumento elegido y sin letra -> MuseScore -> WAV
//!
//! El instrumento se cambia en el MusicXML y no en un MIDI: al importar un MIDI, MuseScore toma el primer
//! instrumento con ese número de programa (la trompeta salía como «Vuvuzela»). Audiveris y MuseScore son programas
//! aparte, descargados dentro de runtime/ a petición del usuario.
//!
//! Uso desde la interfaz: `audiveris()` / `editor::buscar()` dicen qué falta; `instalar` y `editor::instalar_portable`
//! descargan con `progreso(hechos, total)`; `a_musicxml` (con `progreso(texto)`), `sonar` y `tocar` se llaman desde un
//! hilo con un `AtomicBool` de cancelación. `Error::Cancelado` no es un fallo.
use std::collections::HashMap;
use std::ffi::{OsStr, OsString};
use std::fmt;
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use quick_xml::events::{BytesDecl, BytesEnd, BytesStart, BytesText, Event};
use quick_xml::{Reader, Writer};

use crate::descargas::{self, ErrorDescarga};
use crate::editor::{self, Paquete};
use crate::{audio, rutas};

pub const VERSION: &str = "5.11.0";
// Windows: la variante de consola (escribe su registro en la salida). Linux: el paquete de Ubuntu 22.04, el de
// bibliotecas más antiguas, para que funcione también en Debian 12; trae su propio Java.
#[cfg(windows)]
pub const AUDIVERIS: Paquete = Paquete {
    url: "https://github.com/Audiveris/audiveris/releases/download/5.11.0/Audiveris-5.11.0-windowsConsole-x86_64.msi",
    mb: 85, sha256: "5f1b4e96a12c53c7da426814b76e599363c4181e291855996e0a6878dda95f71",
};
#[cfg(not(windows))]
pub const AUDIVERIS: Paquete = Paquete {
    url: "https://github.com/Audiveris/audiveris/releases/download/5.11.0/Audiveris-5.11.0-ubuntu22.04-x86_64.deb",
    mb: 78, sha256: "ae714594f40e54b1a4951fc3f914f08ae38fe5d07b7f2283b1a904fdb6e0a318",
};
pub const LICENCIA: &str = "Audiveris es software libre (AGPL v3) de Hervé Bitteur y colaboradores; se descarga de su página oficial de GitHub.";

pub const IMAGENES: [&str; 7] = [".pdf", ".png", ".jpg", ".jpeg", ".tif", ".tiff", ".bmp"];
pub const PARTITURAS: [&str; 7] = [".musicxml", ".xml", ".mxl", ".mid", ".midi", ".mscz", ".mscx"];

pub fn carpeta() -> PathBuf { rutas::runtime().join("audiveris") }

/// Extensiones de lo que se puede abrir (para el diálogo de archivos de la interfaz).
pub fn extensiones() -> impl Iterator<Item = &'static str> { IMAGENES.into_iter().chain(PARTITURAS) }

/// True si `ruta` es PDF o imagen (necesita Audiveris).
pub fn es_imagen(ruta: &Path) -> bool {
    let e = format!(".{}", ruta.extension().unwrap_or_default().to_string_lossy().to_lowercase());
    IMAGENES.contains(&e.as_str())
}

/// (nombre, sonido MusicXML, nombre con el que MuseScore elige su instrumento)
pub const INSTRUMENTOS: [(&str, &str, &str); 35] = [
    ("Piano", "keyboard.piano", "Piano"), ("Piano eléctrico", "keyboard.piano.electric", "Electric Piano"),
    ("Clavecín", "keyboard.harpsichord", "Harpsichord"), ("Celesta", "keyboard.celesta", "Celesta"),
    ("Vibráfono", "pitched-percussion.vibraphone", "Vibraphone"), ("Marimba", "pitched-percussion.marimba", "Marimba"),
    ("Xilófono", "pitched-percussion.xylophone", "Xylophone"), ("Órgano", "keyboard.organ", "Organ"),
    ("Acordeón", "keyboard.accordion", "Accordion"), ("Armónica", "wind.reed.harmonica", "Harmonica"),
    ("Guitarra clásica", "pluck.guitar.nylon-string", "Classical Guitar"), ("Guitarra acústica", "pluck.guitar.acoustic", "Acoustic Guitar"),
    ("Guitarra eléctrica", "pluck.guitar.electric", "Electric Guitar"), ("Bajo eléctrico", "pluck.bass.electric", "Electric Bass"),
    ("Violín", "strings.violin", "Violin"), ("Viola", "strings.viola", "Viola"), ("Violonchelo", "strings.cello", "Violoncello"),
    ("Contrabajo", "strings.contrabass", "Contrabass"), ("Arpa", "pluck.harp", "Harp"), ("Cuerdas", "strings.group", "Violins"),
    ("Voz (soprano)", "voice.soprano", "Soprano"), ("Trompeta", "brass.trumpet", "Trumpet in B♭"),
    ("Trombón", "brass.trombone", "Trombone"), ("Tuba", "brass.tuba", "Tuba"), ("Trompa", "brass.french-horn", "Horn in F"),
    ("Saxo soprano", "wind.reed.saxophone.soprano", "Soprano Saxophone"), ("Saxo alto", "wind.reed.saxophone.alto", "Alto Saxophone"),
    ("Saxo tenor", "wind.reed.saxophone.tenor", "Tenor Saxophone"), ("Oboe", "wind.reed.oboe", "Oboe"),
    ("Fagot", "wind.reed.bassoon", "Bassoon"), ("Clarinete", "wind.reed.clarinet", "Clarinet in B♭"),
    ("Flautín", "wind.flutes.flute.piccolo", "Piccolo"), ("Flauta", "wind.flutes.flute", "Flute"),
    ("Flauta dulce", "wind.flutes.recorder", "Recorder"), ("Ocarina", "wind.flutes.ocarina", "Ocarina"),
];

#[derive(Debug)]
pub enum Error {
    Cancelado,
    /// Falta un programa (MuseScore o Audiveris): la interfaz ofrece descargarlo.
    Falta(String),
    Fallo(String),
    Io(std::io::Error),
}
impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        match self {
            Self::Cancelado => write!(f, "Cancelado"),
            Self::Falta(m) | Self::Fallo(m) => write!(f, "{m}"),
            Self::Io(e) => write!(f, "{e}"),
        }
    }
}
impl std::error::Error for Error {}
impl From<std::io::Error> for Error { fn from(e: std::io::Error) -> Self { Self::Io(e) } }
fn fallo<T>(m: impl Into<String>) -> Result<T, Error> { Err(Error::Fallo(m.into())) }
fn os(x: impl AsRef<OsStr>) -> OsString { x.as_ref().to_os_string() }

// -- Audiveris ---------------------------------------------------------------
/// Ejecutable de Audiveris de la copia portable, o None. Trae su propio Java (lib/runtime): no hace falta uno del sistema.
pub fn audiveris() -> Option<PathBuf> {
    if rutas::WINDOWS {
        return editor::buscar_archivos(&carpeta(), &|n| n == "audiveris.exe").into_iter().next();
    }
    Some(carpeta().join("opt/audiveris/bin/Audiveris")).filter(|r| r.is_file())
}

/// Descarga Audiveris y lo descomprime en runtime/audiveris, sin instalarlo en el sistema.
pub fn instalar(progreso: Option<&mut dyn FnMut(u64, u64)>, cancelar: Option<&AtomicBool>) -> Result<(), ErrorDescarga> {
    let io = |m: String| ErrorDescarga::Io(std::io::Error::other(m));
    std::fs::create_dir_all(carpeta())?;
    std::fs::create_dir_all(rutas::temp())?;
    let paquete = rutas::temp().join(AUDIVERIS.url.rsplit('/').next().unwrap());
    descargas::descargar(AUDIVERIS.url, &paquete, progreso, cancelar, Some(AUDIVERIS.sha256))?;
    let nueva = rutas::runtime().join(format!("audiveris-{}", std::process::id()));
    let r = (|| -> Result<(), ErrorDescarga> {
        std::fs::create_dir_all(&nueva)?;
        extraer_paquete(&paquete, &nueva).map_err(|e| io(e.to_string()))?;
        for copia in std::fs::read_dir(&nueva)?.flatten().filter(|e| e.path().extension().is_some_and(|x| x == "msi")) {
            let _ = std::fs::remove_file(copia.path()); // la extracción deja también una copia del instalador
        }
        let _ = std::fs::remove_dir_all(carpeta());
        Ok(std::fs::rename(&nueva, carpeta())?)
    })();
    let _ = std::fs::remove_dir_all(&nueva);
    let _ = std::fs::remove_file(&paquete);
    r?;
    if audiveris().is_none() {
        return Err(io("Audiveris se descomprimió, pero no se encuentra su ejecutable.".into()));
    }
    Ok(())
}

/// Descomprime el paquete (.msi en Windows, .deb en Linux) en `destino`.
pub fn extraer_paquete(paquete: &Path, destino: &Path) -> Result<(), Error> {
    let salida = if rutas::WINDOWS {
        // Instalación «administrativa»: solo extrae los archivos en la carpeta, sin registro ni permisos.
        let mut c = Command::new("msiexec");
        #[cfg(windows)]
        std::os::windows::process::CommandExt::raw_arg(&mut c, format!("/a \"{}\" /qn TARGETDIR=\"{}\"", paquete.display(), destino.display()));
        c.status()?
    } else if en_path("dpkg-deb") {
        Command::new("dpkg-deb").arg("-x").arg(paquete).arg(destino).stderr(Stdio::null()).status()?
    } else {
        // sin dpkg (Fedora…): el .deb es un archivo «ar» con un tar comprimido con zstd
        let datos = miembro_ar(paquete, "data.tar")?;
        let r = Command::new("tar").arg("--zstd").arg("-xf").arg(&datos).arg("-C").arg(destino).stderr(Stdio::null()).status();
        let _ = std::fs::remove_file(&datos);
        r?
    };
    if salida.success() { Ok(()) } else { fallo(format!("No se pudo descomprimir Audiveris (código {}).", salida.code().unwrap_or(-1))) }
}

fn en_path(programa: &str) -> bool {
    std::env::var_os("PATH").is_some_and(|p| std::env::split_paths(&p).any(|d| d.join(programa).is_file()))
}

/// Extrae a temp/ el primer miembro de un archivo «ar» (.deb) cuyo nombre empieza por `prefijo`.
pub fn miembro_ar(archivo: &Path, prefijo: &str) -> Result<PathBuf, Error> {
    let mal = || Error::Fallo("El paquete de Audiveris no tiene el formato esperado.".into());
    let mut f = std::fs::File::open(archivo)?;
    let mut magia = [0u8; 8];
    f.read_exact(&mut magia).ok().filter(|_| &magia == b"!<arch>\n").ok_or_else(mal)?;
    let mut cab = [0u8; 60];
    while f.read_exact(&mut cab).is_ok() {
        let nombre = String::from_utf8_lossy(&cab[..16]).trim().trim_end_matches('/').to_string();
        let tam: u64 = String::from_utf8_lossy(&cab[48..58]).trim().parse().map_err(|_| mal())?;
        if nombre.starts_with(prefijo) {
            std::fs::create_dir_all(rutas::temp())?;
            let destino = rutas::temp().join(&nombre);
            std::io::copy(&mut (&mut f).take(tam), &mut std::fs::File::create(&destino)?)?;
            return Ok(destino);
        }
        f.seek(SeekFrom::Current((tam + tam % 2) as i64))?;
    }
    fallo("El paquete de Audiveris no trae sus archivos.")
}

pub fn quitar() {
    let _ = std::fs::remove_dir_all(carpeta());
}

/// Su configuración y cachés, dentro de la carpeta del programa (en Linux van a HOME y XDG; en Windows, a APPDATA).
fn entorno_audiveris() -> HashMap<String, String> {
    let casa = rutas::datos().join("audiveris");
    let _ = std::fs::create_dir_all(&casa);
    let mut e: HashMap<String, String> = std::env::vars().filter(|(k, _)| k != "PYTHONPATH").collect();
    let s = |p: PathBuf| p.to_string_lossy().into_owned();
    let temp = s(rutas::temp());
    for (k, v) in [("HOME", s(casa.clone())), ("XDG_CONFIG_HOME", s(casa.join("config"))), ("XDG_CACHE_HOME", s(casa.join("cache"))),
                   ("XDG_DATA_HOME", s(casa.join("datos"))), ("APPDATA", s(casa.join("config"))), ("LOCALAPPDATA", s(casa.join("cache"))),
                   ("TMP", temp.clone()), ("TEMP", temp.clone()), ("TMPDIR", temp)] {
        e.insert(k.into(), v);
    }
    e
}

// -- ejecución de los programas externos ---------------------------------------
fn matar(p: &mut std::process::Child) {
    #[cfg(unix)]
    unsafe { libc::kill(-(p.id() as i32), libc::SIGKILL); } // el proceso y los que haya lanzado (su propio grupo)
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        let _ = Command::new("taskkill").args(["/T", "/F", "/PID", &p.id().to_string()]).creation_flags(0x0800_0000).output();
    }
    let _ = p.kill();
    let _ = p.wait();
}

fn ultimos(texto: &str, n: usize) -> &str {
    texto.char_indices().rev().nth(n.saturating_sub(1)).map_or(texto, |(i, _)| &texto[i..])
}

/// Ejecuta un programa aparte esperando a que termine. `cancelar` lo corta con todos sus procesos hijo. Su salida va
/// a logs/motores.log; si falla, el error lleva las últimas líneas.
pub fn ejecutar(orden: &[OsString], entorno: &HashMap<String, String>, cancelar: Option<&AtomicBool>, limite: Duration)
                -> Result<String, Error> {
    static N: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
    std::fs::create_dir_all(rutas::logs())?;
    std::fs::create_dir_all(rutas::temp())?;
    let registro = rutas::logs().join("motores.log");
    if std::fs::metadata(&registro).is_ok_and(|m| m.len() > 2_000_000) {
        let _ = std::fs::remove_file(&registro);
    }
    let nombre = Path::new(&orden[0]).file_name().unwrap_or_default().to_string_lossy().into_owned();
    let tmp = rutas::temp().join(format!("motor-{}-{}.out", std::process::id(), N.fetch_add(1, Ordering::Relaxed)));
    let salida = std::fs::File::create(&tmp)?;
    let mut c = Command::new(&orden[0]);
    c.args(&orden[1..]).env_clear().envs(entorno).current_dir(rutas::temp()).stdin(Stdio::null())
        .stdout(salida.try_clone()?).stderr(salida);
    #[cfg(unix)]
    std::os::unix::process::CommandExt::process_group(&mut c, 0);
    #[cfg(windows)]
    std::os::windows::process::CommandExt::creation_flags(&mut c, 0x0800_0000);
    let mut p = c.spawn().inspect_err(|_| { let _ = std::fs::remove_file(&tmp); })?;
    let fin = Instant::now() + limite;
    let estado = loop {
        if let Some(s) = p.try_wait()? {
            break s;
        }
        let cancelado = cancelar.is_some_and(|c| c.load(Ordering::Relaxed));
        if cancelado || Instant::now() > fin {
            matar(&mut p);
            let _ = std::fs::remove_file(&tmp);
            return if cancelado { Err(Error::Cancelado) } else {
                fallo(format!("{nombre} no terminó en {} min y se ha detenido.", limite.as_secs() / 60))
            };
        }
        std::thread::sleep(Duration::from_millis(100));
    };
    let texto = String::from_utf8_lossy(&std::fs::read(&tmp)?).into_owned();
    let _ = std::fs::remove_file(&tmp);
    if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(&registro) {
        let ord: Vec<_> = orden.iter().map(|x| x.to_string_lossy()).collect();
        let _ = write!(f, "\n--- {}\n{}", ord.join(" "), ultimos(&texto, 20000));
    }
    if !estado.success() {
        let utiles = texto.lines().filter(|l| !l.trim().is_empty()).collect::<Vec<_>>().join("\n");
        return fallo(format!("{nombre} terminó con error (código {}).\n{}", estado.code().unwrap_or(-1), ultimos(&utiles, 600)));
    }
    Ok(texto)
}

/// (programa, entorno) para usar MuseScore sin ventana.
fn musescore_cli() -> Result<(PathBuf, HashMap<String, String>), Error> {
    let Some((mut exe, origen)) = editor::buscar() else {
        return Err(Error::Falta("Hace falta MuseScore para convertir la partitura y darle sonido. Descárgalo en esta misma pestaña.".into()));
    };
    let nombre = exe.file_name().unwrap_or_default().to_string_lossy().to_lowercase();
    if rutas::WINDOWS && nombre.ends_with("portable.exe") {
        // el lanzador de PortableApps abre la ventana; para exportar se usa el programa en sí, que en esta
        // edición guarda su configuración dentro de su carpeta (Data/settings), no en el perfil
        let dir = exe.parent().unwrap_or(Path::new(".")).join("App/MuseScore/bin");
        if let Some(r) = editor::buscar_archivos(&dir, &|n| n.starts_with("musescore") && n.ends_with(".exe")).into_iter().next() {
            exe = r;
        }
    }
    let mut e = editor::entorno(origen).unwrap_or_else(|| std::env::vars().collect());
    e.remove("PYTHONPATH");
    if rutas::WINDOWS {
        // Windows solo tiene la plataforma «windows»: con otra, MuseScore abre un aviso y se queda esperando
        e.remove("QT_QPA_PLATFORM");
        e.remove("MU_QT_QPA_PLATFORM");
    } else { // sin ventana; MuseScore no hace caso de QT_QPA_PLATFORM, sino de la suya
        e.insert("QT_QPA_PLATFORM".into(), "offscreen".into());
        e.insert("MU_QT_QPA_PLATFORM".into(), "offscreen".into());
    }
    Ok((exe, e))
}

/// Carpeta Documentos de Windows, también si está en otro sitio (OneDrive…). Sin probar (solo Linux al portarlo).
fn documentos() -> PathBuf {
    let por_defecto = || PathBuf::from(std::env::var_os("USERPROFILE").unwrap_or_default()).join("Documents");
    let mut c = Command::new("reg");
    c.args(["query", r"HKCU\Software\Microsoft\Windows\CurrentVersion\Explorer\User Shell Folders", "/v", "Personal"]);
    #[cfg(windows)]
    std::os::windows::process::CommandExt::creation_flags(&mut c, 0x0800_0000);
    let Ok(s) = c.output() else { return por_defecto() };
    let texto = String::from_utf8_lossy(&s.stdout).into_owned();
    let Some(valor) = texto.lines().find(|l| l.contains("Personal")).and_then(|l| l.split("REG_").nth(1))
        .and_then(|l| l.split_once(char::is_whitespace)).map(|(_, v)| v.trim().to_string()) else { return por_defecto() };
    let mut r = String::new(); // expande %VARIABLE%
    for (i, trozo) in valor.split('%').enumerate() {
        if i % 2 == 1 {
            r += &std::env::var(trozo).unwrap_or_else(|_| format!("%{trozo}%"));
        } else {
            r += trozo;
        }
    }
    PathBuf::from(r)
}

fn absoluta(p: &Path) -> PathBuf {
    p.canonicalize().unwrap_or_else(|_| if p.is_absolute() { p.to_path_buf() } else { std::env::current_dir().unwrap_or_default().join(p) })
}

/// Convierte con MuseScore; el formato lo da la extensión de `salida` (.musicxml, .wav, .mid…).
pub fn musescore(entrada: &Path, salida: &Path, cancelar: Option<&AtomicBool>) -> Result<PathBuf, Error> {
    let (exe, e) = musescore_cli()?;
    let (entrada, salida) = (absoluta(entrada), absoluta(salida)); // se ejecuta desde temp/
    let _ = std::fs::remove_file(&salida);
    // En Windows, MuseScore crea Documentos\MuseScore4 (carpetas vacías de plugins y estilos y un acceso directo a
    // los suyos) y no hay forma de llevarla a otro sitio: si la crea esta conversión y no tiene nada más, se quita.
    let rastro = rutas::WINDOWS.then(|| documentos().join("MuseScore4"));
    let habia = rastro.as_ref().is_some_and(|r| r.exists());
    let orden = [os(&exe), os("-o"), os(&salida), os(&entrada)];
    let r = ejecutar(&orden, &e, cancelar, Duration::from_secs(600)).or_else(|err| match err {
        // MuseScore se cierra a veces de golpe (visto en Windows: 0xC0000005, 1 vez en unas 80 conversiones), al
        // arrancar o con el archivo ya creado, y a la segunda va bien: se reintenta una vez antes de dar el error,
        // sin fiarse de lo que haya escrito, que puede estar a medias
        Error::Fallo(_) => {
            let _ = std::fs::remove_file(&salida);
            ejecutar(&orden, &e, cancelar, Duration::from_secs(600))
        }
        otro => Err(otro),
    });
    if let Some(r) = rastro.filter(|r| !habia && r.is_dir()) && editor::buscar_archivos(&r, &|n| n != "built-in styles.lnk").is_empty() {
        let _ = std::fs::remove_dir_all(r);
    }
    r?;
    if !salida.is_file() {
        return fallo(format!("MuseScore no pudo convertir «{}».", entrada.file_name().unwrap_or_default().to_string_lossy()));
    }
    Ok(salida)
}

// -- de la partitura al sonido ------------------------------------------------
/// MusicXML de cualquier partitura en `carpeta` (`leida.musicxml`). Un PDF o una imagen se lee antes con Audiveris
/// (≈ 20 s por página). `progreso(texto)` cuenta en qué paso va.
pub fn a_musicxml(entrada: &Path, carpeta: &Path, cancelar: Option<&AtomicBool>, mut progreso: Option<&mut dyn FnMut(&str)>)
                  -> Result<PathBuf, Error> {
    std::fs::create_dir_all(carpeta)?;
    let (mut entrada, carpeta) = (absoluta(entrada), absoluta(carpeta));
    let mut avisar = |t: &str| if let Some(p) = progreso.as_mut() { p(t) };
    if es_imagen(&entrada) {
        let Some(exe) = audiveris() else {
            return Err(Error::Falta("Para leer partituras en PDF o en imagen hace falta Audiveris. Descárgalo en esta misma pestaña.".into()));
        };
        avisar("Leyendo la partitura con Audiveris (≈ 20 s por página)…");
        // Audiveris nombra sus archivos según el de entrada: se le pasa una copia con un nombre sencillo
        let copia = carpeta.join(format!("partitura.{}", entrada.extension().unwrap_or_default().to_string_lossy().to_lowercase()));
        std::fs::copy(&entrada, &copia)?;
        let orden = [os(&exe), os("-batch"), os("-export"), os("-output"), os(&carpeta), os(&copia)];
        ejecutar(&orden, &entorno_audiveris(), cancelar, Duration::from_secs(1800))?;
        let mut leidas: Vec<PathBuf> = std::fs::read_dir(&carpeta)?.flatten().map(|e| e.path()).filter(|p| {
            let n = p.file_name().unwrap_or_default().to_string_lossy();
            n.starts_with("partitura") && n.ends_with(".mxl")
        }).collect();
        leidas.sort();
        let Some(primera) = leidas.into_iter().next() else {
            return fallo("Audiveris no ha encontrado ninguna partitura que pueda leer en ese archivo. \
                          Funciona mejor con partituras impresas y bien escaneadas (300 ppp o más).");
        };
        entrada = primera;
    }
    avisar("Preparando la partitura…");
    musescore(&entrada, &carpeta.join("leida.musicxml"), cancelar)
}

/// Copia del MusicXML con todas las partes tocadas por `instrumento` (nombre de INSTRUMENTOS) y sin letra.
pub fn con_instrumento(xml: &Path, instrumento: &str, salida: &Path) -> Result<PathBuf, Error> {
    let Some(&(_, sonido, nombre)) = INSTRUMENTOS.iter().find(|i| i.0 == instrumento) else {
        return fallo(format!("Instrumento desconocido: {instrumento}"));
    };
    let datos = std::fs::read(xml)?;
    let nuevo = reescribir(&datos, nombre, sonido).map_err(|e| Error::Fallo(format!("MusicXML no válido: {e}")))?;
    std::fs::write(salida, nuevo)?;
    Ok(salida.to_path_buf())
}

type R<T> = Result<T, Box<dyn std::error::Error>>;

fn elemento(w: &mut Writer<Vec<u8>>, inicio: BytesStart, texto: &str, hijos: &[(&str, &str)]) -> R<()> {
    let nombre = String::from_utf8_lossy(inicio.name().as_ref()).into_owned();
    w.write_event(Event::Start(inicio))?;
    if !texto.is_empty() {
        w.write_event(Event::Text(BytesText::new(texto)))?;
    }
    for (n, t) in hijos {
        w.write_event(Event::Start(BytesStart::new(*n)))?;
        w.write_event(Event::Text(BytesText::new(t)))?;
        w.write_event(Event::End(BytesEnd::new(*n)))?;
    }
    Ok(w.write_event(Event::End(BytesEnd::new(nombre)))?)
}

/// Añade al final de una `score-part` lo que le falte: `part-name` y `score-instrument`.
fn completar(w: &mut Writer<Vec<u8>>, id: &str, vistos: (bool, bool), nombre: &str, sonido: &str) -> R<()> {
    if !vistos.0 {
        elemento(w, BytesStart::new("part-name"), nombre, &[])?;
    }
    if !vistos.1 {
        let mut si = BytesStart::new("score-instrument");
        si.push_attribute(("id", format!("{id}-I1").as_str()));
        elemento(w, si, "", &[("instrument-name", nombre), ("instrument-sound", sonido)])?;
    }
    Ok(())
}

/// Quita la letra y deja en cada `score-part` el nombre y el sonido del instrumento (sin `midi-instrument`: su número
/// de programa haría elegir otro instrumento). Equivale a `con_instrumento` de Python salvo el formato del texto.
fn reescribir(xml: &[u8], nombre: &str, sonido: &str) -> R<Vec<u8>> {
    struct Parte { id: String, nombre: bool, instrumento: bool, prof: usize }
    let mut r = Reader::from_reader(xml);
    let mut w = Writer::new(Vec::new());
    w.write_event(Event::Decl(BytesDecl::new("1.0", Some("UTF-8"), None)))?;
    let mut parte: Option<Parte> = None;
    loop {
        let ev = r.read_event()?;
        let (e, vacio) = match ev {
            Event::Eof => break,
            Event::Decl(_) | Event::DocType(_) | Event::Comment(_) => continue,
            Event::Start(e) => (e, false),
            Event::Empty(e) => (e, true),
            Event::End(e) => {
                match parte.as_mut() {
                    Some(p) if p.prof > 0 => p.prof -= 1,
                    Some(p) => {
                        completar(&mut w, p.id.as_str(), (p.nombre, p.instrumento), nombre, sonido)?;
                        parte = None;
                    }
                    None => {}
                }
                w.write_event(Event::End(e))?;
                continue;
            }
            otro => { w.write_event(otro)?; continue; }
        };
        let n = e.name().as_ref().to_vec();
        if n == b"lyric" {
            if !vacio { r.read_to_end(e.name())?; }
            continue;
        }
        if n == b"score-part" && parte.is_none() {
            let id = e.attributes().flatten().find(|a| a.key.as_ref() == b"id").map(|a| String::from_utf8_lossy(&a.value).into_owned());
            parte = Some(Parte { id: id.unwrap_or_default(), nombre: false, instrumento: false, prof: 0 });
            w.write_event(Event::Start(e.borrow()))?;
            if vacio { // una parte vacía se abre para rellenarla
                completar(&mut w, parte.take().unwrap().id.as_str(), (false, false), nombre, sonido)?;
                w.write_event(Event::End(BytesEnd::new("score-part")))?;
            }
            continue;
        }
        let Some(p) = parte.as_mut().filter(|p| p.prof == 0) else {
            if let Some(p) = parte.as_mut() && !vacio { p.prof += 1; }
            w.write_event(if vacio { Event::Empty(e) } else { Event::Start(e) })?;
            continue;
        };
        match n.as_slice() {
            b"midi-instrument" => if !vacio { r.read_to_end(e.name())?; },
            b"part-name" => {
                if !vacio { r.read_to_end(e.name())?; }
                p.nombre = true;
                elemento(&mut w, e.into_owned(), nombre, &[])?;
            }
            b"score-instrument" => {
                if !vacio { r.read_to_end(e.name())?; }
                p.instrumento = true;
                elemento(&mut w, e.into_owned(), "", &[("instrument-name", nombre), ("instrument-sound", sonido)])?;
            }
            _ => {
                if !vacio { p.prof += 1; }
                w.write_event(if vacio { Event::Empty(e) } else { Event::Start(e) })?;
            }
        }
    }
    Ok(w.into_inner())
}

/// WAV de la partitura (MusicXML) tocada por `instrumento`, en `carpeta/interpretacion.wav`.
pub fn sonar(xml: &Path, instrumento: &str, carpeta: &Path, cancelar: Option<&AtomicBool>) -> Result<PathBuf, Error> {
    std::fs::create_dir_all(carpeta)?;
    let tocada = con_instrumento(xml, instrumento, &carpeta.join("instrumento.musicxml"))?;
    musescore(&tocada, &carpeta.join("interpretacion.wav"), cancelar)
}

/// `sonar` y reproduce el WAV: devuelve (WAV, duración en segundos). Parar con `audio::parar_reproduccion`.
pub fn tocar(xml: &Path, instrumento: &str, carpeta: &Path, cancelar: Option<&AtomicBool>) -> Result<(PathBuf, f64), Error> {
    let wav = sonar(xml, instrumento, carpeta, cancelar)?;
    let segundos = audio::reproducir_archivo(&wav, 0.0).map_err(|e| Error::Fallo(e.to_string()))?;
    Ok((wav, segundos))
}
