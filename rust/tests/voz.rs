//! Letras (letras.py) y el proceso de voz (workers/voz.py) contra las salidas de referencia de faster-whisper.
//! Las pruebas con el modelo ejecutan el binario `voz` y se saltan si falta models/whisper/ggml-small.bin.
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Mutex;
use std::time::{Duration, Instant};


use partitura_libre::exportar::Segmento;
use partitura_libre::letras;
use serde_json::Value;

const WER_MAX: f64 = 0.15;
/// faster-whisper en Python, 4 hilos (comentarios de workers/voz.py): segundos de cálculo por minuto de canción.
const PYTHON_S_POR_MIN: f64 = 26.0;
static SERIE: Mutex<()> = Mutex::new(()); // una prueba pesada a la vez: así los tiempos son comparables

fn raiz() -> PathBuf { PathBuf::from(env!("CARGO_MANIFEST_DIR")) }
fn modelo() -> PathBuf { raiz().join("models/whisper/ggml-small.bin") }

// ---- letras: partes puras, valores comprobados con letras.py ----------------------------------------------------------

fn seg(i: Option<f64>, f: Option<f64>, t: &str, d: bool) -> Segmento {
    Segmento { inicio: i, fin: f, texto: t.into(), dudoso: Some(d) }
}

#[test]
fn letras_texto_y_marcas() {
    assert_eq!(letras::marca(75.5), "[01:15.50] ");
    assert_eq!(letras::marca(3725.257), "[62:05.26] ");
    assert_eq!(letras::marca(59.999), "[00:60.00] ");
    let segs = vec![seg(Some(1.0), Some(2.0), "hola", false), seg(Some(75.5), None, "adiós", true), seg(None, None, "sin marca", false)];
    let t = letras::a_texto(&segs, true);
    assert_eq!(t, "[00:01.00] hola\n[01:15.50] ⚠ adiós\nsin marca");
    let vuelta = letras::de_texto(&t, &segs);
    assert_eq!(vuelta, vec![seg(Some(1.0), Some(2.0), "hola", false), seg(Some(75.5), Some(79.5), "adiós", true), seg(None, None, "sin marca", false)]);
    let nuevo = letras::de_texto("[01:02.50] ⚠ nuevo\n\n[1:00:05] otro\nsolo texto\n", &[]);
    assert_eq!(nuevo, vec![seg(Some(62.5), Some(3605.0), "nuevo", true), seg(Some(3605.0), Some(3609.0), "otro", false), seg(None, None, "solo texto", false)]);
}

#[test]
fn letras_relleno_huecos_y_bucles() {
    let r = |t, l| letras::es_relleno(t, l);
    assert_eq!([r("¡Gracias!", -0.5), r("la", -0.1), r("Suscríbete al canal", -0.1), r("hola mundo", -1.3), r("  ¡¡ja!!  ", -0.1), r("hola mundo", -0.5)],
               [false, true, true, true, true, false]);
    assert_eq!(letras::huecos(&[(10.0, 12.0), (2.0, 3.0), (30.0, 31.0)], 60.0), vec![(12.0, 30.0), (31.0, 60.0)]);
    assert!(letras::huecos(&[], 5.0).is_empty());
    assert_eq!(letras::huecos(&[(0.0, 20.0)], 30.0), vec![(20.0, 30.0)]);
    let s = |t: &str, c| (t.to_string(), c);
    assert_eq!(letras::sin_bucles(&[s("¡Presa!", 1.0), s("presa", 1.0), s("Presa!!", 1.0), s("otra", 1.0), s("aaa", 3.0)]),
               [false, false, false, true, false]);
    assert!(letras::es_dudoso(-0.9, 0.0, 0.0) && letras::es_dudoso(-0.1, 0.6, 0.0) && letras::es_dudoso(-0.1, 0.1, 2.5));
    assert!(!letras::es_dudoso(-0.1, 0.1, 1.0));
}

