//! Detección de notas (la parte de `workers/notas.py` que usa los motores ONNX): `detectar` con Basic Pitch por
//! trozos, `detectar_canto` (GAME o, si no, Basic Pitch), `detectar_instrumental`, `en_vivo` y `ajustar_compases`.
//! El tempo se recibe por `EstimarBpm` (en el worker, `analisis::estimar_bpm`: librosa).
use std::collections::HashMap;
use std::io::{BufRead, Write};
use std::path::Path;

use serde_json::{Map, Value, json};

use crate::basic_pitch::{self, Ajustes, Modelo};
use crate::compat::redondear_n;
use crate::partituras::{self, Nota, Tempo};
use crate::audio::Decodificado;
use crate::{audio, canto, pulso, tareas};

type R<T> = Result<T, Box<dyn std::error::Error + Send + Sync>>;

/// Segundos de cada trozo: en Windows, una inferencia larga dejaba la barra quieta demasiado tiempo.
pub const TROZO_S: f64 = if cfg!(windows) { 15.0 } else { 120.0 };
/// Detección afinada para una voz aislada: su registro (Do2–Do6), notas más cortas y umbrales algo más bajos.
pub const VOZ: Ajustes = Ajustes {
    onset_threshold: 0.4,
    frame_threshold: 0.25,
    minimum_note_length: 70.0,
    minimum_frequency: Some(65.0),
    maximum_frequency: Some(1050.0),
};
pub const MARGEN_S: f64 = 2.0; // contexto que se analiza de más a cada lado de un trozo

/// Estimador de tempo (`estimar_bpm`, ver `analisis::estimar_bpm`). Recibe el audio mono y su frecuencia.
pub type EstimarBpm<'a> = &'a dyn Fn(&[f32], u32) -> i64;

/// Para los análisis cuyo tempo no se usa (los instrumentos): no se gasta tiempo en medirlo.
fn sin_bpm(_x: &[f32], _sr: u32) -> i64 { 120 }

type Progreso<'a> = Box<dyn FnMut(f64, &str) + 'a>;

/// Avance y petición de parada de un análisis (`emitir("progreso", …)` y `parada_pedida()` de Python).
#[derive(Default)]
pub struct Control<'a> {
    pub progreso: Option<Progreso<'a>>,
    pub parar: Option<Box<dyn Fn() -> bool + 'a>>,
}

impl Control<'_> {
    pub fn avanzar(&mut self, v: f64, msg: &str) {
        if let Some(p) = self.progreso.as_mut() { p(v, msg) }
    }
    pub fn parada(&self) -> bool { self.parar.as_ref().is_some_and(|f| f()) }
}

fn hms(s: f64) -> String { format!("{}:{:02}", (s / 60.0) as i64, (s % 60.0) as i64) }

/// Lo que escribe soundfile como PCM_16 y se vuelve a leer (el trozo se pasaba por un WAV temporal).
fn como_pcm16(x: f32) -> f32 { (x * 32767.0).round_ties_even().clamp(-32768.0, 32767.0) / 32768.0 }

#[allow(clippy::too_many_arguments)]
/// (notas, bpm, segundo analizado) de un archivo. Con `limite` o si llega «parar», se detiene ahí.
pub fn detectar(ruta: &Path, trozo_s: f64, ajustes: Option<&Ajustes>, limite: Option<f64>, avance: (f64, f64), que: &str,
                ctl: &mut Control, bpm: EstimarBpm) -> R<(Vec<Nota>, i64, f64)> {
    let a = audio::leer_archivo(ruta)?;
    detectar_muestras(&a.mono(), a.sr, trozo_s, ajustes, limite, avance, que, ctl, bpm)
}

/// `detectar` sobre un audio ya decodificado (se decodifica una sola vez y se reparte).
#[allow(clippy::too_many_arguments)]
pub fn detectar_dec(dec: &Decodificado, trozo_s: f64, ajustes: Option<&Ajustes>, limite: Option<f64>, avance: (f64, f64), que: &str,
                    ctl: &mut Control, bpm: EstimarBpm) -> R<(Vec<Nota>, i64, f64)> {
    detectar_muestras(&dec.original().mono(), dec.original().sr, trozo_s, ajustes, limite, avance, que, ctl, bpm)
}

