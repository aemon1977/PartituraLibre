//! Lo que `workers/notas.py` toma de librosa 0.11: tempo (`estimar_bpm`, `detectar_tempos`), cromagramas
//! (`detectar_acordes`) y comparación de compases (`detectar_repeticiones`). Cada pieza es una traducción de la
//! función de librosa que se usaba (`onset_strength`, `tempo`, `cqt`, `chroma_cqt`, `chroma_cens`, `estimate_tuning`,
//! `effects.harmonic`, `rms`), con los mismos parámetros por defecto. Se comparan con librosa en tests/analisis.rs.
//! El audio llega ya decodificado (mono, a 22,05 kHz salvo `estimar_bpm`, que usa el del archivo): ver `audio::Decodificado`.
use std::collections::HashSet;

use realfft::RealFftPlanner;
use realfft::num_complex::Complex;
use rustfft::FftPlanner;

use crate::compat::{div_entera, redondear};
use crate::partituras::{self, Acorde, Nota, Repeticion, Tempo};
use crate::{audio, dsp};

type R<T> = Result<T, Box<dyn std::error::Error + Send + Sync>>;
type C32 = Complex<f32>;

pub const SR: u32 = 22050;

/// Matriz de `filas` × `cols`, por filas.
#[derive(Clone, Debug)]
pub struct Mat {
    pub filas: usize,
    pub cols: usize,
    pub d: Vec<f64>,
}

impl Mat {
    fn ceros(filas: usize, cols: usize) -> Self { Mat { filas, cols, d: vec![0.0; filas * cols] } }
    pub fn at(&self, i: usize, j: usize) -> f64 { self.d[i * self.cols + j] }
    fn set(&mut self, i: usize, j: usize, v: f64) { self.d[i * self.cols + j] = v }
}

// ---- STFT ------------------------------------------------------------------------------------------------------------

/// `librosa.stft(y, n_fft, hop_length=salto, window=ventana, center=True, pad_mode="constant")`: (tramas, bins, datos
/// por tramas). La FFT va en f64 y se guarda en complejo de f32, como librosa (complex64).
pub fn stft(y: &[f32], n_fft: usize, salto: usize, ventana: &[f64]) -> (usize, Vec<C32>) {
    let (m, bins) = (n_fft / 2, n_fft / 2 + 1);
    let mut p = vec![0f32; m];
    p.extend_from_slice(y);
    p.resize(p.len() + m, 0.0);
    let tramas = 1 + (p.len() - n_fft) / salto;
    let fft = RealFftPlanner::<f64>::new().plan_fft_forward(n_fft);
    let (mut entrada, mut salida) = (fft.make_input_vec(), fft.make_output_vec());
    let mut datos = Vec::with_capacity(tramas * bins);
    for t in 0..tramas {
        for (k, e) in entrada.iter_mut().enumerate() {
            *e = p[t * salto + k] as f64 * ventana[k];
        }
        fft.process(&mut entrada, &mut salida).expect("tamaños de FFT coherentes");
        datos.extend(salida.iter().map(|c| C32::new(c.re as f32, c.im as f32)));
    }
    (tramas, datos)
}

/// `scipy.signal.get_window("hann", n, fftbins=False)`.
fn hann_simetrica(n: usize) -> Vec<f64> {
    if n == 1 { return vec![1.0]; }
    (0..n).map(|k| 0.5 - 0.5 * (2.0 * std::f64::consts::PI * k as f64 / (n - 1) as f64).cos()).collect()
}

// ---- tempo -----------------------------------------------------------------------------------------------------------

const SALTO_ONSET: usize = 512;
const N_FFT: usize = 2048;