#[test]
fn letras_catalogo() {
    assert_eq!(letras::MODELOS.map(|m| m.nombre), ["tiny", "base", "small", "medium", "large-v3"]);
    for m in &letras::MODELOS {
        assert_eq!(m.sha256.len(), 64, "{}", m.nombre);
        assert!(m.sha256.bytes().all(|b| b.is_ascii_hexdigit()));
        assert_eq!(m.archivo, format!("ggml-{}.bin", m.nombre));
    }
    assert_eq!(letras::IDIOMAS.len(), 22);
    assert!(letras::archivo_modelo("small").ends_with("models/whisper/ggml-small.bin"));
}

/// El fichero descargado es el publicado: su sha256 es el del catálogo.
#[test]
fn letras_modelo_descargado_coincide_con_el_catalogo() {
    use sha2::{Digest, Sha256};
    use std::io::Read;
    let vad = raiz().join("models/whisper").join(letras::VAD.archivo);
    for (ruta, esperado) in [(modelo(), letras::modelo("small").unwrap().sha256), (vad, letras::VAD.sha256)] {
        let Ok(mut f) = std::fs::File::open(&ruta) else { eprintln!("sin {}: se salta", ruta.display()); continue };
        let (mut h, mut buf) = (Sha256::new(), vec![0u8; 1 << 20]);
        loop {
            let n = f.read(&mut buf).unwrap();
            if n == 0 { break; }
            h.update(&buf[..n]);
        }
        let suma: String = h.finalize().iter().map(|b| format!("{b:02x}")).collect();
        assert_eq!(suma, esperado, "{}", ruta.display());
    }
}

// ---- el proceso `voz` -------------------------------------------------------------------------------------------------

fn ordenes(ruta: &str) -> String {
    // las órdenes de referencia llevan rutas absolutas del equipo donde se generaron
    std::fs::read_to_string(raiz().join(ruta)).unwrap()
        .replace("/media/aemon77/dockerjuegos/Partituras/PartituraLibre-rust", raiz().to_str().unwrap())
}

fn jsonl(texto: &str) -> Vec<Value> {
    texto.lines().filter(|l| !l.trim().is_empty()).map(|l| serde_json::from_str(l).unwrap()).collect()
}

fn lanzar(raiz_tmp: &Path, hilos: &str) -> std::process::Child {
    std::fs::create_dir_all(raiz_tmp.join("temp")).unwrap();
    Command::new(env!("CARGO_BIN_EXE_voz")).arg(modelo())
        .env("PARTITURA_LIBRE_RAIZ", raiz_tmp).env("PARTITURA_LIBRE_HILOS", hilos)
        .stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null()).spawn().unwrap()
}

/// Ejecuta las órdenes y devuelve los mensajes y lo que tardó (modelo incluido: es lo que paga quien lo lanza).
fn ejecutar(ordenes: &str) -> (Vec<Value>, Duration) {
    let tmp = tempfile::tempdir().unwrap();
    let ini = Instant::now();
    let mut hijo = lanzar(tmp.path(), "4");
    let mut stdin = hijo.stdin.take().unwrap();
    stdin.write_all(ordenes.as_bytes()).unwrap();
    drop(stdin);
    let mut salida = String::new();
    std::io::Read::read_to_string(&mut hijo.stdout.take().unwrap(), &mut salida).unwrap();
    assert!(hijo.wait().unwrap().success());
    (jsonl(&salida), ini.elapsed())
}

fn normalizar(t: &str) -> Vec<String> {
    t.to_lowercase().chars().map(|c| if c.is_alphanumeric() { c } else { ' ' }).collect::<String>()
        .split_whitespace().map(String::from).collect()
}

/// Tasa de error de palabras: distancia de edición entre palabras / palabras de la referencia.
fn wer(referencia: &str, hipotesis: &str) -> f64 {
    let (r, h) = (normalizar(referencia), normalizar(hipotesis));
    let mut d: Vec<usize> = (0..=h.len()).collect();
    for (i, x) in r.iter().enumerate() {
        let mut previo = d[0];
        d[0] = i + 1;
        for (j, y) in h.iter().enumerate() {
            let antes = d[j + 1];
            d[j + 1] = (d[j + 1] + 1).min(d[j] + 1).min(previo + usize::from(x != y));
            previo = antes;
        }
    }
    d[h.len()] as f64 / r.len().max(1) as f64
}

