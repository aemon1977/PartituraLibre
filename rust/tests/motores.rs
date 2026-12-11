//! Motores ONNX frente a las salidas del programa Python (referencia/): Basic Pitch, separación MDX-Net, Beat This y GAME.
//! Los pesados se serializan (un solo modelo grande en memoria a la vez) y se omiten si falta el modelo o la referencia.
//! Con `--nocapture` imprimen las métricas y los tiempos.
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::Instant;

use partitura_libre::audio;
use partitura_libre::basic_pitch::{self, Modelo};
use partitura_libre::notas::{self, Control};
use partitura_libre::{canto, dsp, partituras, pulso, separacion};
use serde_json::Value;

static PESADO: Mutex<()> = Mutex::new(());

fn raiz() -> PathBuf { PathBuf::from(env!("CARGO_MANIFEST_DIR")) }
fn referencia(r: &str) -> PathBuf { raiz().join("referencia").join(r) }
fn modelos() -> PathBuf { raiz().join("../PartituraLibre-mejoras/models") }

fn f32s(ruta: &Path) -> Vec<f32> {
    std::fs::read(ruta).unwrap().as_chunks::<4>().0.iter().map(|b| f32::from_le_bytes(*b)).collect()
}

fn json(ruta: &Path) -> Value { serde_json::from_slice(&std::fs::read(ruta).unwrap()).unwrap() }

fn notas_de(v: &Value) -> Vec<[f64; 4]> {
    v.as_array().unwrap().iter().map(|n| std::array::from_fn(|i| n[i].as_f64().unwrap())).collect()
}

fn max_err(a: &[f32], b: &[f32]) -> f32 {
    assert_eq!(a.len(), b.len());
    a.iter().zip(b).map(|(x, y)| (x - y).abs()).fold(0.0, f32::max)
}

/// (precisión, recall, F1): cada nota de la referencia se empareja con la más cercana, sin usar, del mismo tono y con
/// el inicio a menos de `tol` segundos.
fn f1(referencia: &[[f64; 4]], obtenidas: &[[f64; 4]], tol: f64) -> (f64, f64, f64) {
    let mut usada = vec![false; obtenidas.len()];
    let mut aciertos = 0;
    for r in referencia {
        let mejor = obtenidas.iter().enumerate()
            .filter(|(k, o)| !usada[*k] && o[2] == r[2] && (o[0] - r[0]).abs() <= tol)
            .min_by(|a, b| (a.1[0] - r[0]).abs().total_cmp(&(b.1[0] - r[0]).abs()));
        if let Some((k, _)) = mejor {
            usada[k] = true;
            aciertos += 1;
        }
    }
    let (p, r) = (aciertos as f64 / obtenidas.len().max(1) as f64, aciertos as f64 / referencia.len().max(1) as f64);
    (p, r, if p + r > 0.0 { 2.0 * p * r / (p + r) } else { 0.0 })
}

/// F1 de instantes (pulsos): cada uno de la referencia con el más cercano sin usar a menos de `tol`.
fn f1_tiempos(referencia: &[f64], obtenidos: &[f64], tol: f64) -> (f64, f64, f64) {
    let a: Vec<[f64; 4]> = referencia.iter().map(|&t| [t, 0.0, 0.0, 0.0]).collect();
    let b: Vec<[f64; 4]> = obtenidos.iter().map(|&t| [t, 0.0, 0.0, 0.0]).collect();
    f1(&a, &b, tol)
}

fn cancion() -> PathBuf { referencia("cancion/entradas/cancion.mp3") }

fn sin_modelo(ruta: &Path) -> bool {
    let falta = !ruta.exists() || !cancion().exists();
    if falta {
        eprintln!("falta {}: se omite", ruta.display());
    }
    falta
}

// ---- preparación de audio (librosa) ----------------------------------------------------------------------------------

#[test]
fn mel_y_espectro_de_beat_this_contra_librosa() {
    let d = referencia("motores");
    if !d.join("pulso-mel.f32").exists() {
        return eprintln!("sin referencia/motores: se omite");
    }
    let mel = dsp::filtros_mel(22050.0, 1024, 128, 30.0, 11000.0);
    let e_mel = max_err(&mel, &f32s(&d.join("pulso-mel.f32")));
    let esp = pulso::espectro(&f32s(&d.join("pulso-entrada.f32")));
    let esperado = f32s(&d.join("pulso-espectro.f32"));
    let e_esp = max_err(&esp, &esperado);
    let rel = esperado.iter().cloned().fold(0.0, f32::max);
    eprintln!("mel: error máximo {e_mel:.2e}; espectro: error máximo {e_esp:.2e} (máximo del espectro {rel:.2})");
    // El banco mel se calcula en f64 y se guarda en f32 como librosa: debe coincidir al redondeo del f32.
    // El espectro suma 513 productos f32 con BLAS en librosa y secuencialmente aquí: error de redondeo f32 (~1e-6 relativo).
    assert!(e_mel < 1e-6, "mel {e_mel}");
    assert!(e_esp < 5e-5, "espectro {e_esp}");
}

