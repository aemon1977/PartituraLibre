//! Worker de notas (src/bin/notas.rs) y de separación (src/bin/separar.rs) frente a las salidas del programa Python:
//! se ejecuta el binario con las órdenes de referencia/salidas/notas y referencia/cancion/salidas/notas (con la carpeta de
//! salida sustituida por una temporal) y se comparan mensajes y .notas.json. Con `--nocapture` imprime las métricas.
//!
//! Mientras `src/salidas.rs` no escriba MIDI y MusicXML, el worker termina con el error «pendiente: …» justo antes de
//! publicar los archivos; entonces se compara lo anterior (mensajes hasta ahí y el `.notas.json.parcial`).
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Mutex;
use std::time::Instant;

use partitura_libre::partituras::{self, Nota};
use serde_json::Value;

static PESADO: Mutex<()> = Mutex::new(()); // una prueba pesada a la vez: así los tiempos son comparables

fn raiz() -> PathBuf { PathBuf::from(env!("CARGO_MANIFEST_DIR")) }
fn referencia(r: &str) -> PathBuf { raiz().join("referencia").join(r) }
fn modelos() -> PathBuf { raiz().join("../PartituraLibre-mejoras/models") }

fn json(ruta: &Path) -> Value { serde_json::from_slice(&std::fs::read(ruta).unwrap()).unwrap() }
fn lineas(ruta: &Path) -> Vec<Value> {
    std::fs::read_to_string(ruta).unwrap().lines().filter(|l| !l.is_empty()).map(|l| serde_json::from_str(l).unwrap()).collect()
}

/// Las rutas de la orden de referencia apuntan a donde se generó: se rehacen sobre esta copia.
fn reubicar(v: &mut Value, carpeta: &Path) {
    match v {
        Value::String(s) => {
            if let Some(i) = s.find("/referencia/") { *s = format!("{}{}", raiz().display(), &s[i..]); }
        }
        Value::Array(a) => a.iter_mut().for_each(|x| reubicar(x, carpeta)),
        Value::Object(m) => {
            for (k, x) in m.iter_mut() {
                if k == "carpeta" { *x = Value::String(carpeta.to_string_lossy().into_owned()); } else { reubicar(x, carpeta); }
            }
        }
        _ => {}
    }
}

fn notas_de(v: &Value) -> Vec<Nota> {
    v.as_array().unwrap().iter().map(|n| std::array::from_fn(|i| n[i].as_f64().unwrap())).collect()
}

/// Empareja cada nota de la referencia con la más cercana, sin usar, del mismo tono y con el inicio a menos de `tol`.
fn emparejar(referencia: &[Nota], obtenidas: &[Nota], tol: f64) -> Vec<Option<usize>> {
    let mut usada = vec![false; obtenidas.len()];
    referencia.iter().map(|r| {
        let mejor = obtenidas.iter().enumerate().filter(|(k, o)| !usada[*k] && o[2] == r[2] && (o[0] - r[0]).abs() <= tol)
            .min_by(|a, b| (a.1[0] - r[0]).abs().total_cmp(&(b.1[0] - r[0]).abs())).map(|(k, _)| k);
        if let Some(k) = mejor { usada[k] = true; }
        mejor
    }).collect()
}

fn f1(referencia: &[Nota], obtenidas: &[Nota], tol: f64) -> f64 {
    let a = emparejar(referencia, obtenidas, tol).iter().flatten().count() as f64;
    let (p, r) = (a / obtenidas.len().max(1) as f64, a / referencia.len().max(1) as f64);
    if p + r > 0.0 { 2.0 * p * r / (p + r) } else { 0.0 }
}

struct Ejecucion { mensajes: Vec<Value>, segundos: f64, carpeta: tempfile::TempDir }

fn ejecutar(orden: &Value, raiz_tmp: &Path, carpeta: tempfile::TempDir) -> Ejecucion {
    let mut o = orden.clone();
    reubicar(&mut o, carpeta.path());
    let t = Instant::now();
    let salida = Command::new(env!("CARGO_BIN_EXE_notas")).arg(o.to_string()).env("PARTITURA_LIBRE_RAIZ", raiz_tmp)
        .stdin(Stdio::null()).stderr(Stdio::inherit()).output().unwrap();
    let mensajes = String::from_utf8(salida.stdout).unwrap().lines().map(|l| serde_json::from_str(l).expect("línea JSON")).collect();
    Ejecucion { mensajes, segundos: t.elapsed().as_secs_f64(), carpeta }
}