/// `librosa.onset.onset_strength(y, sr, hop_length=512)`, con `mediana` el agregado entre bandas es la mediana (como
/// en `beat_track`) y si no la media.
pub fn onset_strength(y: &[f32], sr: u32, mediana: bool) -> Vec<f64> {
    let (tramas, d) = stft(y, N_FFT, SALTO_ONSET, &dsp::hann_periodica(N_FFT));
    let bins = N_FFT / 2 + 1;
    let n_mels = 128;
    let mel = dsp::filtros_mel_norm(sr as f64, N_FFT, n_mels, 0.0, sr as f64 / 2.0, true);
    // melspectrogram (potencia) a dB: 10·log10(max(1e-10, S)), recortado a 80 dB bajo el máximo
    let mut s = vec![0f64; tramas * n_mels];
    let mut potencia = vec![0f32; bins];
    for t in 0..tramas {
        for (p, c) in potencia.iter_mut().zip(&d[t * bins..(t + 1) * bins]) { *p = c.norm_sqr(); }
        for m in 0..n_mels {
            let v: f32 = mel[m * bins..(m + 1) * bins].iter().zip(&potencia).map(|(a, b)| a * b).sum();
            s[t * n_mels + m] = 10.0 * (v as f64).max(1e-10).log10();
        }
    }
    let tope = s.iter().cloned().fold(f64::MIN, f64::max) - 80.0;
    s.iter_mut().for_each(|v| *v = v.max(tope));
    // diferencia con la trama anterior (lag 1), sin negativos, agregada entre bandas; se retrasa 1 + 2 tramas
    let mut env = vec![0f64; tramas];
    let mut col = vec![0f64; n_mels];
    for t in 1..tramas {
        for m in 0..n_mels { col[m] = (s[t * n_mels + m] - s[(t - 1) * n_mels + m]).max(0.0); }
        let v = if mediana { mediana_de(&mut col.clone()) } else { col.iter().sum::<f64>() / n_mels as f64 };
        if t + 2 < tramas { env[t + 2] = v; }
    }
    env
}

/// `np.median`.
fn mediana_de(v: &mut [f64]) -> f64 {
    v.sort_by(|a, b| a.total_cmp(b));
    let n = v.len();
    if n % 2 == 1 { v[n / 2] } else { (v[n / 2 - 1] + v[n / 2]) / 2.0 }
}

/// `librosa.feature.tempo(onset_envelope, sr, hop_length=512, start_bpm=start_bpm)`: un valor con `agregar` (media del
/// tempograma) o uno por trama (`aggregate=None`).
pub fn tempo(env: &[f64], sr: u32, start_bpm: f64, agregar: bool) -> Vec<f64> {
    let (salto, n) = (SALTO_ONSET, env.len());
    let ventana_n = ((8.0 * sr as f64) / salto as f64) as usize; // time_to_frames(8 s)
    let (mitad, ventana) = (ventana_n / 2, dsp::hann_periodica(ventana_n));
    // relleno «linear_ramp» hasta 0 a cada lado
    let mut p = vec![0f64; mitad];
    if n > 0 {
        for (k, v) in p.iter_mut().enumerate() { *v = env[0] * k as f64 / mitad as f64; }
    }
    p.extend_from_slice(env);
    if n > 0 {
        let ultimo = env[n - 1];
        p.extend((0..mitad).map(|k| ultimo * (mitad - 1 - k) as f64 / mitad as f64));
    }
    // autocorrelación de cada trama ventaneada (FFT de tamaño suficiente: el resultado es el mismo)
    let n_pad = (2 * ventana_n - 1).next_power_of_two();
    let planner = RealFftPlanner::<f64>::new().plan_fft_forward(n_pad);
    let inversa = RealFftPlanner::<f64>::new().plan_fft_inverse(n_pad);
    let (mut x, mut esp) = (planner.make_input_vec(), planner.make_output_vec());
    let mut ac = inversa.make_output_vec();
    let mut tramas = vec![0f64; n * ventana_n];
    for t in 0..n {
        x.fill(0.0);
        for k in 0..ventana_n { x[k] = p[t + k] * ventana[k]; }
        planner.process(&mut x, &mut esp).expect("FFT");
        for c in esp.iter_mut() { *c = Complex::new(c.norm_sqr(), 0.0); }
        inversa.process(&mut esp, &mut ac).expect("FFT inversa");
        let maximo = ac[..ventana_n].iter().fold(0f64, |m, v| m.max(v.abs() / n_pad as f64));
        let largo = if maximo < f64::MIN_POSITIVE { 1.0 } else { maximo };
        for k in 0..ventana_n { tramas[t * ventana_n + k] = ac[k] / n_pad as f64 / largo; }
    }
    // frecuencias de tempo (sin el retardo 0), a priori log-normal y tope de 320 bpm
    let bpms: Vec<f64> = (0..ventana_n).map(|k| if k == 0 { f64::INFINITY } else { 60.0 * sr as f64 / (salto as f64 * k as f64) }).collect();
    let max_idx = bpms.iter().position(|&b| b < 320.0).unwrap_or(0);
    let prior: Vec<f64> = bpms.iter().enumerate().map(|(k, &b)| {
        if k < max_idx { f64::NEG_INFINITY } else { -0.5 * ((b.log2() - start_bpm.log2()) / 1.0).powi(2) }
    }).collect();
    let mejor = |g: &dyn Fn(usize) -> f64| -> f64 {
        let mut mejor = (f64::NEG_INFINITY, 0);
        for (k, p) in prior.iter().enumerate() {
            let v = (1e6 * g(k)).ln_1p() + p;
            if v > mejor.0 { mejor = (v, k); }
        }
        bpms[mejor.1]
    };
    if agregar {
        let media: Vec<f64> = (0..ventana_n).map(|k| (0..n).map(|t| tramas[t * ventana_n + k]).sum::<f64>() / n.max(1) as f64).collect();
        vec![mejor(&|k| media[k])]
    } else {
        (0..n).map(|t| mejor(&|k| tramas[t * ventana_n + k])).collect()
    }
}

