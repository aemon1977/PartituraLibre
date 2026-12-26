//! Audio (audio.py): lectura y remuestreo de archivos, captura con micrófono (cpal), reproducción y escritura de WAV.
//!
//! Lectura: `symphonia` (mp3, flac, wav, ogg/vorbis, m4a/aac, alac…) -> f32; mezcla a mono promediando canales y
//! remuestreo tipo soxr HQ, en el mismo orden y con la misma longitud de salida que `librosa.load(ruta, sr, mono)`.
//! Mejora de rendimiento: [`Decodificado`] decodifica UNA vez y reparte el audio a varios análisis (Python volvía a
//! llamar a `librosa.load` en cada uno).
use std::collections::HashMap;
use std::fmt;
use std::io::{self, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::mpsc::{self, RecvTimeoutError, SyncSender, TrySendError};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{FromSample, Sample, SampleFormat};
use symphonia::core::codecs::audio::AudioDecoderOptions;
use symphonia::core::errors::Error as ErrorSymphonia;
use symphonia::core::formats::probe::Hint;
use symphonia::core::formats::{FormatOptions, TrackType};
use symphonia::core::io::MediaSourceStream;
use symphonia::core::meta::MetadataOptions;

use crate::rutas;

pub fn ayuda_micro() -> String {
    format!("Puede estar ocupado por otra aplicación, desconectado o sin permiso. Cierra otros programas que usen el micrófono, \
             pulsa «Actualizar» y elige otro dispositivo{}", if rutas::WINDOWS {
        ". En Windows revisa Configuración > Privacidad y seguridad > Micrófono." } else { "." })
}

#[derive(Debug, Clone, PartialEq)]
pub struct ErrorAudio(pub String);
impl fmt::Display for ErrorAudio {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result { f.write_str(&self.0) }
}
impl std::error::Error for ErrorAudio {}
impl From<io::Error> for ErrorAudio {
    fn from(e: io::Error) -> Self {
        ErrorAudio(if e.kind() == io::ErrorKind::StorageFull {
            "No queda espacio en el disco para grabar. Libera espacio y vuelve a intentarlo.".into()
        } else { format!("No se pudo escribir la grabación: {e}") })
    }
}
fn err(m: impl Into<String>) -> ErrorAudio { ErrorAudio(m.into()) }

// ---- lectura, mezcla y remuestreo -------------------------------------------------------------------------------

/// Audio decodificado: muestras f32 entrelazadas.
#[derive(Debug, Clone)]
pub struct Audio {
    pub muestras: Vec<f32>,
    pub canales: usize,
    pub sr: u32,
}

impl Audio {
    pub fn frames(&self) -> usize { self.muestras.len() / self.canales.max(1) }
    pub fn segundos(&self) -> f64 { self.frames() as f64 / self.sr as f64 }

    /// Promedio de los canales (`librosa.to_mono`).
    pub fn mono(&self) -> Vec<f32> {
        if self.canales <= 1 {
            return self.muestras.clone();
        }
        let c = self.canales as f32;
        self.muestras.chunks_exact(self.canales).map(|f| f.iter().sum::<f32>() / c).collect()
    }

    /// A la frecuencia `sr` (todos los canales). Longitud de salida: `ceil(frames * sr / self.sr)`, como librosa.
    pub fn remuestrear(&self, sr: u32) -> Result<Audio, ErrorAudio> {
        if sr == self.sr {
            return Ok(self.clone());
        }
        Ok(Audio { muestras: remuestrear(&self.muestras, self.canales, self.sr, sr)?, canales: self.canales, sr })
    }
}

/// Función de Bessel modificada de orden 0 (ventana de Kaiser).
fn bessel_i0(x: f64) -> f64 {
    let (mut suma, mut termino, q) = (1.0f64, 1.0f64, x * x / 4.0);
    for k in 1..200 {
        termino *= q / (k * k) as f64;
        suma += termino;
        if termino < suma * 1e-17 {
            break;
        }
    }
    suma
}

/// Remuestrea audio entrelazado de `de` a `a` Hz. Salida de `ceil(frames * a / de)` frames, como `librosa.resample`
/// con `fix=True`. Imita a soxr «HQ» (el remuestreador de librosa): FIR de fase lineal con ventana de Kaiser, banda de paso
/// hasta el 91,3 % de la frecuencia de Nyquist más baja y 126 dB de rechazo desde esa Nyquist, polifásico exacto
/// (la razón `a/de` es racional), con ceros fuera del audio y sin retardo. Así recorta el agudo como lo hace librosa
/// (a 22,05 kHz, desde 10,1 kHz hasta 11 kHz); el `rubato::Fft` que se usó antes lo dejaba pasar y cambiaba el último
/// banco mel de Beat This lo bastante para mover algunos picos.
pub fn remuestrear(x: &[f32], canales: usize, de: u32, a: u32) -> Result<Vec<f32>, ErrorAudio> {
    if de == a || x.is_empty() {
        return Ok(x.to_vec());
    }
    let frames = x.len() / canales;
    let esperado = (frames as u64 * a as u64).div_ceil(de as u64) as usize;
    let (mut g, mut r_) = (de as u64, a as u64);
    while r_ != 0 { (g, r_) = (r_, g % r_); }
    let (paso, fases) = (de as u64 / g, (a as u64 / g) as usize); // entradas por salida = paso / fases
    let nyquist = de.min(a) as f64 / 2.0;
    let (corte, transicion) = (0.9565 * nyquist / de as f64, 0.087 * nyquist / de as f64); // ciclos por muestra de entrada
    const RECHAZO: f64 = 126.0;
    let beta = 0.1102 * (RECHAZO - 8.7);
    let medio = (((RECHAZO - 7.95) / (14.36 * transicion)).ceil() as usize).div_ceil(2); // muestras a cada lado
    let (largo, i0_beta) = (2 * medio, bessel_i0(beta));
    // tabla: para cada fase, el peso de las `largo` entradas desde `i0 - medio + 1`, con suma 1
    let mut tabla = vec![0f32; fases * largo];
    for (p, fila) in tabla.chunks_mut(largo).enumerate() {
        let frac = p as f64 / fases as f64;
        let h: Vec<f64> = (0..largo).map(|k| {
            let t = k as f64 - (medio as f64 - 1.0) - frac;
            let u = t / medio as f64;
            let sinc = if t == 0.0 { 1.0 } else { (2.0 * std::f64::consts::PI * corte * t).sin() / (2.0 * std::f64::consts::PI * corte * t) };
            if u.abs() >= 1.0 { 0.0 } else { sinc * bessel_i0(beta * (1.0 - u * u).sqrt()) / i0_beta }
        }).collect();
        let suma: f64 = h.iter().sum();
        for (d, v) in fila.iter_mut().zip(h) { *d = (v / suma) as f32; }
    }
    let mut salida = vec![0f32; esperado * canales];
    let mut ch = vec![0f32; medio + frames + largo]; // medio-1 ceros delante (y uno más de holgura) y ceros detrás
    for c in 0..canales {
        ch.fill(0.0);
        for (d, f) in ch[medio..medio + frames].iter_mut().zip(x.chunks_exact(canales)) { *d = f[c]; }
        for m in 0..esperado {
            let (pos, fase) = ((m as u64 * paso / fases as u64) as usize, (m as u64 * paso % fases as u64) as usize);
            let ventana = &ch[pos + 1..pos + 1 + largo]; // = entradas pos - medio + 1 ..= pos + medio
            let fila = &tabla[fase * largo..(fase + 1) * largo];
            let ((vc, vr), (fc, fr)) = (ventana.as_chunks::<8>(), fila.as_chunks::<8>());
            let mut acc = [0f32; 8];
            for (v, f) in vc.iter().zip(fc) {
                for i in 0..8 { acc[i] += v[i] * f[i]; }
            }
            let resto: f32 = vr.iter().zip(fr).map(|(a, b)| a * b).sum();
            salida[m * canales + c] = acc.iter().sum::<f32>() + resto;
        }
    }
    Ok(salida)
}

/// Decodifica un archivo (mp3, flac, wav, ogg, m4a…) a f32 entrelazado, a su frecuencia original.
pub fn leer_archivo(ruta: &Path) -> Result<Audio, ErrorAudio> {
    let mal = |e: &dyn fmt::Display| err(format!("No se pudo leer el audio {}: {e}", ruta.display()));
    let f = std::fs::File::open(ruta).map_err(|e| mal(&e))?;
    let mss = MediaSourceStream::new(Box::new(f), Default::default());
    let mut hint = Hint::new();
    if let Some(e) = ruta.extension().and_then(|e| e.to_str()) {
        hint.with_extension(e);
    }
    let mut formato = symphonia::default::get_probe().probe(&hint, mss, FormatOptions::default(), MetadataOptions::default())
        .map_err(|e| mal(&e))?;
    let pista = formato.default_track(TrackType::Audio).ok_or_else(|| mal(&"no hay pista de audio"))?;
    let id = pista.id;
    let params = pista.codec_params.as_ref().and_then(|p| p.audio()).ok_or_else(|| mal(&"códec no reconocido"))?;
    let mut decodificador = symphonia::default::get_codecs().make_audio_decoder(params, &AudioDecoderOptions::default())
        .map_err(|e| mal(&e))?;
    let (mut muestras, mut canales, mut sr, mut trozo) = (Vec::new(), 0usize, 0u32, Vec::<f32>::new());
    loop {
        let paquete = match formato.next_packet() {
            Ok(Some(p)) => p,
            Ok(None) | Err(ErrorSymphonia::ResetRequired) => break,
            // wav/flac truncados: se conserva lo leído hasta el corte
            Err(ErrorSymphonia::IoError(e)) if e.kind() == io::ErrorKind::UnexpectedEof => break,
            Err(e) => return Err(mal(&e)),
        };
        if paquete.track_id != id {
            continue;
        }
        match decodificador.decode(&paquete) {
            Ok(b) => {
                canales = b.spec().channels().count();
                sr = b.spec().rate();
                b.copy_to_vec_interleaved(&mut trozo);
                muestras.extend_from_slice(&trozo);
            }
            Err(ErrorSymphonia::DecodeError(_) | ErrorSymphonia::IoError(_)) => continue, // paquete dañado: se salta
            Err(e) => return Err(mal(&e)),
        }
    }
    if canales == 0 {
        return Err(mal(&"el archivo no contiene audio"));
    }
    Ok(Audio { muestras, canales, sr })
}

/// Lo mismo que `librosa.load(ruta, sr=sr, mono=mono)`: `sr = None` conserva la frecuencia original.
/// Con `mono = false` devuelve todos los canales entrelazados.
pub fn cargar(ruta: &Path, sr: Option<u32>, mono: bool) -> Result<Audio, ErrorAudio> {
    let a = leer_archivo(ruta)?;
    let a = if mono && a.canales > 1 { Audio { muestras: a.mono(), canales: 1, sr: a.sr } } else { a };
    match sr {
        Some(s) => a.remuestrear(s),
        None => Ok(a),
    }
}

/// Un análisis: recibe el audio mono y devuelve su resultado.
pub type Analisis<'a, R> = Box<dyn FnOnce(&[f32]) -> R + Send + 'a>;

/// Audio decodificado una sola vez para repartirlo a varios análisis. Cada frecuencia pedida se calcula una
/// vez y se comparte (`Arc`) entre todos los análisis, también entre hilos.
pub struct Decodificado {
    original: Audio,
    mono: Mutex<HashMap<u32, Arc<Vec<f32>>>>,
}

impl Decodificado {
    pub fn leer(ruta: &Path) -> Result<Self, ErrorAudio> {
        Ok(Self::de(leer_archivo(ruta)?))
    }
    pub fn de(original: Audio) -> Self {
        Decodificado { original, mono: Mutex::default() }
    }
    pub fn original(&self) -> &Audio { &self.original }

    /// Mono a `sr` Hz (= `librosa.load(ruta, sr=sr, mono=True)`), calculado la primera vez y compartido después.
    pub fn mono(&self, sr: u32) -> Result<Arc<Vec<f32>>, ErrorAudio> {
        let mut m = self.mono.lock().unwrap();
        if let Some(x) = m.get(&sr) {
            return Ok(x.clone());
        }
        let x = Arc::new(remuestrear(&self.original.mono(), 1, self.original.sr, sr)?);
        m.insert(sr, x.clone());
        Ok(x)
    }

    /// Ejecuta cada análisis en su hilo con el mismo audio mono a `sr` Hz, y devuelve sus resultados en orden.
    pub fn repartir<'a, R: Send>(&self, sr: u32, analisis: Vec<Analisis<'a, R>>) -> Result<Vec<R>, ErrorAudio> {
        let x = self.mono(sr)?;
        Ok(std::thread::scope(|s| {
            let hilos: Vec<_> = analisis.into_iter().map(|f| { let x = &x; s.spawn(move || f(x)) }).collect();
            hilos.into_iter().map(|h| h.join().expect("un análisis entró en pánico")).collect()
        }))
    }
}