fn id_de(m: &Value) -> i64 { m["id"].as_i64().unwrap_or(0) }

fn de_orden(msgs: &[Value], id: i64) -> impl Iterator<Item = &Value> { msgs.iter().filter(move |m| id_de(m) == id) }

fn texto_de(msgs: &[Value], id: i64) -> String {
    de_orden(msgs, id).filter(|m| m["t"] == "segmento").map(|m| m["texto"].as_str().unwrap()).collect::<Vec<_>>().join(" ")
}

fn tipo(v: &Value) -> &'static str {
    match v { Value::Null => "null", Value::Bool(_) => "bool", Value::Number(_) => "number", Value::String(_) => "string",
              Value::Array(_) => "array", Value::Object(_) => "object" }
}

/// Orden de los tipos de mensaje de una orden, sin repeticiones seguidas: progreso, idioma, segmento, fin.
fn secuencia(msgs: &[Value], id: i64) -> Vec<String> {
    let mut v: Vec<String> = de_orden(msgs, id).map(|m| m["t"].as_str().unwrap().to_string()).collect();
    v.dedup();
    v
}

/// (a) mismas claves, en el mismo orden y con los mismos tipos que la referencia, y mismos tipos de mensaje.
fn comprobar_protocolo(nombre: &str, mio: &[Value], referencia: &[Value]) {
    assert_eq!(mio[0]["t"], "listo", "{nombre}");
    let forma = |m: &Value| m.as_object().unwrap().iter().map(|(k, v)| (k.clone(), tipo(v))).collect::<Vec<_>>();
    for r in referencia {
        let t = r["t"].as_str().unwrap();
        let Some(m) = mio.iter().find(|m| m["t"] == t) else { panic!("{nombre}: falta un mensaje «{t}»") };
        assert_eq!(forma(m), forma(r), "{nombre}: claves de «{t}»");
    }
    for m in mio {
        let t = m["t"].as_str().unwrap();
        assert!(referencia.iter().any(|r| r["t"] == t), "{nombre}: «{t}» no existe en la referencia");
        if t == "segmento" {
            assert!((0.0..=1.0).contains(&m["v"].as_f64().unwrap()), "{nombre}: v fuera de 0..1");
        }
    }
    let ids: std::collections::BTreeSet<i64> = referencia.iter().map(id_de).filter(|&i| i != 0).collect();
    for id in ids {
        assert_eq!(secuencia(mio, id), secuencia(referencia, id), "{nombre}: orden de mensajes de la orden {id}");
        assert!(de_orden(mio, id).any(|m| m["t"] == "fin" && m.get("parada").is_none()), "{nombre}: la orden {id} no terminó con «fin»");
    }
}

/// (c) idioma detectado igual y (d) segmentos y palabras dentro de la duración.
fn comprobar_idioma_y_tiempos(nombre: &str, mio: &[Value], referencia: &[Value], ordenes: &[Value]) {
    for o in ordenes {
        let id = id_de(o);
        let desfase = o["desfase"].as_f64().unwrap_or(0.0);
        let idioma = |ms: &[Value]| de_orden(ms, id).find(|m| m["t"] == "idioma").cloned().unwrap();
        let (mi, ri) = (idioma(mio), idioma(referencia));
        assert_eq!(mi["idioma"], ri["idioma"], "{nombre}: idioma de la orden {id}");
        let dur = mi["dur"].as_f64().unwrap();
        assert!((dur - ri["dur"].as_f64().unwrap()).abs() < 0.01, "{nombre}: duración de la orden {id}");
        let con_palabras = o["palabras"].as_bool().unwrap_or(false);
        for m in de_orden(mio, id).filter(|m| m["t"] == "segmento") {
            let (a, b) = (m["inicio"].as_f64().unwrap(), m["fin"].as_f64().unwrap());
            assert!(a >= desfase - 0.01 && a <= b && b <= dur + desfase + 0.5, "{nombre}: segmento {a}-{b} fuera de 0-{dur} (+{desfase})");
            let palabras = m["palabras"].as_array().unwrap();
            assert_eq!(!palabras.is_empty(), con_palabras && !m["texto"].as_str().unwrap().is_empty(), "{nombre}: palabras de la orden {id}");
            for p in palabras {
                let (pa, pb) = (p[0].as_f64().unwrap(), p[1].as_f64().unwrap());
                assert!(pa <= pb && pa >= a - 0.02 && pb <= b + 0.02, "{nombre}: palabra {p} fuera del segmento {a}-{b}");
                assert!(p[2].is_string());
            }
        }
    }
}

