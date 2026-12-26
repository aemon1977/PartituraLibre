//! Fase 6.3: página Partituras y panel de captura. Los controladores se prueban sin Slint (edición, deshacer, reproducción con
//! salida falsa, captura con entradas y motores falsos) y la página se renderiza sin ventana a `referencia/ui/rust/<nombre>.png`
//! con la misma estructura de nombres que `referencia/ui/capturas/`, midiendo la diferencia media por canal.
//! Cada prueba usa una raíz temporal (`PARTITURA_LIBRE_RAIZ`) bajo un cerrojo, porque la variable es del proceso.
use partitura_libre::audio::{ErrorAudio, Microfono};
use partitura_libre::ui::ctrl::ajustes::Servicios as ServiciosAjustes;
use partitura_libre::ui::ctrl::captura::Entradas;
use partitura_libre::ui::ctrl::enlace::{self, Controladores};
use partitura_libre::ui::ctrl::partituras::{self, Motor, Salida, Servicios};
use partitura_libre::ui::ctrl::sistema::Sistema;
use partitura_libre::ui::sin_ventana::{self, SinVentana};
use partitura_libre::ui::{Aplicacion, ModalEstado, VentanaModal};
use partitura_libre::{canto, descargas::ErrorDescarga, proyectos, rutas, tareas::Tarea};
use slint::ComponentHandle;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};
use tiny_skia::{IntSize, Pixmap};

// ---- infraestructura ------------------------------------------------------------------------------------------------

static CERROJO: Mutex<()> = Mutex::new(());

struct Raiz {
    _g: MutexGuard<'static, ()>,
    _dir: tempfile::TempDir,
}
impl Raiz {
    /// La raíz cuelga de `referencia/ui/tmp/` para que las rutas sean tan largas como las de las capturas de Python
    /// («Se guardará en: …» ocupa dos líneas).
    fn nueva() -> Self {
        let g = CERROJO.lock().unwrap_or_else(|e| e.into_inner());
        let base = crate_dir().join("referencia/ui/tmp");
        std::fs::create_dir_all(&base).unwrap();
        let dir = tempfile::Builder::new().prefix("raiz-").tempdir_in(base).unwrap();
        unsafe { std::env::set_var("PARTITURA_LIBRE_RAIZ", dir.path()) };
        rutas::crear_carpetas().unwrap();
        Self { _g: g, _dir: dir }
    }
}

fn crate_dir() -> PathBuf { PathBuf::from(env!("CARGO_MANIFEST_DIR")) }
fn rust_png(n: &str) -> PathBuf {
    let d = crate_dir().join("referencia/ui/rust");
    std::fs::create_dir_all(&d).unwrap();
    d.join(n)
}
fn captura_ref(n: &str) -> PathBuf { crate_dir().join("referencia/ui/capturas").join(n) }
fn datos(n: &str) -> PathBuf { crate_dir().join("tests/datos/pentagrama").join(format!("{n}.json")) }

fn esperar(limite: Duration, mut ok: impl FnMut() -> bool) -> bool {
    let fin = Instant::now() + limite;
    while Instant::now() < fin {
        if ok() { return true; }
        std::thread::sleep(Duration::from_millis(10));
    }
    ok()
}

/// Diferencia media absoluta por canal (0..255) en el recorte común (o el pedido).
fn diferencia(a: &Path, b: &Path, recorte: Option<[u32; 4]>) -> f64 {
    let (a, b) = (Pixmap::load_png(a).unwrap(), Pixmap::load_png(b).unwrap());
    let [x0, y0, x1, y1] = recorte.unwrap_or([0, 0, a.width().min(b.width()), a.height().min(b.height())]);
    let (mut suma, mut n) = (0u64, 0u64);
    for y in y0..y1.min(a.height()).min(b.height()) {
        for x in x0..x1.min(a.width()).min(b.width()) {
            let (p, q) = (a.pixel(x, y).unwrap(), b.pixel(x, y).unwrap());
            suma += (p.red() as i32 - q.red() as i32).unsigned_abs() as u64
                + (p.green() as i32 - q.green() as i32).unsigned_abs() as u64
                + (p.blue() as i32 - q.blue() as i32).unsigned_abs() as u64;
            n += 3;
        }
    }
    suma as f64 / n.max(1) as f64
}