/// Audio de un archivo a partir de `desde` segundos, mono y a su frecuencia original (`cargar_audio`).
pub fn cargar_audio(ruta: &Path, desde: f64) -> Result<(Vec<f32>, u32), ErrorAudio> {
    let a = leer_archivo(ruta)?;
    let x = a.mono();
    let ini = ((desde * a.sr as f64) as usize).min(x.len());
    Ok((x[ini..].to_vec(), a.sr))
}

// ---- WAV -----------------------------------------------------------------------------------------------------------

/// WAV PCM16 válido en todo momento: la cabecera se corrige cada segundo, así un cierre inesperado conserva lo grabado.
pub struct EscritorWav {
    f: Option<io::BufWriter<std::fs::File>>,
    sr: u32,
    canales: u16,
    bytes: u64,
    t: Instant,
}

impl EscritorWav {
    /// Tope del formato WAV (4 GB ≈ 13 h en mono a 44,1 kHz).
    pub const LIMITE: u64 = 0xFFFF_FFFF - 44 - (1 << 20);

    pub fn nuevo(ruta: &Path, sr: u32, canales: u16) -> io::Result<Self> {
        let mut w = EscritorWav { f: Some(io::BufWriter::new(std::fs::File::create(ruta)?)), sr, canales, bytes: 0, t: Instant::now() };
        w.cabecera()?;
        Ok(w)
    }