#[test]
fn voz_hablada_y_cantada_contra_referencia() {
    if !modelo().is_file() { eprintln!("sin {}: se salta", modelo().display()); return; }
    let _g = SERIE.lock().unwrap_or_else(|e| e.into_inner());
    let (texto, referencia) = (ordenes("referencia/salidas/voz/ordenes.jsonl"), jsonl(&std::fs::read_to_string(raiz().join("referencia/salidas/voz/small.jsonl")).unwrap()));
    let (mio, t) = ejecutar(&texto);
    let ords = jsonl(&texto);
    comprobar_protocolo("voz hablada", &mio, &referencia);
    comprobar_idioma_y_tiempos("voz hablada", &mio, &referencia, &ords);
    eprintln!("voz hablada: {} órdenes en {:.1} s (modelo incluido)", ords.len(), t.as_secs_f64());
    for o in &ords {
        let id = id_de(o);
        let w = wer(&texto_de(&referencia, id), &texto_de(&mio, id));
        let cantada = o["cantada"].as_bool().unwrap_or(false);
        eprintln!("  orden {id}{}: WER {:.1} %\n    ref: {}\n    voz: {}", if cantada { " (cantada)" } else { "" }, w * 100.0, texto_de(&referencia, id), texto_de(&mio, id));
        if !cantada {
            assert!(w <= WER_MAX, "orden {id}: WER {:.1} % > {:.0} %", w * 100.0, WER_MAX * 100.0);
        }
    }

    // La canción: el protocolo, el idioma y los tiempos se comprueban; el WER solo se informa.
    let (texto, referencia) = (ordenes("referencia/cancion/salidas/voz-ordenes.jsonl"), jsonl(&std::fs::read_to_string(raiz().join("referencia/cancion/salidas/whisper-small.jsonl")).unwrap()));
    let (mio, t) = ejecutar(&texto);
    comprobar_protocolo("canción", &mio, &referencia);
    comprobar_idioma_y_tiempos("canción", &mio, &referencia, &jsonl(&texto));
    let dur = mio.iter().find(|m| m["t"] == "idioma").unwrap()["dur"].as_f64().unwrap();
    let n = |ms: &[Value]| ms.iter().filter(|m| m["t"] == "segmento").count();
    eprintln!("canción: {:.0} s de audio en {:.1} s ({:.1} s por minuto, modelo incluido; Python con 4 hilos: {PYTHON_S_POR_MIN} s por minuto)",
              dur, t.as_secs_f64(), t.as_secs_f64() / (dur / 60.0));
    eprintln!("canción: {} segmentos (referencia {}), WER {:.1} % (solo informativo)", n(&mio), n(&referencia), wer(&texto_de(&referencia, 1), &texto_de(&mio, 1)) * 100.0);
}

