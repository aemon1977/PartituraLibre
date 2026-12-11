//! Voz a texto: catálogo de modelos Whisper, descarga a models/whisper y texto editable por segmentos (letras.py).
//!
//! Cambio respecto a Python: los modelos son los GGML de whisper.cpp (`ggml-<tamaño>.bin`, un solo fichero) en vez de
//! las carpetas CTranslate2 de faster-whisper; por eso no hay `.completo` (la descarga se publica con un `rename`
//! atómico tras comprobar el sha256) y el hash se conoce de antemano.
use std::path::PathBuf;
use std::sync::LazyLock;
use std::sync::atomic::AtomicBool;

use regex::Regex;

use crate::compat::{div_entera, lineas, modulo, recortar};
use crate::descargas::{self, ErrorDescarga};
use crate::exportar::{self, Segmento};
use crate::{equipo, rutas};

pub struct Modelo {
    pub nombre: &'static str,
    pub repo: &'static str,
    pub archivo: &'static str,
    pub bytes: u64,
    /// RAM aproximada en MB.
    pub ram_mb: u32,
    /// SHA-256 LFS del fichero en huggingface (API `tree/main`, campo `lfs.oid`).
    pub sha256: &'static str,
    pub descripcion: &'static str,
}

impl Modelo {
    /// Tamaño en disco en MB.
    pub fn mb(&self) -> u64 { self.bytes.div_ceil(1_000_000) }
    pub fn url(&self) -> String { format!("https://huggingface.co/{}/resolve/main/{}", self.repo, self.archivo) }
}

const REPO: &str = "ggerganov/whisper.cpp";

pub const MODELOS: [Modelo; 5] = [
    Modelo { nombre: "tiny", repo: REPO, archivo: "ggml-tiny.bin", bytes: 77_691_713, ram_mb: 400,
        sha256: "be07e048e1e599ad46341c8d2a135645097a538221678b7acdd1b1919c6e1b21",
        descripcion: "Mínimo: muy rápido, comete bastantes errores" },
    Modelo { nombre: "base", repo: REPO, archivo: "ggml-base.bin", bytes: 147_951_465, ram_mb: 500,
        sha256: "60ed5bc3dd14eea856493d334349b405782ddcaf0028d4b5df4088345fba2efe",
        descripcion: "Ligero: rápido, válido para voz clara" },
    Modelo { nombre: "small", repo: REPO, archivo: "ggml-small.bin", bytes: 487_601_967, ram_mb: 1000,
        sha256: "1be3a9b2063867b937e64e2ec7483364a79917e157fa98c5d94b5c1fffea987b",
        descripcion: "Equilibrado: recomendado para español" },
    Modelo { nombre: "medium", repo: REPO, archivo: "ggml-medium.bin", bytes: 1_533_763_059, ram_mb: 2600,
        sha256: "6c14d5adee5f86394037b4e4e8b59f1673b6cee10e3cf0b11bbdbee79c156208",
        descripcion: "Preciso: lento en CPU (≈ tiempo real)" },
    Modelo { nombre: "large-v3", repo: REPO, archivo: "ggml-large-v3.bin", bytes: 3_095_033_483, ram_mb: 4700,
        sha256: "64d182b440b98d5203c4f9bd541544d84c605196c4f7b845dfa11fb23594d1e2",
        descripcion: "Máxima precisión: muy lento en CPU" },
];

/// Detector de voz Silero (GGML de whisper.cpp) que sustituye al `vad_filter` de faster-whisper en voz hablada.
/// Opcional: sin él se transcribe sin filtro de silencios.
pub const VAD: Modelo = Modelo { nombre: "silero", repo: "ggml-org/whisper-vad", archivo: "ggml-silero-v5.1.2.bin",
    bytes: 885_098, ram_mb: 50, sha256: "29940d98d42b91fbd05ce489f3ecf7c72f0a42f027e4875919a28fb4c04ea2cf",
    descripcion: "Detector de voz (silencios) para voz hablada" };

