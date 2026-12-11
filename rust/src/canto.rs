//! Canto (canto.py): detección de las notas de una voz aislada con GAME (ONNX) y descarga del modelo.
use std::path::{Path, PathBuf};

use ort::session::Session;
use ort::value::Tensor;

use crate::compat::{redondear, redondear_n};
use crate::{audio, equipo, rutas};

type R<T> = Result<T, Box<dyn std::error::Error + Send + Sync>>;

/// Carpeta de los modelos de GAME.
pub fn carpeta() -> PathBuf { rutas::modelos().join("canto") }

pub fn instalado() -> bool {
    PIEZAS.iter().all(|p| carpeta().join(format!("{p}.onnx")).is_file())
}

pub const CUADRO_S: f64 = 0.02;
pub const SILENCIO: f64 = 0.01;
pub const MIN_SILENCIO_S: f64 = 0.2; // silencio: −40 dB durante 0,2 s o más
pub const ALREDEDOR_S: f64 = 0.1;
pub const MIN_TRAMO_S: f64 = 1.0;
pub const MAX_TRAMO_S: f64 = 30.0;
pub const JUNTAR_S: f64 = 2.0;
pub const SR: u32 = 44100;
pub const PASOS: usize = 8;
pub const UMBRAL: f32 = 0.2;
pub const RADIO: i64 = 2;
pub const SEMILLA: i64 = 0;
pub const HILOS: usize = 4;
pub const PIEZAS: [&str; 5] = ["encoder", "segmenter", "estimator", "dur2bd", "bd2dur"];
pub const URL: &str = "https://github.com/openvpi/GAME/releases/download/v1.0.3/GAME-1.0.3-small-onnx.zip";
pub const SHA256: &str = "00ba0c64115b6b874d9ea4afd3e6cf822abda2a04e52569233b0a044fd40e4e8";
pub const MB: u32 = 44;
pub const LICENCIA: &str = "GAME 1.0 (modelo «small»), de OpenVPI, github.com/openvpi/GAME. El código es MIT, pero el modelo tiene licencia \
Creative Commons BY-NC-SA 4.0 (creativecommons.org/licenses/by-nc-sa/4.0): hay que citar a sus autores, NO se \
permite el uso comercial y las versiones modificadas del modelo deben compartirse con esa misma licencia.";

/// Texto de confirmación de la descarga (`canto.DETALLE`).
pub fn detalle() -> String {
    format!("Detecta las notas de una voz cantada con más precisión que Basic Pitch. Funciona en tu equipo, sin internet.\n\n\
• Descarga: {MB} MB, de la página oficial de sus autores\n• Se guarda en: {}\n\n\
SOLO PARA USO NO COMERCIAL. {LICENCIA}\n\nSi lo descargas, aceptas esas condiciones. Si no, el programa sigue usando Basic Pitch.", carpeta().display())
}

pub fn borrar() { let _ = std::fs::remove_dir_all(carpeta()); }

/// Solo las piezas que hacen falta, por su nombre (nunca por la ruta que traiga el .zip), y la licencia.
pub fn extraer(paquete: &Path, carpeta: &Path) -> std::io::Result<()> {
    let _ = std::fs::remove_dir_all(carpeta);
    std::fs::create_dir_all(carpeta)?;
    let mut z = zip::ZipArchive::new(std::fs::File::open(paquete)?).map_err(std::io::Error::other)?;
    let mut dentro = std::collections::HashMap::new();
    for i in 0..z.len() {
        let nombre = z.name_for_index(i).and_then(Result::ok).and_then(|n| n.rsplit('/').next().map(str::to_string)).unwrap_or_default();
        dentro.insert(nombre, i);
    }
    for pieza in PIEZAS {
        let i = *dentro.get(&format!("{pieza}.onnx")).ok_or_else(|| std::io::Error::other(format!("Al paquete de GAME le falta {pieza}.onnx.")))?;
        let mut origen = z.by_index(i).map_err(std::io::Error::other)?;
        std::io::copy(&mut origen, &mut std::fs::File::create(carpeta.join(format!("{pieza}.onnx")))?)?;
    }
    std::fs::write(carpeta.join("LICENCIA.txt"), format!("{LICENCIA}\n"))
}

/// Baja GAME a models/canto (acción explícita del usuario). `progreso(hecho, total)`.
pub fn descargar(progreso: Option<&mut dyn FnMut(u64, u64)>, cancelar: Option<&std::sync::atomic::AtomicBool>) -> Result<(), crate::descargas::ErrorDescarga> {
    let (paquete, nueva) = (rutas::modelos().join("canto.zip"), rutas::modelos().join("canto.nueva"));
    let r = (|| {
        crate::descargas::descargar(URL, &paquete, progreso, cancelar, Some(SHA256))?;
        extraer(&paquete, &nueva)?;
        borrar();
        std::fs::rename(&nueva, carpeta())?;
        Ok(())
    })();
    let _ = std::fs::remove_file(&paquete);
    let _ = std::fs::remove_dir_all(&nueva);
    r
}

