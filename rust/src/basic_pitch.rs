//! Basic Pitch (Spotify, Apache-2.0; recursos/nmp.onnx): inferencia por ventanas (`basic_pitch/inference.py`) y creación
//! de notas polifónicas (`basic_pitch/note_creation.py`, `output_to_notes_polyphonic`). Sin las curvas de afinación
//! (pitch bends): workers/notas.py las descarta.
use std::path::PathBuf;

use ort::session::Session;
use ort::value::Tensor;

use crate::{compat::redondear, equipo};

type R<T> = Result<T, Box<dyn std::error::Error + Send + Sync>>;

pub const SR: u32 = 22050; // AUDIO_SAMPLE_RATE
pub const FFT_HOP: usize = 256;
pub const FPS: usize = 86; // ANNOTATIONS_FPS = AUDIO_SAMPLE_RATE // FFT_HOP
pub const VENTANA: usize = SR as usize * 2 - FFT_HOP; // AUDIO_N_SAMPLES
const ANNOT_N_FRAMES: usize = FPS * 2;
const SOLAPE_CUADROS: usize = 30;
const SOLAPE: usize = SOLAPE_CUADROS * FFT_HOP;
const SALTO: usize = VENTANA - SOLAPE;
const NOTAS: usize = 88;
const MIDI_OFFSET: i64 = 21;
const ENERGY_TOL: i64 = 11;

/// Parámetros de `basic_pitch.inference.predict` que usa PartituraLibre.
#[derive(Clone, Copy, Debug)]
pub struct Ajustes {
    pub onset_threshold: f64,
    pub frame_threshold: f64,
    pub minimum_note_length: f64, // ms
    pub minimum_frequency: Option<f64>,
    pub maximum_frequency: Option<f64>,
}

impl Default for Ajustes {
    fn default() -> Self {
        Ajustes { onset_threshold: 0.5, frame_threshold: 0.3, minimum_note_length: 127.70, minimum_frequency: None, maximum_frequency: None }
    }
}

/// Nota de Basic Pitch: (inicio s, fin s, tono MIDI, amplitud).
pub type Evento = (f64, f64, i64, f64);

pub fn ruta_modelo() -> PathBuf { equipo::recurso("nmp.onnx") }

/// Salida cruda del modelo para toda la canción: cuadros × 88 (nota y arranque).
pub struct Salida {
    pub cuadros: usize,
    pub nota: Vec<f32>,
    pub onset: Vec<f32>,
}

pub struct Modelo {
    sesion: Session,
}

impl Modelo {
    pub fn cargar() -> R<Self> {
        Ok(Modelo { sesion: equipo::sesion_onnx(&ruta_modelo(), None)? })
    }

    /// Salida cruda para una ventana de `VENTANA` muestras: (nota, arranque, contorno), con 172 cuadros cada una.
    pub fn ventana(&mut self, x: &[f32]) -> R<(Vec<f32>, Vec<f32>, Vec<f32>)> {
        let r = self.sesion.run(ort::inputs!["serving_default_input_2:0" => Tensor::from_array(([1usize, VENTANA, 1], x.to_vec()))?])?;
        let sacar = |n: &str| -> R<Vec<f32>> { Ok(r[n].try_extract_tensor::<f32>()?.1.to_vec()) };
        Ok((sacar("StatefulPartitionedCall:1")?, sacar("StatefulPartitionedCall:2")?, sacar("StatefulPartitionedCall:0")?))
    }