pub const IDIOMAS: [(&str, &str); 22] = [
    ("", "Detección automática"), ("es", "Español"), ("en", "Inglés"), ("ca", "Catalán"), ("gl", "Gallego"),
    ("eu", "Euskera"), ("pt", "Portugués"), ("fr", "Francés"), ("it", "Italiano"), ("de", "Alemán"),
    ("nl", "Neerlandés"), ("pl", "Polaco"), ("ru", "Ruso"), ("ar", "Árabe"), ("zh", "Chino"), ("ja", "Japonés"),
    ("ko", "Coreano"), ("tr", "Turco"), ("ro", "Rumano"), ("sv", "Sueco"), ("uk", "Ucraniano"), ("el", "Griego"),
];

pub const MEDIOS: &str = "*.wav *.mp3 *.flac *.ogg *.opus *.m4a *.aac *.wma *.mp4 *.mkv *.mov *.webm *.avi";

pub fn modelo(nombre: &str) -> Option<&'static Modelo> {
    MODELOS.iter().find(|m| m.nombre == nombre)
}

pub fn carpeta() -> PathBuf { rutas::modelos().join("whisper") }

/// Fichero GGML de ese modelo (exista o no).
pub fn archivo_modelo(nombre: &str) -> PathBuf {
    carpeta().join(modelo(nombre).map_or_else(|| format!("ggml-{nombre}.bin"), |m| m.archivo.to_string()))
}

pub fn archivo_vad() -> PathBuf { carpeta().join(VAD.archivo) }

pub fn descargar_vad(cancelar: Option<&AtomicBool>) -> Result<PathBuf, ErrorDescarga> {
    descargas::descargar(&VAD.url(), &archivo_vad(), None, cancelar, Some(VAD.sha256))
}

pub fn instalado(nombre: &str) -> bool { archivo_modelo(nombre).is_file() }

/// Modelo con el que reconocer la letra de una canción. En un equipo potente, el más preciso que haya descargado
/// (con canto, large-v3 acierta claramente más). En uno modesto, «small»: large-v3 pide casi 5 GB de memoria y en
/// 4 núcleos tarda varias veces lo que dura la canción.
pub fn para_canto(elegido: &str, modesto: Option<bool>) -> String {
    if modesto.unwrap_or_else(|| equipo::modesto(None, None)) {
        return if instalado("small") { "small" } else { elegido }.to_string();
    }
    ["large-v3", "medium"].into_iter().find(|m| instalado(m)).unwrap_or(elegido).to_string()
}

pub fn borrar_modelo(nombre: &str) {
    let _ = std::fs::remove_file(archivo_modelo(nombre));
}

/// Baja el modelo a models/whisper/ggml-<nombre>.bin comprobando su sha256. `progreso(fracción 0..1)`.
pub fn descargar_modelo(nombre: &str, mut progreso: Option<&mut dyn FnMut(f64)>, cancelar: Option<&AtomicBool>)
                        -> Result<PathBuf, ErrorDescarga> {
    let m = modelo(nombre).ok_or_else(|| ErrorDescarga::Red(format!("Modelo desconocido: {nombre}")))?;
    let mut p = |hecho: u64, total: u64| {
        if let Some(f) = progreso.as_mut() { f(hecho as f64 / if total > 0 { total } else { m.bytes } as f64) }
    };
    descargas::descargar(&m.url(), &archivo_modelo(nombre), Some(&mut p), cancelar, Some(m.sha256))
}

// -- texto editable: una línea por segmento, «[mm:ss.cc] texto» si hay marcas ----
static MARCA: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^\[(?:(\d+):)?(\d{1,2}):(\d{1,2}(?:\.\d+)?)\]\s?").unwrap());

pub fn marca(t: f64) -> String {
    format!("[{:02}:{:05.2}] ", div_entera(t, 60.0) as i64, modulo(t, 60.0))
}

pub fn a_texto(segs: &[Segmento], marcas: bool) -> String {
    segs.iter().map(|s| {
        let m = match s.inicio { Some(i) if marcas => marca(i), _ => String::new() };
        format!("{m}{}{}", if s.dudoso.unwrap_or(false) { exportar::DUDA } else { "" }, s.texto)
    }).collect::<Vec<_>>().join("\n")
}