/// `estimar_bpm` de notas.py: el pulso de `beat_track`, plegado a 60–160, o 120 si no hay pulso claro.
pub fn estimar_bpm(x: &[f32], sr: u32) -> i64 {
    if x.len() < 2048 { return 120; }
    let env = onset_strength(x, sr, true);
    if env.iter().all(|&v| v == 0.0) { return 120; }
    let mut bpm = tempo(&env, sr, 120.0, true)[0];
    if !(30.0..=300.0).contains(&bpm) { return 120; }
    while bpm > 160.0 { bpm /= 2.0; }
    while bpm < 60.0 { bpm *= 2.0; }
    redondear(bpm) as i64
}

/// `detectar_tempos`: cambios de tempo de la canción (ver `partituras::cambios_de_tempo`).
pub fn detectar_tempos(x: &[f32], bpm: i64) -> Vec<Tempo> {
    let env = onset_strength(x, SR, false);
    let local = tempo(&env, SR, bpm as f64, false);
    let tramo = (partituras::SECCION_TEMPO_S * SR as f64 / SALTO_ONSET as f64) as usize;
    let valores: Vec<f64> = local.chunks(tramo).filter(|c| c.len() > tramo / 2).map(|c| mediana_de(&mut c.to_vec())).collect();
    partituras::cambios_de_tempo(&valores, bpm as f64, partituras::SECCION_TEMPO_S)
}

// ---- afinación -------------------------------------------------------------------------------------------------------

/// `librosa.estimate_tuning(y, sr, bins_per_octave=bpo)`: desviación (en fracción de bin) de los tonos más fuertes.
pub fn estimar_afinacion(y: &[f32], sr: u32, bpo: usize) -> f64 {
    let (tramas, d) = stft(y, N_FFT, N_FFT / 4, &dsp::hann_periodica(N_FFT));
    let bins = N_FFT / 2 + 1;
    let (mut frecuencias, mut magnitudes) = (vec![], vec![]);
    let mut s = vec![0f64; bins];
    for t in 0..tramas {
        for (v, c) in s.iter_mut().zip(&d[t * bins..(t + 1) * bins]) { *v = c.norm() as f64; }
        let umbral = 0.1 * s.iter().cloned().fold(0.0, f64::max);
        for k in 1..bins - 1 {
            let f = k as f64 * sr as f64 / N_FFT as f64;
            if !(150.0 <= f && f < (4000f64).min(sr as f64 / 2.0)) { continue; }
            let (a, b, c) = (s[k - 1], s[k], s[k + 1]);
            let th = |v: f64| if v > umbral { v } else { 0.0 };
            if !(th(b) > th(a) && th(b) >= th(c)) { continue; }
            let (dos_a, dos_b) = (c + a - 2.0 * b, (c - a) / 2.0);
            let desplazo = if dos_b.abs() >= dos_a.abs() { 0.0 } else { -dos_b / dos_a };
            frecuencias.push((k as f64 + desplazo) * sr as f64 / N_FFT as f64);
            magnitudes.push(b + 0.5 * ((c - a) / 2.0) * desplazo);
        }
    }
    if frecuencias.is_empty() { return 0.0; }
    let umbral = mediana_de(&mut magnitudes.clone());
    let elegidas: Vec<f64> = frecuencias.iter().zip(&magnitudes).filter(|(f, m)| **m >= umbral && **f > 0.0).map(|(f, _)| *f).collect();
    if elegidas.is_empty() { return 0.0; }
    // pitch_tuning: histograma de 100 casillas de los residuos
    let mut cuentas = [0usize; 100];
    for f in elegidas {
        let o = bpo as f64 * (f / (440.0 / 16.0)).log2();
        let mut r = o - o.floor();
        if r >= 0.5 { r -= 1.0; }
        let borde = |i: usize| -0.5 + i as f64 * 0.01;
        cuentas[(0..100).take_while(|&i| borde(i) <= r).count().saturating_sub(1)] += 1;
    }
    let mejor = cuentas.iter().enumerate().fold((0, 0), |m, (i, &c)| if c > m.1 { (i, c) } else { m }).0;
    -0.5 + mejor as f64 * 0.01
}