    fn cabecera(&mut self) -> io::Result<()> {
        let (c, n) = (self.canales as u32, self.bytes as u32);
        let f = self.f.as_mut().expect("escritor abierto");
        f.seek(SeekFrom::Start(0))?;
        f.write_all(b"RIFF")?;
        f.write_all(&(36 + n).to_le_bytes())?;
        f.write_all(b"WAVEfmt ")?;
        f.write_all(&16u32.to_le_bytes())?;
        f.write_all(&1u16.to_le_bytes())?;
        f.write_all(&(c as u16).to_le_bytes())?;
        f.write_all(&self.sr.to_le_bytes())?;
        f.write_all(&(self.sr * c * 2).to_le_bytes())?;
        f.write_all(&((c * 2) as u16).to_le_bytes())?;
        f.write_all(&16u16.to_le_bytes())?;
        f.write_all(b"data")?;
        f.write_all(&n.to_le_bytes())?;
        f.seek(SeekFrom::End(0))?;
        Ok(())
    }

    pub fn bytes(&self) -> u64 { self.bytes }

    pub fn escribir(&mut self, datos: &[u8]) -> Result<(), ErrorAudio> {
        if self.bytes + datos.len() as u64 > Self::LIMITE {
            return Err(err("Se alcanzó el tamaño máximo de un archivo WAV (4 GB). La toma se ha guardado completa hasta aquí; \
                            inicia otra grabación para continuar."));
        }
        self.f.as_mut().ok_or_else(|| err("archivo cerrado"))?.write_all(datos)?;
        self.bytes += datos.len() as u64;
        if self.t.elapsed() > Duration::from_secs(1) {
            self.cabecera()?;
            self.f.as_mut().expect("abierto").flush()?;
            self.t = Instant::now();
        }
        Ok(())
    }

    pub fn cerrar(&mut self) -> io::Result<()> {
        if self.f.is_some() {
            let r = self.cabecera();
            if let Some(mut f) = self.f.take() {
                f.flush()?;
            }
            r?;
        }
        Ok(())
    }
}

impl Drop for EscritorWav {
    fn drop(&mut self) { let _ = self.cerrar(); }
}

// ---- servidor de sonido de Linux (pactl) ---------------------------------------------------------------------------

pub const SISTEMA: &str = "Sonido del equipo (lo que suena en este ordenador)";
/// Se resuelve al empezar a grabar: la salida por la que esté sonando algo.
pub const FUENTE_SISTEMA: &str = "@sistema@";
/// Pico por debajo del cual una toma de micrófono es demasiado floja (−20 dB).
pub const UMBRAL_MICRO: f32 = 0.1;
/// En la captura directa del equipo no hay ruido de sala: basta con mucho menos (−34 dB).
pub const UMBRAL_SISTEMA: f32 = 0.02;