/// Raíz temporal con los modelos de GAME y de separación (si no están, las pruebas con ellos se omiten).
fn raiz_temporal() -> Option<tempfile::TempDir> {
    if !modelos().join("canto/encoder.onnx").exists() || !referencia("cancion/entradas/cancion.mp3").exists() {
        eprintln!("faltan los modelos o la canción de referencia: se omite");
        return None;
    }
    let tmp = tempfile::tempdir().unwrap();
    std::os::unix::fs::symlink(modelos(), tmp.path().join("models")).unwrap();
    Some(tmp)
}

fn tipos(ms: &[Value]) -> Vec<String> { ms.iter().map(|m| m["t"].as_str().unwrap().to_string()).collect() }

/// Mensajes de progreso que no dependen de dónde caiga un trozo: su texto debe ser idéntico.
fn fijo(m: &Value) -> bool {
    m["t"] == "progreso" && ["hasta", "GAME"].iter().all(|x| !m["msg"].as_str().unwrap_or("").contains(x))
}

fn comparar_caso(base: &str, caso: &str) {
    let Some(tmp) = raiz_temporal() else { return };
    let _g = PESADO.lock().unwrap_or_else(|e| e.into_inner());
    let dir = referencia(base);
    let orden = json(&dir.join(format!("{caso}.orden.json")));
    let r = lineas(&dir.join(format!("{caso}.jsonl")));
    let e = ejecutar(&orden, tmp.path(), tempfile::tempdir().unwrap());
    let m = &e.mensajes;
    eprintln!("{base}/{caso}: {:.1} s, {} mensajes (referencia {})", e.segundos, m.len(), r.len());

    let ultimo = m.last().expect("el worker no emitió nada");
    let pendiente = ultimo["t"] == "error" && ultimo["msg"].as_str().unwrap().contains("pendiente");
    // 1. secuencia y tipos de mensajes
    let (mio, esperado): (Vec<&Value>, Vec<&Value>) = if pendiente {
        let corte = r.iter().position(|x| x["msg"] == "Creando MusicXML").unwrap_or(r.len());
        (m[..m.len() - 1].iter().collect(), r[..corte].iter().collect())
    } else {
        (m.iter().collect(), r.iter().collect())
    };
    let (mio, esperado): (Vec<Value>, Vec<Value>) = (mio.into_iter().cloned().collect(), esperado.into_iter().cloned().collect());
    let compacta = |ms: &[Value]| { let mut t = tipos(ms); t.dedup(); t };
    assert_eq!(compacta(&mio), compacta(&esperado), "{caso}: secuencia de tipos");
    let textos = |ms: &[Value]| ms.iter().filter(|x| fijo(x)).map(|x| x["msg"].as_str().unwrap().to_string()).collect::<Vec<_>>();
    assert_eq!(textos(&mio), textos(&esperado), "{caso}: mensajes de progreso");
    for x in &mio {
        if x["t"] == "progreso" { assert!((0.0..=1.0).contains(&x["v"].as_f64().unwrap()), "{caso}: v fuera de 0..1"); }
    }
    let fin_r = r.last().unwrap();
    if fin_r["t"] == "error" { // la referencia termina en error: el mismo mensaje
        assert_eq!(ultimo, fin_r, "{caso}: error");
        return;
    }
    let fin = if pendiente { None } else { Some(ultimo) };
    if let Some(fin) = fin {
        let claves = |v: &Value| v.as_object().unwrap().keys().cloned().collect::<Vec<_>>();
        assert_eq!(claves(fin), claves(fin_r), "{caso}: claves de «fin»");
        if let Some(b) = fin_r.get("bpm") { assert!((fin["bpm"].as_f64().unwrap() - b.as_f64().unwrap()).abs() <= 1.0, "{caso}: bpm de «fin»"); }
        for k in ["compases", "cambios_de_tempo", "repeticiones", "con_letra", "ia", "sobre"] {
            if let (Some(a), Some(b)) = (fin.get(k), fin_r.get(k)) { assert_eq!(a, b, "{caso}: «{k}» de «fin»"); }
        }
    }
    if let Some(fin) = fin.filter(|f| f["midi"].is_string()) { // lo publicado se puede volver a leer
        for k in ["midi", "musicxml", "notas"] {
            let f = e.carpeta.path().join(fin[k].as_str().unwrap());
            assert!(std::fs::metadata(&f).is_ok_and(|m| m.len() > 0), "{caso}: falta {}", f.display());
        }
        let leida = partitura_libre::musicxml::importar(e.carpeta.path().join(fin["musicxml"].as_str().unwrap())).unwrap();
        let mid = partitura_libre::musicxml::importar(e.carpeta.path().join(fin["midi"].as_str().unwrap())).unwrap();
        eprintln!("{caso}: el MusicXML se lee de vuelta con {} notas y el MIDI con {} (n = {})", leida.notas.len(), mid.notas.len(), fin["n"]);
        assert!(!leida.notas.is_empty() && !mid.notas.is_empty());
    }
    if caso == "compases" { return comparar_compases(fin.expect("fin"), fin_r); }
    if caso == "instrumental" { return comparar_instrumental(fin.expect("fin"), fin_r); }
    // 2. el .notas.json (si se publicó; si no, el parcial)
    let nombre = orden["nombre"].as_str().unwrap();
    let propio = ["notas.json", "notas.json.parcial"].iter().map(|x| e.carpeta.path().join(format!("{nombre}.{x}"))).find(|p| p.exists());
    let Some(propio) = propio else {
        assert!(pendiente && caso == "importar-mid", "{caso}: no escribió el .notas.json");
        return eprintln!("{caso}: importar espera a src/salidas.rs (leer MIDI/MusicXML)");
    };
    comparar_notas(caso, &propio, &dir.join(caso).join(format!("{}.notas.json", fin_r["notas"].as_str().unwrap().trim_end_matches(".notas.json"))));
}

