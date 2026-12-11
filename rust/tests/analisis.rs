//! Análisis de audio (src/analisis.rs) frente a librosa 0.11: referencias de referencia/analisis.py. Se omiten si faltan.
//! Con `--nocapture` imprimen las métricas.
use std::path::{Path, PathBuf};
use std::time::Instant;

use partitura_libre::analisis::{self, Mat};
use partitura_libre::audio::Decodificado;
use partitura_libre::partituras::{self, Tempo};
use serde_json::Value;

fn raiz() -> PathBuf { PathBuf::from(env!("CARGO_MANIFEST_DIR")) }
fn referencia(r: &str) -> PathBuf { raiz().join("referencia").join(r) }
fn ref_a(r: &str) -> PathBuf { referencia("analisis").join(r) }

fn f32s(ruta: &Path) -> Vec<f32> {
    std::fs::read(ruta).unwrap().as_chunks::<4>().0.iter().map(|b| f32::from_le_bytes(*b)).collect()
}
fn json(ruta: &Path) -> Value { serde_json::from_slice(&std::fs::read(ruta).unwrap()).unwrap() }

fn hay(caso: &str) -> bool {
    let ok = ref_a(&format!("{caso}.json")).exists();
    if !ok { eprintln!("sin referencia/analisis/{caso}: se omite"); }
    ok
}

/// Error máximo y error relativo al máximo de la referencia.
fn error(a: &[f64], r: &[f32]) -> (f64, f64) {
    assert_eq!(a.len(), r.len(), "longitudes");
    let maximo = r.iter().fold(0f64, |m, v| m.max(v.abs() as f64)).max(1e-12);
    let e = a.iter().zip(r).fold(0f64, |m, (x, y)| m.max((x - *y as f64).abs()));
    (e, e / maximo)
}

fn forma(d: &Value, k: &str) -> (usize, usize) { (d[k][0].as_u64().unwrap() as usize, d[k][1].as_u64().unwrap() as usize) }

fn comparar_mat(nombre: &str, m: &Mat, r: &[f32], tol_rel: f64) {
    assert_eq!(m.d.len(), r.len(), "{nombre}: tamaño");
    let (e, rel) = error(&m.d, r);
    let media = m.d.iter().zip(r).map(|(a, b)| (a - *b as f64).abs()).sum::<f64>() / r.len() as f64;
    eprintln!("{nombre}: error máx {e:.3e} (relativo {rel:.3e}), medio {media:.3e}");
    assert!(rel < tol_rel, "{nombre}: error relativo {rel}");
}

fn tempos_de(d: &Value) -> Vec<Tempo> { serde_json::from_value(d["tempos"].clone()).unwrap() }

fn casos() -> Vec<&'static str> { ["minueto", "cancion"].into_iter().filter(|c| hay(c)).collect() }

#[test]
fn audio_decodificado_una_vez_como_librosa() {
    for c in casos() {
        let entrada = if c == "minueto" { referencia("entradas/minueto-sinte.wav") } else { referencia("cancion/entradas/cancion.mp3") };
        let y = f32s(&ref_a(&format!("{c}-y.f32")));
        let t = Instant::now();
        let dec = Decodificado::leer(&entrada).unwrap();
        let x = dec.mono(analisis::SR).unwrap();
        let (e, rel) = error(&x.iter().map(|&v| v as f64).collect::<Vec<_>>(), &y);
        eprintln!("{c}: audio a 22,05 kHz: error máx {e:.3e} ({rel:.3e}), {:.1} s", t.elapsed().as_secs_f64());
        assert!(rel < 5e-3);
    }
}

#[test]
fn tempo_contra_librosa() {
    for c in casos() {
        let (y, d) = (f32s(&ref_a(&format!("{c}-y.f32"))), json(&ref_a(&format!("{c}.json"))));
        let t = Instant::now();
        let media = analisis::onset_strength(&y, 22050, false);
        let mediana = analisis::onset_strength(&y, 22050, true);
        eprintln!("{c}: onset_strength {:.2} s", t.elapsed().as_secs_f64());
        let (e, rel) = error(&media, &f32s(&ref_a(&format!("{c}-onset-media.f32"))));
        eprintln!("{c}: onset (media) error máx {e:.3e} ({rel:.3e})");
        assert!(rel < 1e-3);
        let (e, rel) = error(&mediana, &f32s(&ref_a(&format!("{c}-onset-mediana.f32"))));
        eprintln!("{c}: onset (mediana) error máx {e:.3e} ({rel:.3e})");
        assert!(rel < 1e-3);
        assert_eq!(analisis::estimar_bpm(&y, 22050), d["estimar_bpm"].as_i64().unwrap(), "{c}: estimar_bpm");
        let bruto = analisis::tempo(&mediana, 22050, 120.0, true)[0];
        eprintln!("{c}: tempo {bruto} (librosa {})", d["tempo_bpm"]);
        assert!((bruto - d["tempo_bpm"].as_f64().unwrap()).abs() < 1e-6);
        let local = analisis::tempo(&media, 22050, 100.0, false);
        let rl = f32s(&ref_a(&format!("{c}-tempo-local.f32")));
        let iguales = local.iter().zip(&rl).filter(|(a, b)| (**a - **b as f64).abs() < 1e-3).count();
        eprintln!("{c}: tempo por trama igual en {iguales}/{}", rl.len());
        assert!(iguales as f64 >= 0.999 * rl.len() as f64);
        let td: Vec<Tempo> = serde_json::from_value(d["tempos_detectados"].clone()).unwrap();
        assert_eq!(analisis::detectar_tempos(&y, d["tempos"][0][1].as_f64().unwrap().round() as i64), td, "{c}: detectar_tempos");
    }
}