/// `detectar` sobre audio mono ya decodificado a `sr` Hz.
// ponytail: el audio está entero en memoria (Python lo leía por trozos); aceptable para canciones, no para horas de audio.
#[allow(clippy::too_many_arguments)]
pub fn detectar_muestras(x: &[f32], sr: u32, trozo_s: f64, ajustes: Option<&Ajustes>, limite: Option<f64>, avance: (f64, f64), que: &str,
                         ctl: &mut Control, estimar_bpm: EstimarBpm) -> R<(Vec<Nota>, i64, f64)> {
    let mut modelo = Modelo::cargar()?;
    let ajustes = ajustes.copied().unwrap_or_default();
    let (mut notas, mut ultima, mut bpm): (Vec<Nota>, HashMap<i64, usize>, Option<i64>) = (vec![], HashMap::new(), None);
    let total = x.len().max(1);
    let srf = sr as f64;
    let margen = (MARGEN_S.min(trozo_s / 2.0) * srf) as usize;
    let trozo = (trozo_s * srf) as usize;
    let mut pos = 0usize;
    let mut leer = |n: usize| -> &[f32] {
        let r = &x[pos.min(x.len())..(pos + n).min(x.len())];
        pos += r.len();
        r
    };
    let (mut antes, mut nucleo, mut c0): (Vec<f32>, Vec<f32>, f64) = (vec![], leer(trozo).to_vec(), 0.0);
    while !nucleo.is_empty() && !ctl.parada() && limite.is_none_or(|l| c0 < l) {
        let despues = leer(margen).to_vec();
        if bpm.is_none() {
            bpm = Some(estimar_bpm(&nucleo, sr));
        }
        let mut v: Vec<f32> = antes.iter().chain(&nucleo).chain(&despues).map(|&s| como_pcm16(s)).collect();
        if v.len() < sr as usize / 2 { // Basic Pitch necesita un mínimo de audio
            v.resize(sr as usize / 2, 0.0);
        }
        let y = audio::remuestrear(&v, 1, sr, basic_pitch::SR)?;
        let a0 = c0 - antes.len() as f64 / srf;
        let c1 = if despues.is_empty() { f64::INFINITY } else { c0 + nucleo.len() as f64 / srf };
        let nuevas: Vec<Nota> = modelo.predecir(&y, &ajustes)?.into_iter()
            .map(|(i, e, t, v)| [redondear_n(a0 + i, 4), redondear_n(a0 + e, 4), t as f64, redondear_n(v, 3)]).collect();
        partituras::integrar(&mut notas, &mut ultima, &nuevas, a0, c0, c1);
        let hasta = c0 + nucleo.len() as f64 / srf;
        ctl.avanzar(redondear_n(avance.0 + (avance.1 - avance.0) * (hasta * srf / total as f64).min(1.0), 3), &format!("{que} hasta {}", hms(hasta)));
        antes = nucleo[nucleo.len().saturating_sub(margen)..].to_vec();
        c0 += nucleo.len() as f64 / srf;
        let resto = if despues.len() == margen { leer(trozo - despues.len()).to_vec() } else { vec![] };
        nucleo = [despues, resto].concat();
    }
    let final_ = limite.map_or(c0, |l| c0.min(l));
    let mut salida: Vec<Nota> = partituras::quitar_armonicos(&notas).into_iter().filter(|n| n[0] < final_).collect();
    salida.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    Ok((salida, bpm.unwrap_or(120), final_))
}

