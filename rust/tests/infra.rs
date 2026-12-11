//! Infraestructura: rutas, config, proyectos, equipo, descargas, tareas, limpieza, actualizar y diagnóstico.
//! Todo corre sobre una raíz temporal (PARTITURA_LIBRE_RAIZ), común a los tests: los que tocan ficheros de la raíz
//! toman `bloqueo()` para no pisarse.
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock};
use std::time::Duration;

use partitura_libre::{actualizar, config, descargas, diagnostico, equipo, limpieza, proyectos, rutas, tareas};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

static RAIZ: OnceLock<tempfile::TempDir> = OnceLock::new();
static CERROJO: Mutex<()> = Mutex::new(());

/// Raíz temporal limpia (data/, config/, temp/ vacíos) y exclusiva mientras dure el guard.
fn bloqueo() -> MutexGuard<'static, ()> {
    let g = CERROJO.lock().unwrap_or_else(|e| e.into_inner());
    let r = RAIZ.get_or_init(|| tempfile::tempdir().unwrap());
    unsafe { std::env::set_var("PARTITURA_LIBRE_RAIZ", r.path()) };
    for c in ["data", "config", "temp", "logs"] {
        let _ = std::fs::remove_dir_all(r.path().join(c));
    }
    rutas::crear_carpetas().unwrap();
    g
}