fn comparar_notas(caso: &str, mio: &Path, referencia: &Path) {
    let (a, r) = (json(mio), json(referencia));
    let (na, nr) = (notas_de(&a["notas"]), notas_de(&r["notas"]));
    let bpm = (a["bpm"].as_f64().unwrap(), r["bpm"].as_f64().unwrap());
    assert!((bpm.0 - bpm.1).abs() <= 1.0, "{caso}: bpm {} frente a {}", bpm.0, bpm.1);
    let f = f1(&nr, &na, 0.05);
    eprintln!("{caso}: bpm {} (ref {}), notas {} (ref {}), F1 {f:.4}", bpm.0, bpm.1, na.len(), nr.len());
    assert!(f >= 0.95, "{caso}: F1 de notas {f}");
    // letra: la sílaba de cada nota de la referencia está en la nota equivalente
    let (la, lr) = (partituras::leer_letra(mio).unwrap(), partituras::leer_letra(referencia).unwrap());
    let con: Vec<usize> = (0..lr.len()).filter(|&i| !lr[i].is_empty()).collect();
    if !con.is_empty() {
        let par = emparejar(&nr, &na, 0.05);
        let bien = con.iter().filter(|&&i| par[i].is_some_and(|k| la.get(k) == Some(&lr[i]))).count();
        eprintln!("{caso}: letra igual en {bien}/{} sílabas", con.len());
        assert!(bien as f64 >= 0.95 * con.len() as f64, "{caso}: letra");
    } else {
        assert!(la.iter().all(|t| t.is_empty()), "{caso}: letra donde no debería haberla");
    }
    // tempos
    let (ta, tr) = (partituras::leer_tempos(mio).unwrap(), partituras::leer_tempos(referencia).unwrap());
    assert_eq!(ta.len(), tr.len(), "{caso}: cambios de tempo");
    for (x, y) in ta.iter().zip(&tr) {
        assert!((x.bpm - y.bpm).abs() <= 1.0 && (x.segundo - y.segundo).abs() <= 0.1, "{caso}: tempo {x:?} frente a {y:?}");
    }
    // acordes: el mismo acorde en el mismo compás
    let compas = |t: f64, tempos: &[partituras::Tempo]| (partituras::negras_en(t, tempos) / 4.0).floor() as i64;
    let (aa, ar) = (partituras::leer_acordes(mio).unwrap(), partituras::leer_acordes(referencia).unwrap());
    let propios: Vec<(i64, i64, String)> = aa.iter().map(|x| (compas(x.0, &ta), x.1, x.2.clone())).collect();
    let bien = ar.iter().filter(|x| propios.contains(&(compas(x.0, &tr), x.1, x.2.clone()))).count();
    eprintln!("{caso}: acordes {} (ref {}), iguales {bien}", aa.len(), ar.len());
    assert!(aa.len().abs_diff(ar.len()) <= 1 + ar.len() / 20 && bien as f64 >= 0.9 * ar.len() as f64, "{caso}: acordes");
    // repeticiones
    let (ra, rr) = (partituras::leer_repeticiones(mio).unwrap(), partituras::leer_repeticiones(referencia).unwrap());
    eprintln!("{caso}: repeticiones {:?} (ref {:?})", ra.as_ref().map(|r| &r.tramos), rr.as_ref().map(|r| &r.tramos));
    assert_eq!(ra.map(|r| r.tramos), rr.map(|r| r.tramos), "{caso}: repeticiones");
    assert_eq!(partituras::leer_piano(mio).unwrap(), partituras::leer_piano(referencia).unwrap(), "{caso}: piano");
    assert_eq!(partituras::leer_instrumental(mio).unwrap().len(), partituras::leer_instrumental(referencia).unwrap().len(), "{caso}: instrumental");
}