// ---- CQT y cromagramas -----------------------------------------------------------------------------------------------

fn c1() -> f64 { 440.0 * 2f64.powf((24.0 - 69.0) / 12.0) }

/// Anchos de banda relativos (`filters._relative_bandwidth`).
fn ancho_relativo(freqs: &[f64]) -> Vec<f64> {
    let n = freqs.len();
    let lf: Vec<f64> = freqs.iter().map(|f| f.log2()).collect();
    (0..n).map(|i| {
        let bpo = if i == 0 { 1.0 / (lf[1] - lf[0]) } else if i == n - 1 { 1.0 / (lf[n - 1] - lf[n - 2]) } else { 2.0 / (lf[i + 1] - lf[i - 1]) };
        ((2f64).powf(2.0 / bpo) - 1.0) / ((2f64).powf(2.0 / bpo) + 1.0)
    }).collect()
}

const ANCHO_HANN: f64 = 1.50018310546875; // librosa.filters.window_bandwidth("hann")

/// `filters.wavelet_lengths` (hann, filter_scale 1, gamma 0): (longitudes, frecuencia de corte).
fn longitudes(freqs: &[f64], sr: f64, alpha: &[f64]) -> (Vec<f64>, f64) {
    let q: Vec<f64> = alpha.iter().map(|a| 1.0 / a).collect();
    let corte = freqs.iter().zip(&q).map(|(f, q)| f * (1.0 + 0.5 * ANCHO_HANN / q)).fold(f64::MIN, f64::max);
    (freqs.iter().zip(&q).map(|(f, q)| q * sr / f).collect(), corte)
}

/// Banco de filtros de una octava en el dominio de la frecuencia, ya disperso (`__vqt_filter_fft`): (n_fft, filas de
/// (bin, valor) por filtro).
type Filtros = Vec<Vec<(usize, Complex<f64>)>>;

fn banco(freqs: &[f64], sr: f64, alpha: &[f64]) -> (usize, Filtros) {
    let (largos, _) = longitudes(freqs, sr, alpha);
    let max_len = largos.iter().cloned().fold(f64::MIN, f64::max);
    let n_fft = 2f64.powf(max_len.log2().ceil()) as usize;
    let fft = FftPlanner::<f64>::new().plan_fft_forward(n_fft);
    let mut filas = vec![];
    for (&largo, &f) in largos.iter().zip(freqs) {
        let (a, b) = ((-largo / 2.0).floor(), (largo / 2.0).floor());
        let n = (b - a) as usize;
        let ventana = dsp::hann_periodica(n);
        let mut sig: Vec<Complex<f64>> = (0..n).map(|k| {
            let ang = (a + k as f64) * 2.0 * std::f64::consts::PI * f / sr;
            Complex::from_polar(ventana[k], ang)
        }).collect();
        let l1: f64 = sig.iter().map(|c| c.norm()).sum();
        sig.iter_mut().for_each(|c| *c = *c / l1 * (largo / n_fft as f64));
        let mut x = vec![Complex::new(0.0, 0.0); n_fft];
        let izq = (n_fft - n) / 2;
        x[izq..izq + n].copy_from_slice(&sig);
        fft.process(&mut x);
        // dispersar: se descarta el 1 % de la magnitud más pequeña
        let x: Vec<Complex<f64>> = x[..n_fft / 2 + 1].to_vec();
        let mags: Vec<f64> = x.iter().map(|c| c.norm()).collect();
        let norma: f64 = mags.iter().sum();
        let mut orden = mags.clone();
        orden.sort_by(|a, b| a.total_cmp(b));
        let mut acum = 0.0;
        let mut j = 0;
        for (k, m) in orden.iter().enumerate() {
            acum += m / norma;
            if acum >= 0.01 { j = k; break; }
        }
        let corte = orden[j];
        filas.push(x.iter().enumerate().filter(|(k, _)| mags[*k] >= corte).map(|(k, c)| (k, *c)).collect());
    }
    (n_fft, filas)
}

