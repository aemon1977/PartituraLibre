//! Pulsos y primeros tiempos de compás de una canción con Beat This! (pulso.py; modelo «small0» en ONNX, licencia MIT,
//! recursos/beat-this-small0.onnx). La preparación del audio reproduce la de librosa (ver `dsp`).
use std::path::Path;

use ort::value::Tensor;

use crate::{audio, dsp, equipo};

type R<T> = Result<T, Box<dyn std::error::Error + Send + Sync>>;

/// Ruta del modelo.
pub fn modelo() -> std::path::PathBuf { equipo::recurso("beat-this-small0.onnx") }

pub const SR: u32 = 22050;
pub const SALTO: usize = 441;
pub const POR_S: f64 = 50.0; // 50 cuadros por segundo
pub const TROZO: usize = 1500; // cuadros que ve el modelo de una vez
pub const BORDE: usize = 6; // y los que se descartan en cada extremo

/// Espectrograma mel logarítmico (cuadros × 128, por cuadros) como el que se usó para entrenar el modelo.
pub fn espectro(y: &[f32]) -> Vec<f32> {
    const N_FFT: usize = 1024;
    let (tramas, bins, s) = dsp::stft_magnitud(y, N_FFT, SALTO);
    let mel = dsp::filtros_mel(SR as f64, N_FFT, 128, 30.0, 11000.0);
    let raiz = (N_FFT as f32).sqrt();
    let mut x = Vec::with_capacity(tramas * 128);
    for t in 0..tramas {
        let fila: Vec<f32> = s[t * bins..(t + 1) * bins].iter().map(|&v| v as f32 / raiz).collect();
        for m in 0..128 {
            let suma: f32 = mel[m * bins..(m + 1) * bins].iter().zip(&fila).map(|(a, b)| a * b).sum();
            x.push((1000.0 * suma).ln_1p());
        }
    }
    x
}

/// (segundos de cada pulso, segundos de cada primer tiempo de compás) de un archivo de audio.
pub fn detectar(ruta: &Path) -> R<(Vec<f64>, Vec<f64>)> {
    detectar_mono(&audio::cargar(ruta, Some(SR), true)?.muestras)
}

/// Lo mismo, con el audio ya en mono a `SR` Hz.
pub fn detectar_mono(y: &[f32]) -> R<(Vec<f64>, Vec<f64>)> {
    if y.len() < SR as usize {
        return Ok((vec![], vec![]));
    }
    let x = espectro(y);
    let n = x.len() / 128;
    let mut sesion = equipo::sesion_onnx(&modelo(), None)?;
    let (trozo, borde) = (TROZO as i64, BORDE as i64);
    let mut inicios: Vec<i64> = (-borde..n as i64 - borde).step_by(TROZO - 2 * BORDE).collect();
    if n > TROZO - 2 * BORDE {
        *inicios.last_mut().unwrap() = n as i64 - (trozo - borde); // el último acaba con la canción: nunca es demasiado corto
    }
    let mut salida = vec![vec![-1000.0f64; n]; 2];
    for &a in inicios.iter().rev() { // del último al primero: donde se solapan vale el anterior
        let (desde, hasta) = (a.max(0) as usize, ((a + trozo).max(0) as usize).min(n));
        let (antes, despues) = ((-a).max(0) as usize, (borde.min(a + trozo - n as i64)).max(0) as usize);
        let mut t = vec![0f32; antes * 128];
        t.extend_from_slice(&x[desde * 128..hasta * 128]);
        t.resize(t.len() + despues * 128, 0.0);
        let filas = t.len() / 128;
        let r = sesion.run(ort::inputs!["espectro" => Tensor::from_array(([1usize, filas, 128], t))?])?;
        let (pulso, compas) = (r["pulso"].try_extract_tensor::<f32>()?.1, r["compas"].try_extract_tensor::<f32>()?.1);
        for (fila, p) in [pulso, compas].into_iter().enumerate() {
            for (k, &v) in p[BORDE..p.len() - BORDE].iter().enumerate() {
                if let Some(d) = salida[fila].get_mut((a + borde) as usize + k) {
                    *d = v as f64;
                }
            }
        }
    }
    let (pulsos, primeros) = (picos(&salida[0]), picos(&salida[1]));
    if pulsos.is_empty() {
        return Ok((pulsos, primeros));
    }
    // cada primer tiempo es también un pulso
    let mut cerca: Vec<f64> = primeros.iter().map(|&t| {
        pulsos.iter().copied().reduce(|m, p| if (p - t).abs() < (m - t).abs() { p } else { m }).unwrap()
    }).collect();
    cerca.sort_by(f64::total_cmp);
    cerca.dedup();
    Ok((pulsos, cerca))
}

/// Segundos de los máximos (en ±70 ms) con más de un 50 % de probabilidad; los contiguos cuentan como uno.
pub fn picos(s: &[f64]) -> Vec<f64> {
    let mut grupos: Vec<Vec<usize>> = vec![];
    for k in 0..s.len() {
        let alrededor = s[k.saturating_sub(3)..(k + 4).min(s.len())].iter().copied().fold(f64::NEG_INFINITY, f64::max);
        if s[k] == alrededor && s[k] > 0.0 {
            match grupos.last_mut() {
                Some(g) if k - g[g.len() - 1] <= 1 => g.push(k),
                _ => grupos.push(vec![k]),
            }
        }
    }
    grupos.iter().map(|g| g.iter().sum::<usize>() as f64 / g.len() as f64 / POR_S).collect()
}

#[cfg(test)]
mod pruebas {
    use super::*;

    #[test]
    fn picos_contiguos_y_separados() {
        let mut s = vec![0.0; 30];
        s[5] = 0.9;
        s[6] = 0.9; // contiguos: uno, en 5,5
        s[20] = 0.7;
        assert_eq!(picos(&s), [5.5 / POR_S, 20.0 / POR_S]);
    }
}
