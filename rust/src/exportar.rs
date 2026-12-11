//! Formatos de salida de letras (TXT, SRT, VTT, LRC) y su lectura de vuelta (exportar.py).
use std::sync::LazyLock;

use regex::Regex;
use serde::{Deserialize, Serialize};

use crate::compat::{div_entera, lineas, modulo, recortar, redondear};

pub const DUDA: &str = "⚠ ";

/// {'inicio': s, 'fin': s, 'texto': str, 'dudoso': bool}. Como en Python, los campos pueden faltar o ser None
/// (las líneas de un TXT no tienen tiempo); `dudoso` ausente cuenta como falso y no se escribe.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Default)]
pub struct Segmento {
    #[serde(default)]
    pub inicio: Option<f64>,
    #[serde(default)]
    pub fin: Option<f64>,
    pub texto: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dudoso: Option<bool>,
}

/// «hh:mm:ss,mmm» (o con el separador `sep`). Los tiempos negativos valen 0.
pub fn hms(t: f64, sep: &str) -> String {
    let ms = redondear(t.max(0.0) * 1000.0) as i64;
    format!("{:02}:{:02}:{:02}{sep}{:03}", ms / 3_600_000, ms / 60_000 % 60, ms / 1000 % 60, ms % 1000)
}

fn texto_de(s: &Segmento) -> String {
    format!("{}{}", if s.dudoso.unwrap_or(false) { DUDA } else { "" }, s.texto)
}

// Los tiempos que faltan (en Python daría TypeError) se toman como 0.
fn inicio(s: &Segmento) -> f64 {
    s.inicio.unwrap_or(0.0)
}

fn fin(s: &Segmento) -> f64 {
    s.fin.unwrap_or(0.0)
}

pub fn txt(segs: &[Segmento]) -> String {
    segs.iter().map(texto_de).collect::<Vec<_>>().join("\n") + "\n"
}

pub fn srt(segs: &[Segmento]) -> String {
    segs.iter()
        .enumerate()
        .map(|(i, s)| format!("{}\n{} --> {}\n{}\n", i + 1, hms(inicio(s), ","), hms(fin(s), ","), texto_de(s)))
        .collect::<Vec<_>>()
        .join("\n")
}

pub fn vtt(segs: &[Segmento]) -> String {
    let cuerpo: Vec<String> =
        segs.iter().map(|s| format!("{} --> {}\n{}\n", hms(inicio(s), "."), hms(fin(s), "."), texto_de(s))).collect();
    format!("WEBVTT\n\n{}", cuerpo.join("\n"))
}

pub fn lrc(segs: &[Segmento]) -> String {
    let lineas: Vec<String> = segs
        .iter()
        .map(|s| {
            let t = inicio(s);
            format!("[{:02}:{:05.2}]{}", div_entera(t, 60.0) as i64, modulo(t, 60.0), texto_de(s))
        })
        .collect();
    lineas.join("\n") + "\n"
}

/// Formato de salida según la extensión (con el punto).
pub fn formato(extension: &str) -> Option<fn(&[Segmento]) -> String> {
    match extension {
        ".txt" => Some(txt),
        ".srt" => Some(srt),
        ".vtt" => Some(vtt),
        ".lrc" => Some(lrc),
        _ => None,
    }
}

// Las cifras son ASCII (en Python `\d` admite otras cifras Unicode).
const T: &str = r"(?:([0-9]+):)?([0-9]{1,2}):([0-9]{1,2}(?:[.,][0-9]+)?)";
static FLECHA: LazyLock<Regex> = LazyLock::new(|| Regex::new(&format!(r"{T}\s*-->\s*{T}")).unwrap());
static LRC: LazyLock<Regex> = LazyLock::new(|| Regex::new(&format!(r"^\[{T}\]\s*(.*)$")).unwrap());

fn seg(c: &regex::Captures, desde: usize) -> f64 {
    let h = c.get(desde).map_or(0.0, |m| m.as_str().parse().unwrap_or(f64::MAX));
    let m: f64 = c[desde + 1].parse().unwrap_or(0.0);
    h * 3600.0 + m * 60.0 + c[desde + 2].replace(',', ".").parse::<f64>().unwrap_or(0.0)
}

fn nuevo(inicio: Option<f64>, fin: Option<f64>, texto: &str) -> Segmento {
    let marca = recortar(DUDA);
    let dudoso = texto.starts_with(marca);
    let texto = recortar(texto.strip_prefix(marca).unwrap_or(texto)).to_string();
    Segmento { inicio, fin, texto, dudoso: Some(dudoso) }
}

/// Lee TXT, SRT, VTT o LRC (lo detecta por el contenido) y devuelve segmentos.
/// Las líneas sin tiempo quedan con inicio/fin en None.
pub fn leer(contenido: &str) -> Vec<Segmento> {
    let mut segs: Vec<Segmento> = vec![];
    let mut actual: Option<usize> = None;
    let con_flecha = contenido.contains("-->");
    for linea in lineas(&contenido.replace('\u{feff}', "")) {
        let linea = recortar(linea);
        if let Some(c) = FLECHA.captures(linea) {
            segs.push(nuevo(Some(seg(&c, 1)), Some(seg(&c, 4)), ""));
            actual = Some(segs.len() - 1);
            continue;
        }
        if let Some(c) = LRC.captures(linea) {
            segs.push(nuevo(Some(seg(&c, 1)), None, &c[4]));
            actual = None;
        } else if linea.is_empty() {
            actual = None;
        } else if let Some(k) = actual {
            let previo = &segs[k].texto;
            let unido = nuevo(Some(0.0), Some(0.0), &if previo.is_empty() { linea.to_string() } else { recortar(&format!("{previo} {linea}")).to_string() });
            segs[k].dudoso = Some(segs[k].dudoso.unwrap_or(false) || unido.dudoso == Some(true));
            segs[k].texto = unido.texto;
        // un número solo es el índice de SRT (isdigit: aquí solo cifras ASCII)
        } else if linea != "WEBVTT" && !(linea.chars().all(|c| c.is_ascii_digit()) && con_flecha) {
            segs.push(nuevo(None, None, linea));
        }
    }
    let mut segs: Vec<Segmento> = segs.into_iter().filter(|s| !s.texto.is_empty()).collect();
    completar_tiempos(&mut segs);
    segs
}

/// Rellena los 'fin' que faltan (LRC) con el inicio del siguiente.
pub fn completar_tiempos(segs: &mut [Segmento]) {
    for i in 0..segs.len() {
        if let (Some(ini), None) = (segs[i].inicio, segs[i].fin) {
            let sig = segs[i + 1..].iter().find_map(|x| x.inicio);
            segs[i].fin = Some(match sig {
                Some(s) if s > ini => s,
                _ => ini + 4.0,
            });
        }
    }
}

pub fn con_tiempos(segs: &[Segmento]) -> Vec<Segmento> {
    segs.iter().filter(|s| s.inicio.is_some()).cloned().collect()
}