    /// `run_inference`: audio mono a `SR` Hz → salida del modelo por ventanas con solape, recortada al audio original.
    pub fn inferir(&mut self, y: &[f32]) -> R<Salida> {
        let mut audio = vec![0f32; SOLAPE / 2];
        audio.extend_from_slice(y);
        let (mut nota, mut onset) = (Vec::new(), Vec::new());
        let n_olap = SOLAPE_CUADROS / 2;
        for i in (0..audio.len()).step_by(SALTO) {
            let mut v = audio[i..(i + VENTANA).min(audio.len())].to_vec();
            v.resize(VENTANA, 0.0);
            let (n, o, _) = self.ventana(&v)?;
            // quita la mitad de los cuadros solapados al principio y al final
            let corte = |a: &[f32]| a[n_olap * NOTAS..a.len() - n_olap * NOTAS].to_vec();
            nota.extend(corte(&n));
            onset.extend(corte(&o));
        }
        let cuadros = ((y.len() as f64 * (FPS as f64 / SR as f64)).floor() as usize).min(nota.len() / NOTAS);
        nota.truncate(cuadros * NOTAS);
        onset.truncate(cuadros * NOTAS);
        Ok(Salida { cuadros, nota, onset })
    }

    /// `predict(...)[2]`: eventos de nota de un audio mono a `SR` Hz.
    pub fn predecir(&mut self, y: &[f32], ajustes: &Ajustes) -> R<Vec<Evento>> {
        let s = self.inferir(y)?;
        Ok(notas_de_salida(s, ajustes))
    }
}

/// Conversión de cuadros del modelo a segundos (`model_frames_to_time`), con su corrección por ventana.
fn cuadros_a_tiempo(n: usize) -> Vec<f64> {
    let desfase = (FFT_HOP as f64 / SR as f64) * (ANNOT_N_FRAMES as f64 - VENTANA as f64 / FFT_HOP as f64) + 0.0018;
    (0..n).map(|k| ((k * FFT_HOP) as f64 / SR as f64) - desfase * (k / ANNOT_N_FRAMES) as f64).collect()
}

/// `model_output_to_notes` sin curvas de afinación: eventos (inicio s, fin s, tono, amplitud).
pub fn notas_de_salida(s: Salida, a: &Ajustes) -> Vec<Evento> {
    let min_note_len = redondear(a.minimum_note_length / 1000.0 * (SR as f64 / FFT_HOP as f64)) as i64;
    let tiempos = cuadros_a_tiempo(s.cuadros);
    let frames: Vec<f64> = s.nota.iter().map(|&v| v as f64).collect();
    let onsets: Vec<f64> = s.onset.iter().map(|&v| v as f64).collect();
    output_to_notes_polyphonic(frames, onsets, s.cuadros, a, min_note_len)
        .into_iter()
        .map(|(i, f, tono, amp)| (tiempos[i], tiempos[f], tono, amp))
        .collect()
}

fn hz_a_midi(f: f64) -> f64 {
    12.0 * (f / 440.0).log2() + 69.0
}

