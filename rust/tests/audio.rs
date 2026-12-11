//! Audio: comparación con librosa (referencia/audio/, generado por referencia/audio.py con librosa 0.11, soxr_hq),
//! WAV, pactl, síntesis, reparto del audio decodificado y grabadora sin dispositivo.
use std::path::{Path, PathBuf};

use partitura_libre::audio::{self, Audio, Decodificado, EscritorWav, Grabadora};
use serde_json::Value;

fn raiz() -> PathBuf { PathBuf::from(env!("CARGO_MANIFEST_DIR")) }

fn f32s(ruta: &Path) -> Vec<f32> {
    std::fs::read(ruta).unwrap().as_chunks::<4>().0.iter().map(|b| f32::from_le_bytes(*b)).collect()
}

/// (rms del error / rms de la referencia, correlación)
fn comparar(a: &[f32], b: &[f32]) -> (f64, f64) {
    assert_eq!(a.len(), b.len());
    let (mut ee, mut aa, mut bb, mut ab) = (0f64, 0f64, 0f64, 0f64);
    for (&x, &y) in a.iter().zip(b) {
        let (x, y) = (x as f64, y as f64);
        ee += (x - y) * (x - y);
        aa += x * x;
        bb += y * y;
        ab += x * y;
    }
    ((ee / bb).sqrt(), ab / (aa.sqrt() * bb.sqrt()))
}

/// Umbrales. Rubato (FFT, ventana Blackman-Harris 2) y soxr HQ filtran con distinta banda de paso y transición
/// cerca de Nyquist, así que no pueden coincidir muestra a muestra. Medido: en el audio sintético (sinusoides, sin
/// contenido cerca de Nyquist) el error RMS relativo es 1e-4 (−78 dB); en música real (cancion.mp3, 48 → 22,05 kHz)
/// 2,4 % (−32 dB) y correlación 0,9997, y el 99,99 % de ese error está por encima de 9,5 kHz (soxr corta ahí con más
/// pendiente; ninguno de los análisis usa esa banda). Sin remuestreo (misma frecuencia) la decodificación coincide
/// bit a bit con libsndfile (error 4e-7, ruido de redondeo de f32).
const ERR_SINTETICO: f64 = 5e-4;
const ERR_MUSICA: f64 = 0.03;
const ERR_SIN_REMUESTREO: f64 = 1e-5;
const CORR_MIN: f64 = 0.9995;

#[test]
fn contra_librosa() {
    let ref_dir = raiz().join("referencia/audio");
    let meta: Value = serde_json::from_str(&std::fs::read_to_string(ref_dir.join("casos.json")).unwrap()).unwrap();
    eprintln!("librosa {}", meta["librosa"]);
    for c in meta["casos"].as_array().unwrap() {
        let nombre = c["nombre"].as_str().unwrap();
        let sr = c["sr"].as_u64().map(|s| s as u32);
        let a = audio::cargar(&raiz().join(c["archivo"].as_str().unwrap()), sr, c["mono"].as_bool().unwrap()).unwrap();
        let n = c["n"].as_u64().unwrap() as usize;
        assert_eq!(a.sr as u64, c["sr_real"].as_u64().unwrap(), "{nombre}: frecuencia");
        let referencia = f32s(&ref_dir.join(format!("{nombre}.f32")));
        let ini = c["inicio"].as_u64().unwrap() as usize;
        let ruta = a.muestras.get(ini..ini + referencia.len()).unwrap_or_else(|| panic!("{nombre}: demasiado corto ({} < {n})", a.frames()));
        let (e, r) = comparar(ruta, &referencia);
        let rms_total = (a.muestras.iter().map(|&x| (x as f64).powi(2)).sum::<f64>() / a.muestras.len() as f64).sqrt();
        eprintln!("{nombre:24} muestras Rust {:>8} librosa {n:>8} | error RMS relativo {e:.2e} ({:.1} dB) | correlación {r:.7} | rms total Rust {rms_total:.5} librosa {:.5}",
                  a.frames(), 20.0 * e.log10(), c["rms_total"].as_f64().unwrap());
        assert_eq!(a.frames(), n, "{nombre}: duración exacta en muestras");
        let nativo = c["sr"].is_null() || c["origen"]["sr"] == c["sr_real"];
        let limite = if nativo { ERR_SIN_REMUESTREO } else if nombre.starts_with("minueto") { ERR_SINTETICO } else { ERR_MUSICA };
        assert!(e < limite, "{nombre}: error RMS {e} (límite {limite})");
        assert!(r > CORR_MIN, "{nombre}: correlación {r}");
    }
}