/// `librosa.cqt(y, sr, hop_length=salto, n_bins, bins_per_octave, tuning)` en módulo: `n_bins` × tramas. Con
/// `afinacion` a `None` se estima como librosa.
pub fn cqt(y: &[f32], sr: u32, salto: usize, n_bins: usize, bpo: usize, afinacion: Option<f64>) -> R<Mat> {
    let n_oct = n_bins.div_ceil(bpo);
    let n_filtros = bpo.min(n_bins);
    let afinacion = afinacion.unwrap_or_else(|| estimar_afinacion(y, sr, bpo));
    let fmin = c1() * 2f64.powf(afinacion / bpo as f64);
    let freqs: Vec<f64> = (0..n_bins).map(|k| fmin * 2f64.powf(k as f64 / bpo as f64)).collect();
    let alpha = ancho_relativo(&freqs);
    let (_, corte) = longitudes(&freqs, sr as f64, &alpha);
    let nyquist = sr as f64 / 2.0;
    if corte > nyquist { return Err("la CQT pasaría de la frecuencia de Nyquist".into()); }
    // reducción inicial de la frecuencia de muestreo
    let (mut x, mut mi_sr, mut mi_salto) = (y.to_vec(), sr as f64, salto);
    let cuenta1 = (((nyquist / corte).log2().ceil() as i64) - 2).max(0);
    let doses = if salto == 0 { 0 } else { salto.trailing_zeros() as i64 };
    let cuenta = cuenta1.min((doses - n_oct as i64 + 1).max(0));
    if cuenta > 0 {
        let f = 1u32 << cuenta;
        mi_salto /= f as usize;
        x = audio::remuestrear(&x, 1, f, 1)?;
        x.iter_mut().for_each(|v| *v *= (f as f32).sqrt());
        mi_sr = sr as f64 / f as f64;
    }
    let sr_base = mi_sr;
    let mut respuestas: Vec<Mat> = vec![];
    for i in 0..n_oct {
        let (a, b) = (n_bins.saturating_sub(n_filtros * (i + 1)), n_bins - n_filtros * i);
        let (n_fft, filas) = banco(&freqs[a..b], mi_sr, &alpha[a..b]);
        let escala = (sr_base / mi_sr).sqrt();
        let (tramas, d) = stft(&x, n_fft, mi_salto, &vec![1.0; n_fft]);
        let bins = n_fft / 2 + 1;
        let mut r = Mat::ceros(b - a, tramas);
        for t in 0..tramas {
            for (f, fila) in filas.iter().enumerate() {
                let s: Complex<f64> = fila.iter().map(|&(k, c)| c * Complex::new(d[t * bins + k].re as f64, d[t * bins + k].im as f64)).sum();
                r.set(f, t, s.norm() * escala);
            }
        }
        respuestas.push(r);
        if mi_salto % 2 == 0 {
            mi_salto /= 2;
            mi_sr /= 2.0;
            x = audio::remuestrear(&x, 1, 2, 1)?;
            x.iter_mut().for_each(|v| *v *= std::f32::consts::SQRT_2);
        }
    }
    // __trim_stack
    let max_col = respuestas.iter().map(|r| r.cols).min().unwrap_or(0);
    let mut v = Mat::ceros(n_bins, max_col);
    let mut fin = n_bins;
    for r in &respuestas {
        let n = r.filas;
        for f in 0..n.min(fin) {
            let (dest, orig) = if fin < n { (f, n - fin + f) } else { (fin - n + f, f) };
            for t in 0..max_col { v.set(dest, t, r.at(orig, t)); }
        }
        fin = fin.saturating_sub(n);
    }
    let (largos, _) = longitudes(&freqs, sr_base, &alpha);
    for (f, l) in largos.iter().enumerate() {
        for t in 0..max_col { v.set(f, t, v.at(f, t) / l.sqrt()); }
    }
    Ok(v)
}

/// `librosa.feature.chroma_cqt(y, sr, hop_length=salto, norm=None)`: 12 × tramas, con 7 octavas a 36 bins por octava.
pub fn chroma_cqt(y: &[f32], sr: u32, salto: usize) -> R<Mat> {
    let c = cqt(y, sr, salto, 7 * 36, 36, None)?;
    let mut croma = Mat::ceros(12, c.cols);
    for f in 0..c.filas {
        let ch = (((f % 36) + 1) % 36) / 3; // 3 bins por nota, centrados en ella
        for t in 0..c.cols { croma.d[ch * c.cols + t] += c.at(f, t); }
    }
    Ok(croma)
}

