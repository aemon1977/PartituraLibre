//! Separación de la voz y los instrumentos de una canción (separacion.py), con un modelo MDX-Net en ONNX
//! (UVR-MDX-NET-Voc_FT, del proyecto Ultimate Vocal Remover, licencia MIT) y su propia STFT.
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;

use ort::value::Tensor;
use realfft::RealFftPlanner;
use realfft::num_complex::Complex;

use crate::{audio, descargas, dsp, equipo, rutas};

type R<T> = Result<T, Box<dyn std::error::Error + Send + Sync>>;

pub const URL: &str = "https://github.com/TRvlvr/model_repo/releases/download/all_public_uvr_models/UVR-MDX-NET-Voc_FT.onnx";
pub const SHA256: &str = "534b2070fcc7df514b13ef660dc8cbb328679c2374d04354a5c42bb14ecce111";
pub const MB: u32 = 64;
pub const CREDITO: &str = "Modelo UVR-MDX-NET-Voc_FT de Ultimate Vocal Remover (Anjok07, aufr33 y colaboradores), licencia MIT.";
pub const SR: u32 = 44100;

pub fn carpeta() -> PathBuf { rutas::modelos().join("separacion") }
pub fn archivo() -> PathBuf { carpeta().join("UVR-MDX-NET-Voc_FT.onnx") }
pub fn instalado() -> bool { archivo().is_file() }

pub fn descargar(progreso: Option<&mut dyn FnMut(u64, u64)>, cancelar: Option<&AtomicBool>) -> Result<PathBuf, descargas::ErrorDescarga> {
    descargas::descargar(URL, &archivo(), progreso, cancelar, Some(SHA256))
}

pub fn borrar() { let _ = std::fs::remove_dir_all(carpeta()); }

/// `x`: audio estéreo entrelazado (L, R, L, R…) en f32 a 44,1 kHz. Devuelve solo la voz, con la misma forma.
/// El audio se procesa en trozos de unos 6 s que se solapan, y se descartan los bordes de cada uno.
pub fn separar(x: &[f32], progreso: Option<&mut dyn FnMut(f64)>) -> R<Vec<f32>> {
    separar_con(&archivo(), x, progreso)
}

/// `separar` con el modelo de otra ruta.
pub fn separar_con(modelo: &Path, x: &[f32], mut progreso: Option<&mut dyn FnMut(f64)>) -> R<Vec<f32>> {
    let mut sesion = equipo::sesion_onnx(modelo, None)?;
    let forma = sesion.inputs()[0].dtype().tensor_shape().ok_or("el modelo no tiene una entrada de tensor")?.to_vec();
    let (nombre, dim_f, dim_t) = (sesion.inputs()[0].name().to_string(), forma[2] as usize, forma[3] as usize);
    let n_fft = match dim_f { 2048 => 6144, 3072 => 7680, _ => return Err(format!("dim_f {dim_f} no soportado").into()) };
    let (salto, bins) = (1024usize, n_fft / 2 + 1);
    let (trozo, borde) = (salto * (dim_t - 1), n_fft / 2);
    let util = trozo - 2 * borde;
    let ventana = dsp::hann_periodica(n_fft);
    let n = x.len() / 2;
    let relleno = (n as isize).wrapping_neg().rem_euclid(util as isize) as usize;
    let canal = |c: usize| -> Vec<f32> {
        let mut v = vec![0f32; borde];
        v.extend(x.as_chunks::<2>().0.iter().map(|f| f[c]));
        v.resize(v.len() + relleno + borde, 0.0);
        v
    };
    let mezcla = [canal(0), canal(1)];
    let mut voz = vec![0f32; (n + relleno) * 2];
    let mut peso = vec![0f64; trozo + n_fft];
    for t in 0..dim_t {
        for (k, p) in peso[t * salto..t * salto + n_fft].iter_mut().enumerate() {
            *p += ventana[k] * ventana[k];
        }
    }
    let mut planner = RealFftPlanner::<f64>::new();
    let (directa, inversa) = (planner.plan_fft_forward(n_fft), planner.plan_fft_inverse(n_fft));
    let (mut tiempo, mut esp) = (directa.make_input_vec(), directa.make_output_vec());
    let mut entrada = vec![0f32; 4 * dim_f * dim_t];
    let mut i = 0;
    while i < n + relleno {
        // STFT de cada canal: (re, im) × dim_f × dim_t
        for c in 0..2 {
            let onda = dsp::reflejar(&mezcla[c][i..i + trozo], borde);
            for t in 0..dim_t {
                for k in 0..n_fft {
                    tiempo[k] = onda[t * salto + k] as f64 * ventana[k];
                }
                directa.process(&mut tiempo, &mut esp)?;
                for f in 0..dim_f {
                    entrada[((2 * c) * dim_f + f) * dim_t + t] = esp[f].re as f32;
                    entrada[((2 * c + 1) * dim_f + f) * dim_t + t] = esp[f].im as f32;
                }
            }
        }
        let r = sesion.run(vec![(nombre.clone(), Tensor::from_array(([1usize, 4, dim_f, dim_t], entrada.clone()))?)])?;
        let (_, r) = r[0].try_extract_tensor::<f32>()?;
        // ISTFT con solape y suma, normalizada por la suma de ventanas²
        for c in 0..2 {
            let mut y = vec![0f64; trozo + n_fft];
            for t in 0..dim_t {
                let mut e = vec![Complex::new(0.0f64, 0.0); bins];
                for f in 0..dim_f {
                    e[f] = Complex::new(r[((2 * c) * dim_f + f) * dim_t + t] as f64, r[((2 * c + 1) * dim_f + f) * dim_t + t] as f64);
                }
                e[0].im = 0.0; // la inversa real exige reales el continuo y el último bin
                e[bins - 1].im = 0.0;
                inversa.process(&mut e, &mut tiempo)?;
                for k in 0..n_fft {
                    y[t * salto + k] += tiempo[k] / n_fft as f64 * ventana[k];
                }
            }
            for k in 0..util {
                let p = borde + borde + k;
                voz[(i + k) * 2 + c] = (y[p] / peso[p].max(1e-8)) as f32;
            }
        }
        if let Some(p) = progreso.as_mut() {
            p(((i + util) as f64 / (n + relleno) as f64).min(1.0));
        }
        i += util;
    }
    voz.truncate(n * 2);
    Ok(voz)
}