fn pactl(args: &[&str]) -> io::Result<String> {
    let s = Command::new("pactl").args(args).env("LC_ALL", "C.UTF-8").output()?;
    Ok(String::from_utf8_lossy(&s.stdout).into_owned())
}

/// Campos de primer nivel de cada bloque de un listado de `pactl list …`.
pub fn bloques(texto: &str) -> Vec<HashMap<String, String>> {
    texto.split("\n\n").map(|b| {
        b.lines().filter(|l| l.starts_with('\t') && !l.starts_with("\t\t")).filter_map(|l| {
            let (k, v) = l.trim().split_once(": ")?;
            Some((k.to_string(), v.to_string()))
        }).collect()
    }).collect()
}

/// Salida de audio por la que está sonando algo ahora mismo; si no suena nada, la predeterminada.
pub fn salida_que_suena() -> String {
    (|| -> io::Result<String> {
        let salidas: HashMap<String, String> = pactl(&["list", "short", "sinks"])?.lines()
            .filter_map(|l| { let mut c = l.split('\t'); Some((c.next()?.to_string(), c.next()?.to_string())) }).collect();
        let sonando: Vec<&String> = bloques(&pactl(&["list", "sink-inputs"])?).iter()
            .filter(|c| c.get("Corked").map(String::as_str) == Some("no")).filter_map(|c| c.get("Sink"))
            .filter_map(|s| salidas.get(s)).collect::<Vec<_>>();
        match sonando.last() {
            Some(s) => Ok((*s).clone()),
            None => Ok(pactl(&["get-default-sink"])?.trim().to_string()),
        }
    })().unwrap_or_default()
}

/// Entrada que publica el servidor de sonido.
#[derive(Debug, Clone, PartialEq)]
pub struct Fuente {
    pub nombre: String,
    pub fuente: String,
    pub predeterminado: bool,
    pub sistema: bool,
}

/// Micrófonos y, al final, la entrada «sistema», a partir del texto de `pactl list sources` y el nombre de la fuente por defecto.
pub fn fuentes_de_texto(listado: &str, predeterminada: &str) -> Vec<Fuente> {
    let campos = bloques(listado);
    let monitor = |c: &HashMap<String, String>| c.get("Monitor of Sink").map_or("n/a", String::as_str) != "n/a";
    let mut f: Vec<Fuente> = campos.iter().filter(|c| c.contains_key("Name") && !monitor(c)).map(|c| Fuente {
        nombre: c.get("Description").filter(|d| !d.is_empty()).unwrap_or(&c["Name"]).clone(), fuente: c["Name"].clone(),
        predeterminado: c["Name"] == predeterminada, sistema: false }).collect();
    if campos.iter().any(monitor) {
        f.push(Fuente { nombre: SISTEMA.into(), fuente: FUENTE_SISTEMA.into(), predeterminado: false, sistema: true });
    }
    f
}

/// Entradas del servidor de sonido de Linux (PipeWire o PulseAudio). Vacío si no hay servidor o en Windows.
pub fn fuentes_del_servidor() -> Vec<Fuente> {
    if rutas::WINDOWS {
        return vec![];
    }
    match (pactl(&["list", "sources"]), pactl(&["get-default-source"])) {
        (Ok(l), Ok(p)) => fuentes_de_texto(&l, p.trim()),
        _ => vec![],
    }
}

/// True si alguna aplicación está reproduciendo sonido ahora; None si no se puede saber.
/// En Windows se escucha un instante la salida predeterminada (WASAPI loopback; sin probar, solo Linux aquí).
pub fn suena_algo(espera: Duration) -> Option<bool> {
    if rutas::WINDOWS {
        let mut g = Grabadora::new(None, None, Some(FUENTE_SISTEMA.into()));
        g.iniciar().ok()?;
        std::thread::sleep(espera);
        let p = g.pico();
        g.detener();
        return Some(p > 30.0 / 32768.0);
    }
    match pactl(&["list", "sink-inputs"]) {
        Ok(t) => Some(bloques(&t).iter().any(|c| c.get("Corked").map(String::as_str) == Some("no"))),
        Err(e) if e.kind() == io::ErrorKind::NotFound => None,
        Err(_) => Some(false),
    }
}

// ---- dispositivos --------------------------------------------------------------------------------------------------

/// Entrada de audio disponible. `id` identifica el dispositivo de cpal (None = el predeterminado) y `fuente` es la
/// fuente del servidor de sonido que hay que pedirle (Linux).
#[derive(Debug, Clone, PartialEq)]
pub struct Microfono {
    pub id: Option<String>,
    pub nombre: String,
    pub sr: u32,
    pub predeterminado: bool,
    pub fuente: Option<String>,
    pub sistema: bool,
}

fn nombre_de(d: &cpal::Device) -> String {
    d.description().map(|x| x.name().to_string()).or_else(|_| d.id().map(|i| i.to_string())).unwrap_or_default()
}