fn comparar_compases(fin: &Value, r: &Value) {
    let tempos = |v: &Value| -> Vec<partituras::Tempo> { serde_json::from_value(v["tempos"].clone()).unwrap() };
    let (ta, tr) = (tempos(fin), tempos(r));
    assert_eq!(ta.len(), tr.len());
    for (x, y) in ta.iter().zip(&tr) { assert!((x.bpm - y.bpm).abs() <= 1.0 && (x.segundo - y.segundo).abs() <= 0.05, "{x:?} frente a {y:?}"); }
    let acordes = |v: &Value, t: &[partituras::Tempo]| -> Vec<(i64, i64, String)> {
        let a: Vec<partituras::Acorde> = serde_json::from_value(v["acordes"].clone()).unwrap();
        a.iter().map(|x| ((partituras::negras_en(x.0, t) / 4.0).floor() as i64, x.1, x.2.clone())).collect()
    };
    let (aa, ar) = (acordes(fin, &ta), acordes(r, &tr));
    let bien = ar.iter().filter(|x| aa.contains(x)).count();
    eprintln!("compases: tempos {ta:?}, acordes {} (ref {}), iguales {bien}", aa.len(), ar.len());
    assert!(bien as f64 >= 0.9 * ar.len() as f64);
}

fn comparar_instrumental(fin: &Value, r: &Value) {
    let (na, nr) = (notas_de(&fin["nuevas"]), notas_de(&r["nuevas"]));
    let f = f1(&nr, &na, 0.05);
    eprintln!("instrumental: {} notas (ref {}), F1 {f:.4}", na.len(), nr.len());
    assert!(f >= 0.95);
    let tr = |v: &Value| -> Vec<[f64; 2]> { serde_json::from_value(v["instrumental"].clone()).unwrap() };
    let (ta, tb) = (tr(fin), tr(r));
    assert_eq!(ta.len(), tb.len());
    for (x, y) in ta.iter().zip(&tb) { assert!((x[0] - y[0]).abs() <= 0.1 && (x[1] - y[1]).abs() <= 0.1, "{x:?} frente a {y:?}"); }
}