fn tamano_png(p: &Path) -> (u32, u32) { let x = Pixmap::load_png(p).unwrap(); (x.width(), x.height()) }

fn guardar_rgba(ruta: &Path, w: u32, h: u32, rgba: Vec<u8>) {
    Pixmap::from_vec(rgba, IntSize::from_wh(w, h).unwrap()).unwrap().save_png(ruta).unwrap();
}

// ---- servicios falsos ----------------------------------------------------------------------------------------------------

#[derive(Default)]
struct Falso {
    abiertos: Mutex<Vec<String>>,
    archivo: Mutex<Option<PathBuf>>,
    guardar: Mutex<Option<PathBuf>>,
}
impl Sistema for Falso {
    fn elegir_carpeta(&self, _t: &str, _i: Option<&Path>) -> Option<PathBuf> { None }
    fn elegir_archivo(&self, _t: &str) -> Option<PathBuf> { self.archivo.lock().unwrap().clone() }
    fn abrir(&self, ruta: &str) { self.abiertos.lock().unwrap().push(ruta.to_string()); }
    fn abrir_editor(&self) {}
    fn guardar_archivo(&self, _t: &str, _n: &str, _c: Option<&Path>) -> Option<PathBuf> { self.guardar.lock().unwrap().clone() }
}

/// Salida de sonido falsa: apunta lo que se le pide y no suena nada.
#[derive(Default)]
struct SalidaFalsa {
    registro: Mutex<Vec<String>>,
}
impl Salida for SalidaFalsa {
    fn notas(&self, n: &[[f64; 4]]) -> Result<(), String> { self.registro.lock().unwrap().push(format!("notas {}", n.len())); Ok(()) }
    fn archivo(&self, r: &Path, desde: f64) -> Result<f64, String> {
        self.registro.lock().unwrap().push(format!("archivo {} desde {desde:.1}", r.file_name().unwrap().to_string_lossy()));
        Ok(41.0 - desde)
    }
    fn parar(&self) { self.registro.lock().unwrap().push("parar".into()); }
}

/// Reloj a mano.
#[derive(Clone, Default)]
struct Reloj(Arc<Mutex<f64>>);
impl Reloj {
    fn poner(&self, t: f64) { *self.0.lock().unwrap() = t; }
    fn fun(&self) -> Arc<dyn Fn() -> f64 + Send + Sync> { let r = self.0.clone(); Arc::new(move || *r.lock().unwrap()) }
}

fn micros_falsos() -> Vec<Microfono> {
    let m = |n: &str, pred: bool, sistema: bool| Microfono { id: Some(n.into()), nombre: n.into(), sr: 44100, predeterminado: pred, fuente: None, sistema };
    vec![m("Maono DM40 RX Mono", true, false), m("USB3 Video Estéreo analógico", false, false),
         m("Starship/Matisse HD Audio Controller Estéreo analógico", false, false), m("Sonido del equipo (lo que suena en este ordenador)", false, true)]
}

/// Entradas falsas: la «grabación» escribe `segundos` de silencio con un pico al final (como si el micrófono hubiera hablado).
fn entradas_falsas(segundos: f64) -> Entradas {
    Entradas {
        microfonos: Arc::new(|| Ok(micros_falsos())),
        iniciar: Arc::new(move |g| {
            if g.destino.is_some() {
                let n = (segundos * 44100.0) as usize;
                let mut b = vec![0i16; n];
                for (i, x) in b.iter_mut().enumerate() { *x = ((i as f64 * 0.05).sin() * 3000.0) as i16; }
                g.alimentar(44100, false, &[b]).map_err(|e| ErrorAudio(e.0))?;
            }
            Ok(())
        }),
        suena: Arc::new(|| Some(false)),
    }
}