/// El aviso de parada (temp/parar-<pid>) detiene la orden en curso y termina con `fin` + `parada`.
#[test]
fn voz_parada() {
    if !modelo().is_file() { eprintln!("sin {}: se salta", modelo().display()); return; }
    let _g = SERIE.lock().unwrap_or_else(|e| e.into_inner());
    let tmp = tempfile::tempdir().unwrap();
    let mut hijo = lanzar(tmp.path(), "4");
    let mut stdin = hijo.stdin.take().unwrap();
    stdin.write_all(ordenes("referencia/cancion/salidas/voz-ordenes.jsonl").as_bytes()).unwrap();
    let mut lector = BufReader::new(hijo.stdout.take().unwrap());
    let mut linea = String::new();
    let mut fin = None;
    loop {
        linea.clear();
        if lector.read_line(&mut linea).unwrap() == 0 { break; }
        let m: Value = serde_json::from_str(&linea).unwrap();
        match m["t"].as_str().unwrap() {
            "idioma" => {
                std::thread::sleep(Duration::from_secs(2));
                std::fs::write(tmp.path().join("temp").join(format!("parar-{}", hijo.id())), "").unwrap();
            }
            "fin" => { fin = Some(m); break; }
            "error" => panic!("{m}"),
            _ => {}
        }
    }
    let fin = fin.expect("sin «fin»");
    assert_eq!(fin["parada"], true, "{fin}");
    assert!(fin["hasta"].is_number());
    drop(stdin);
    assert!(hijo.wait().unwrap().success());
}

/// Lanza la canción y devuelve (instante de llegada, mensaje) de cada línea; con `parar_al_primero` crea el aviso de
/// parada al llegar el primer segmento.
fn leer_cancion(parar_al_primero: bool) -> Vec<(Instant, Value)> {
    let tmp = tempfile::tempdir().unwrap();
    let mut hijo = lanzar(tmp.path(), "4");
    let mut stdin = hijo.stdin.take().unwrap();
    stdin.write_all(ordenes("referencia/cancion/salidas/voz-ordenes.jsonl").as_bytes()).unwrap();
    let mut lector = BufReader::new(hijo.stdout.take().unwrap());
    let (mut linea, mut msgs) = (String::new(), Vec::new());
    loop {
        linea.clear();
        if lector.read_line(&mut linea).unwrap() == 0 { break; }
        let m: Value = serde_json::from_str(&linea).unwrap();
        let t = m["t"].as_str().unwrap().to_string();
        if t == "segmento" && parar_al_primero && !msgs.iter().any(|(_, m): &(Instant, Value)| m["t"] == "segmento") {
            std::fs::write(tmp.path().join("temp").join(format!("parar-{}", hijo.id())), "").unwrap();
        }
        msgs.push((Instant::now(), m));
        if t == "fin" || t == "error" { break; }
    }
    drop(stdin);
    assert!(hijo.wait().unwrap().success());
    msgs
}

/// Los segmentos salen según se reconocen (no todos juntos al acabar), y si se para tras el primero, `fin` lleva
/// `parada` y `hasta` y se conserva lo ya emitido.
#[test]
fn voz_segmentos_en_directo_y_parada_tras_el_primero() {
    if !modelo().is_file() { eprintln!("sin {}: se salta", modelo().display()); return; }
    let _g = SERIE.lock().unwrap_or_else(|e| e.into_inner());

    let msgs = leer_cancion(false);
    let llegadas: Vec<Instant> = msgs.iter().filter(|(_, m)| m["t"] == "segmento").map(|(t, _)| *t).collect();
    let fin = msgs.last().unwrap();
    assert_eq!(fin.1["t"], "fin", "{}", fin.1);
    assert!(llegadas.len() > 3, "{} segmentos", llegadas.len());
    let (primero, ultimo) = (llegadas[0], *llegadas.last().unwrap());
    eprintln!("segmentos: {} entre {:.1} s y {:.1} s antes del fin", llegadas.len(),
              fin.0.duration_since(primero).as_secs_f64(), fin.0.duration_since(ultimo).as_secs_f64());
    assert!(ultimo.duration_since(primero) > Duration::from_secs(2), "los segmentos llegaron todos juntos");

    let msgs = leer_cancion(true);
    let fin = &msgs.last().unwrap().1;
    assert_eq!(fin["t"], "fin", "{fin}");
    assert_eq!(fin["parada"], true, "{fin}");
    let segs: Vec<&Value> = msgs.iter().map(|(_, m)| m).filter(|m| m["t"] == "segmento").collect();
    assert!(!segs.is_empty(), "no llegó ningún segmento antes de «fin»");
    assert_eq!(fin["hasta"].as_f64().unwrap(), segs.last().unwrap()["fin"].as_f64().unwrap(), "{fin}");
}