macro_rules! casos {
    ($($nombre:ident: $base:literal, $caso:literal;)*) => { $(#[test] fn $nombre() { comparar_caso($base, $caso); })* };
}

casos! {
    escala: "salidas/notas", "escala";
    escala_con_nombres: "salidas/notas", "escala-nombres";
    minueto: "salidas/notas", "minueto";
    regenerar_el_minueto: "salidas/notas", "regenerar";
    importar_midi: "salidas/notas", "importar-mid";
    compases_del_minueto_sin_pulso: "salidas/notas", "compases";
    voz_con_palabras: "salidas/notas", "voz-game";
    voz_con_tempo_automatico: "salidas/notas", "voz-game-tempo-auto";
    instrumentales_de_la_voz: "salidas/notas", "instrumental";
    cancion_como_piano: "cancion/salidas/notas", "piano";
    cancion_voz_con_instrumentos: "cancion/salidas/notas", "voz";
    cancion_compases: "cancion/salidas/notas", "compases";
}

#[test]
fn vivo_emite_listo_y_notas_de_cada_segmento() {
    let Some(tmp) = raiz_temporal() else { return };
    let _g = PESADO.lock().unwrap_or_else(|e| e.into_inner());
    let segmento = tmp.path().join("segmento.wav");
    std::fs::copy(referencia("entradas/escala.wav"), &segmento).unwrap();
    let mut hijo = Command::new(env!("CARGO_BIN_EXE_notas")).arg(r#"{"cmd":"vivo"}"#).env("PARTITURA_LIBRE_RAIZ", tmp.path())
        .stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::inherit()).spawn().unwrap();
    let mut entrada = hijo.stdin.take().unwrap();
    writeln!(entrada, "{}", serde_json::json!({"audio": segmento, "desfase": 10.0})).unwrap();
    drop(entrada);
    let ms: Vec<Value> = BufReader::new(hijo.stdout.take().unwrap()).lines().map(|l| serde_json::from_str(&l.unwrap()).unwrap()).collect();
    assert!(hijo.wait().unwrap().success());
    assert_eq!(tipos(&ms), ["listo", "notas"]);
    let n = notas_de(&ms[1]["notas"]);
    let r = notas_de(&json(&referencia("salidas/notas/escala/escala.notas.json"))["notas"]);
    let desplazadas: Vec<Nota> = r.iter().map(|x| [x[0] + 10.0, x[1] + 10.0, x[2], x[3]]).collect();
    eprintln!("vivo: {} notas, F1 {:.3}", n.len(), f1(&desplazadas, &n, 0.05));
    assert!(f1(&desplazadas, &n, 0.05) >= 0.95);
    assert!(!segmento.exists(), "el segmento temporal se borra");
}

// ---- separar ---------------------------------------------------------------------------------------------------------

#[test]
fn separar_sin_argumentos_falla_y_con_padre_inexistente_se_cierra() {
    let s = Command::new(env!("CARGO_BIN_EXE_separar")).output().unwrap();
    assert_eq!(s.status.code(), Some(2));
    // el padre indicado no es este proceso: al medio segundo se da cuenta de que no hay a quién servir y termina
    let tmp = tempfile::tempdir().unwrap();
    let t = Instant::now();
    let s = Command::new(env!("CARGO_BIN_EXE_separar")).args(["/no/existe.wav", "destino.wav", "999999"])
        .env("PARTITURA_LIBRE_RAIZ", tmp.path()).output().unwrap();
    assert!(!s.status.success());
    assert!(t.elapsed().as_secs() < 60);
}

/// `voz` con `separar: true` lanza el binario `separar` (junto a él), aísla la voz y la transcribe. Lento: ignorada por defecto
/// (`cargo test --release -- --ignored voz_con_separacion`).
#[test]
#[ignore]
fn voz_con_separacion() {
    let modelo = raiz().join("models/whisper/ggml-small.bin");
    let Some(tmp) = raiz_temporal() else { return };
    if !modelo.exists() || !modelos().join("separacion/UVR-MDX-NET-Voc_FT.onnx").exists() { return eprintln!("faltan modelos: se omite"); }
    let _g = PESADO.lock().unwrap_or_else(|e| e.into_inner());
    std::fs::create_dir_all(tmp.path().join("temp")).unwrap();
    let guardada = tmp.path().join("voz-aislada.wav");
    let orden = serde_json::json!({"id": 1, "audio": referencia("cancion/entradas/cancion.mp3"), "idioma": "es", "cantada": true,
                                   "palabras": true, "separar": true, "guardar_voz": guardada});
    let t = Instant::now();
    let mut hijo = Command::new(env!("CARGO_BIN_EXE_voz")).arg(&modelo).env("PARTITURA_LIBRE_RAIZ", tmp.path())
        .stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::inherit()).spawn().unwrap();
    let mut entrada = hijo.stdin.take().unwrap();
    writeln!(entrada, "{orden}").unwrap();
    drop(entrada);
    let ms: Vec<Value> = BufReader::new(hijo.stdout.take().unwrap()).lines().map(|l| serde_json::from_str(&l.unwrap()).unwrap()).collect();
    assert!(hijo.wait().unwrap().success());
    eprintln!("voz con separar: {:.0} s, {} mensajes", t.elapsed().as_secs_f64(), ms.len());
    let separando = ms.iter().filter(|m| m["t"] == "progreso" && m["msg"].as_str().unwrap_or("").starts_with("Separando")).count();
    assert!(separando > 2, "debe informar de la separación");
    assert!(ms.iter().all(|m| m["t"] != "error"), "{ms:?}");
    assert!(ms.iter().filter(|m| m["t"] == "segmento").count() > 5, "segmentos de la voz cantada");
    assert_eq!(ms.last().unwrap()["t"], "fin");
    let (a, b) = (std::fs::metadata(&guardada).unwrap().len(), std::fs::metadata(referencia("cancion/salidas/voz.wav")).unwrap().len());
    assert!(a.abs_diff(b) < 1000, "la voz aislada dura lo mismo que la de referencia: {a} frente a {b}");
}