fn datos(n: &str) -> PathBuf { Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/datos").join(n) }

// ---- rutas ---------------------------------------------------------------------------------------------------------

#[test]
fn rutas_cuelgan_de_la_raiz() {
    let _g = bloqueo();
    let r = rutas::raiz();
    assert_eq!(r, RAIZ.get().unwrap().path());
    for (p, n) in [(rutas::datos(), "data"), (rutas::config(), "config"), (rutas::temp(), "temp"), (rutas::logs(), "logs"),
                   (rutas::modelos(), "models"), (rutas::runtime(), "runtime")] {
        assert_eq!(p, r.join(n));
        assert!(p.is_dir(), "{n}");
    }
    assert_eq!(rutas::proyectos(), r.join("data/proyectos"));
    assert_eq!(rutas::sitio("app"), r.join("runtime/site-app"));
}

#[test]
fn nombres_seguros_como_en_python() {
    // valores obtenidos con rutas.nombre_seguro del programa Python
    for (entrada, esperado) in [("Canción: «la mía»?", "Canción_ «la mía»_"), ("  ..hola.. ", "hola"), ("", "sin-titulo"), ("CON", "sin-titulo-CON"),
                                ("nul.txt", "sin-titulo-nul.txt"), ("a/b\\c", "a_b_c"), ("\x01x", "_x")] {
        assert_eq!(rutas::nombre_seguro(entrada, "sin-titulo"), esperado, "{entrada:?}");
    }
    assert_eq!(rutas::nombre_seguro(&"ñ".repeat(100), "x").chars().count(), 80);
}

#[test]
fn ruta_unica_y_carpeta_unica() {
    let d = tempfile::tempdir().unwrap();
    std::fs::write(d.path().join("a.wav"), "").unwrap();
    std::fs::write(d.path().join("a-2.txt"), "").unwrap();
    assert_eq!(rutas::ruta_unica(d.path(), "a", ".wav", &[]), d.path().join("a-2.wav"));
    assert_eq!(rutas::ruta_unica(d.path(), "a", ".wav", &[".txt"]), d.path().join("a-3.wav"));
    let (c1, c2) = (rutas::carpeta_unica(d.path(), "t").unwrap(), rutas::carpeta_unica(d.path(), "t").unwrap());
    assert_ne!(c1, c2);
    assert!(c1.is_dir() && c2.is_dir() && c2.ends_with("t-2"));
    assert!(rutas::dentro_de(&c1, d.path()) && !rutas::dentro_de(d.path(), &c1) && !rutas::dentro_de(&d.path().join("../x"), d.path()));
}

#[test]
fn entorno_para_hijos_python() {
    let _g = bloqueo();
    let e = rutas::entorno("partituras", true);
    let r = rutas::raiz();
    assert_eq!(e["PYTHONPATH"], format!("{}:{}", r.join("app").display(), r.join("runtime/site-partituras").display()));
    for (k, v) in [("PYTHONNOUSERSITE", "1"), ("PYTHONUTF8", "1"), ("PYTHONUNBUFFERED", "1"), ("PARTITURA_LIBRE_CONJUNTO", "partituras"),
                   ("HF_HUB_OFFLINE", "1"), ("HF_HUB_DISABLE_TELEMETRY", "1")] {
        assert_eq!(e[k], v, "{k}");
    }
    assert_eq!(e["XDG_CONFIG_HOME"], r.join("config/xdg").to_string_lossy());
    assert_eq!(e["TMPDIR"], r.join("temp").to_string_lossy());
    assert!(!rutas::entorno("app", false).get("XDG_DATA_HOME").is_some_and(|v| v.contains("data/xdg")));
}

// ---- config y proyectos --------------------------------------------------------------------------------------------

#[test]
fn config_compatible_con_ajustes_json_de_python() {
    let _g = bloqueo();
    assert_eq!(config::cargar(), config::defecto());
    assert_eq!(config::defecto().len(), 17);
    // fichero tal como lo escribe Python (json.dumps(..., ensure_ascii=False, indent=1)), con una clave desconocida
    let python = "{\n \"microfono\": \"Micrófono ñ\",\n \"externos\": [\n  \"/a\"\n ],\n \"tonalidad\": null,\n \"futura\": {\n  \"x\": 1.5\n }\n}";
    std::fs::write(config::archivo(), python).unwrap();
    let a = config::cargar();
    assert_eq!(a["microfono"], "Micrófono ñ");
    assert_eq!(a["modelo"], "small", "lo que falta sale del valor por defecto");
    assert_eq!(config::externos(&a), ["/a"]);
    config::guardar(&a).unwrap();
    let txt = std::fs::read_to_string(config::archivo()).unwrap();
    assert!(txt.starts_with("{\n \"microfono\": \"Micrófono ñ\",\n \"modelo\": \"small\"") && txt.ends_with("\n \"futura\": {\n  \"x\": 1.5\n }\n}"), "{txt}");
    assert_eq!(config::cargar(), a, "las claves desconocidas se conservan");
    assert!(!rutas::config().join("ajustes.json.parcial").exists());
    std::fs::write(config::archivo(), "{ roto").unwrap();
    assert_eq!(config::cargar(), config::defecto(), "un JSON roto no impide arrancar");
    // mismo texto que Python para estructuras vacías y anidadas
    assert_eq!(config::a_texto(&json!({"a": [], "b": {}, "c": [1, {"d": "é"}]})), "{\n \"a\": [],\n \"b\": {},\n \"c\": [\n  1,\n  {\n   \"d\": \"é\"\n  }\n ]\n}");
}

#[test]
fn proyecto_json_real_se_lee_y_se_reescribe_igual() {
    let _g = bloqueo();
    let original = std::fs::read_to_string(datos("proyecto-ejemplo.json")).unwrap();
    let carpeta = rutas::proyectos().join("Una_de_arroz_v0");
    std::fs::create_dir_all(&carpeta).unwrap();
    std::fs::write(carpeta.join("proyecto.json"), &original).unwrap();
    let f = proyectos::leer(&carpeta).unwrap();
    assert_eq!(f["nombre"], "Una_de_arroz_v0");
    assert_eq!(f["resultados"].as_array().unwrap().len(), 2);
    assert_eq!(f["resultados"][1]["bpm"], 96);
    proyectos::guardar(&carpeta, &f).unwrap();
    assert_eq!(std::fs::read_to_string(carpeta.join("proyecto.json")).unwrap(), original, "byte a byte igual al de Python");
    let l = proyectos::listar();
    assert_eq!(l.len(), 1);
    assert_eq!(l[0].0, carpeta);
}

#[test]
fn proyectos_ciclo_completo() {
    let _g = bloqueo();
    let a = proyectos::crear("Mi toma", "partitura", None).unwrap();
    let b = proyectos::crear("Mi toma", "letra", None).unwrap();
    assert_eq!((a.file_name().unwrap(), b.file_name().unwrap()), ("Mi toma".as_ref(), "Mi toma-2".as_ref()));
    let f = proyectos::leer(&b).unwrap();
    assert_eq!(f["nombre"], "Mi toma-2");
    assert_eq!((f["estado"].clone(), f["incompleta"].clone()), (json!("nuevo"), json!(false)));
    let claves: Vec<&str> = f.keys().map(String::as_str).collect();
    assert_eq!(claves, ["nombre", "tipo", "creado", "audio", "origen", "estado", "incompleta", "avisos", "resultados"], "mismo orden que Python");
    assert_eq!(f["creado"].as_str().unwrap().len(), 19);

    let audio = datos("../../referencia/entradas/escala.wav");
    let copia = proyectos::importar_audio(&a, &audio).unwrap();
    assert_eq!(copia.file_name().unwrap(), "escala.wav");
    let otra = proyectos::importar_audio(&a, &audio).unwrap();
    assert_eq!(otra.file_name().unwrap(), "escala-2.wav");
    let f = proyectos::leer(&a).unwrap();
    assert_eq!((f["audio"].as_str(), f["origen"].as_str(), f["estado"].as_str()), (Some("escala-2.wav"), Some("importado"), Some("grabado")));

    let mut extra = serde_json::Map::new();
    extra.insert("midi".into(), json!("x.mid"));
    let f = proyectos::anotar_resultado(&a, "partitura", extra).unwrap();
    assert_eq!(f["resultados"][0]["tipo"], "partitura");
    assert_eq!(f["resultados"][0]["midi"], "x.mid");

    proyectos::actualizar(&a, [("estado".to_string(), json!("grabando"))]).unwrap();
    assert_eq!(proyectos::marcar_interrumpidos().unwrap(), 1);
    let f = proyectos::leer(&a).unwrap();
    assert_eq!((f["estado"].as_str(), f["incompleta"].as_bool()), (Some("interrumpida"), Some(true)));
    assert_eq!(f["avisos"].as_array().unwrap().len(), 1);

    let n = proyectos::renombrar(&a, "Otro nombre").unwrap();
    assert!(n.is_dir() && !a.exists());
    assert_eq!(proyectos::leer(&n).unwrap()["nombre"], "Otro nombre");
    let dest = tempfile::tempdir().unwrap();
    let e = proyectos::exportar(&n, dest.path()).unwrap();
    assert!(e.join("proyecto.json").is_file() && e.join("escala.wav").is_file());
    assert_eq!(proyectos::listar().len(), 2);
    proyectos::eliminar(&n).unwrap();
    assert!(!n.exists());
    assert!(proyectos::eliminar(dest.path()).is_err(), "solo borra proyectos");
}

#[test]
fn proyecto_fuera_de_la_biblioteca_queda_en_externos() {
    let _g = bloqueo();
    let fuera = tempfile::tempdir().unwrap();
    let p = proyectos::crear("Externo", "letra", Some(fuera.path())).unwrap();
    assert_eq!(config::externos(&config::cargar()), [p.to_string_lossy()]);
    assert_eq!(proyectos::listar().len(), 1);
    let q = proyectos::renombrar(&p, "Externo 2").unwrap();
    assert_eq!(config::externos(&config::cargar()), [q.to_string_lossy()]);
}

// ---- equipo --------------------------------------------------------------------------------------------------------

#[test]
fn equipo_nucleos_memoria_y_modesto() {
    assert!(equipo::nucleos() >= 1);
    assert!(equipo::memoria_gb() > 0.5, "lee /proc/meminfo");
    assert!(equipo::modesto(Some(4), Some(64.0)) && equipo::modesto(Some(16), Some(8.0)));
    assert!(!equipo::modesto(Some(8), Some(16.0)) && !equipo::modesto(Some(8), Some(0.0)));
    let h = equipo::hilos_de_calculo();
    assert!(h >= 1 && h <= equipo::nucleos());
}

#[test]
fn sesion_onnx_con_la_configuracion_de_python() {
    let modelo = Path::new(env!("CARGO_MANIFEST_DIR")).join("../PartituraLibre/runtime/site-partituras/basic_pitch/saved_models/icassp_2022/nmp.onnx");
    if !modelo.exists() {
        eprintln!("sin modelo ONNX de prueba: se omite");
        return;
    }
    let s = equipo::sesion_onnx(&modelo, Some(2)).unwrap();
    assert!(!s.inputs().is_empty() && !s.outputs().is_empty());
}

// ---- descargas -----------------------------------------------------------------------------------------------------

/// Servidor HTTP mínimo: responde a una petición con `cuerpo` y cierra.
fn servidor(cuerpo: Vec<u8>) -> String {
    let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}/f", l.local_addr().unwrap());
    std::thread::spawn(move || {
        while let Ok((mut c, _)) = l.accept() {
            let mut b = [0u8; 2048];
            let _ = c.read(&mut b);
            let _ = c.write_all(format!("HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", cuerpo.len()).as_bytes());
            let _ = c.write_all(&cuerpo);
        }
    });
    url
}