/// Segundos a cuadros.
fn en(s: f64) -> i64 {
    (s / CUADRO_S).round_ties_even() as i64
}

/// Trozos con voz, [(desde, hasta), …] en cuadros de CUADRO_S, a partir de la fuerza (RMS) de cada cuadro: se
/// corta en los silencios y, si alguien canta más de MAX_TRAMO_S seguidos, por donde suena menos.
pub fn tramos(fuerza: &[f64]) -> Vec<(usize, usize)> {
    let (silencio, max_tramo) = (en(MIN_SILENCIO_S), en(MAX_TRAMO_S));
    let mut salida: Vec<[i64; 2]> = vec![];
    let (mut desde, mut ultimo) = (None, 0i64);
    let cola = std::iter::repeat_n(0.0, silencio.max(0) as usize);
    for (k, f) in fuerza.iter().copied().chain(cola).enumerate() {
        let k = k as i64;
        if f >= SILENCIO {
            desde = Some(desde.unwrap_or(k));
            ultimo = k;
        } else if let Some(d) = desde
            && k - ultimo >= silencio
        {
            salida.push([d, ultimo + 1]);
            desde = None;
        }
    }
    let mut juntos: Vec<[i64; 2]> = vec![]; // una sílaba suelta necesita contexto: va con lo de al lado
    for [a, b] in salida {
        match juntos.last_mut() {
            Some(previo)
                if a - previo[1] <= en(JUNTAR_S)
                    && (previo[1] - previo[0]).min(b - a) < en(MIN_TRAMO_S)
                    && b - previo[0] <= max_tramo =>
            {
                previo[1] = b
            }
            _ => juntos.push([a, b]),
        }
    }
    let mut partidos: Vec<[i64; 2]> = vec![];
    for [mut a, b] in juntos {
        while b - a > max_tramo {
            // el primer mínimo de la zona (min de Python: el primero si empatan)
            let corte = (a + max_tramo * 2 / 3..a + max_tramo)
                .reduce(|m, k| if fuerza[k as usize] < fuerza[m as usize] { k } else { m })
                .unwrap();
            partidos.push([a, corte]);
            a = corte;
        }
        partidos.push([a, b]);
    }
    let margen = en(ALREDEDOR_S); // un poco de silencio alrededor, sin pisar el tramo de al lado
    (0..partidos.len())
        .map(|k| {
            let [a, b] = partidos[k];
            let antes = if k > 0 { partidos[k - 1][1] } else { 0 };
            let despues = partidos.get(k + 1).map_or(fuerza.len() as i64, |p| p[0]);
            let ini = (a - margen).max(a.min((antes + a + 1).div_euclid(2)));
            let fin = (b + margen).min(b.max((b + despues).div_euclid(2)));
            (ini as usize, fin as usize)
        })
        .collect()
}

#[cfg(target_os = "linux")]
unsafe extern "C" {
    /// `onnxruntime::utils::SetRandomSeed(long)`: la semilla de `onnxruntime.set_seed` de Python (el C API no la expone).
    #[link_name = "_ZN11onnxruntime5utils13SetRandomSeedEl"]
    fn set_random_seed(semilla: i64);
}

// ponytail: solo en Linux. En otros sistemas el segmentador parte de otro ruido y las notas pueden variar algo; habría
// que enlazar el símbolo equivalente de su ONNX Runtime.
fn fijar_semilla() {
    #[cfg(target_os = "linux")]
    unsafe {
        set_random_seed(SEMILLA)
    }
}

fn tensor_bool(forma: [usize; 2], v: &[bool]) -> R<Tensor<bool>> { Ok(Tensor::from_array((forma, v.to_vec()))?) }

/// (notas [[inicio, fin, tono, intensidad], …], segundo hasta el que se analizó). Lee el audio por trozos.
pub fn detectar(ruta: &Path, progreso: &mut dyn FnMut(f64, f64), parar: &dyn Fn() -> bool, limite: Option<f64>) -> R<(Vec<[f64; 4]>, f64)> {
    detectar_con(&carpeta(), ruta, progreso, parar, limite)
}