/// `librosa.feature.chroma_cens(y, sr, hop_length=salto, win_len_smooth=suave)`.
pub fn chroma_cens(y: &[f32], sr: u32, salto: usize, suave: usize) -> R<Mat> {
    let mut c = chroma_cqt(y, sr, salto)?;
    let n = c.cols;
    for t in 0..n { // normalización L1 y cuantificación
        let suma: f64 = (0..12).map(|i| c.at(i, t).abs()).sum();
        let largo = if suma < f32::MIN_POSITIVE as f64 { 1.0 } else { suma };
        for i in 0..12 {
            let v = c.at(i, t) / largo;
            let q = [0.4, 0.2, 0.1, 0.05].iter().filter(|&&p| v > p).count() as f64 * 0.25;
            c.set(i, t, q);
        }
    }
    let mut v = hann_simetrica(suave + 2);
    let suma: f64 = v.iter().sum();
    v.iter_mut().for_each(|x| *x /= suma);
    let mitad = (v.len() / 2) as i64;
    let mut s = Mat::ceros(12, n);
    for i in 0..12 {
        for t in 0..n {
            let mut a = 0.0;
            for (j, w) in v.iter().enumerate() {
                let u = t as i64 + j as i64 - mitad;
                if (0..n as i64).contains(&u) { a += w * c.at(i, u as usize); }
            }
            s.set(i, t, a);
        }
    }
    for t in 0..n { // normalización L2
        let l: f64 = (0..12).map(|i| s.at(i, t).powi(2)).sum::<f64>().sqrt();
        let l = if l < f32::MIN_POSITIVE as f64 { 1.0 } else { l };
        for i in 0..12 { s.set(i, t, s.at(i, t) / l); }
    }
    Ok(s)
}

/// `librosa.effects.harmonic(y)`: la parte armónica (filtros de mediana de 31 sobre el tiempo y la frecuencia).
pub fn armonico(y: &[f32]) -> Vec<f32> {
    let bins = N_FFT / 2 + 1;
    let salto = N_FFT / 4;
    let ventana = dsp::hann_periodica(N_FFT);
    let (tramas, mut d) = stft(y, N_FFT, salto, &ventana);
    let s: Vec<f32> = d.iter().map(|c| c.norm()).collect();
    let reflejo = |i: i64, n: usize| -> usize { let n = n as i64; (if i < 0 { -i - 1 } else if i >= n { 2 * n - 1 - i } else { i }) as usize };
    let mut armonica = vec![0f32; s.len()];
    let mut percusiva = vec![0f32; s.len()];
    let mut v = [0f32; 31];
    for k in 0..bins {
        for t in 0..tramas {
            for (j, x) in v.iter_mut().enumerate() { *x = s[reflejo(t as i64 + j as i64 - 15, tramas) * bins + k]; }
            armonica[t * bins + k] = *v.select_nth_unstable_by(15, |a, b| a.total_cmp(b)).1;
        }
    }
    for t in 0..tramas {
        for k in 0..bins {
            for (j, x) in v.iter_mut().enumerate() { *x = s[t * bins + reflejo(k as i64 + j as i64 - 15, bins)]; }
            percusiva[t * bins + k] = *v.select_nth_unstable_by(15, |a, b| a.total_cmp(b)).1;
        }
    }
    // máscara blanda (potencia 2, con split_zeros) de la parte armónica
    for (i, c) in d.iter_mut().enumerate() {
        let (x, r) = (armonica[i], percusiva[i]);
        let mut z = x.max(r);
        let malo = z < f32::MIN_POSITIVE;
        if malo { z = 1.0; }
        let (m, rm) = ((x / z).powi(2), (r / z).powi(2));
        let mascara = if malo { 0.5 } else { m / (m + rm) };
        *c = C32::new(c.re * mascara, c.im * mascara);
    }
    // istft
    let largo = y.len();
    let (inversa, relleno) = (RealFftPlanner::<f64>::new().plan_fft_inverse(N_FFT), N_FFT / 2);
    let n_tramas = tramas.min((largo + 2 * relleno).div_ceil(salto));
    let total = N_FFT + salto * (n_tramas - 1);
    let (mut suma, mut peso) = (vec![0f64; total], vec![0f64; total]);
    let (mut esp, mut onda) = (inversa.make_input_vec(), inversa.make_output_vec());
    for t in 0..n_tramas {
        for (e, c) in esp.iter_mut().zip(&d[t * bins..(t + 1) * bins]) { *e = Complex::new(c.re as f64, c.im as f64); }
        esp[0].im = 0.0;
        esp[bins - 1].im = 0.0;
        inversa.process(&mut esp, &mut onda).expect("FFT inversa");
        for k in 0..N_FFT {
            suma[t * salto + k] += onda[k] / N_FFT as f64 * ventana[k] ;
            peso[t * salto + k] += ventana[k] * ventana[k];
        }
    }
    (0..largo).map(|i| {
        let p = peso.get(i + relleno).copied().unwrap_or(0.0);
        let s = suma.get(i + relleno).copied().unwrap_or(0.0);
        (if p > f32::MIN_POSITIVE as f64 { s / p } else { s }) as f32
    }).collect()
}