fn sha(b: &[u8]) -> String { Sha256::digest(b).iter().map(|x| format!("{x:02x}")).collect() }

#[test]
fn descarga_con_progreso_y_sha256() {
    let cuerpo: Vec<u8> = (0..1_000_000u32).map(|i| (i % 251) as u8).collect();
    let url = servidor(cuerpo.clone());
    let d = tempfile::tempdir().unwrap();
    let destino = d.path().join("sub/modelo.bin");
    let mut vistos = vec![];
    let mut cb = |h: u64, t: u64| vistos.push((h, t));
    descargas::descargar(&url, &destino, Some(&mut cb), None, Some(&sha(&cuerpo))).unwrap();
    assert_eq!(std::fs::read(&destino).unwrap(), cuerpo);
    assert_eq!(*vistos.last().unwrap(), (1_000_000, 1_000_000));
    assert!(vistos.windows(2).all(|w| w[0].0 < w[1].0) && vistos.len() > 1);
    assert!(!d.path().join("sub/modelo.bin.parcial").exists());

    // suma incorrecta: no queda ni destino nuevo ni parcial
    let malo = d.path().join("malo.bin");
    let e = descargas::descargar(&url, &malo, None, None, Some(&"0".repeat(64))).unwrap_err();
    assert!(matches!(e, descargas::ErrorDescarga::Dañada(_)), "{e}");
    assert!(e.to_string().contains("llegó dañada"));
    assert!(!malo.exists() && !d.path().join("malo.bin.parcial").exists());

    // cancelada antes de empezar
    let cancel = AtomicBool::new(true);
    let e = descargas::descargar(&url, &d.path().join("c.bin"), None, Some(&cancel), None).unwrap_err();
    assert!(matches!(e, descargas::ErrorDescarga::Cancelada));
    assert!(!d.path().join("c.bin.parcial").exists());
    cancel.store(false, Ordering::Relaxed);
}