/// Entradas disponibles, la predeterminada primero. En Linux con servidor de sonido se listan sus micrófonos reales
/// (a través del dispositivo ALSA «pulse»); en Windows se añade «Sonido del equipo» (WASAPI loopback).
pub fn microfonos() -> Result<Vec<Microfono>, ErrorAudio> {
    let host = cpal::default_host();
    let pred = host.default_input_device().and_then(|d| d.id().ok()).map(|i| i.to_string());
    let entradas: Vec<cpal::Device> = host.input_devices().map_err(|e| err(format!("No se pudo consultar el audio: {e}")))?.collect();
    let sr_de = |d: &cpal::Device| d.default_input_config().map(|c| c.sample_rate()).unwrap_or(0);
    let mut lista: Vec<Microfono> = entradas.iter().map(|d| {
        let id = d.id().ok().map(|i| i.to_string());
        Microfono { predeterminado: id == pred && id.is_some(), id, nombre: nombre_de(d), sr: sr_de(d), fuente: None, sistema: false }
    }).collect();
    if !rutas::WINDOWS {
        let puente = lista.iter().find(|m| m.id.as_deref().is_some_and(|i| i.ends_with("pulse")) || m.nombre == "pulse").cloned();
        let fuentes = if puente.is_some() { fuentes_del_servidor() } else { vec![] };
        if let (Some(p), false) = (puente, fuentes.is_empty()) {
            let mut v: Vec<Microfono> = fuentes.into_iter().map(|f| Microfono { id: p.id.clone(), nombre: f.nombre, sr: p.sr,
                predeterminado: f.predeterminado, fuente: Some(f.fuente), sistema: f.sistema }).collect();
            v.sort_by_key(|m| (m.sistema, !m.predeterminado));
            return Ok(v);
        }
    } else if host.default_output_device().is_some() {
        lista.push(Microfono { id: None, nombre: SISTEMA.into(), sr: 48000, predeterminado: false, fuente: Some(FUENTE_SISTEMA.into()), sistema: true });
    }
    lista.sort_by_key(|m| !m.predeterminado);
    Ok(lista)
}

// ---- grabación -----------------------------------------------------------------------------------------------------

#[derive(Default)]
struct Estado {
    nivel: AtomicU32,
    pico: AtomicU32,
    frames: AtomicU64,
    desbordes: AtomicU64,
    perdidos: AtomicU64,
    pausada: AtomicBool,
    vivo: AtomicBool,
    ultimo_ms: AtomicU64,
    error: Mutex<String>,
}

impl Estado {
    fn f(a: &AtomicU32) -> f32 { f32::from_bits(a.load(Ordering::Relaxed)) }
    fn error(&self, e: String) {
        let mut g = self.error.lock().unwrap();
        if g.is_empty() { *g = e; }
    }
}

pub type AlSegmento = Box<dyn FnMut(&Path, f64) + Send>;

/// Con `destino = None` solo mide el nivel (prueba de micrófono). Callback ligero -> cola acotada -> hilo que escribe.
pub struct Grabadora {
    pub destino: Option<PathBuf>,
    /// Identificador del dispositivo (ver [`Microfono::id`]); None = el predeterminado.
    pub dispositivo: Option<String>,
    pub fuente: Option<String>,
    pub segmento_s: f64,
    pub carpeta_segmentos: Option<PathBuf>,
    pub al_segmento: Option<AlSegmento>,
    pub sr: u32,
    estado: Arc<Estado>,
    inicio: Instant,
    flujo: Option<cpal::Stream>,
    hilo: Option<std::thread::JoinHandle<()>>,
    tx: Option<SyncSender<Option<Vec<u8>>>>,
}

impl Grabadora {
    /// Bloques en espera antes de declarar pérdida (≈ 1-2 min de audio).
    pub const COLA: usize = 4000;
    /// Sin bloques durante este tiempo = dispositivo caído.
    pub const SILENCIO_S: f64 = 3.0;

    pub fn new(destino: Option<PathBuf>, dispositivo: Option<String>, fuente: Option<String>) -> Self {
        Grabadora { destino, dispositivo, fuente, segmento_s: 0.0, carpeta_segmentos: None, al_segmento: None, sr: 44100,
                    estado: Arc::default(), inicio: Instant::now(), flujo: None, hilo: None, tx: None }
    }

    /// Pico 0..1 del último bloque.
    pub fn nivel(&self) -> f32 { Estado::f(&self.estado.nivel) }
    /// Pico máximo de toda la toma.
    pub fn pico(&self) -> f32 { Estado::f(&self.estado.pico) }
    /// Muestras ya escritas en disco.
    pub fn frames(&self) -> u64 { self.estado.frames.load(Ordering::Relaxed) }
    pub fn segundos(&self) -> f64 { self.frames() as f64 / self.sr as f64 }
    pub fn desbordes(&self) -> u64 { self.estado.desbordes.load(Ordering::Relaxed) }
    pub fn perdidos(&self) -> u64 { self.estado.perdidos.load(Ordering::Relaxed) }
    pub fn error(&self) -> String { self.estado.error.lock().unwrap().clone() }
    pub fn incompleta(&self) -> bool { self.desbordes() > 0 || self.perdidos() > 0 || !self.error().is_empty() }

    pub fn avisos(&self) -> Vec<String> {
        let mut a = vec![];
        if self.desbordes() > 0 {
            a.push(format!("El sistema de audio avisó de {} desbordamiento(s): puede faltar algún instante.", self.desbordes()));
        }
        if self.perdidos() > 0 {
            a.push(format!("Se perdieron {:.1} s porque el disco no pudo escribir a tiempo.", self.perdidos() as f64 / self.sr as f64));
        }
        if !self.error().is_empty() {
            a.push(self.error());
        }
        a
    }

    /// Señal muy débil: suficiente para oír algo, mala para reconocer palabras o notas.
    pub fn floja(&self) -> bool { self.frames() > self.sr as u64 && (0.001..0.1).contains(&self.pico()) }
    /// La toma entera es silencio digital: micrófono silenciado, apagado o entrada equivocada.
    pub fn muda(&self) -> bool { self.frames() > self.sr as u64 && self.pico() < 0.001 }