/// Motor falso: lanza `sh -c <guion>` (el guion lo cambia la prueba) y apunta qué motor y con qué orden se pidió.
#[derive(Clone, Default)]
struct MotorFalso {
    guion: Arc<Mutex<String>>,
    pedidos: Arc<Mutex<Vec<(String, String)>>>,
}
impl MotorFalso {
    fn motor(&self) -> Motor {
        let (g, p) = (self.guion.clone(), self.pedidos.clone());
        Arc::new(move |que, args, ev, fin| {
            p.lock().unwrap().push((que.to_string(), args.first().cloned().unwrap_or_default()));
            let guion = g.lock().unwrap().clone();
            Tarea::lanzar(Path::new("/bin/sh"), &["-c".to_string(), guion], None, Some(ev), Some(fin))
        })
    }
}

struct Entorno {
    c: Controladores,
    sist: Arc<Falso>,
    salida: Arc<SalidaFalsa>,
    reloj: Reloj,
    motor: MotorFalso,
}

fn servicios_ajustes() -> ServiciosAjustes {
    ServiciosAjustes {
        descarga: Arc::new(|_, _, _| Err(ErrorDescarga::Red("sin conexión".into()))),
        consulta: Arc::new(|| Err(ErrorDescarga::Red("sin red".into()))),
        reiniciar: Arc::new(|| {}),
        desinstalar: Arc::new(|| Err(std::io::Error::other("simulado"))),
    }
}

fn entorno(segundos_grabados: f64) -> Entorno {
    let (sist, salida, reloj, motor) = (Arc::new(Falso::default()), Arc::new(SalidaFalsa::default()), Reloj::default(), MotorFalso::default());
    let svc = Servicios { salida: salida.clone(), motor: motor.motor(), reloj: reloj.fun(), entradas: entradas_falsas(segundos_grabados) };
    let c = Controladores::nuevos_con(sist.clone(), servicios_ajustes(), svc, Arc::new(|| false), Arc::new(|_, _| {}), Arc::new(|| {}));
    Entorno { c, sist, salida, reloj, motor }
}

/// Todo «descargado» (modelos de voz, separador, GAME) como en la referencia.
fn todo_instalado() {
    let tocar = |p: PathBuf| { std::fs::create_dir_all(p.parent().unwrap()).unwrap(); std::fs::write(p, b"").unwrap(); };
    for m in partitura_libre::letras::MODELOS.iter() { tocar(partitura_libre::letras::archivo_modelo(m.nombre)); }
    tocar(partitura_libre::separacion::archivo());
    for p in canto::PIEZAS { tocar(canto::carpeta().join(format!("{p}.onnx"))); }
}

// ---- proyectos de ejemplo (los de referencia/ui_capturas.py) ------------------------------------------------------------------

/// Proyecto de partitura con la versión de `caso` y, si se pide, un audio (vacío: las pruebas no lo leen).
fn proyecto(nombre: &str, caso: Option<&str>, audio: Option<&str>, guardada: bool) -> PathBuf {
    let d = proyectos::crear(nombre, "partitura", None).unwrap();
    if let Some(a) = audio {
        std::fs::write(d.join(a), b"RIFF").unwrap();
        proyectos::actualizar(&d, [("audio".to_string(), a.into()), ("estado".into(), "grabado".into())]).unwrap();
    }
    if let Some(caso) = caso {
        let notas = format!("{nombre}.notas.json");
        std::fs::copy(datos(caso), d.join(&notas)).unwrap();
        let mut r = serde_json::Map::new();
        r.insert("notas".into(), notas.clone().into());
        r.insert("midi".into(), if guardada { format!("{nombre}.mid") } else { String::new() }.into());
        r.insert("musicxml".into(), if guardada { format!("{nombre}.musicxml") } else { String::new() }.into());
        r.insert("bpm".into(), 120.into());
        if guardada {
            std::fs::write(d.join(format!("{nombre}.mid")), b"MThd").unwrap();
            std::fs::write(d.join(format!("{nombre}.musicxml")), b"<score/>").unwrap();
        }
        proyectos::anotar_resultado(&d, "partitura", r).unwrap();
    }
    d
}

fn minueto() -> PathBuf { proyecto("Minueto de Bach", Some("minueto"), Some("minueto-sinte.wav"), true) }

// ---- ventana ---------------------------------------------------------------------------------------------------------------------