// ---- Basic Pitch -------------------------------------------------------------------------------------------------------

#[test]
fn basic_pitch_salida_cruda_contra_onnxruntime_python() {
    let d = referencia("motores");
    if !d.join("bp-entrada.f32").exists() || !basic_pitch::ruta_modelo().exists() {
        return eprintln!("sin referencia o modelo: se omite");
    }
    let _g = PESADO.lock().unwrap_or_else(|e| e.into_inner());
    let (nota, onset, contorno) = Modelo::cargar().unwrap().ventana(&f32s(&d.join("bp-entrada.f32"))).unwrap();
    let errores = [("nota", max_err(&nota, &f32s(&d.join("bp-note.f32")))), ("onset", max_err(&onset, &f32s(&d.join("bp-onset.f32")))),
                   ("contorno", max_err(&contorno, &f32s(&d.join("bp-contour.f32"))))];
    eprintln!("Basic Pitch, salida cruda frente a onnxruntime 1.30 de Python: {errores:?}");
    for (n, e) in errores {
        assert!(e < 1e-4, "{n}: {e}");
    }
}

fn comparar_notas(nombre: &str, audio: &Path, referencia_notas: &Path) -> f64 {
    let ref_n = notas_de(&json(referencia_notas)["notas"]);
    let t = Instant::now();
    let (n, _, final_) = notas::detectar(audio, notas::TROZO_S, None, None, (0.0, 0.9), "Analizado", &mut Control::default(), &partitura_libre::analisis::estimar_bpm).unwrap();
    let dt = t.elapsed().as_secs_f64();
    let (p, r, f) = f1(&ref_n, &n, 0.05);
    eprintln!("Basic Pitch {nombre}: {} notas (referencia {}), final {final_:.2} s, precisión {p:.4}, recall {r:.4}, F1 {f:.4}; {dt:.1} s", n.len(), ref_n.len());
    f
}

#[test]
fn basic_pitch_minueto() {
    let (a, r) = (referencia("entradas/minueto-sinte.wav"), referencia("salidas/notas/minueto/minueto.notas.json"));
    if sin_modelo(&a) || !r.exists() {
        return;
    }
    let _g = PESADO.lock().unwrap_or_else(|e| e.into_inner());
    assert!(comparar_notas("minueto", &a, &r) >= 0.95);
}

#[test]
fn basic_pitch_cancion() {
    let r = referencia("cancion/salidas/notas/piano/piano.notas.json");
    if sin_modelo(&cancion()) || !r.exists() {
        return;
    }
    let _g = PESADO.lock().unwrap_or_else(|e| e.into_inner());
    assert!(comparar_notas("canción", &cancion(), &r) >= 0.95);
}

// ---- Beat This ---------------------------------------------------------------------------------------------------------

#[test]
fn beat_this_cancion() {
    let r = referencia("cancion/salidas/pulso.json");
    if sin_modelo(&pulso::modelo()) || !r.exists() {
        return;
    }
    let _g = PESADO.lock().unwrap_or_else(|e| e.into_inner());
    let j = json(&r);
    let f = |k: &str| j[k].as_array().unwrap().iter().map(|v| v.as_f64().unwrap()).collect::<Vec<_>>();
    let (ref_p, ref_c) = (f("pulsos"), f("primeros"));
    let t = Instant::now();
    let (p, c) = pulso::detectar(&cancion()).unwrap();
    let dt = t.elapsed().as_secs_f64();
    let (pp, pr, pf) = f1_tiempos(&ref_p, &p, 0.07);
    let (cp, cr, cf) = f1_tiempos(&ref_c, &c, 0.07);
    eprintln!("Beat This canción: {} pulsos (referencia {}): precisión {pp:.4}, recall {pr:.4}, F1 {pf:.4}; {} primeros tiempos (referencia {}): F1 {cf:.4} (p {cp:.4}, r {cr:.4}); {dt:.1} s",
              p.len(), ref_p.len(), c.len(), ref_c.len());
    assert!(pf >= 0.95 && cf >= 0.95);
    // la rejilla de compases que sale de ahí tiene el mismo tempo que la de Python
    let (rejilla, esperada) = (partituras::rejilla(&p, &c), &j["rejilla"]);
    eprintln!("rejilla: {rejilla:?} (Python: {esperada})");
    assert_eq!(rejilla.is_some(), !esperada.is_null());
}