/// (notas, bpm, segundo analizado, IA usada) de una voz aislada: con GAME si está descargado y, si no o si falla,
/// con Basic Pitch.
pub fn detectar_canto(dec: &Decodificado, ruta: &Path, trozo_s: f64, limite: Option<f64>, ctl: &mut Control, bpm: EstimarBpm)
    -> R<(Vec<Nota>, i64, f64, &'static str)> {
    if canto::instalado() {
        ctl.avanzar(0.0, "Detectando las notas cantadas con GAME");
        let parar = ctl.parar.take();
        let hecho: R<_> = (|| {
            let mut avance = |v: f64, s: f64| ctl.avanzar(0.85 * v, &format!("Notas cantadas (GAME) hasta {}", hms(s)));
            let (notas, final_) = canto::detectar(ruta, &mut avance, &|| parar.as_ref().is_some_and(|f| f()), limite)?;
            let a = dec.original();
            let n = ((TROZO_S * a.sr as f64) as usize).min(a.frames());
            Ok((partituras::legato(&notas), bpm(&a.mono()[..n], a.sr), final_))
        })();
        ctl.parar = parar;
        match hecho {
            Ok((notas, b, f)) => return Ok((notas, b, f, "GAME")),
            Err(e) => eprintln!("GAME falló; se usa Basic Pitch: {e}"),
        }
    }
    let (notas, b, f) = detectar_dec(dec, trozo_s, Some(&VOZ), limite, (0.0, 0.9), "Analizado", ctl, bpm)?;
    Ok((partituras::melodia(&notas), b, f, "Basic Pitch"))
}

/// (notas, trozos) de la línea más aguda de los instrumentos donde nadie canta (ver `partituras::linea_aguda`). Lo
/// Lo que suena además de la voz: la mezcla menos la voz aislada (mono, a `sr`). `None` si la voz está sola.
/// Se mide la energía de lo que queda frente a la de la voz.
pub fn resto_sin_voz(mezcla: &[f32], voz: &[f32]) -> Option<Vec<f32>> {
    let n = mezcla.len().min(voz.len());
    let resto: Vec<f32> = (0..n).map(|i| mezcla[i] - voz[i]).collect();
    let energia = |x: &[f32]| x.iter().map(|v| (*v as f64).powi(2)).sum::<f64>() / x.len().max(1) as f64;
    let (e_resto, e_voz) = (energia(&resto), energia(&voz[..n]));
    // ponytail: umbral fijo. Medido (primer minuto, separador UVR-MDX-NET-Voc_FT): voz sola 0,001 (voz-es.flac) y
    // 0,006 (jfk.flac); voz y guitarra 2,08. La separación deja algo de voz en el resto: no basta con «distinto de cero».
    // Bajarlo si un acompañamiento muy suave no se detecta.
    (e_voz > 0.0 && e_resto / e_voz > UMBRAL_ACOMPANAMIENTO).then_some(resto)
}

pub const UMBRAL_ACOMPANAMIENTO: f64 = 0.05;

/// Notas del acompañamiento (todo lo que no es la voz), en una sola línea de notas a la vez como suenan.
pub fn detectar_acompanamiento(resto: &[f32], sr: u32, avance: (f64, f64), ctl: &mut Control) -> R<Vec<Nota>> {
    Ok(detectar_muestras(resto, sr, TROZO_S, None, None, avance, "Acompañamiento", ctl, &sin_bpm)?.0)
}