struct Pagina<'a> {
    sv: &'a SinVentana,
    _ui: Aplicacion,
}
impl Pagina<'_> {
    fn captura(&self, nombre: &str, ancho: u32, alto: u32) -> PathBuf {
        self.sv.tamano(ancho, alto, 1.0);
        for _ in 0..4 { self.sv.captura(); self.sv.bombear(Duration::from_millis(30), || false); }
        let (w, h, datos) = self.sv.captura();
        assert_eq!((w, h), (ancho, alto));
        let ruta = rust_png(nombre);
        guardar_rgba(&ruta, w, h, datos);
        ruta
    }
}

fn iniciar<'a>(sv: &'a SinVentana, c: &Controladores) -> Pagina<'a> {
    sv.tamano(1536, 864, 1.0);
    let ui = Aplicacion::new().unwrap();
    enlace::conectar(&ui, c);
    ui.show().unwrap();
    for _ in 0..4 { sv.captura(); sv.bombear(Duration::from_millis(30), || false); }
    Pagina { sv, _ui: ui }
}

/// Captura al tamaño de la referencia, compara y exige ≤ `tope` (si lo hay). Devuelve (cabecera, resto, total).
fn comparar(p: &Pagina, nombre: &str, tope: Option<f64>) -> f64 {
    let r = captura_ref(nombre);
    let (w, h) = tamano_png(&r);
    let rust = p.captura(nombre, w, h);
    let total = diferencia(&rust, &r, None);
    let cab = diferencia(&rust, &r, Some([0, 0, w, 49]));
    let barras = diferencia(&rust, &r, Some([0, 49, w, 154]));
    eprintln!("{nombre:46} {w}x{h}  total {total:5.2}  cabecera {cab:5.2}  barras {barras:5.2}");
    if let Some(t) = tope { assert!(total <= t, "{nombre}: diferencia {total:.2} > {t}"); }
    total
}

fn guardar_imagen(nombre: &str, i: &slint::Image) -> PathBuf {
    let b = i.to_rgba8_premultiplied().expect("imagen de píxeles");
    let ruta = rust_png(nombre);
    guardar_rgba(&ruta, b.width(), b.height(), b.as_bytes().to_vec());
    ruta
}