/// `librosa.feature.rms(y, hop_length=salto)[0]` (marco de 2048, relleno de ceros).
pub fn rms(y: &[f32], salto: usize) -> Vec<f64> {
    let m = N_FFT / 2;
    let mut p = vec![0f32; m];
    p.extend_from_slice(y);
    p.resize(p.len() + m, 0.0);
    (0..1 + (p.len() - N_FFT) / salto).map(|t| {
        ((p[t * salto..t * salto + N_FFT].iter().map(|&v| (v * v) as f64).sum::<f64>()) / N_FFT as f64).sqrt()
    }).collect()
}

// ---- acordes y repeticiones --------------------------------------------------------------------------------------------

/// `detectar_acordes`: acordes (segundo, raíz, tipo) de la canción, uno cada dos pulsos como mucho. `x`: mono a 22,05 kHz.
pub fn detectar_acordes(x: &[f32], tempos: &[Tempo], armadura: i32) -> R<Vec<Acorde>> {
    let salto = 2048;
    let croma = chroma_cqt(x, SR, salto)?;
    let n = croma.cols;
    let fin = partituras::negras_en(n as f64 * salto as f64 / SR as f64, tempos);
    let tiempos: Vec<f64> = (0..(fin / 2.0) as usize + 2).map(|k| partituras::segundos_en(2.0 * k as f64, tempos).max(0.0)).collect();
    let bordes: Vec<i64> = tiempos.iter().map(|t| redondear(t * SR as f64 / salto as f64) as i64).collect();
    let mut cromas = vec![];
    let mut origen = vec![];
    for (k, w) in bordes.windows(2).enumerate() {
        let (a, b) = (w[0], w[1].max(w[0] + 1));
        if a >= n as i64 { continue; }
        let (a, b) = (a.max(0) as usize, (b.max(0) as usize).min(n));
        cromas.push((0..12).map(|i| (a..b).map(|t| croma.at(i, t)).sum::<f64>() / (b - a).max(1) as f64).collect::<Vec<f64>>());
        origen.push(k);
    }
    Ok(partituras::acordes(&cromas, 1.0, armadura).into_iter()
        .map(|(k, r, tipo)| (crate::compat::redondear_n(tiempos[origen[k as usize]], 3), r, tipo)).collect())
}

/// Parecido (−1 a 1) entre cada par de compases: (mejor parecido, cuántos puntos cuentan, en cuántos canta cada uno).
struct Comparacion { mejor: Vec<f64>, juntos: Vec<f64>, canta: Vec<usize> }

fn comparar(croma: &Mat, partes: usize, total: usize, tempos: &[Tempo], activo: Option<&[bool]>) -> Comparacion {
    let (salto, n) = (1024.0, croma.cols as i64);
    let trozos = |deriva: f64| -> (Vec<f64>, Vec<bool>) {
        let mut x = vec![0f64; total * partes * 12];
        let mut act = vec![false; total * partes];
        for k in 0..total {
            for e in 0..partes {
                let q = 4.0 * k as f64 + 4.0 * (e as f64 + 0.5) / partes as f64;
                let i = (partituras::segundos_en(q + deriva, tempos) * SR as f64 / salto) as i64;
                let (base, c) = ((k * partes + e) * 12, |j: i64| (j.clamp(0, n - 1)) as usize);
                let mut media = 0.0;
                for ch in 0..12 {
                    let v = (croma.at(ch, c(i - 1)) + croma.at(ch, c(i)) + croma.at(ch, c(i + 1))) / 3.0;
                    x[base + ch] = v;
                    media += v;
                }
                media /= 12.0;
                let mut norma = 0.0;
                for ch in 0..12 { x[base + ch] -= media; norma += x[base + ch].powi(2); }
                let norma = norma.sqrt() + 1e-9;
                for ch in 0..12 { x[base + ch] /= norma; }
                if let Some(a) = activo { act[k * partes + e] = a[i.clamp(0, a.len() as i64 - 1) as usize]; }
            }
        }
        (x, act)
    };
    let (base, a0) = trozos(0.0);
    let mut mejor = vec![-1.0f64; total * total];
    let mut juntos = vec![0f64; total * total];
    for deriva in [-0.25, -0.125, 0.0, 0.125, 0.25] {
        let (otro, a1) = trozos(deriva);
        for i in 0..total {
            for j in 0..total {
                let (mut s, mut cuantos) = (0.0, 0usize);
                for e in 0..partes {
                    if activo.is_some() && !(a0[i * partes + e] && a1[j * partes + e]) { continue; }
                    cuantos += 1;
                    s += (0..12).map(|c| base[(i * partes + e) * 12 + c] * otro[(j * partes + e) * 12 + c]).sum::<f64>();
                }
                let media = s / cuantos.max(1) as f64;
                if media > mejor[i * total + j] {
                    mejor[i * total + j] = media;
                    juntos[i * total + j] = cuantos as f64;
                }
            }
        }
    }
    let canta = (0..total).map(|i| a0[i * partes..(i + 1) * partes].iter().filter(|&&v| v).count()).collect();
    Comparacion { mejor, juntos, canta }
}