/// Reconstruye los segmentos tras editar. Cada línea conserva el tiempo que lleva escrito; si no lleva marca,
/// hereda el del segmento que ocupaba esa posición.
pub fn de_texto(texto: &str, previos: &[Segmento]) -> Vec<Segmento> {
    let lineas: Vec<&str> = lineas(texto).into_iter().filter(|l| !recortar(l).is_empty()).collect();
    let mismos = lineas.len() == previos.len();
    let duda = recortar(exportar::DUDA);
    let mut segs = Vec::new();
    for (i, linea) in lineas.iter().enumerate() {
        let m = MARCA.captures(linea);
        let cuerpo = m.as_ref().map_or(*linea, |c| &linea[c.get(0).unwrap().end()..]);
        let dudoso = cuerpo.trim_start().starts_with(duda);
        let limpio = recortar(recortar(cuerpo).strip_prefix(duda).unwrap_or(recortar(cuerpo)));
        let mut s = Segmento { inicio: None, fin: None, texto: limpio.to_string(), dudoso: Some(dudoso) };
        if let Some(c) = &m {
            let h: f64 = c.get(1).map_or(0.0, |x| x.as_str().parse().unwrap_or(0.0));
            s.inicio = Some(h * 3600.0 + c[2].parse::<f64>().unwrap_or(0.0) * 60.0 + c[3].parse::<f64>().unwrap_or(0.0));
        }
        if mismos {
            let p = &previos[i];
            if s.inicio.is_none() {
                s.inicio = p.inicio;
            }
            if let (Some(pf), Some(si)) = (p.fin, s.inicio)
                && (si - p.inicio.unwrap_or(0.0)).abs() < 0.02
            {
                s.fin = Some(pf);
            }
        }
        segs.push(s);
    }
    exportar::completar_tiempos(&mut segs);
    segs
}

const MULETILLAS: [&str; 6] = ["suscríbete", "subtítulos", "gracias por ver", "amara.org", "thanks for watching", "subscribe"];

/// Texto que el modelo inventa cuando no entiende nada (modo voz cantada): casi sin probabilidad, una sola sílaba, o
/// las coletillas de vídeos con las que fue entrenado. Eso no se muestra.
pub fn es_relleno(texto: &str, logprob: f64) -> bool {
    let t = recortar(texto).to_lowercase();
    logprob < -1.2 || t.trim_matches(|c| " .,¡!¿?…".contains(c)).chars().count() < 3 || MULETILLAS.iter().any(|m| t.contains(m))
}

/// Un tramo de canción sin ninguna frase reconocida de al menos esto (en segundos) se vuelve a escuchar.
pub const HUECO_S: f64 = 8.0;

/// [(inicio, fin)] de los tramos sin frase. Con voz cantada el modelo a veces escucha una ventana de 30 s, contesta
/// «¡Gracias!» y salta a la siguiente: se pierden estrofas enteras (sobre todo con «small»).
pub fn huecos(tramos: &[(f64, f64)], duracion: f64) -> Vec<(f64, f64)> {
    let mut t = tramos.to_vec();
    t.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    let mut bordes = vec![0.0];
    bordes.extend(t.iter().flat_map(|&(a, b)| [a, b]));
    bordes.push(duracion);
    bordes.as_chunks::<2>().0.iter().map(|c| (c[0], c[1])).filter(|(a, b)| b - a >= HUECO_S).collect()
}

static NO_PALABRA: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\W+").unwrap());

/// De lo reescuchado en los huecos, fuera lo que el modelo inventa sobre música sin voz: la misma frase tres o más
/// veces («¡Presa!» ×10) o un texto muy repetitivo («¡Aaaaa…!»). `segs`: (texto, compresión). Devuelve qué se queda.
pub fn sin_bucles(segs: &[(String, f64)]) -> Vec<bool> {
    let clave = |t: &str| recortar(&NO_PALABRA.replace_all(&t.to_lowercase(), " ")).to_string();
    let mut veces = std::collections::HashMap::new();
    for (t, _) in segs {
        *veces.entry(clave(t)).or_insert(0) += 1;
    }
    segs.iter().map(|(t, c)| veces[&clave(t)] < 3 && *c <= 2.4).collect()
}

/// Criterio para pedir revisión humana de un segmento.
pub fn es_dudoso(logprob: f64, sin_voz: f64, compresion: f64) -> bool {
    logprob < -0.8 || sin_voz > 0.5 || compresion > 2.4
}