    fn dispositivo_cpal(&self) -> Result<(cpal::Device, bool), ErrorAudio> {
        let host = cpal::default_host();
        let del_equipo_windows = rutas::WINDOWS && self.fuente.as_deref() == Some(FUENTE_SISTEMA);
        if del_equipo_windows {
            // WASAPI loopback: cpal captura una salida si se abre como entrada. Sin probar (solo Linux aquí).
            return host.default_output_device().map(|d| (d, true)).ok_or_else(|| err(
                "No se encuentra ninguna salida de audio activa de la que grabar el sonido del equipo. Comprueba en Windows \
                 que hay altavoces o auriculares conectados y activos."));
        }
        if let Some(f) = self.fuente.as_deref().filter(|_| !rutas::WINDOWS) {
            let origen = if f == FUENTE_SISTEMA { format!("{}.monitor", salida_que_suena()) } else { f.to_string() };
            // El servidor de sonido conecta este flujo a la entrada elegida. Se fija antes de abrir el flujo.
            unsafe { std::env::set_var("PULSE_SOURCE", origen) };
        }
        let d = match &self.dispositivo {
            Some(id) => id.parse().ok().and_then(|id| host.device_by_id(&id)),
            None => host.default_input_device(),
        };
        d.map(|d| (d, false)).ok_or_else(|| err(format!("No se pudo abrir el micrófono. {} Detalle: dispositivo no encontrado", ayuda_micro())))
    }

    pub fn iniciar(&mut self) -> Result<(), ErrorAudio> {
        let (dev, equipo) = self.dispositivo_cpal()?;
        let abrir = |e: String| err(format!("No se pudo abrir el micrófono. {} Detalle: {e}", ayuda_micro()));
        let conf = if equipo { dev.default_output_config() } else { dev.default_input_config() }.map_err(|e| abrir(texto_cpal(&e)))?;
        self.sr = conf.sample_rate();
        self.preparar(equipo)?;
        let tx = self.tx.clone();
        let (estado, canales, inicio) = (self.estado.clone(), conf.channels() as usize, self.inicio);
        let e2 = self.estado.clone();
        let fallo = move |e: cpal::Error| {
            use cpal::ErrorKind::{DeviceChanged, RealtimeDenied, Xrun};
            match e.kind() {
                Xrun => { e2.desbordes.fetch_add(1, Ordering::Relaxed); }
                DeviceChanged | RealtimeDenied => {}
                _ => e2.error(format!("El dispositivo de audio falló: {e}")),
            }
        };
        macro_rules! flujo {
            ($t:ty) => {{
                let (estado, tx) = (estado.clone(), tx.clone());
                dev.build_input_stream(conf.config(), move |d: &[$t], _| bloque(d, canales, &estado, tx.as_ref(), inicio), fallo, None)
            }};
        }
        let f = match conf.sample_format() {
            SampleFormat::F32 => flujo!(f32),
            SampleFormat::I16 => flujo!(i16),
            SampleFormat::I32 => flujo!(i32),
            SampleFormat::U16 => flujo!(u16),
            SampleFormat::I8 => flujo!(i8),
            otro => { self.cerrar_hilo(); return Err(abrir(format!("formato de muestra no soportado: {otro}"))); }
        };
        let arrancado = f.map_err(|e| texto_cpal(&e)).and_then(|f| f.play().map(|()| f).map_err(|e| texto_cpal(&e)));
        match arrancado {
            Ok(f) => { self.flujo = Some(f); Ok(()) }
            Err(e) => {
                self.cerrar_hilo();
                Err(abrir(e))
            }
        }
    }

    /// Abre el archivo y arranca el hilo de escritura (separado del flujo para poder probarlo sin micrófono).
    fn preparar(&mut self, rellenar: bool) -> Result<(), ErrorAudio> {
        self.inicio = Instant::now();
        self.estado.ultimo_ms.store(0, Ordering::Relaxed);
        self.estado.vivo.store(true, Ordering::SeqCst);
        if let Some(d) = self.destino.clone() {
            let wav = EscritorWav::nuevo(&d, self.sr, 1)?;
            let (tx, rx) = mpsc::sync_channel(Self::COLA);
            self.tx = Some(tx);
            let (estado, sr, inicio) = (self.estado.clone(), self.sr, self.inicio);
            let (seg_s, carpeta, al_seg) = (self.segmento_s, self.carpeta_segmentos.clone(), self.al_segmento.take());
            self.hilo = Some(std::thread::spawn(move || escribir(rx, wav, estado, sr, inicio, rellenar, seg_s, carpeta, al_seg)));
        }
        Ok(())
    }

    fn cerrar_hilo(&mut self) {
        if let Some(tx) = self.tx.take() {
            let _ = tx.send(None);
        }
        if let Some(h) = self.hilo.take() {
            let _ = h.join();
        }
        self.estado.vivo.store(false, Ordering::SeqCst);
    }

    pub fn pausar(&self, si: bool) {
        self.estado.pausada.store(si, Ordering::SeqCst);
        self.estado.ultimo_ms.store(self.inicio.elapsed().as_millis() as u64, Ordering::Relaxed);
    }

    /// Para la captura y espera a que todo lo encolado esté en disco.
    pub fn detener(&mut self) {
        self.flujo = None; // al soltar el flujo, cpal lo detiene
        self.cerrar_hilo();
        self.estado.nivel.store(0, Ordering::Relaxed);
    }

    /// Detiene y borra la toma (solo tras confirmación explícita del usuario).
    pub fn cancelar(&mut self) {
        self.detener();
        if let Some(d) = &self.destino {
            let _ = std::fs::remove_file(d);
        }
    }

    /// Para pruebas sin dispositivo: entrega a la grabadora bloques PCM16 mono como lo haría el callback de cpal.
    #[doc(hidden)]
    pub fn alimentar(&mut self, sr: u32, rellenar: bool, bloques: &[Vec<i16>]) -> Result<(), ErrorAudio> {
        self.sr = sr;
        self.preparar(rellenar)?;
        for b in bloques {
            bloque(b, 1, &self.estado, self.tx.as_ref(), self.inicio);
        }
        self.detener();
        Ok(())
    }
}

impl Drop for Grabadora {
    fn drop(&mut self) { self.detener(); }
}