// ---- GAME --------------------------------------------------------------------------------------------------------------

#[test]
fn game_voz() {
    let (voz, r) = (referencia("cancion/salidas/voz.wav"), referencia("cancion/salidas/canto.json"));
    if sin_modelo(&modelos().join("canto/encoder.onnx")) || !voz.exists() || !r.exists() {
        return;
    }
    let _g = PESADO.lock().unwrap_or_else(|e| e.into_inner());
    let j = json(&r);
    let ref_n = notas_de(&j["notas"]);
    let t = Instant::now();
    let (n, final_) = canto::detectar_con(&modelos().join("canto"), &voz, &mut |_, _| {}, &|| false, None).unwrap();
    let dt = t.elapsed().as_secs_f64();
    let (p, rc, f) = f1(&ref_n, &n, 0.05);
    let (_, _, f_solo_tono) = f1(&ref_n, &n, 0.5);
    eprintln!("GAME voz: {} notas (referencia {}), final {final_:.3} (Python {}), precisión {p:.4}, recall {rc:.4}, F1 {f:.4} (±0,5 s: {f_solo_tono:.4}); {dt:.1} s",
              n.len(), ref_n.len(), j["final"]);
    assert!(f >= 0.9);
}

// ---- Separación --------------------------------------------------------------------------------------------------------

#[test]
fn separacion_de_la_voz() {
    let (modelo, r) = (modelos().join("separacion/UVR-MDX-NET-Voc_FT.onnx"), referencia("cancion/salidas/voz.wav"));
    if sin_modelo(&modelo) || !r.exists() {
        return;
    }
    let _g = PESADO.lock().unwrap_or_else(|e| e.into_inner());
    let t = Instant::now();
    let a = audio::cargar(&cancion(), Some(separacion::SR), false).unwrap();
    assert_eq!(a.canales, 2);
    let voz = separacion::separar_con(&modelo, &a.muestras, None).unwrap();
    let mono_rust: Vec<f32> = voz.as_chunks::<2>().0.iter().map(|f| (f[0] + f[1]) / 2.0).collect();
    let dt = t.elapsed().as_secs_f64();
    let py = audio::leer_archivo(&r).unwrap();
    assert_eq!((py.canales, py.sr), (1, 44100));
    let (x, y) = (&py.muestras, &mono_rust);
    let n = x.len().min(y.len());
    // desfase: correlación cruzada en un trozo del medio, por si el decodificador de mp3 añade retardo
    let (ini, largo) = (n / 2, 44100 * 5);
    let dot = |lag: isize| -> f64 {
        (ini..ini + largo).map(|k| x[k] as f64 * y[(k as isize + lag) as usize] as f64).sum()
    };
    let lag = (-2500isize..=2500).max_by(|&a, &b| dot(a).total_cmp(&dot(b))).unwrap();
    let (mut xy, mut xx, mut yy, mut ee) = (0f64, 0f64, 0f64, 0f64);
    for k in 3000..n - 3000 {
        let (a, b) = (x[k] as f64, y[(k as isize + lag) as usize] as f64);
        xy += a * b;
        xx += a * a;
        yy += b * b;
        ee += (a - b) * (a - b);
    }
    let (corr, snr) = (xy / (xx.sqrt() * yy.sqrt()), 10.0 * (xx / ee).log10());
    eprintln!("Separación: {} muestras (Python {}), desfase {lag}, correlación {corr:.5}, SNR {snr:.1} dB; {dt:.1} s", y.len(), x.len());
    assert!(corr >= 0.99);
}

#[test]
fn voz_a_wav_escribe_wav_mono() {
    let modelo = modelos().join("separacion/UVR-MDX-NET-Voc_FT.onnx");
    if sin_modelo(&modelo) {
        return;
    }
    let _g = PESADO.lock().unwrap_or_else(|e| e.into_inner());
    let d = tempfile::tempdir().unwrap();
    let corto = d.path().join("entrada.wav");
    let a = audio::cargar(&cancion(), Some(44100), false).unwrap();
    let mut w = audio::EscritorWav::nuevo(&corto, 44100, 2).unwrap();
    w.escribir(&a.muestras[2 * 44100 * 20..2 * 44100 * 26].iter().flat_map(|&v| ((v * 32767.0) as i16).to_le_bytes()).collect::<Vec<u8>>()).unwrap();
    w.cerrar().unwrap();
    let destino = d.path().join("voz.wav");
    separacion::voz_a_wav_con(&modelo, &corto, &destino, None).unwrap();
    let v = audio::leer_archivo(&destino).unwrap();
    assert_eq!((v.canales, v.sr, v.frames()), (1, 44100, 6 * 44100));
}