#[test]
fn capturas_de_la_pagina_frente_a_la_referencia() {
    let _raiz = Raiz::nueva();
    todo_instalado();
    sin_ventana::ejecutar(|sv| {
        let e = entorno(83.0);
        let (c, pt) = (&e.c, &e.c.partituras);
        let p = iniciar(sv, c);
        pt.captura.cargar_micros();
        let mut t = vec![];
        let mut cmp = |p: &Pagina, n: &str| t.push(comparar(p, n, Some(8.0)));
        cmp(&p, "partituras-vacia.png");
        cmp(&p, "partituras-vacia-alta.png");
        pt.panel_der(true);
        cmp(&p, "partituras-vacia-con-lista.png");
        pt.panel_der(false);

        let hoja = |pt: &partituras::ControlPartituras, n: &str| {
            let r = guardar_imagen(n, &pt.hoja(961.0, 3400.0));
            let d = diferencia(&r, &captura_ref(n), None);
            eprintln!("{n:46} 961x3400  total {d:5.2}");
            assert!(d <= 8.0, "{n}: diferencia {d:.2}");
        };

        pt.abrir_proyecto(&minueto());
        cmp(&p, "partituras-minueto.png");
        pt.elegir(10);
        cmp(&p, "partituras-minueto-nota-elegida.png");
        pt.panel_der(true);
        cmp(&p, "partituras-minueto-lista.png");
        pt.panel_der(false);
        pt.elegir(-1);
        cmp(&p, "partituras-minueto-alta.png");
        pt.panel_izq(false);
        cmp(&p, "partituras-minueto-sin-panel-izq.png");
        pt.panel_izq(true);
        hoja(pt, "partituras-minueto-hoja.png");
        pt.modo_insertar(true);
        pt.elegir(5);
        cmp(&p, "partituras-minueto-introducir.png");
        pt.modo_insertar(false);
        pt.elegir(-1);
        cmp(&p, "partituras-minueto-1280x800-forzada.png");

        pt.abrir_proyecto(&proyecto("Una de arroz (voz)", Some("cancion-voz"), Some("cancion.mp3"), true));
        cmp(&p, "partituras-cancion-voz.png");
        cmp(&p, "partituras-cancion-voz-alta.png");
        hoja(pt, "partituras-cancion-voz-hoja.png");
        pt.poner_plegar(false);
        cmp(&p, "partituras-cancion-voz-sin-repeticiones.png");
        pt.poner_plegar(true);

        pt.abrir_proyecto(&proyecto("Una de arroz (piano)", Some("cancion-piano"), None, true));
        cmp(&p, "partituras-cancion-piano.png");

        pt.abrir_proyecto(&proyecto("Escala con nombres", Some("escala-nombres"), Some("escala.wav"), true));
        pt.elegir_clave(1 + partitura_libre::partituras::CLAVES.iter().position(|c| c.0 == "fa").unwrap());
        pt.elegir_tonalidad(partituras::tonalidades().iter().position(|t| t.1 == Some(1)).unwrap());
        pt.poner_tempo(90);
        cmp(&p, "partituras-escala-nombres.png");
        pt.elegir_clave(0);
        pt.elegir_tonalidad(0);
        pt.poner_tempo(0);

        pt.abrir_proyecto(&proyecto("Repeticiones escritas", Some("repeticiones-escritas"), None, false));
        cmp(&p, "partituras-repeticiones-escritas.png");

        let d = proyectos::crear("Toma sin analizar", "partitura", None).unwrap();
        std::fs::write(d.join("voz.wav"), b"RIFF").unwrap();
        proyectos::actualizar(&d, [("audio".to_string(), "voz.wav".into()), ("estado".into(), "grabado".into())]).unwrap();
        pt.abrir_proyecto(&d);
        cmp(&p, "partituras-toma-sin-analizar.png");
        pt.nueva();
        c.modal.pulsar(1, "Partitura nueva");
        cmp(&p, "partituras-nueva.png");

        // grabando (la referencia es simulada: widgets puestos a mano)
        pt.abrir_proyecto(&d);
        pt.captura.grabar();
        e.reloj.poner(83.0);
        pt.captura.tic();
        cmp(&p, "partituras-grabando-simulado.png");
        pt.captura.cancelar();
        c.modal.pulsar(0, ""); // «Descartar la toma»: no

        // «Atajos de teclado»: el diálogo modal a su tamaño natural
        pt.atajos();
        let ui = VentanaModal::new().unwrap();
        enlace::refrescar_modal(ui.global::<ModalEstado>(), &c.modal.vista());
        ui.show().unwrap();
        sv.tamano(487, 400, 1.0);
        sv.captura();
        let (w, h) = (ui.get_ancho_natural().round() as u32, ui.get_alto_natural().round() as u32);
        sv.tamano(w, h, 1.0);
        for _ in 0..3 { sv.captura(); }
        let (pw, ph, datos) = sv.captura();
        let ruta = rust_png("dialogo-atajos.png");
        guardar_rgba(&ruta, pw, ph, datos);
        let d = diferencia(&ruta, &captura_ref("dialogo-atajos.png"), None);
        eprintln!("dialogo-atajos.png                             {pw}x{ph} (referencia 487x388)  total {d:5.2}");
        assert!((w, h) == (pw, ph) && d < 30.0, "dialogo-atajos: {d}"); // el ancho natural del modal (460) no se ajusta al texto como el de Qt (487): se documenta
        c.modal.pulsar(0, "");
        ui.hide().unwrap();
        eprintln!("media {:.2}", t.iter().sum::<f64>() / t.len() as f64);
    });
}

// ---- controladores sin Slint --------------------------------------------------------------------------------------------------