/// Callback de audio: no hace E/S ni espera nunca.
fn bloque<T: Sample>(datos: &[T], canales: usize, estado: &Estado, tx: Option<&SyncSender<Option<Vec<u8>>>>, inicio: Instant)
where f32: FromSample<T> {
    let mut pcm = Vec::with_capacity(datos.len() * 2 / canales.max(1));
    let mut pico = 0f32;
    for f in datos.chunks_exact(canales.max(1)) {
        let m = f.iter().map(|&x| f32::from_sample(x)).sum::<f32>() / canales.max(1) as f32;
        let v = (m * 32768.0).round().clamp(-32768.0, 32767.0) as i16;
        pico = pico.max((v as i32).unsigned_abs() as f32 / 32768.0);
        pcm.extend_from_slice(&v.to_le_bytes());
    }
    estado.nivel.store(pico.to_bits(), Ordering::Relaxed);
    if pico > Estado::f(&estado.pico) {
        estado.pico.store(pico.to_bits(), Ordering::Relaxed);
    }
    estado.ultimo_ms.store(inicio.elapsed().as_millis() as u64, Ordering::Relaxed);
    let Some(tx) = tx else { return };
    if estado.pausada.load(Ordering::SeqCst) || !estado.vivo.load(Ordering::SeqCst) {
        return;
    }
    let n = (pcm.len() / 2) as u64;
    if let Err(TrySendError::Full(_)) = tx.try_send(Some(pcm)) {
        estado.perdidos.fetch_add(n, Ordering::Relaxed);
    }
}

#[allow(clippy::too_many_arguments)]
fn escribir(rx: mpsc::Receiver<Option<Vec<u8>>>, mut wav: EscritorWav, estado: Arc<Estado>, sr: u32, inicio: Instant, rellenar: bool,
            segmento_s: f64, carpeta: Option<PathBuf>, mut al_segmento: Option<AlSegmento>) {
    let (mut seg, mut seg_n, mut n_seg, mut seg_t0) = (Vec::<u8>::new(), 0usize, 0u32, 0f64);
    let ms = || inicio.elapsed().as_millis() as u64;
    let r = (|| -> Result<(), ErrorAudio> {
        loop {
            let datos = match rx.recv_timeout(Duration::from_millis(500)) {
                Ok(Some(d)) => d,
                Ok(None) | Err(RecvTimeoutError::Disconnected) => return Ok(()),
                Err(RecvTimeoutError::Timeout) => {
                    let quieto = ms().saturating_sub(estado.ultimo_ms.load(Ordering::Relaxed));
                    if rellenar {
                        // no sonaba nada en ese medio segundo: se escribe silencio para no perder el compás del tiempo
                        if !estado.pausada.load(Ordering::SeqCst) && quieto >= 500 {
                            let hueco = vec![0u8; 2 * (sr as usize / 2)];
                            wav.escribir(&hueco)?;
                            estado.frames.fetch_add(hueco.len() as u64 / 2, Ordering::Relaxed);
                        }
                    } else if !estado.pausada.load(Ordering::SeqCst) && quieto as f64 > Grabadora::SILENCIO_S * 1000.0 {
                        return Err(err("El micrófono dejó de enviar audio (¿se desconectó?). La toma se ha guardado hasta ese momento."));
                    }
                    continue;
                }
            };
            wav.escribir(&datos)?;
            estado.frames.fetch_add(datos.len() as u64 / 2, Ordering::Relaxed);
            if segmento_s > 0.0 && al_segmento.is_some() {
                seg_n += datos.len() / 2;
                seg.extend_from_slice(&datos);
                if seg_n as f64 >= segmento_s * sr as f64 {
                    n_seg += 1;
                    let ruta = carpeta.clone().unwrap_or_default().join(format!("segmento-{n_seg:04}.wav"));
                    let mut w = EscritorWav::nuevo(&ruta, sr, 1)?;
                    w.escribir(&seg)?;
                    w.cerrar()?;
                    if let Some(f) = al_segmento.as_mut() { f(&ruta, seg_t0); }
                    seg_t0 += seg_n as f64 / sr as f64;
                    seg.clear();
                    seg_n = 0;
                }
            }
        }
    })();
    if let Err(e) = r {
        estado.error(e.0);
    }
    estado.vivo.store(false, Ordering::SeqCst);
    if let Err(e) = wav.cerrar() {
        estado.error(format!("No se pudo cerrar el archivo de audio: {e}"));
    }
}

// ---- reproducción --------------------------------------------------------------------------------------------------

struct Sonando {
    parar: Arc<AtomicBool>,
    hilo: std::thread::JoinHandle<()>,
}
static SONANDO: Mutex<Option<Sonando>> = Mutex::new(None);

/// Hace sonar muestras mono por la salida predeterminada, sin esperar a que terminen.
/// Texto de un fallo de cpal para la persona. «Ocupado» se explica: el mensaje de Windows no dice nada útil.
fn texto_cpal(e: &cpal::Error) -> String {
    if e.kind() == cpal::ErrorKind::DeviceBusy {
        "otro programa tiene la tarjeta de sonido ocupada en exclusiva (por ejemplo, un programa de música que usa ASIO4ALL \
         o el modo exclusivo de Windows). Ciérralo, o elige en él otra tarjeta, y vuelve a probar.".into()
    } else {
        e.to_string()
    }
}