#[test]
fn decodificar_una_vez_y_repartir() {
    let d = Decodificado::leer(&raiz().join("referencia/entradas/minueto-sinte.wav")).unwrap();
    let (a, b) = (d.mono(22050).unwrap(), d.mono(22050).unwrap());
    assert!(std::sync::Arc::ptr_eq(&a, &b), "la misma frecuencia se calcula una sola vez");
    let r = d.repartir(22050, vec![
        Box::new(|x: &[f32]| x.len()),
        Box::new(|x: &[f32]| x.iter().map(|v| v.abs()).fold(0f32, f32::max).to_bits() as usize),
    ]).unwrap();
    assert_eq!(r[0], a.len());
    assert!(f32::from_bits(r[1] as u32) > 0.01);
    assert_eq!(d.mono(16000).unwrap().len(), 674285);
}

#[test]
fn remuestreo_conserva_un_tono() {
    // 440 Hz a 48 kHz -> 22 050 Hz: la frecuencia se mantiene y la duración sale de ceil(n·sr/sr0)
    let x: Vec<f32> = (0..48000).map(|i| (std::f32::consts::TAU * 440.0 * i as f32 / 48000.0).sin() * 0.5).collect();
    let y = audio::remuestrear(&x, 1, 48000, 22050).unwrap();
    assert_eq!(y.len(), 22050);
    let cruces = y[1000..21000].windows(2).filter(|w| w[0] < 0.0 && w[1] >= 0.0).count();
    assert!((cruces as f64 - 440.0 * 20000.0 / 22050.0).abs() <= 1.0, "cruces {cruces}");
    let esteroeo = audio::Audio { muestras: x.iter().flat_map(|&v| [v, -v]).collect(), canales: 2, sr: 48000 };
    assert!(esteroeo.mono().iter().all(|&v| v == 0.0));
    assert_eq!(esteroeo.remuestrear(24000).unwrap().frames(), 24000);
}

fn leer_wav(ruta: &Path) -> (Vec<u8>, u32, u32, u32) {
    let b = std::fs::read(ruta).unwrap();
    let u = |i: usize| u32::from_le_bytes(b[i..i + 4].try_into().unwrap());
    let r = (u(4), u(24), u(40));
    (b, r.0, r.1, r.2)
}

#[test]
fn escritor_wav_cabecera_valida_siempre() {
    let dir = tempfile::tempdir().unwrap();
    let ruta = dir.path().join("a.wav");
    let mut w = EscritorWav::nuevo(&ruta, 44100, 1).unwrap();
    // vacío: ya es un WAV válido
    let (b, riff, sr, datos) = leer_wav(&ruta);
    assert_eq!((b.len(), riff, sr, datos), (44, 36, 44100, 0));
    w.escribir(&vec![1u8; 1000]).unwrap();
    std::thread::sleep(std::time::Duration::from_millis(1100));
    w.escribir(&[2u8; 200]).unwrap(); // pasado 1 s: corrige la cabecera y vuelca
    let (b, riff, _, datos) = leer_wav(&ruta); // sin cerrar (como tras un cierre inesperado)
    assert_eq!((b.len(), riff, datos), (1244, 1244 - 8, 1200));
    w.cerrar().unwrap();
    // lo lee el decodificador del programa
    let mut w2 = EscritorWav::nuevo(&dir.path().join("b.wav"), 8000, 1).unwrap();
    let pcm: Vec<u8> = (0..8000i16).flat_map(|i| (i * 3).to_le_bytes()).collect();
    w2.escribir(&pcm).unwrap();
    w2.cerrar().unwrap();
    let a = audio::leer_archivo(&dir.path().join("b.wav")).unwrap();
    assert_eq!((a.sr, a.canales, a.frames()), (8000, 1, 8000));
    assert!((a.muestras[100] - 300.0 / 32768.0).abs() < 1e-6);
}

#[test]
fn grabadora_sin_dispositivo_escribe_y_mide() {
    let dir = tempfile::tempdir().unwrap();
    let ruta = dir.path().join("toma.wav");
    let mut g = Grabadora::new(Some(ruta.clone()), None, None);
    let bloques: Vec<Vec<i16>> = (0..50).map(|k| (0..1000).map(|i| if k == 10 { 16384 } else { (i % 100) as i16 }).collect()).collect();
    g.alimentar(22050, false, &bloques).unwrap();
    assert_eq!(g.frames(), 50_000);
    assert!((g.pico() - 0.5).abs() < 1e-4 && g.perdidos() == 0 && !g.incompleta() && g.avisos().is_empty());
    assert!(!g.muda() && !g.floja() == (g.pico() >= 0.1));
    let a = audio::leer_archivo(&ruta).unwrap();
    assert_eq!((a.sr, a.frames()), (22050, 50_000));
    g.cancelar();
    assert!(!ruta.exists());
}