#[test]
fn afinacion_y_cromagramas_contra_librosa() {
    for c in casos() {
        let (y, d) = (f32s(&ref_a(&format!("{c}-y.f32"))), json(&ref_a(&format!("{c}.json"))));
        let t = analisis::estimar_afinacion(&y, 22050, 36);
        eprintln!("{c}: afinación {t} (librosa {})", d["tuning"]);
        assert!((t - d["tuning"].as_f64().unwrap()).abs() < 1e-9);
        let (inicio, (f, n)) = (Instant::now(), forma(&d, "cqt2048"));
        let m = analisis::chroma_cqt(&y, 22050, 2048).unwrap();
        eprintln!("{c}: chroma_cqt(2048) {:.2} s", inicio.elapsed().as_secs_f64());
        assert_eq!((m.filas, m.cols), (f, n));
        comparar_mat(&format!("{c}: chroma_cqt 2048"), &m, &f32s(&ref_a(&format!("{c}-croma2048.f32"))), 1e-3);
        let mut m = analisis::chroma_cqt(&y, 22050, 1024).unwrap();
        m.d.iter_mut().for_each(|v| *v = v.sqrt());
        comparar_mat(&format!("{c}: detalle"), &m, &f32s(&ref_a(&format!("{c}-detalle.f32"))), 1e-3);
    }
}

#[test]
fn armonico_y_cens_contra_librosa() {
    for c in casos() {
        let (y, d) = (f32s(&ref_a(&format!("{c}-y.f32"))), json(&ref_a(&format!("{c}.json"))));
        let t = Instant::now();
        let h = analisis::armonico(&y);
        eprintln!("{c}: armonico {:.2} s", t.elapsed().as_secs_f64());
        let (e, rel) = error(&h.iter().map(|&v| v as f64).collect::<Vec<_>>(), &f32s(&ref_a(&format!("{c}-armonico.f32"))));
        eprintln!("{c}: armónico error máx {e:.3e} ({rel:.3e})");
        assert!(rel < 1e-3);
        let m = analisis::chroma_cens(&h, 22050, 1024, 21).unwrap();
        comparar_mat(&format!("{c}: cens"), &m, &f32s(&ref_a(&format!("{c}-cens.f32"))), 1e-3);
        let _ = d;
    }
}

#[test]
fn rms_y_melodia_contra_librosa() {
    if !hay("cancion") { return; }
    let v = f32s(&ref_a("cancion-voz.f32"));
    let r = analisis::rms(&v, 1024);
    let (e, rel) = error(&r, &f32s(&ref_a("cancion-rms.f32")));
    eprintln!("rms: error máx {e:.3e} ({rel:.3e})");
    assert!(rel < 1e-4);
    let mut m = analisis::chroma_cqt(&v, 22050, 1024).unwrap();
    m.d.iter_mut().for_each(|x| *x = x.sqrt());
    comparar_mat("melodía", &m, &f32s(&ref_a("cancion-melodia.f32")), 1e-3);
}

#[test]
fn acordes_y_repeticiones_contra_librosa() {
    for c in casos() {
        let (y, d) = (f32s(&ref_a(&format!("{c}-y.f32"))), json(&ref_a(&format!("{c}.json"))));
        let tempos = tempos_de(&d);
        let t = Instant::now();
        let a = analisis::detectar_acordes(&y, &tempos, 0).unwrap();
        let r: Vec<(f64, i64, String)> = serde_json::from_value(d["acordes"].clone()).unwrap();
        let iguales = a.iter().filter(|x| r.iter().any(|z| z == *x)).count();
        eprintln!("{c}: acordes {} (librosa {}), iguales {iguales}, {:.2} s", a.len(), r.len(), t.elapsed().as_secs_f64());
        assert!(a.len().abs_diff(r.len()) <= 1 && iguales as f64 >= 0.9 * r.len() as f64);
        let notas_json = if c == "minueto" { referencia("salidas/notas/minueto/minueto.notas.json") } else { referencia("cancion/salidas/notas/piano/piano.notas.json") };
        let (_, notas) = partituras::leer_notas(&notas_json).unwrap();
        let t = Instant::now();
        let rep = analisis::detectar_repeticiones(&y, &notas, &tempos, None).unwrap();
        let esperado: Vec<partituras::Repeticion> = serde_json::from_value(d["repeticiones"].clone()).unwrap();
        eprintln!("{c}: repeticiones {rep:?} (librosa {esperado:?}) {:.2} s", t.elapsed().as_secs_f64());
        assert_eq!(rep, esperado);
        if c == "cancion" {
            let voz = f32s(&ref_a("cancion-voz.f32"));
            let (_, nv) = partituras::leer_notas(referencia("cancion/salidas/notas/voz/voz.notas.json")).unwrap();
            let tv = partituras::leer_tempos(referencia("cancion/salidas/notas/voz/voz.notas.json")).unwrap();
            let rep = analisis::detectar_repeticiones(&y, &nv, &tv, Some(&voz)).unwrap();
            let esperado: Vec<partituras::Repeticion> = serde_json::from_value(d["repeticiones_voz"].clone()).unwrap();
            eprintln!("{c}: repeticiones con voz {rep:?} (librosa {esperado:?})");
            assert_eq!(rep, esperado);
        }
    }
}