/// `detectar_repeticiones`: partes de la canción que se repiten. `x` y `voz` (la voz aislada, si la hay): mono a 22,05 kHz.
pub fn detectar_repeticiones(x: &[f32], notas: &[Nota], tempos: &[Tempo], voz: Option<&[f32]>) -> R<Vec<Repeticion>> {
    let salto = 1024;
    let fin = notas.iter().map(|n| n[1]).fold(f64::MIN, f64::max);
    let total = (-div_entera(-partituras::negras_en(fin, tempos), 4.0)) as usize;
    let acordes = comparar(&chroma_cens(&armonico(x), SR, salto, 21)?, 8, total, tempos, None).mejor;
    let raiz = |mut m: Mat| { m.d.iter_mut().for_each(|v| *v = v.sqrt()); m };
    let detalle = comparar(&raiz(chroma_cqt(x, SR, salto)?), 16, total, tempos, None).mejor;
    let base: Vec<bool> = acordes.iter().zip(&detalle).map(|(a, d)| *a >= 0.65 && *d >= 0.6).collect();
    let misma: Box<dyn Fn(usize, usize) -> bool> = if let Some(v) = voz {
        let fuerza = rms(v, salto);
        let mut orden = fuerza.clone();
        orden.sort_by(|a, b| a.total_cmp(b));
        let p95 = { let p = 0.95 * (orden.len() - 1) as f64; let (a, f) = (p.floor() as usize, p.fract()); orden[a] + f * (orden[(a + 1).min(orden.len() - 1)] - orden[a]) };
        let activo: Vec<bool> = fuerza.iter().map(|&f| f > 0.12 * p95).collect();
        let c = comparar(&raiz(chroma_cqt(v, SR, salto)?), 16, total, tempos, Some(&activo));
        Box::new(move |i, j| {
            let mas = c.canta[i].max(c.canta[j]) as f64;
            mas <= 4.0 || (c.juntos[i * total + j] >= 3f64.max(0.4 * mas) && c.mejor[i * total + j] >= 0.5)
        })
    } else {
        let mut suena: Vec<HashSet<(i64, i64)>> = vec![HashSet::new(); total];
        for n in notas {
            let (a, b) = (redondear(partituras::negras_en(n[0], tempos) * 4.0) as i64, (redondear(partituras::negras_en(n[1], tempos) * 4.0) as i64).max(0));
            for s in a..b {
                if (s.div_euclid(16) as usize) < total { suena[s.div_euclid(16) as usize].insert((n[2] as i64, s.rem_euclid(16))); }
            }
        }
        Box::new(move |i, j| {
            let cerca = |x: &HashSet<(i64, i64)>, y: &HashSet<(i64, i64)>| x.iter().filter(|(t, s)| (-1..=1).any(|d| y.contains(&(*t, s + d)))).count();
            (!suena[i].is_empty() || !suena[j].is_empty())
                && (cerca(&suena[i], &suena[j]) + cerca(&suena[j], &suena[i])) as f64 / (suena[i].len() + suena[j].len()) as f64 >= 0.75
        })
    };
    Ok(partituras::elegir_repeticiones(total, |i, j| base[i * total + j] && misma(i, j), &partituras::compases_de_cambio(tempos)))
}