#[test]
fn leer_json_y_error_de_red() {
    let url = servidor(br#"{"tag_name": "v1.2.3", "n": [1, 2]}"#.to_vec());
    assert_eq!(descargas::leer_json(&url).unwrap()["n"], json!([1, 2]));
    assert!(descargas::leer_json("http://127.0.0.1:1/").is_err());
}

// ---- tareas --------------------------------------------------------------------------------------------------------

type Eventos = Arc<Mutex<Vec<Value>>>;

fn lanzar_sh(script: &str) -> (tareas::Tarea, Eventos, std::sync::mpsc::Receiver<(i32, bool)>) {
    let ev: Eventos = Arc::default();
    let (e2, (tx, rx)) = (ev.clone(), std::sync::mpsc::channel());
    let t = tareas::Tarea::lanzar(Path::new("/bin/sh"), &["-c".into(), script.into()], None,
        Some(Box::new(move |v| e2.lock().unwrap().push(v))), Some(Box::new(move |c, x| tx.send((c, x)).unwrap()))).unwrap();
    (t, ev, rx)
}

#[test]
fn tarea_lee_json_por_linea_e_ignora_basura() {
    let _g = bloqueo();
    let (_t, ev, rx) = lanzar_sh(r#"echo '{"t": "progreso", "p": 0.5}'; echo 'esto no es JSON'; echo '{"t": "fin", "ok": true}'; exit 3"#);
    assert_eq!(rx.recv_timeout(Duration::from_secs(60)).unwrap(), (3, false));
    let ev = ev.lock().unwrap();
    assert_eq!(*ev, [json!({"t": "progreso", "p": 0.5}), json!({"t": "fin", "ok": true})]);
    tareas::cancelar_todas();
}

#[test]
fn tarea_enviar_ordenes_por_la_entrada() {
    let _g = bloqueo();
    let (t, ev, rx) = lanzar_sh(r#"read l; echo "{\"t\": \"eco\", \"l\": $(echo "$l")}""#);
    assert!(t.enviar(&json!({"id": 7})));
    assert_eq!(rx.recv_timeout(Duration::from_secs(60)).unwrap().0, 0);
    assert_eq!(ev.lock().unwrap()[0]["l"], json!({"id": 7}));
    assert!(!t.enviar(&json!({})), "ya terminó");
    assert!(!t.viva() && !t.parar());
}

#[test]
fn tarea_parar_por_fichero_y_cancelar() {
    let _g = bloqueo();
    // el hijo ve el aviso `temp/parar-<pid>` y termina por su cuenta, como los workers Python
    let raiz = rutas::raiz();
    let (t, _ev, rx) = lanzar_sh(&format!("while [ ! -e '{}/temp/parar-'$$ ]; do sleep 0.05; done; echo '{{\"t\": \"parado\"}}'", raiz.display()));
    assert!(t.viva() && t.parar());
    assert!(tareas::aviso_de_parar(Some(t.pid)).exists());
    let (c, cancelada) = rx.recv_timeout(Duration::from_secs(60)).unwrap();
    assert_eq!((c, cancelada), (0, false));
    assert!(!tareas::aviso_de_parar(Some(t.pid)).exists(), "el aviso se borra al terminar");

    let (t, ev, rx) = lanzar_sh("sleep 30");
    t.cancelar();
    let (c, cancelada) = rx.recv_timeout(Duration::from_secs(60)).unwrap();
    assert!(cancelada && c == -15, "código {c}");
    assert!(t.cancelada() && !t.viva() && ev.lock().unwrap().is_empty());

    // un hijo que ignora SIGTERM se mata a los 3 s
    let (t, _ev, rx) = lanzar_sh("trap '' TERM; while true; do sleep 0.1; done");
    std::thread::sleep(Duration::from_millis(300));
    let t0 = std::time::Instant::now();
    t.cancelar();
    let (c, cancelada) = rx.recv_timeout(Duration::from_secs(60)).unwrap();
    assert!(cancelada && c == -9 && t0.elapsed() >= Duration::from_secs(3), "código {c}, {:?}", t0.elapsed());
}

#[test]
fn tarea_emitir_escribe_el_protocolo() {
    let mut b = Vec::new();
    let mut m = serde_json::Map::new();
    m.insert("p".into(), json!(0.25));
    m.insert("texto".into(), json!("canción"));
    tareas::emitir_en(&mut b, "progreso", m).unwrap();
    assert_eq!(String::from_utf8(b).unwrap(), "{\"t\":\"progreso\",\"p\":0.25,\"texto\":\"canción\"}\n");
}

#[test]
fn tarea_habla_con_un_worker_python_de_verdad() {
    // El protocolo es el de la interfaz Python: se lee lo que emite `partitura_libre.workers.emitir` del programa
    // Python y este mismo programa Rust (vivo/parada) lee lo que Python espera.
    let _g = bloqueo();
    let base = Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
    let python = std::fs::read_dir(base.join("PartituraLibre/runtime/python")).ok()
        .and_then(|d| d.flatten().map(|e| e.path().join("bin/python3.11")).find(|p| p.is_file()));
    let app = base.join("PartituraLibre-mejoras/app");
    let (Some(python), true) = (python, app.join("partitura_libre/workers/__init__.py").is_file()) else {
        eprintln!("sin Python portable: se omite");
        return;
    };
    let ev: Eventos = Arc::default();
    let (e2, (tx, rx)) = (ev.clone(), std::sync::mpsc::channel());
    let mut env: std::collections::HashMap<String, String> = std::env::vars().collect();
    env.insert("PYTHONPATH".into(), app.to_string_lossy().into_owned());
    env.insert("PYTHONDONTWRITEBYTECODE".into(), "1".into());
    env.insert("PYTHONUTF8".into(), "1".into());
    let guion = "import os, sys\nfrom partitura_libre import rutas\nfrom partitura_libre.workers import emitir, parada_pedida, aviso_de_parar, vivo\n\
        emitir('progreso', p=0.5, texto='canción')\nprint('esto va al log, no al protocolo')\n\
        emitir('fin', parar=str(aviso_de_parar()), raiz=str(rutas.RAIZ), hijo=os.getpid())";
    let t = tareas::Tarea::lanzar(&python, &["-s".into(), "-c".into(), guion.into()], Some(&env),
        Some(Box::new(move |v| e2.lock().unwrap().push(v))), Some(Box::new(move |c, x| tx.send((c, x)).unwrap()))).unwrap();
    assert_eq!(rx.recv_timeout(Duration::from_secs(60)).unwrap(), (0, false));
    let ev = ev.lock().unwrap();
    assert_eq!(ev.len(), 2, "{ev:?}");
    assert_eq!(ev[0], json!({"t": "progreso", "p": 0.5, "texto": "canción"}));
    // Python calcula `temp/parar-<pid>` bajo SU raíz (la de la copia de app/): la ruta usa el mismo nombre
    assert!(ev[1]["parar"].as_str().unwrap().ends_with(&format!("temp/parar-{}", t.pid)));
    assert_eq!(ev[1]["hijo"], json!(t.pid));
}

#[test]
fn vivo_compara_con_el_padre() {
    assert!(tareas::vivo(std::os::unix::process::parent_id()));
    assert!(!tareas::vivo(std::process::id()));
}

#[test]
fn limpiar_parciales_y_reemplazar() {
    let d = tempfile::tempdir().unwrap();
    std::fs::write(d.path().join("a.mid.parcial"), "x").unwrap();
    std::fs::write(d.path().join("b.mid"), "y").unwrap();
    tareas::reemplazar(&d.path().join("a.mid.parcial"), &d.path().join("a.mid")).unwrap();
    std::fs::write(d.path().join("c.json.parcial"), "x").unwrap();
    tareas::limpiar_parciales(d.path());
    let mut v: Vec<_> = std::fs::read_dir(d.path()).unwrap().map(|e| e.unwrap().file_name().to_string_lossy().into_owned()).collect();
    v.sort();
    assert_eq!(v, ["a.mid", "b.mid"]);
}

// ---- limpieza, actualizar, diagnóstico -----------------------------------------------------------------------------

#[test]
fn limpieza_contenido_temporales_y_salvaguarda() {
    let _g = bloqueo();
    std::fs::write(rutas::temp().join("x.bin"), vec![0u8; 5000]).unwrap();
    std::fs::create_dir_all(rutas::temp().join("sub")).unwrap();
    std::fs::write(rutas::temp().join("sub/y.bin"), vec![0u8; 700]).unwrap();
    assert_eq!(limpieza::tamano(&rutas::temp()), 5700);
    let c = limpieza::contenido();
    assert!(c.iter().any(|(n, d, b)| n == "temp" && *d == "temporales" && *b == 5700), "{c:?}");
    limpieza::vaciar_temporales().unwrap();
    assert!(rutas::temp().is_dir() && limpieza::tamano(&rutas::temp()) == 0);
    // salvaguarda: sin lanzador no es la carpeta del programa; nunca la carpeta personal
    assert!(!limpieza::es_carpeta_del_programa(&rutas::raiz()));
    assert!(limpieza::desinstalar().is_err(), "no borra una carpeta que no reconoce");
    assert!(rutas::raiz().is_dir());
    std::fs::write(rutas::raiz().join("PartituraLibre"), "").unwrap();
    assert!(limpieza::es_carpeta_del_programa(&rutas::raiz()));
    std::fs::remove_file(rutas::raiz().join("PartituraLibre")).unwrap();
    assert!(!limpieza::es_carpeta_del_programa(Path::new("/")) && !limpieza::es_carpeta_del_programa(Path::new("/no/existe")));
    if let Some(h) = std::env::var_os("HOME") {
        assert!(!limpieza::es_carpeta_del_programa(Path::new(&h)));
    }
}

#[test]
fn actualizar_versiones_y_aplicar_deshacer() {
    assert_eq!(actualizar::numero("v1.10.2"), [1, 10, 2]);
    assert!(actualizar::numero("v1.10.0") > actualizar::numero("1.9.9") && actualizar::numero("2") < actualizar::numero("2.0.1"));
    let nombre = format!("PartituraLibre-9.9.9{}", actualizar::SUFIJO);
    let json = json!({"tag_name": "v9.9.9", "body": " notas \n", "html_url": "https://x/y", "assets": [
        {"name": "otro", "browser_download_url": "u0"},
        {"name": nombre, "browser_download_url": "https://x/exe", "digest": "sha256:abc", "size": 5_242_880}]});
    let i = actualizar::info_de(&json);
    assert_eq!((i.version.as_str(), i.nueva, i.notas.as_str(), i.url.as_str(), i.sha256.as_str(), i.mb), ("9.9.9", true, "notas", "https://x/exe", "abc", 5.0));
    let sin_asset = actualizar::info_de(&json!({"tag_name": "v9.9.9", "assets": []}));
    assert!(!sin_asset.nueva && sin_asset.url.is_empty());
    assert!(!actualizar::info_de(&json!({"tag_name": "v0.0.1", "assets": [{"name": format!("PartituraLibre-0.0.1{}", actualizar::SUFIJO)}]})).nueva);

    // aplicar / deshacer sobre un «ejecutable» falso
    let d = tempfile::tempdir().unwrap();
    let (exe, pend) = (d.path().join("PartituraLibre"), d.path().join("pend"));
    std::fs::create_dir_all(&pend).unwrap();
    std::fs::write(&exe, "viejo").unwrap();
    assert_eq!(actualizar::aplicar_en(&exe, &pend).unwrap(), "", "nada pendiente");
    std::fs::create_dir_all(&pend).unwrap();
    std::fs::write(pend.join(&nombre), "nuevo").unwrap();
    assert_eq!(actualizar::aplicar_en(&exe, &pend).unwrap(), "9.9.9");
    assert_eq!(std::fs::read_to_string(&exe).unwrap(), "nuevo");
    assert_eq!(std::fs::read_to_string(d.path().join("PartituraLibre.anterior")).unwrap(), "viejo");
    assert!(!pend.exists());
    use std::os::unix::fs::PermissionsExt;
    assert_eq!(std::fs::metadata(&exe).unwrap().permissions().mode() & 0o111, 0o111);
    assert!(actualizar::deshacer_en(&exe).unwrap());
    assert_eq!(std::fs::read_to_string(&exe).unwrap(), "viejo");
    assert!(!actualizar::deshacer_en(&exe).unwrap());
}

#[test]
fn diagnostico_informe_y_guardado() {
    let _g = bloqueo();
    let r = diagnostico::comprobar(false);
    assert_eq!(r[0].0, "Sistema");
    assert!(r.iter().any(|(n, e, _)| n == "Espacio libre" && *e != diagnostico::ERROR));
    assert!(!r.iter().any(|(n, e, _)| n.starts_with("Escritura en") && *e == diagnostico::ERROR), "{r:?}");
    assert!(r.iter().all(|(_, _, d)| !d.contains(&*rutas::raiz().to_string_lossy())), "el informe no lleva la ruta de la carpeta");
    let txt = diagnostico::informe(&r);
    assert!(txt.lines().all(|l| l.starts_with('[')) && txt.ends_with('\n'));
    let p = diagnostico::guardar(&r).unwrap();
    assert_eq!(std::fs::read_to_string(p).unwrap(), txt);
}