/// `output_to_notes_polyphonic` (con `infer_onsets` y `melodia_trick`): notas (cuadro inicial, cuadro final, tono, amplitud).
fn output_to_notes_polyphonic(mut frames: Vec<f64>, mut onsets: Vec<f64>, n: usize, a: &Ajustes, min_note_len: i64) -> Vec<(usize, usize, i64, f64)> {
    let b = NOTAS;
    if n == 0 {
        return vec![];
    }
    // constrain_frequency
    if let Some(f) = a.maximum_frequency {
        let idx = (redondear(hz_a_midi(f) - MIDI_OFFSET as f64) as i64).clamp(0, b as i64) as usize;
        for t in 0..n {
            onsets[t * b + idx..(t + 1) * b].fill(0.0);
            frames[t * b + idx..(t + 1) * b].fill(0.0);
        }
    }
    if let Some(f) = a.minimum_frequency {
        let idx = (redondear(hz_a_midi(f) - MIDI_OFFSET as f64) as i64).clamp(0, b as i64) as usize;
        for t in 0..n {
            onsets[t * b..t * b + idx].fill(0.0);
            frames[t * b..t * b + idx].fill(0.0);
        }
    }
    // get_infered_onsets: arranques deducidos de los saltos de energía, reescalados al máximo de los previstos
    let max_on = onsets.iter().copied().fold(f64::NEG_INFINITY, f64::max);
    let mut dif = vec![0f64; n * b];
    for t in 0..n * b {
        let fila = t / b;
        let paso = |k: usize| frames[t] - if fila >= k { frames[t - k * b] } else { 0.0 };
        dif[t] = if fila < 2 { 0.0 } else { paso(1).min(paso(2)).max(0.0) };
    }
    let max_dif = dif.iter().copied().fold(f64::NEG_INFINITY, f64::max);
    if max_dif > 0.0 {
        for (o, d) in onsets.iter_mut().zip(&dif) {
            *o = o.max(max_on * d / max_dif);
        }
    } else {
        onsets.fill(f64::NAN); // 0/0 de numpy: sin ningún pico
    }
    // picos (argrelmax en el tiempo, estrictos) por encima del umbral, de atrás adelante
    let mut arranques: Vec<(usize, usize)> = vec![];
    for t in 1..n.saturating_sub(1) {
        for f in 0..b {
            let v = onsets[t * b + f];
            if v > onsets[(t - 1) * b + f] && v > onsets[(t + 1) * b + f] && v >= a.onset_threshold {
                arranques.push((t, f));
            }
        }
    }
    arranques.reverse();

    let mut resto = frames.clone();
    let mut notas = vec![];
    let amplitud = |frames: &[f64], i0: usize, i1: usize, f: usize| (i0..i1).map(|t| frames[t * b + f]).sum::<f64>() / (i1 - i0) as f64;
    let apagar = |resto: &mut Vec<f64>, t: usize, f: usize| {
        resto[t * b + f] = 0.0;
        if f < b - 1 { resto[t * b + f + 1] = 0.0; }
        if f > 0 { resto[t * b + f - 1] = 0.0; }
    };
    let ni = n as i64;
    for (inicio, f) in arranques {
        if inicio as i64 >= ni - 1 {
            continue;
        }
        let (mut i, mut k) = (inicio as i64 + 1, 0);
        while i < ni - 1 && k < ENERGY_TOL {
            if resto[i as usize * b + f] < a.frame_threshold { k += 1 } else { k = 0 }
            i += 1;
        }
        i -= k;
        if i - inicio as i64 <= min_note_len {
            continue;
        }
        for t in inicio..i as usize {
            apagar(&mut resto, t, f);
        }
        notas.push((inicio, i as usize, f as i64 + MIDI_OFFSET, amplitud(&frames, inicio, i as usize, f)));
    }

    // melodia_trick: lo que queda por encima del umbral, de mayor a menor energía (a igual energía, el primero en orden de filas)
    let mut candidatos: Vec<usize> = (0..n * b).filter(|&p| resto[p] > a.frame_threshold).collect();
    candidatos.sort_by(|&x, &y| resto[y].total_cmp(&resto[x]).then(x.cmp(&y)));
    for p in candidatos {
        if resto[p] <= a.frame_threshold {
            continue; // ya consumida por otra nota
        }
        let (i_mid, f) = ((p / b) as i64, p % b);
        resto[p] = 0.0;
        let (mut i, mut k) = (i_mid + 1, 0);
        while i < ni - 1 && k < ENERGY_TOL {
            if resto[i as usize * b + f] < a.frame_threshold { k += 1 } else { k = 0 }
            apagar(&mut resto, i as usize, f);
            i += 1;
        }
        let i_fin = i - 1 - k;
        let (mut i, mut k) = (i_mid - 1, 0);
        while i > 0 && k < ENERGY_TOL {
            if resto[i as usize * b + f] < a.frame_threshold { k += 1 } else { k = 0 }
            apagar(&mut resto, i as usize, f);
            i -= 1;
        }
        let i_ini = i + 1 + k;
        if i_fin - i_ini <= min_note_len {
            continue;
        }
        notas.push((i_ini as usize, i_fin as usize, f as i64 + MIDI_OFFSET, amplitud(&frames, i_ini as usize, i_fin as usize, f)));
    }
    notas
}