/// `detectar` con los modelos de otra carpeta.
pub fn detectar_con(modelos: &Path, ruta: &Path, progreso: &mut dyn FnMut(f64, f64), parar: &dyn Fn() -> bool, limite: Option<f64>)
    -> R<(Vec<[f64; 4]>, f64)> {
    let a = audio::leer_archivo(ruta)?;
    let (sr, total) = (a.sr as usize, a.frames());
    let x_todo = a.mono();
    let cuadro = (a.sr as f64 * CUADRO_S).round_ties_even() as usize;
    let fuerza: Vec<f64> = x_todo.chunks(cuadro).map(|b| (b.iter().map(|&v| v as f64 * v as f64).sum::<f64>() / b.len() as f64).sqrt()).collect();
    fijar_semilla(); // antes de abrir los modelos
    let [mut encoder, mut segmenter, mut estimator, mut dur2bd, mut bd2dur] = {
        let abrir = |p: &str| -> R<Session> { equipo::sesion_onnx(&modelos.join(format!("{p}.onnx")), Some(HILOS)) };
        [abrir("encoder")?, abrir("segmenter")?, abrir("estimator")?, abrir("dur2bd")?, abrir("bd2dur")?]
    };
    let umbral = || -> R<Tensor<f32>> { Ok(Tensor::from_array(((), vec![UMBRAL]))?) };
    let mut notas: Vec<[f64; 4]> = vec![];
    let mut final_ = limite.map_or(total as f64 / sr as f64, |l| l.min(total as f64 / sr as f64));
    for (ini, fin) in tramos(&fuerza) {
        let inicio = (ini * cuadro) as f64 / sr as f64;
        if parar() || inicio >= final_ {
            final_ = final_.min(inicio);
            break;
        }
        let x = &x_todo[(ini * cuadro).min(total)..(fin * cuadro).min(total)];
        let y = if sr as u32 == SR { x.to_vec() } else { audio::remuestrear(x, 1, sr as u32, SR)? };
        let dura = y.len() as f32 / SR as f32;
        let n = y.len();
        let o = encoder.run(ort::inputs!["waveform" => Tensor::from_array(([1usize, n], y))?, "duration" => Tensor::from_array(([1usize], vec![dura]))?])?;
        let ((f_seg, seg), (f_est, est), (f_m, mascara)) = (
            o["x_seg"].try_extract_tensor::<f32>()?, o["x_est"].try_extract_tensor::<f32>()?, o["maskT"].try_extract_tensor::<bool>()?);
        let (seg, est, mascara) = (seg.to_vec(), est.to_vec(), mascara.to_vec());
        let t = f_m[1] as usize;
        assert_eq!((f_seg[1] as usize, f_est[1] as usize), (t, t));
        drop(o);
        let m = |v: &[bool]| tensor_bool([1, t], v);
        let fijas: Vec<bool> = dur2bd.run(ort::inputs!["durations" => Tensor::from_array(([1usize, 1], vec![dura]))?, "maskT" => m(&mascara)?])?
            ["boundaries"].try_extract_tensor::<bool>()?.1.to_vec();
        let mut cortes = fijas.clone();
        for k in 0..PASOS {
            let r = segmenter.run(ort::inputs![
                "x_seg" => Tensor::from_array(([1usize, t, 128], seg.clone()))?,
                "language" => Tensor::from_array(([1usize], vec![0i64]))?,
                "known_boundaries" => m(&fijas)?,
                "prev_boundaries" => m(&cortes)?,
                "t" => Tensor::from_array(([1usize], vec![k as f32 / PASOS as f32]))?,
                "maskT" => m(&mascara)?,
                "threshold" => umbral()?,
                "radius" => Tensor::from_array(((), vec![RADIO]))?,
            ])?;
            cortes = r["boundaries"].try_extract_tensor::<bool>()?.1.to_vec();
        }
        let r = bd2dur.run(ort::inputs!["boundaries" => m(&cortes)?, "maskT" => m(&mascara)?])?;
        let (f_d, duraciones) = r["durations"].try_extract_tensor::<f32>()?;
        let (duraciones, validas) = (duraciones.to_vec(), r["maskN"].try_extract_tensor::<bool>()?.1.to_vec());
        let nn = f_d[1] as usize;
        drop(r);
        let r = estimator.run(ort::inputs![
            "x_est" => Tensor::from_array(([1usize, t, 128], est))?,
            "boundaries" => m(&cortes)?,
            "maskT" => m(&mascara)?,
            "maskN" => tensor_bool([1, nn], &validas)?,
            "threshold" => umbral()?,
        ])?;
        let (suena, tonos) = (r["presence"].try_extract_tensor::<bool>()?.1.to_vec(), r["scores"].try_extract_tensor::<f32>()?.1.to_vec());
        let mut t_ = inicio;
        for k in 0..nn {
            let d = duraciones[k] as f64;
            if validas[k] && suena[k] {
                let (a0, a1) = (((t_ - inicio) * sr as f64) as usize, ((t_ - inicio + d) * sr as f64) as usize);
                let trozo = &x[a0.min(x.len())..a1.min(x.len())];
                let intensidad = if trozo.is_empty() { 0.0 } else { (trozo.iter().map(|&v| v as f64 * v as f64).sum::<f64>() / trozo.len() as f64).sqrt() };
                let tono = redondear(tonos[k] as f64).clamp(0.0, 127.0);
                notas.push([redondear_n(t_, 4), redondear_n(t_ + d, 4), tono, intensidad]);
            }
            if validas[k] {
                t_ += d;
            }
        }
        progreso(((fin * cuadro) as f64 / total.max(1) as f64).min(1.0), (fin * cuadro) as f64 / sr as f64);
    }
    let fuerte = notas.iter().map(|n| n[3]).fold(0.0, f64::max);
    let fuerte = if fuerte == 0.0 { 1.0 } else { fuerte };
    Ok((notas.iter().filter(|n| n[0] < final_).map(|n| [n[0], n[1], n[2], redondear_n(0.3 + 0.6 * n[3] / fuerte, 3)]).collect(), final_))
}