/// demás se silencia antes de analizar la canción, para no escribir la voz dos veces.
pub fn detectar_instrumental(cancion: &Decodificado, cantadas: &[Nota], hasta: Option<f64>, avance: (f64, f64), ctl: &mut Control)
    -> R<(Vec<Nota>, Vec<[f64; 2]>)> {
    let a = cancion.original();
    let (x, sr) = (a.mono(), a.sr);
    let huecos = partituras::sin_voz(cantadas, hasta.unwrap_or(f64::INFINITY).min(a.frames() as f64 / sr as f64));
    if huecos.is_empty() {
        return Ok((vec![], vec![]));
    }
    let mut y = vec![0f32; x.len()];
    for &(d, h) in &huecos {
        let (d, h) = ((d * sr as f64) as usize, ((h * sr as f64) as usize).min(x.len()));
        if d < h {
            y[d..h].copy_from_slice(&x[d..h]);
        }
    }
    let notas = detectar_muestras(&y, sr, TROZO_S, None, None, avance, "Instrumentos", ctl, &sin_bpm)?.0;
    let (mut salida, mut tramos) = (vec![], vec![]);
    for (d, h) in huecos {
        let propias: Vec<Nota> = notas.iter().filter(|n| d - 0.02 <= n[0] && n[0] < h - partituras::CORTE_S).copied().collect();
        let linea: Vec<Nota> = partituras::linea_aguda(&propias).into_iter()
            .filter(|n| n[1].min(h) - n[0].max(d) >= partituras::CORTE_S)
            .map(|n| [n[0].max(d), n[1].min(h), n[2], n[3]])
            .collect();
        if linea.len() >= 3 { // una o dos notas sueltas son ruido, no una melodía
            tramos.push([linea[0][0], linea[linea.len() - 1][1]]);
            salida.extend(linea);
        }
    }
    Ok((salida, tramos))
}

/// Notas de un segmento de audio ya a 22,05 kHz mono, desplazadas `desfase` segundos (redondeadas a milésimas).
pub fn en_vivo_segmento(modelo: &mut Modelo, y: &[f32], desfase: f64) -> R<Vec<Nota>> {
    let notas: Vec<Nota> = modelo.predecir(y, &Ajustes::default())?.into_iter()
        .map(|(i, e, t, v)| [redondear_n(desfase + i, 3), redondear_n(desfase + e, 3), t as f64, redondear_n(v, 3)]).collect();
    Ok(partituras::quitar_armonicos(&notas))
}

/// Borrador durante la grabación: el modelo se carga una vez y cada segmento (una línea JSON `{"audio", "desfase"}`
/// de la entrada) se analiza al llegar; los segmentos son temporales y se borran.
pub fn en_vivo(entrada: impl BufRead, salida: &mut impl Write) -> R<i32> {
    let mut modelo = Modelo::cargar()?;
    tareas::emitir_en(salida, "listo", Map::new())?;
    for linea in entrada.lines() {
        let o: Value = serde_json::from_str(&linea?)?;
        let ruta = Path::new(o["audio"].as_str().ok_or("falta «audio»")?);
        let desfase = o["desfase"].as_f64().ok_or("falta «desfase»")?;
        let hecho: R<Vec<Nota>> = audio::cargar(ruta, Some(basic_pitch::SR), true).map_err(Into::into)
            .and_then(|a| en_vivo_segmento(&mut modelo, &a.muestras, desfase));
        match hecho {
            Ok(notas) => {
                let mut d = Map::new();
                d.insert("desfase".into(), json!(desfase));
                d.insert("notas".into(), json!(notas.iter().map(|n| json!([n[0], n[1], n[2] as i64, n[3]])).collect::<Vec<_>>()));
                tareas::emitir_en(salida, "notas", d)?;
            }
            Err(e) => eprintln!("Segmento en vivo no analizado: {e}"),
        }
        let _ = std::fs::remove_file(ruta);
    }
    Ok(0)
}

/// Tempos con los compases donde suenan en la música (Beat This!), o `None` si no son fiables o falla.
pub fn ajustar_compases(ruta: &Path) -> Option<Vec<Tempo>> {
    resultado_compases(pulso::detectar(ruta))
}

/// Lo mismo con el audio ya decodificado (mono a 22,05 kHz).
pub fn ajustar_compases_mono(y: &[f32]) -> Option<Vec<Tempo>> {
    resultado_compases(pulso::detectar_mono(y))
}

fn resultado_compases(r: R<(Vec<f64>, Vec<f64>)>) -> Option<Vec<Tempo>> {
    match r {
        Ok((pulsos, primeros)) => partituras::rejilla(&pulsos, &primeros),
        Err(e) => {
            eprintln!("No se pudieron detectar los pulsos con Beat This!: {e}");
            None
        }
    }
}