#[test]
fn grabadora_cola_acotada_cuenta_perdidos_y_segmenta() {
    let dir = tempfile::tempdir().unwrap();
    let segs = std::sync::Arc::new(std::sync::Mutex::new(vec![]));
    let s2 = segs.clone();
    let mut g = Grabadora::new(Some(dir.path().join("t.wav")), None, None);
    g.segmento_s = 1.0;
    g.carpeta_segmentos = Some(dir.path().to_path_buf());
    g.al_segmento = Some(Box::new(move |p, t0| s2.lock().unwrap().push((p.to_path_buf(), t0))));
    let bloques: Vec<Vec<i16>> = (0..30).map(|_| vec![100i16; 1000]).collect();
    g.alimentar(10000, false, &bloques).unwrap();
    assert_eq!(g.frames() + g.perdidos(), 30_000);
    let s = segs.lock().unwrap();
    assert_eq!(s.len() as u64, g.frames() / 10000);
    assert!(s.iter().all(|(p, _)| p.exists()));
    if s.len() > 1 { assert!((s[1].1 - 1.0).abs() < 1e-9); }
}

#[test]
fn pactl_bloques_y_fuentes() {
    let listado = "Source #1\n\tState: SUSPENDED\n\tName: alsa_input.pci.analog-stereo\n\tDescription: Audio interno Estéreo analógico\n\t\
Monitor of Sink: n/a\n\tProperties:\n\t\tdevice.description = \"x: y\"\n\nSource #2\n\tState: RUNNING\n\tName: alsa_output.pci.analog-stereo.monitor\n\t\
Description: Monitor of Audio interno\n\tMonitor of Sink: alsa_output.pci.analog-stereo\n";
    let b = audio::bloques(listado);
    assert_eq!(b.len(), 2);
    assert_eq!(b[0]["Name"], "alsa_input.pci.analog-stereo");
    assert!(!b[0].contains_key("device.description"), "los campos de segundo nivel no cuentan");
    let f = audio::fuentes_de_texto(listado, "alsa_input.pci.analog-stereo");
    assert_eq!(f.len(), 2);
    assert!(f[0].predeterminado && !f[0].sistema && f[0].nombre.starts_with("Audio interno"));
    assert!(f[1].sistema && f[1].fuente == audio::FUENTE_SISTEMA);
    assert_eq!(audio::fuentes_de_texto("Source #2\n\tName: m.monitor\n\tMonitor of Sink: s\n", "").len(), 1); // solo «sistema»
}

#[test]
fn sintesis_de_notas() {
    let x = audio::sintetizar(&[[0.0, 1.0, 69.0, 0.5], [0.5, 1.5, 76.0, 1.0]], 22050);
    assert_eq!(x.len(), ((1.5 + 0.3) * 22050.0) as usize);
    let pico = x.iter().fold(0f32, |m, v| m.max(v.abs()));
    assert!(pico > 0.2 && pico <= 1.0);
    assert!(x[x.len() - 100..].iter().all(|v| v.abs() < 1e-3), "el final queda en silencio");
    assert!(audio::sintetizar(&[], 22050).is_empty());
}

#[test]
fn formatos_no_wav() {
    let r = raiz().join("referencia/cancion/entradas/cancion.mp3");
    let (x, sr) = audio::cargar_audio(&r, 100.0).unwrap();
    assert_eq!(sr, 48000);
    assert!((x.len() as f64 / 48000.0 - (8767872.0 / 48000.0 - 100.0)).abs() < 0.01);
    assert!(audio::leer_archivo(&raiz().join("Cargo.toml")).is_err());
    let flac = raiz().join("referencia/entradas/datos/jfk.flac");
    if flac.exists() {
        let a = audio::leer_archivo(&flac).unwrap();
        assert!(a.frames() > 10_000 && a.sr > 0);
    }
    let _: Option<Audio> = None;
}

/// Micrófono real: graba 2 s con el dispositivo predeterminado. `cargo test -- --ignored grabar_2s`.
#[test]
#[ignore = "necesita un micrófono"]
fn grabar_2s_con_el_dispositivo_por_defecto() {
    let dir = tempfile::tempdir().unwrap();
    let ruta = dir.path().join("mic.wav");
    eprintln!("micrófonos: {:#?}", audio::microfonos());
    let mut g = Grabadora::new(Some(ruta.clone()), None, None);
    g.iniciar().expect("abrir el micrófono");
    std::thread::sleep(std::time::Duration::from_secs(2));
    g.detener();
    eprintln!("sr {} frames {} pico {} avisos {:?}", g.sr, g.frames(), g.pico(), g.avisos());
    assert!(g.segundos() > 1.5 && g.segundos() < 2.6, "segundos {}", g.segundos());
    assert_eq!(audio::leer_archivo(&ruta).unwrap().frames() as u64, g.frames());
}
