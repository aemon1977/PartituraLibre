//! Lo poco de librosa que usan los motores (por ahora, la preparación de Beat This): STFT centrada y banco de
//! filtros mel de Slaney. Se comparan con librosa 0.11 en tests/motores.rs.
use realfft::RealFftPlanner;

/// Ventana de Hann periódica de `n` puntos (`scipy.signal.get_window("hann", n)`).
pub fn hann_periodica(n: usize) -> Vec<f64> {
    (0..n).map(|k| 0.5 - 0.5 * (2.0 * std::f64::consts::PI * k as f64 / n as f64).cos()).collect()
}

/// Relleno `reflect` de numpy (sin repetir el borde), `m` muestras a cada lado. Exige `x.len() > m`.
pub fn reflejar(x: &[f32], m: usize) -> Vec<f32> {
    let n = x.len();
    let mut y = Vec::with_capacity(n + 2 * m);
    y.extend((1..=m).rev().map(|k| x[k]));
    y.extend_from_slice(x);
    y.extend((1..=m).map(|k| x[n - 1 - k]));
    y
}

/// `|librosa.stft(y, n_fft, hop_length=salto, window="hann", center=True, pad_mode="reflect")|`: (tramas, `n_fft/2+1`
/// bins, datos por tramas). La FFT va en f64, como la de numpy.
pub fn stft_magnitud(y: &[f32], n_fft: usize, salto: usize) -> (usize, usize, Vec<f64>) {
    let bins = n_fft / 2 + 1;
    let y = reflejar(y, n_fft / 2);
    let tramas = 1 + (y.len() - n_fft) / salto;
    let ventana = hann_periodica(n_fft);
    let fft = RealFftPlanner::<f64>::new().plan_fft_forward(n_fft);
    let (mut entrada, mut salida) = (fft.make_input_vec(), fft.make_output_vec());
    let mut datos = Vec::with_capacity(tramas * bins);
    for t in 0..tramas {
        for (k, e) in entrada.iter_mut().enumerate() {
            *e = y[t * salto + k] as f64 * ventana[k];
        }
        fft.process(&mut entrada, &mut salida).expect("tamaños de FFT coherentes");
        datos.extend(salida.iter().map(|c| c.norm()));
    }
    (tramas, bins, datos)
}

fn hz_a_mel(f: f64) -> f64 {
    let (f_sp, min_log_hz) = (200.0 / 3.0, 1000.0);
    let (min_log_mel, paso) = (min_log_hz / f_sp, 6.4f64.ln() / 27.0);
    if f >= min_log_hz { min_log_mel + (f / min_log_hz).ln() / paso } else { f / f_sp }
}

fn mel_a_hz(m: f64) -> f64 {
    let (f_sp, min_log_hz) = (200.0 / 3.0, 1000.0);
    let (min_log_mel, paso) = (min_log_hz / f_sp, 6.4f64.ln() / 27.0);
    if m >= min_log_mel { min_log_hz * (paso * (m - min_log_mel)).exp() } else { f_sp * m }
}

/// `librosa.filters.mel(sr, n_fft, n_mels, fmin, fmax, htk=False, norm=None)`: `n_mels` filas de `n_fft/2+1` pesos (f32).
pub fn filtros_mel(sr: f64, n_fft: usize, n_mels: usize, fmin: f64, fmax: f64) -> Vec<f32> {
    filtros_mel_norm(sr, n_fft, n_mels, fmin, fmax, false)
}

/// Como `filtros_mel`, con `norm="slaney"` si `slaney` (el valor por defecto de librosa: energía parecida por banda).
pub fn filtros_mel_norm(sr: f64, n_fft: usize, n_mels: usize, fmin: f64, fmax: f64, slaney: bool) -> Vec<f32> {
    let bins = n_fft / 2 + 1;
    let (a, b) = (hz_a_mel(fmin), hz_a_mel(fmax));
    let mel_f: Vec<f64> = (0..n_mels + 2).map(|i| mel_a_hz(a + (b - a) * i as f64 / (n_mels + 1) as f64)).collect();
    let fft_f: Vec<f64> = (0..bins).map(|k| sr / 2.0 * k as f64 / (bins - 1) as f64).collect();
    let mut w = vec![0f32; n_mels * bins];
    for i in 0..n_mels {
        let (d0, d1) = (mel_f[i + 1] - mel_f[i], mel_f[i + 2] - mel_f[i + 1]);
        let enorm = if slaney { 2.0 / (mel_f[i + 2] - mel_f[i]) } else { 1.0 };
        for (k, &f) in fft_f.iter().enumerate() {
            let (inferior, superior) = ((f - mel_f[i]) / d0, (mel_f[i + 2] - f) / d1);
            let v = inferior.min(superior).max(0.0) as f32;
            w[i * bins + k] = if slaney { (v as f64 * enorm) as f32 } else { v };
        }
    }
    w
}