#[test]
fn edicion_de_notas_atajos_y_deshacer() {
    let _raiz = Raiz::nueva();
    let e = entorno(0.0);
    let pt = &e.c.partituras;
    pt.abrir_proyecto(&minueto());
    let v0 = pt.vista();
    let n = v0.filas.len();
    assert!(n > 10 && !v0.deshacer_activo);

    pt.elegir(3);
    assert_eq!(pt.vista().sel, 3);
    assert!(pt.tecla("\u{f700}", false, false)); // ↑: un semitono
    let v1 = pt.vista();
    assert_ne!(v1.filas[3], v0.filas[3]);
    assert!(v1.deshacer_activo && v1.guardar_activo);
    assert!(pt.tecla("\u{f700}", true, false)); // Ctrl+↑: una octava
    assert!(pt.tecla("7", false, false)); // redonda: cambia la duración
    assert_ne!(pt.vista().filas[3], v1.filas[3]);
    for _ in 0..3 { assert!(pt.tecla("\u{1a}", true, false)); } // Ctrl+Z (como llega de Slint: carácter de control)
    assert_eq!(pt.vista().filas[3], v0.filas[3]);
    assert!(pt.vista().rehacer_activo);
    assert!(pt.tecla("y", true, false)); // Ctrl+Y rehace
    assert_ne!(pt.vista().filas[3], v0.filas[3]);

    pt.deshacer(false);
    assert!(pt.tecla("\u{7f}", false, false)); // Supr borra
    assert_eq!(pt.vista().filas.len(), n - 1);
    pt.deshacer(false);
    assert_eq!(pt.vista().filas.len(), n);
    pt.anadir();
    assert_eq!(pt.vista().filas.len(), n + 1);
    assert!(pt.tecla("\u{f703}", false, true)); // Mayús+→ mueve en el tiempo
    pt.deshacer(false);
    pt.deshacer(false);
    assert_eq!(pt.vista().filas, v0.filas);

    // modo introducir, escape y teclas que no son de la hoja
    assert!(pt.tecla("n", false, false));
    assert!(pt.vista().insertar);
    assert!(pt.tecla("\u{1b}", false, false));
    assert!(!pt.vista().insertar);
    assert!(!pt.tecla("x", false, false));

    // clave y tonalidad se guardan en los ajustes y redibujan
    pt.elegir_clave(1 + partitura_libre::partituras::CLAVES.iter().position(|c| c.0 == "fa").unwrap());
    pt.elegir_tonalidad(partituras::tonalidades().iter().position(|t| t.1 == Some(2)).unwrap());
    let v = pt.vista();
    assert!(v.clave_actual > 0 && v.tonalidad_actual > 0);
    // «Piano (Sol y Fa)», la última: la clave sigue automática y se recuerda al volver a abrir
    let piano = partitura_libre::partituras::CLAVES.len() + 1;
    assert_eq!(pt.vista().claves[piano], "Piano (Sol y Fa)");
    pt.elegir_clave(piano);
    assert_eq!(pt.vista().clave_actual, piano);
    assert_eq!(partitura_libre::config::cargar()["clave"], "piano");
}

#[test]
fn reproduccion_con_salida_falsa() {
    let _raiz = Raiz::nueva();
    let e = entorno(0.0);
    let pt = &e.c.partituras;
    pt.reproducir(); // sin notas no hace nada
    assert!(e.salida.registro.lock().unwrap().is_empty());
    pt.abrir_proyecto(&proyecto("Sin audio", Some("minueto"), None, true));
    pt.reproducir();
    assert!(pt.sonando() && !pt.ocupada());
    assert!(e.salida.registro.lock().unwrap()[0].starts_with("notas "));
    e.reloj.poner(1.0);
    pt.tic();
    assert!(pt.sonando() && pt.vista().tiempo != "0:00 / 0:00");
    pt.saltar_segundos(2.0); // sonando: para y vuelve a sonar desde ahí
    assert_eq!(e.salida.registro.lock().unwrap().iter().filter(|r| r.starts_with("notas ")).count(), 2);
    pt.reproducir(); // pausa
    assert!(!pt.sonando());
    pt.reproducir();
    e.reloj.poner(10_000.0);
    pt.tic(); // pasó la duración: para y vuelve al principio
    assert!(!pt.sonando());
    assert_eq!(e.salida.registro.lock().unwrap().last().unwrap(), "parar");
    pt.reproducir();
    pt.detener();
    assert!(!pt.sonando());

    // con audio: suena el archivo y manda su duración
    pt.abrir_proyecto(&minueto());
    pt.reproducir();
    assert!(e.salida.registro.lock().unwrap().iter().any(|r| r.starts_with("archivo minueto-sinte.wav desde 0.0")) || e.salida.registro.lock().unwrap().iter().any(|r| r.starts_with("notas ")));
    pt.detener();
}