/// Decodifica cualquier audio o vídeo, aísla la voz y la guarda en `destino` (WAV mono de 16 bits a 44,1 kHz).
pub fn voz_a_wav(entrada: &Path, destino: &Path, progreso: Option<&mut dyn FnMut(f64)>) -> R<PathBuf> {
    voz_a_wav_con(&archivo(), entrada, destino, progreso)
}

/// `voz_a_wav` con el modelo de otra ruta.
pub fn voz_a_wav_con(modelo: &Path, entrada: &Path, destino: &Path, progreso: Option<&mut dyn FnMut(f64)>) -> R<PathBuf> {
    let a = audio::cargar(entrada, Some(SR), false)?;
    // ponytail: con más de dos canales se usan los dos primeros (PyAV los mezclaba); un solo canal se duplica
    let estereo: Vec<f32> = match a.canales {
        1 => a.muestras.iter().flat_map(|&v| [v, v]).collect(),
        2 => a.muestras,
        c => a.muestras.chunks_exact(c).flat_map(|f| [f[0], f[1]]).collect(),
    };
    let voz = separar_con(modelo, &estereo, progreso)?;
    let mut w = audio::EscritorWav::nuevo(destino, SR, 1)?;
    let bytes: Vec<u8> = voz.as_chunks::<2>().0.iter()
        .flat_map(|f| (((f[0] + f[1]) / 2.0 * 32767.0).round_ties_even().clamp(-32768.0, 32767.0) as i16).to_le_bytes())
        .collect();
    w.escribir(&bytes)?;
    w.cerrar()?;
    Ok(destino.to_path_buf())
}

/// Proceso separador: `separar <audio> <destino.wav> <pid del proceso que lo lanza>`. Termina solo si ese proceso
/// pide parar (archivo `temp/parar-<pid>`) o deja de existir: así nunca queda trabajando huérfano.
pub fn proceso(a: &[String]) -> i32 {
    use serde_json::{Map, json};
    let emitir = |t: &str, datos: serde_json::Value| {
        let m: Map<_, _> = datos.as_object().cloned().unwrap_or_default();
        let _ = crate::tareas::emitir(t, m);
    };
    let Some(padre) = a.get(2).and_then(|p| p.parse::<u32>().ok()) else {
        eprintln!("uso: separar <audio> <destino.wav> <pid del padre>");
        return 2;
    };
    std::thread::spawn(move || { // cada medio segundo, sin esperar en ninguna tubería
        while !(crate::tareas::parada_pedida(Some(padre)) || !crate::tareas::vivo(padre)) {
            std::thread::sleep(std::time::Duration::from_millis(500));
        }
        std::process::exit(1);
    });
    let mut progreso = |f: f64| emitir("progreso", json!({"v": crate::compat::redondear_n(f, 3)}));
    match voz_a_wav(Path::new(&a[0]), Path::new(&a[1]), Some(&mut progreso)) {
        Ok(_) => { emitir("fin", json!({})); 0 }
        Err(e) => {
            eprintln!("{e}");
            emitir("error", json!({"msg": e.to_string()}));
            1
        }
    }
}