/// Abre `dev` y empieza a sonar `x`; devuelve el flujo y la marca de fin.
fn abrir_salida(dev: &cpal::Device, x: &[f32], sr: u32) -> Result<(cpal::Stream, Arc<AtomicBool>), String> {
    let conf = dev.default_output_config().map_err(|e| texto_cpal(&e))?;
    let (canales, sr_s) = (conf.channels() as usize, conf.sample_rate());
    let y = Arc::new(remuestrear(x, 1, sr, sr_s).map_err(|e| e.0)?);
    let (fin, mut pos) = (Arc::new(AtomicBool::new(false)), 0usize);
    let fin_cb = fin.clone();
    macro_rules! salida {
        ($t:ty) => {
            dev.build_output_stream(conf.config(), move |d: &mut [$t], _| {
                for f in d.chunks_mut(canales) {
                    let v = y.get(pos).copied().unwrap_or(0.0);
                    pos += 1;
                    f.fill(<$t>::from_sample(v));
                }
                if pos >= y.len() { fin_cb.store(true, Ordering::SeqCst); }
            }, |_| {}, None)
        };
    }
    let s = match conf.sample_format() {
        SampleFormat::F32 => salida!(f32),
        SampleFormat::I16 => salida!(i16),
        SampleFormat::I32 => salida!(i32),
        SampleFormat::U16 => salida!(u16),
        f => return Err(format!("formato de muestra no soportado: {f}")),
    }.map_err(|e| texto_cpal(&e))?;
    s.play().map_err(|e| texto_cpal(&e))?;
    Ok((s, fin))
}

pub fn reproducir_muestras(x: Vec<f32>, sr: u32) -> Result<(), ErrorAudio> {
    parar_reproduccion();
    let (tx, rx) = mpsc::channel::<Result<(), String>>();
    let parar = Arc::new(AtomicBool::new(false));
    let p2 = parar.clone();
    let hilo = std::thread::spawn(move || {
        // El flujo de cpal vive y muere en este hilo (en algunas plataformas no se puede mover entre hilos).
        // La predeterminada primero; si otro programa la tiene en exclusiva (ASIO4ALL, modo exclusivo), las demás.
        let host = cpal::default_host();
        let pred = host.default_output_device();
        let id_pred = pred.as_ref().and_then(|d| d.id().ok());
        let otras = host.output_devices().into_iter().flatten().filter(|d| d.id().ok() != id_pred);
        let mut r = Err("no hay salida de audio".to_string());
        for (i, dev) in pred.into_iter().chain(otras).enumerate() {
            match abrir_salida(&dev, &x, sr) {
                Ok(v) => { r = Ok(v); break; }
                Err(e) if i == 0 => r = Err(e), // se informa del fallo de la predeterminada, que es la que importa
                Err(_) => {}
            }
        }
        match r {
            Ok((s, fin)) => {
                let _ = tx.send(Ok(()));
                while !p2.load(Ordering::SeqCst) && !fin.load(Ordering::SeqCst) {
                    std::thread::sleep(Duration::from_millis(20));
                }
                if fin.load(Ordering::SeqCst) {
                    std::thread::sleep(Duration::from_millis(200)); // que se vacíe el búfer de la tarjeta
                }
                drop(s);
            }
            Err(e) => { let _ = tx.send(Err(e)); }
        }
    });
    match rx.recv() {
        Ok(Ok(())) => {
            *SONANDO.lock().unwrap() = Some(Sonando { parar, hilo });
            Ok(())
        }
        Ok(Err(e)) => Err(err(format!("No se pudo reproducir por ninguna salida de audio. Detalle: {e}"))),
        Err(_) => Err(err("No se pudo reproducir por la salida de audio predeterminada.")),
    }
}

pub fn parar_reproduccion() {
    if let Some(s) = SONANDO.lock().unwrap().take() {
        s.parar.store(true, Ordering::SeqCst);
        let _ = s.hilo.join();
    }
}

/// Voz sencilla (tres armónicos con envolvente) para oír una corrección; no pretende sonar como un instrumento real.
/// `notas`: [inicio, fin, tono MIDI, intensidad 0..1].
pub fn sintetizar(notas: &[[f64; 4]], sr: u32) -> Vec<f32> {
    if notas.is_empty() {
        return vec![];
    }
    let srf = sr as f64;
    let total = notas.iter().map(|n| n[1]).fold(f64::MIN, f64::max) + 0.3;
    let mut x = vec![0f32; (total * srf) as usize];
    for &[ini, fin, tono, vel] in notas {
        let n = ((fin - ini).max(0.05) * srf) as usize;
        let t_ult = (n as f64 - 1.0) / srf;
        let f = 440.0 * 2f64.powf((tono - 69.0) / 12.0);
        let a = (ini * srf) as usize;
        for i in 0..n.min(x.len().saturating_sub(a)) {
            let t = i as f64 / srf;
            let tau = std::f64::consts::TAU;
            let onda = (tau * f * t).sin() + 0.35 * (2.0 * tau * f * t).sin() + 0.15 * (3.0 * tau * f * t).sin();
            let env = (t / 0.01).min(1.0) * (-2.2 * t).exp() * ((t_ult - t) / 0.03 + 1e-3).min(1.0);
            x[a + i] += ((0.25 + 0.3 * vel) * onda * env) as f32;
        }
    }
    let pico = x.iter().fold(1f32, |m, v| m.max(v.abs()));
    x.iter_mut().for_each(|v| *v /= pico);
    x
}

/// Hace sonar una lista de notas por la salida predeterminada.
pub fn reproducir(notas: &[[f64; 4]], sr: u32) -> Result<(), ErrorAudio> {
    if notas.is_empty() {
        return Ok(());
    }
    reproducir_muestras(sintetizar(notas, sr), sr)
}

/// Hace sonar un archivo desde `desde` segundos por la salida predeterminada (sin esperar). Devuelve su duración.
pub fn reproducir_archivo(ruta: &Path, desde: f64) -> Result<f64, ErrorAudio> {
    let (x, sr) = cargar_audio(ruta, desde)?;
    let dur = x.len() as f64 / sr as f64;
    reproducir_muestras(x, sr)?;
    Ok(dur)
}