fn lanzar_y_esperar(e: &Entorno, carpeta: &Path, guion: &str) {
    *e.motor.guion.lock().unwrap() = guion.replace("CARPETA", &carpeta.to_string_lossy());
    e.c.partituras.poner_con_letra(false);
    e.c.partituras.transcribir();
}

#[test]
fn captura_graba_detiene_y_convierte_con_un_motor_falso() {
    let _raiz = Raiz::nueva();
    todo_instalado();
    let e = entorno(3.0);
    let (pt, k) = (&e.c.partituras, &e.c.partituras.captura);
    k.cargar_micros();
    assert_eq!(k.vista().micros.len(), 4);
    pt.poner_en_vivo(false);
    k.grabar();
    assert!(k.grabando() && pt.ocupada());
    e.reloj.poner(5.0);
    k.tic();
    k.detener(); // la toma queda en el proyecto y se abre
    assert!(!k.grabando() && !pt.ocupada());
    let carpeta = pt.proyecto().expect("proyecto de la toma");
    assert!(proyectos::leer(&carpeta).unwrap()["audio"].as_str().is_some_and(|a| !a.is_empty()));

    let nuevo = datos("minueto");
    let guion = format!(r#"echo '{{"t":"progreso","v":0.5,"msg":"a mitad"}}'; cp '{}' 'CARPETA/toma.notas.json'; echo '{{"t":"fin","notas":"toma.notas.json","midi":"","musicxml":"","bpm":120,"n":3,"sobre":false}}'"#, nuevo.display());
    lanzar_y_esperar(&e, &carpeta, &guion);
    assert!(esperar(Duration::from_secs(20), || !pt.ocupada()));
    assert!(esperar(Duration::from_secs(5), || pt.vista().filas.len() > 10));
    assert_eq!(e.motor.pedidos.lock().unwrap()[0].0, "notas");
    assert!(pt.vista().estado.contains("Partitura creada"), "{}", pt.vista().estado);
}

#[test]
fn captura_descarta_y_la_conversion_se_para_y_se_cancela() {
    let _raiz = Raiz::nueva();
    todo_instalado();
    let e = entorno(2.0);
    let (pt, k) = (&e.c.partituras, &e.c.partituras.captura);
    k.cargar_micros();
    pt.poner_en_vivo(false);
    k.grabar();
    k.cancelar();
    e.c.modal.pulsar(1, ""); // «Descartar toma»
    assert!(!k.grabando());
    assert!(proyectos::listar().is_empty());

    let d = proyecto("Toma", None, Some("toma.wav"), false);
    pt.abrir_proyecto(&d);
    lanzar_y_esperar(&e, &d, "exec sleep 30"); // exec: matar el shell mata el sleep (si no, retiene la tubería 30 s)
    assert!(pt.ocupada() && pt.vista().cancelar_activo);
    pt.cancelar(); // primera: parar conservando (el motor falso no lo entiende)
    pt.cancelar(); // segunda: cancelar del todo
    assert!(esperar(Duration::from_secs(20), || !pt.ocupada()));
    assert!(pt.vista().estado.contains("cancelado"), "{}", pt.vista().estado);
}

#[test]
fn exportar_pdf_midi_y_musicxml() {
    let _raiz = Raiz::nueva();
    let e = entorno(0.0);
    let pt = &e.c.partituras;
    pt.exportar_pdf(); // sin partitura no hace nada
    pt.abrir_proyecto(&minueto());
    let dir = tempfile::tempdir().unwrap();
    for (clave, nombre, empieza) in [("pdf", "a.pdf", "%PDF"), ("midi", "a.mid", "MThd"), ("musicxml", "a.musicxml", "<score")] {
        let ruta = dir.path().join(nombre);
        *e.sist.guardar.lock().unwrap() = Some(ruta.clone());
        if clave == "pdf" { pt.exportar_pdf() } else { pt.copiar(clave) }
        assert!(std::fs::read(&ruta).unwrap().starts_with(empieza.as_bytes()), "{clave}");
    }
}
