//! Fase 6.4: páginas Letras y Lector. Los controladores se prueban sin Slint (transcribir con un motor de voz falso, parar
//! conservando lo reconocido, editar, guardar y exportar la letra; abrir un archivo y el estado «ocupado» del Lector con una
//! lectura falsa) y las páginas se renderizan sin ventana a `referencia/ui/rust/<nombre>.png`, con el nombre de cada captura de
//! `referencia/ui/capturas/`, midiendo la diferencia media por canal.
//! Cada prueba usa una raíz temporal (`PARTITURA_LIBRE_RAIZ`) bajo un cerrojo, porque la variable es del proceso.
use partitura_libre::audio::{ErrorAudio, Microfono};
use partitura_libre::exportar::{self, Segmento};
use partitura_libre::lector::Error as ErrorLector;
use partitura_libre::ui::ctrl::ajustes::Servicios as ServiciosAjustes;
use partitura_libre::ui::ctrl::captura::Entradas;
use partitura_libre::ui::ctrl::enlace::{self, Controladores};
use partitura_libre::ui::ctrl::lector::Lectura;
use partitura_libre::ui::ctrl::partituras::{Motor, Salida, Servicios};
use partitura_libre::ui::ctrl::sistema::Sistema;
use partitura_libre::ui::sin_ventana::{self, SinVentana};
use partitura_libre::ui::Aplicacion;
use partitura_libre::{canto, descargas::ErrorDescarga, proyectos, rutas, tareas::Tarea};
use slint::ComponentHandle;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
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
    /// La raíz cuelga de `referencia/ui/tmp/` para que las rutas sean tan largas como las de las capturas de Python.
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

fn micros_falsos() -> Vec<Microfono> {
    let m = |n: &str, pred: bool, sistema: bool| Microfono { id: Some(n.into()), nombre: n.into(), sr: 44100, predeterminado: pred, fuente: None, sistema };
    vec![m("Maono DM40 RX Mono", true, false), m("USB3 Video Estéreo analógico", false, false),
         m("Starship/Matisse HD Audio Controller Estéreo analógico", false, false), m("Sonido del equipo (lo que suena en este ordenador)", false, true)]
}

fn entradas_falsas() -> Entradas {
    Entradas {
        microfonos: Arc::new(|| Ok(micros_falsos())),
        iniciar: Arc::new(|g| {
            if g.destino.is_some() {
                let b: Vec<i16> = (0..44100).map(|i| ((i as f64 * 0.05).sin() * 3000.0) as i16).collect();
                g.alimentar(44100, false, &[b]).map_err(|e| ErrorAudio(e.0))?;
            }
            Ok(())
        }),
        suena: Arc::new(|| Some(false)),
    }
}

/// Motor falso: lanza `sh -c <guion>` (el guion lo cambia la prueba) y apunta qué motor y con qué argumento se pidió.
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

/// Lectura falsa del Lector: apunta lo que se le pide y puede quedarse esperando (`retener`) hasta que se cancele.
struct LecturaFalsa {
    musescore: Mutex<Option<String>>,
    audiveris: AtomicBool,
    retener: AtomicBool,
    llamadas: Mutex<Vec<String>>,
}
impl Default for LecturaFalsa {
    fn default() -> Self {
        Self { musescore: Mutex::new(Some("portable".into())), audiveris: AtomicBool::new(true), retener: AtomicBool::new(false), llamadas: Mutex::default() }
    }
}
impl Lectura for LecturaFalsa {
    fn musescore(&self) -> Option<String> { self.musescore.lock().unwrap().clone() }
    fn audiveris(&self) -> bool { self.audiveris.load(Ordering::SeqCst) }
    fn a_musicxml(&self, archivo: &Path, carpeta: &Path, cancelar: &AtomicBool, progreso: &mut dyn FnMut(&str)) -> Result<PathBuf, ErrorLector> {
        self.llamadas.lock().unwrap().push(format!("leer {}", archivo.file_name().unwrap().to_string_lossy()));
        progreso("Leyendo la partitura con Audiveris (≈ 20 s por página)…");
        while self.retener.load(Ordering::SeqCst) {
            if cancelar.load(Ordering::SeqCst) { return Err(ErrorLector::Cancelado); }
            std::thread::sleep(Duration::from_millis(5));
        }
        std::fs::create_dir_all(carpeta)?;
        std::fs::write(carpeta.join("leida.musicxml"), b"<score/>")?;
        Ok(carpeta.join("leida.musicxml"))
    }
    fn sonar(&self, _xml: &Path, instrumento: &str, carpeta: &Path, _cancelar: &AtomicBool) -> Result<PathBuf, ErrorLector> {
        self.llamadas.lock().unwrap().push(format!("sonar {instrumento}"));
        std::fs::create_dir_all(carpeta)?;
        std::fs::write(carpeta.join("interpretacion.wav"), b"RIFF")?;
        Ok(carpeta.join("interpretacion.wav"))
    }
}

struct Entorno {
    c: Controladores,
    sist: Arc<Falso>,
    salida: Arc<SalidaFalsa>,
    motor: MotorFalso,
    lectura: Arc<LecturaFalsa>,
}

fn servicios_ajustes() -> ServiciosAjustes {
    ServiciosAjustes {
        descarga: Arc::new(|_, _, _| Err(ErrorDescarga::Red("sin conexión".into()))),
        consulta: Arc::new(|| Err(ErrorDescarga::Red("sin red".into()))),
        reiniciar: Arc::new(|| {}),
        desinstalar: Arc::new(|| Err(std::io::Error::other("simulado"))),
    }
}

fn entorno() -> Entorno {
    let (sist, salida, motor, lectura) = (Arc::new(Falso::default()), Arc::new(SalidaFalsa::default()), MotorFalso::default(), Arc::new(LecturaFalsa::default()));
    let t0 = Instant::now();
    let svc = Servicios { salida: salida.clone(), motor: motor.motor(), reloj: Arc::new(move || t0.elapsed().as_secs_f64()), entradas: entradas_falsas() };
    let c = Controladores::nuevos_con_lectura(sist.clone(), servicios_ajustes(), svc, lectura.clone(), Arc::new(|| false), Arc::new(|_, _| {}), Arc::new(|| {}));
    Entorno { c, sist, salida, motor, lectura }
}

/// Todo «descargado» (modelos de voz, separador, GAME) como en la referencia.
fn todo_instalado() {
    let tocar = |p: PathBuf| { std::fs::create_dir_all(p.parent().unwrap()).unwrap(); std::fs::write(p, b"").unwrap(); };
    for m in partitura_libre::letras::MODELOS.iter() { tocar(partitura_libre::letras::archivo_modelo(m.nombre)); }
    tocar(partitura_libre::separacion::archivo());
    for p in canto::PIEZAS { tocar(canto::carpeta().join(format!("{p}.onnx"))); }
}

// ---- proyectos de ejemplo (los de referencia/ui_capturas.py) ------------------------------------------------------------------

/// «Una de arroz (letra)»: 30 frases, 21 dudosas, como la captura de Python (los tiempos y los textos están leídos de ella).
fn letra_de_arroz() -> Vec<Segmento> {
    const F: [(f64, &str, bool); 30] = [
        (2.88, "Gracias.", true), (9.12, "Yo no tengo tiempo para andar con tus bobadas", true), (14.22, "Paso de seguirte en tus juegos y jugadas", true),
        (20.44, "Seguramente se nos fue de las manos", true),
        (24.40, "Nos apostamos todo y salimos desplumados. Debimos pararlo o tal vez nunca empezarlo. Pero tus amigos te vendían lo contrario.", true),
        (40.44, "tiré mis dudas sin dudar al cubo de la basura", true), (46.02, "y me marché como llegué con la mirada segura", true),
        (53.22, "porque a ti te gusta gustar", true), (58.92, "y buscar armas gemelas entre las copas del bar", true), (63.48, "pero a ti se te irá la edad", true),
        (67.94, "y no te darás ni cuenta", false), (71.28, "que el arroz se te pasará", false), (74.68, "Amén.", true),
        (83.02, "y ahora llegan tus llamadas", false), (86.84, "como bombas en la guerra", false), (89.46, "y hasta suena divertido", false),
        (91.90, "las excusas que te inventas", false), (94.52, "los hombres de ahora", false),
        (95.92, "Ahora aprendemos a tortazos, que es mejor la soledad que estar mal acompañado,", true),
        (106.30, "que me duele pagarlo o tal vez nunca empezarlo.", true),
        (111.12, "Pero tus amigos te vendían lo contrario, tiré mis dudas sin dudar al cubo de la basura.", true),
        (120.66, "y me marché como llegué con la mirada segura", true), (128.42, "porque a ti te gusta gustar", true),
        (133.92, "y buscar armas gemelas entre las copas del bar", true), (138.48, "pero a ti se te irá la edad", true),
        (143.82, "y no te darás ni cuenta y el arroz se te par", true),
        (148.56, "Pero a ti te gusta buscar y buscar armas gemelas entre las copas del bar", false),
        (158.42, "Pero a ti se te irá la edad y no te darás ni cuenta y el arroz se te pasará", false),
        (169.86, "Amén.", true), (178.56, "Gracias.", true),
    ];
    (0..30).map(|i| Segmento { inicio: Some(F[i].0), fin: Some(F.get(i + 1).map_or(F[i].0 + 4.0, |s| s.0)), texto: F[i].1.into(), dudoso: Some(F[i].2) }).collect()
}

fn proyecto_letra(nombre: &str, audio: Option<&str>, segs: Option<&[Segmento]>) -> PathBuf {
    let d = proyectos::crear(nombre, "letra", None).unwrap();
    if let Some(a) = audio {
        std::fs::write(d.join(a), b"RIFF").unwrap();
        proyectos::actualizar(&d, [("audio".to_string(), a.into()), ("estado".into(), "grabado".into())]).unwrap();
    }
    if let Some(s) = segs {
        let (j, t) = (format!("{nombre}.letra.json"), format!("{nombre}.txt"));
        partitura_libre::config::escribir_json(&d.join(&j), &serde_json::json!({"idioma": "es", "modelo": "small", "cantada": false, "segmentos": s})).unwrap();
        std::fs::write(d.join(&t), exportar::txt(s)).unwrap();
        let mut r = serde_json::Map::new();
        r.insert("segmentos".into(), j.into());
        r.insert("texto".into(), t.into());
        proyectos::anotar_resultado(&d, "letra", r).unwrap();
    }
    d
}

fn arroz() -> PathBuf { proyecto_letra("Una de arroz (letra)", Some("cancion.mp3"), Some(&letra_de_arroz())) }

// ---- ventana ---------------------------------------------------------------------------------------------------------------------

struct Pagina<'a> {
    sv: &'a SinVentana,
    ui: Aplicacion,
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

fn iniciar<'a>(sv: &'a SinVentana, c: &Controladores, pestana: i32) -> Pagina<'a> {
    sv.tamano(1536, 864, 1.0);
    let ui = Aplicacion::new().unwrap();
    enlace::conectar(&ui, c);
    ui.set_pestana(pestana);
    ui.show().unwrap();
    for _ in 0..4 { sv.captura(); sv.bombear(Duration::from_millis(30), || false); }
    Pagina { sv, ui }
}

/// Captura al tamaño de la referencia, compara y exige ≤ `tope`. Devuelve la diferencia total.
fn comparar(p: &Pagina, nombre: &str, tope: f64) -> f64 {
    let r = captura_ref(nombre);
    let (w, h) = tamano_png(&r);
    let rust = p.captura(nombre, w, h);
    let total = diferencia(&rust, &r, None);
    let cab = diferencia(&rust, &r, Some([0, 0, w, 49]));
    eprintln!("{nombre:46} {w}x{h}  total {total:5.2}  cabecera {cab:5.2}");
    assert!(total <= tope, "{nombre}: diferencia {total:.2} > {tope}");
    total
}

#[test]
fn capturas_de_letras_frente_a_la_referencia() {
    let _raiz = Raiz::nueva();
    todo_instalado();
    sin_ventana::ejecutar(|sv| {
        let e = entorno();
        let (c, l) = (&e.c, &e.c.letras);
        let p = iniciar(sv, c, 1);
        l.captura.cargar_micros();
        let mut t = vec![];
        t.push(comparar(&p, "letras-vacia.png", 8.0));
        t.push(comparar(&p, "letras-vacia-alta.png", 8.0));

        l.abrir_proyecto(&arroz());
        t.push(comparar(&p, "letras-transcripcion.png", 8.0));
        t.push(comparar(&p, "letras-transcripcion-alta.png", 8.0));
        l.cambiar_marcas(false);
        t.push(comparar(&p, "letras-transcripcion-sin-marcas.png", 8.0));
        l.cambiar_marcas(true);
        assert_eq!(l.segmentos().len(), 30);
        eprintln!("media letras {:.2}", t.iter().sum::<f64>() / t.len() as f64);
    });
}

#[test]
fn capturas_del_lector_frente_a_la_referencia() {
    let _raiz = Raiz::nueva();
    sin_ventana::ejecutar(|sv| {
        let e = entorno();
        let (c, k) = (&e.c, &e.c.lector);
        let p = iniciar(sv, c, 2);
        let mut t = vec![];
        t.push(comparar(&p, "lector-vacio.png", 8.0));
        k.abrir_de(Path::new("/tmp/minueto-bach.pdf"));
        t.push(comparar(&p, "lector-con-archivo.png", 8.0));
        t.push(comparar(&p, "lector-alta.png", 8.0));
        // ocupado: la referencia es simulada (widgets a mano); aquí es una lectura real que se queda esperando
        e.lectura.retener.store(true, Ordering::SeqCst);
        k.tocar();
        assert!(esperar(Duration::from_secs(5), || k.vista().estado.starts_with("Leyendo la partitura")));
        t.push(comparar(&p, "lector-ocupado-simulado.png", 8.0));
        k.cancelar();
        assert!(esperar(Duration::from_secs(5), || !k.ocupada()));
        eprintln!("media lector {:.2}", t.iter().sum::<f64>() / t.len() as f64);
    });
}

/// Proyecto de partitura con audio (el minueto de `tests/datos/pentagrama`): con él los dos elementos del menú «Letra ▾» están activos.
fn minueto() -> PathBuf {
    let d = proyectos::crear("Minueto de Bach", "partitura", None).unwrap();
    std::fs::write(d.join("minueto-sinte.wav"), b"RIFF").unwrap();
    proyectos::actualizar(&d, [("audio".to_string(), "minueto-sinte.wav".into()), ("estado".into(), "grabado".into())]).unwrap();
    std::fs::copy(crate_dir().join("tests/datos/pentagrama/minueto.json"), d.join("Minueto de Bach.notas.json")).unwrap();
    let mut r = serde_json::Map::new();
    r.insert("notas".into(), "Minueto de Bach.notas.json".into());
    r.insert("midi".into(), "".into());
    r.insert("musicxml".into(), "".into());
    r.insert("bpm".into(), 120.into());
    proyectos::anotar_resultado(&d, "partitura", r).unwrap();
    d
}

/// Recorta de `pagina` el rectángulo que más se parece a `referencia` cerca de (x0, y0), lo guarda en `rust/<nombre>` y devuelve la diferencia.
fn menu_frente_a_la_referencia(p: &Pagina, nombre: &str, x0: u32, y0: u32) -> f64 {
    let r = captura_ref(nombre);
    let (w, h) = tamano_png(&r);
    let pagina = p.captura("pagina-con-menu.png", 1536, 864);
    let (pm, rm) = (Pixmap::load_png(&pagina).unwrap(), Pixmap::load_png(&r).unwrap());
    let recorte = |x: u32, y: u32| {
        let mut v = Vec::with_capacity((w * h * 4) as usize);
        for yy in y..y + h { for xx in x..x + w { let c = pm.pixel(xx, yy).unwrap(); v.extend_from_slice(&[c.red(), c.green(), c.blue(), 255]); } }
        v
    };
    let diff = |x: u32, y: u32| {
        let mut suma = 0u64;
        for yy in 0..h { for xx in 0..w {
            let (a, b) = (pm.pixel(x + xx, y + yy).unwrap(), rm.pixel(xx, yy).unwrap());
            suma += (a.red() as i32 - b.red() as i32).unsigned_abs() as u64 + (a.green() as i32 - b.green() as i32).unsigned_abs() as u64
                + (a.blue() as i32 - b.blue() as i32).unsigned_abs() as u64;
        } }
        suma as f64 / (w * h * 3) as f64
    };
    let mut mejor = (f64::MAX, 0, 0);
    for y in y0.saturating_sub(10)..y0 + 10 {
        for x in x0.saturating_sub(14)..x0 + 14 {
            let d = diff(x, y);
            if d < mejor.0 { mejor = (d, x, y); }
        }
    }
    guardar_rgba(&rust_png(nombre), w, h, recorte(mejor.1, mejor.2));
    let _ = std::fs::remove_file(&pagina);
    eprintln!("{nombre:46} {w}x{h}  total {:5.2}  (en {},{} de la ventana)", mejor.0, mejor.1, mejor.2);
    mejor.0
}

/// `menu-letra.png` y `menu-exportar.png` son los menús «Letra ▾» y «Exportar ▾» de la página Partituras (no de Letras).
#[test]
fn capturas_de_los_menus_de_partituras() {
    let _raiz = Raiz::nueva();
    todo_instalado();
    sin_ventana::ejecutar(|sv| {
        let e = entorno();
        let p = iniciar(sv, &e.c, 0);
        e.c.partituras.abrir_proyecto(&minueto());
        let g = p.ui.global::<partitura_libre::ui::PartiturasEstado>();
        g.set_menu(1);
        let d1 = menu_frente_a_la_referencia(&p, "menu-letra.png", 841, 91);
        g.set_menu(2);
        let d2 = menu_frente_a_la_referencia(&p, "menu-exportar.png", 928, 91);
        g.set_menu(0);
        assert!(d1 <= 8.0, "menu-letra: {d1}");
        assert!(d2 <= 8.0, "menu-exportar: {d2}");
    });
}

// ---- controladores sin Slint --------------------------------------------------------------------------------------------------

/// Guion del motor falso: lee la orden (para copiar su `id`, que cambia en cada petición), emite `listo`, el progreso y el idioma, y luego `extra`.
/// En `extra`, `@ID@` se sustituye por el id de la orden.
fn guion_de_voz(extra: &str) -> String {
    let extra = extra.replace("@ID@", "'\"$id\"'");
    format!(r#"read -r orden; id=$(printf '%s' "$orden" | sed 's/.*"id":\([0-9]*\).*/\1/'); printf '%s\n' '{{"t":"listo"}}' '{{"t":"progreso","id":'"$id"',"v":1.0,"msg":"Cargando el reconocedor de voz…"}}' '{{"t":"idioma","id":'"$id"',"idioma":"es","prob":0.987,"dur":12.3}}' {extra}"#)
}

const SEG1: &str = r#"'{"t":"segmento","id":@ID@,"inicio":0.5,"fin":3.0,"texto":"hola mundo","dudoso":false,"v":0.3}'"#;
const SEG2: &str = r#"'{"t":"segmento","id":@ID@,"inicio":3.0,"fin":6.5,"texto":"esto es dudoso","dudoso":true,"v":0.6}'"#;
const SEG3: &str = r#"'{"t":"segmento","id":@ID@,"inicio":6.5,"fin":9.0,"texto":"adiós","dudoso":false,"v":1.0}'"#;
const FIN: &str = r#"'{"t":"fin","id":@ID@}'"#;

fn audio_de_prueba(nombre: &str) -> PathBuf {
    let d = rutas::datos().join("fuera");
    std::fs::create_dir_all(&d).unwrap();
    let f = d.join(nombre);
    std::fs::write(&f, b"RIFF").unwrap();
    f
}

#[test]
fn transcribir_con_un_motor_falso_guarda_la_letra() {
    let _raiz = Raiz::nueva();
    todo_instalado();
    let e = entorno();
    let l = &e.c.letras;
    *e.motor.guion.lock().unwrap() = guion_de_voz(&format!("{SEG1} {SEG2} {SEG3} {FIN}"));
    // sin audio no hay nada que transcribir
    assert!(!l.vista().transcribir_activo);
    *e.sist.archivo.lock().unwrap() = Some(audio_de_prueba("charla.wav"));
    l.importar();
    let carpeta = l.proyecto().expect("la importación abre el proyecto");
    assert!(carpeta.join("charla.wav").is_file());
    assert!(l.vista().toma_negrita == "charla" && l.vista().toma.contains("audio: charla.wav"));
    assert!(l.vista().transcribir_activo && l.vista().oir_activo && !l.vista().guardar_activo);

    l.transcribir();
    assert!(l.ocupada() || !l.vista().estado.is_empty());
    assert!(esperar(Duration::from_secs(10), || !l.ocupada() && l.vista().estado.starts_with("Transcripción terminada")), "estado: {}", l.vista().estado);
    let v = l.vista();
    assert_eq!(v.estado, "Transcripción terminada y guardada: 3 frases, 1 marcadas con ⚠ para revisar.");
    assert_eq!(v.texto, "[00:00.50] hola mundo\n[00:03.00] ⚠ esto es dudoso\n[00:06.50] adiós");
    assert_eq!(v.nota, "3 frases · 1 con ⚠ (poco fiables: escúchalas y corrígelas; borra el símbolo cuando estén revisadas)");
    assert_eq!(v.barra, 1.0);
    assert!(v.guardar_activo && v.exportar_activo && v.copiar_activo && !v.cancelar_activo);
    assert_eq!(e.motor.pedidos.lock().unwrap().as_slice(), &[("voz".to_string(), "small".to_string())]);

    // quedó anotada en el proyecto y escrita en disco (JSON con segmentos y TXT)
    let ficha = proyectos::leer(&carpeta).unwrap();
    let r = &ficha["resultados"][0];
    assert_eq!(r["tipo"], "letra");
    let json: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(carpeta.join(r["segmentos"].as_str().unwrap())).unwrap()).unwrap();
    assert_eq!(json["segmentos"].as_array().unwrap().len(), 3);
    assert_eq!(json["idioma"], "es");
    assert_eq!(std::fs::read_to_string(carpeta.join(r["texto"].as_str().unwrap())).unwrap(), exportar::txt(&l.segmentos()));

    // una transcripción nueva no pisa la anterior: segunda letra en el mismo proyecto
    l.transcribir();
    assert!(esperar(Duration::from_secs(10), || !l.ocupada() && l.vista().estado.starts_with("Transcripción terminada") && l.vista().barra == 1.0));
    assert!(esperar(Duration::from_secs(10), || proyectos::leer(&carpeta).unwrap()["resultados"].as_array().unwrap().len() == 2));
}

#[test]
fn sin_palabras_y_motor_caido_avisan() {
    let _raiz = Raiz::nueva();
    todo_instalado();
    let e = entorno();
    let l = &e.c.letras;
    l.abrir_proyecto(&proyecto_letra("Silencio", Some("silencio.wav"), None));
    *e.motor.guion.lock().unwrap() = guion_de_voz(FIN);
    l.transcribir();
    assert!(esperar(Duration::from_secs(10), || e.c.modal.vista().visible));
    let m = e.c.modal.vista();
    assert_eq!(m.titulo, "No se reconoció ninguna palabra");
    assert_eq!(l.vista().estado, "No se reconoció ninguna palabra en el audio. No se ha inventado texto.");
    assert_eq!(l.vista().clase_estado, 1);
    assert!(l.vista().texto.is_empty() && !l.ocupada());
    e.c.modal.pulsar(0, "");

    // el motor muere sin terminar (falta de memoria)
    *e.motor.guion.lock().unwrap() = "exit 3".into();
    l.transcribir();
    assert!(esperar(Duration::from_secs(10), || e.c.modal.vista().visible));
    assert_eq!(e.c.modal.vista().titulo, "El motor de voz se detuvo");
    assert!(l.vista().estado.contains("código 3") && l.vista().clase_estado == 2 && !l.ocupada());
    e.c.modal.pulsar(0, "");

    // error del motor
    *e.motor.guion.lock().unwrap() = guion_de_voz(r#"'{"t":"error","id":@ID@,"msg":"No se pudo leer el audio"}'"#);
    l.transcribir();
    assert!(esperar(Duration::from_secs(10), || e.c.modal.vista().visible));
    assert_eq!(e.c.modal.vista().titulo, "No se pudo transcribir");
    assert_eq!(l.vista().estado, "No se pudo leer el audio");
}

#[test]
fn parar_conserva_lo_reconocido_y_se_puede_guardar() {
    let _raiz = Raiz::nueva();
    todo_instalado();
    let e = entorno();
    let l = &e.c.letras;
    let carpeta = proyecto_letra("Larga", Some("larga.wav"), None);
    l.abrir_proyecto(&carpeta);
    // dos frases y el motor se queda trabajando
    *e.motor.guion.lock().unwrap() = guion_de_voz(&format!("{SEG1} {SEG2}; exec sleep 30"));
    l.transcribir();
    assert!(esperar(Duration::from_secs(10), || l.segmentos().len() == 2), "frases: {}", l.segmentos().len());
    let v = l.vista();
    assert!(l.ocupada() && v.cancelar_activo && v.solo_lectura && !v.guardar_activo && !v.transcribir_activo);
    assert!(v.estado.starts_with("Transcribiendo… 6 s de audio hechos"), "{}", v.estado);

    l.cancelar();
    let v = l.vista();
    assert!(!l.ocupada() && !v.cancelar_activo && !v.solo_lectura);
    assert_eq!(v.estado, "Transcripción cancelada. El audio original se conserva.");
    assert_eq!(v.barra, 0.0);
    // lo reconocido sigue en el editor y se puede guardar
    assert_eq!(v.texto, "[00:00.50] hola mundo\n[00:03.00] ⚠ esto es dudoso");
    assert!(v.guardar_activo && v.transcribir_activo);
    assert!(proyectos::leer(&carpeta).unwrap()["resultados"].as_array().unwrap().is_empty(), "cancelar no guarda solo");
    l.guardar();
    let ficha = proyectos::leer(&carpeta).unwrap();
    assert_eq!(ficha["resultados"].as_array().unwrap().len(), 1);
    let txt = std::fs::read_to_string(carpeta.join(ficha["resultados"][0]["texto"].as_str().unwrap())).unwrap();
    assert_eq!(txt, "hola mundo\n⚠ esto es dudoso\n");
    assert!(l.vista().nota.starts_with("Guardado en "));
    // el motor ya no está: la señal de cierre del cancelado no inventa un error
    std::thread::sleep(Duration::from_millis(200));
    assert!(!e.c.modal.vista().visible);
}

#[test]
fn editar_la_letra_guardar_y_exportar() {
    let _raiz = Raiz::nueva();
    todo_instalado();
    let e = entorno();
    let l = &e.c.letras;
    let segs = vec![
        Segmento { inicio: Some(1.0), fin: Some(4.0), texto: "Primera frase".into(), dudoso: Some(false) },
        Segmento { inicio: Some(4.0), fin: Some(8.5), texto: "Segunda dudosa".into(), dudoso: Some(true) },
    ];
    let carpeta = proyecto_letra("Para editar", Some("a.wav"), Some(&segs));
    l.abrir_proyecto(&carpeta);
    assert_eq!(l.vista().texto, "[00:01.00] Primera frase\n[00:04.00] ⚠ Segunda dudosa");
    assert_eq!(l.vista().nota, "2 frases · 1 con ⚠ (poco fiables: escúchalas y corrígelas; borra el símbolo cuando estén revisadas)");

    // el usuario corrige una palabra y quita el ⚠ de la segunda
    l.texto_editado("[00:01.00] Primera frase corregida\n[00:04.00] Segunda revisada");
    assert!(l.vista().guardar_activo);
    l.guardar();
    let ficha = proyectos::leer(&carpeta).unwrap();
    assert_eq!(ficha["resultados"].as_array().unwrap().len(), 1, "«Guardar» actualiza la letra abierta, no añade otra");
    let json: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(carpeta.join("Para editar.letra.json")).unwrap()).unwrap();
    assert_eq!(json["segmentos"][0]["texto"], "Primera frase corregida");
    assert_eq!(json["segmentos"][1]["dudoso"], false);
    assert_eq!(json["segmentos"][1]["fin"], 8.5, "la línea que conserva su tiempo conserva su fin");
    assert_eq!(std::fs::read_to_string(carpeta.join("Para editar.txt")).unwrap(), "Primera frase corregida\nSegunda revisada\n");

    // quitar las marcas y volver a ponerlas conserva los tiempos
    l.cambiar_marcas(false);
    assert_eq!(l.vista().texto, "[00:01.00] Primera frase corregida\n[00:04.00] Segunda revisada".replace("[00:01.00] ", "").replace("[00:04.00] ", ""));
    l.cambiar_marcas(true);
    assert_eq!(l.vista().texto, "[00:01.00] Primera frase corregida\n[00:04.00] Segunda revisada");

    // exportar a SRT dentro del programa
    let srt = carpeta.join("salida.srt");
    *e.sist.guardar.lock().unwrap() = Some(srt.clone());
    l.exportar();
    assert_eq!(std::fs::read_to_string(&srt).unwrap(), exportar::srt(&l.segmentos()));
    assert!(l.vista().nota.starts_with("Exportado a "));
    // sin extensión conocida se añade .txt
    *e.sist.guardar.lock().unwrap() = Some(carpeta.join("sin-extension"));
    l.exportar();
    assert_eq!(std::fs::read_to_string(carpeta.join("sin-extension.txt")).unwrap(), exportar::txt(&l.segmentos()));
    // un SRT con una línea sin tiempo pide confirmación; con «Cancelar» no se escribe
    l.texto_editado("[00:01.00] Con tiempo\nSin tiempo\nOtra sin tiempo");
    let lrc = carpeta.join("parcial.lrc");
    *e.sist.guardar.lock().unwrap() = Some(lrc.clone());
    l.exportar();
    assert_eq!(e.c.modal.vista().titulo, "Líneas sin tiempo");
    e.c.modal.pulsar(0, ""); // Cancelar
    assert!(!lrc.exists());
    l.exportar();
    e.c.modal.pulsar(1, ""); // Exportar igualmente
    assert_eq!(std::fs::read_to_string(&lrc).unwrap(), "[00:01.00]Con tiempo\n");
    // sin ningún tiempo, SRT es un error
    l.texto_editado("Todo sin tiempo");
    *e.sist.guardar.lock().unwrap() = Some(carpeta.join("nada.vtt"));
    l.exportar();
    assert_eq!(e.c.modal.vista().titulo, "Faltan las marcas de tiempo");
    e.c.modal.pulsar(0, "");
    assert!(!carpeta.join("nada.vtt").exists());
    // fuera del programa: avisa y solo escribe si se acepta
    let fuera = tempfile::tempdir().unwrap();
    let destino = fuera.path().join("fuera.txt");
    *e.sist.guardar.lock().unwrap() = Some(destino.clone());
    l.exportar();
    assert_eq!(e.c.modal.vista().titulo, "Ubicación externa");
    e.c.modal.pulsar(0, "");
    assert!(!destino.exists());
    l.exportar();
    e.c.modal.pulsar(1, "");
    assert_eq!(std::fs::read_to_string(&destino).unwrap(), "Todo sin tiempo\n");
}

#[test]
fn buscar_abrir_texto_y_ajustes_de_la_pagina() {
    let _raiz = Raiz::nueva();
    todo_instalado();
    let e = entorno();
    let l = &e.c.letras;
    l.abrir_proyecto(&arroz());
    // «Siguiente»: coincidencias sucesivas sin distinguir mayúsculas, y vuelta al principio
    l.buscar("AMÉN");
    let (a, b) = l.vista().seleccion;
    assert_eq!(&l.texto()[a as usize..b as usize], "Amén");
    let (n1, p1) = (l.vista().seleccion_n, a);
    l.buscar("amén");
    assert!(l.vista().seleccion.0 > p1 && l.vista().seleccion_n == n1 + 1);
    l.buscar("amén");
    assert_eq!(l.vista().seleccion.0, p1, "vuelve a empezar desde arriba");
    l.buscar("palabra que no está");
    assert_eq!(l.vista().nota, "«palabra que no está» no aparece en el texto.");

    // abrir un TXT con tiempos
    let t = audio_de_prueba("letra.lrc");
    std::fs::write(&t, "\u{feff}[00:05.00]Hola\n[00:09.50]Adiós\n").unwrap();
    *e.sist.archivo.lock().unwrap() = Some(t);
    l.abrir_texto();
    assert_eq!(l.vista().texto, "[00:05.00] Hola\n[00:09.50] Adiós");

    // modelo, idioma y voz cantada
    let v = l.vista();
    assert_eq!(v.modelos.len(), 5);
    assert_eq!(v.modelos[2], "small — Equilibrado: recomendado para español  [descargado]");
    assert_eq!(v.modelo_actual, 2);
    assert!(v.modelo_info.ends_with("Ya está descargado.") && !v.descargar_activo);
    l.elegir_modelo(0);
    l.elegir_idioma(2);
    let v = l.vista();
    assert_eq!((v.modelo_actual, v.idiomas[v.idioma_actual].as_str()), (0, "Inglés"));
    assert_eq!(partitura_libre::config::cargar()["modelo"], "tiny");
    assert_eq!(partitura_libre::config::cargar()["idioma"], "en");
    assert!(!v.cantada && !v.separador_visible);
    l.poner_cantada(true);
    let v = l.vista();
    assert!(v.cantada && v.separar_activo && !v.separador_visible && v.consejo.starts_with("Para canciones, el modelo «large-v3»"));
    // sin el separador: se ofrece descargarlo y el consejo lo explica
    std::fs::remove_file(partitura_libre::separacion::archivo()).unwrap();
    let v = l.vista();
    assert!(v.separador_visible && !v.separar_activo && v.separador_texto == "Descargar separador (64 MB)");
    assert!(v.consejo.starts_with("Con el separador, la letra"));
    // el modelo elegido no está: no se puede transcribir hasta descargarlo
    std::fs::remove_file(partitura_libre::letras::archivo_modelo("tiny")).unwrap();
    let v = l.vista();
    assert!(v.descargar_activo && !v.transcribir_activo && v.modelo_info.ends_with("pulsa «Descargar modelo»."));
    assert!(v.modelos[0].ends_with("[78 MB por descargar]"), "{}", v.modelos[0]);
    l.descargar();
    assert_eq!(e.c.modal.vista().titulo, "Descargar el modelo «tiny»");
    e.c.modal.pulsar(0, ""); // Cancelar
}

#[test]
fn grabar_en_letras_transcribe_la_toma_al_detener() {
    let _raiz = Raiz::nueva();
    todo_instalado();
    let e = entorno();
    let l = &e.c.letras;
    l.captura.cargar_micros();
    *e.motor.guion.lock().unwrap() = guion_de_voz(&format!("{SEG1} {FIN}"));
    l.poner_nombre("Mi toma");
    l.captura.grabar();
    assert!(l.captura.grabando() && l.ocupada());
    assert_eq!(l.vista().toma, "Grabando una toma nueva…");
    l.captura.detener();
    let carpeta = l.proyecto().expect("la toma queda abierta");
    assert!(carpeta.file_name().unwrap().to_string_lossy().starts_with("Mi toma"));
    assert!(esperar(Duration::from_secs(10), || !l.ocupada() && l.vista().estado.starts_with("Transcripción terminada")), "{}", l.vista().estado);
    assert_eq!(l.vista().texto, "[00:00.50] hola mundo");
    assert!(carpeta.join(proyectos::leer(&carpeta).unwrap()["audio"].as_str().unwrap()).is_file());
}

#[test]
fn el_lector_abre_un_archivo_toca_y_reutiliza_lo_preparado() {
    let _raiz = Raiz::nueva();
    let e = entorno();
    let k = &e.c.lector;
    let v = k.vista();
    assert_eq!(v.archivo, "Ninguna partitura abierta.");
    assert!(!v.archivo_abierto && !v.tocar_activo && !v.parar_activo && !v.guardar_activo && v.abrir_activo && !v.ocupada);
    assert_eq!(v.instrumentos.len(), 35);
    assert_eq!(v.ms_texto, " (necesario: convierte la partitura y le da sonido): disponible (portable).");
    assert_eq!(v.av_texto, " (solo para PDF e imágenes: reconoce la partitura impresa): disponible.");
    assert!(!v.ms_bajar_visible && !v.av_bajar_visible);

    *e.sist.archivo.lock().unwrap() = Some(PathBuf::from("/tmp/minueto-bach.pdf"));
    k.abrir();
    let v = k.vista();
    assert_eq!((v.archivo.as_str(), v.archivo_abierto, v.tocar_activo), ("minueto-bach.pdf", true, true));
    assert_eq!(v.estado, "Elige el instrumento y pulsa «Interpretar».");

    k.tocar();
    assert!(esperar(Duration::from_secs(5), || k.vista().estado.starts_with("Sonando")), "{}", k.vista().estado);
    let v = k.vista();
    assert_eq!(v.estado, "Sonando «minueto-bach.pdf» con piano (0:41).");
    assert!(v.parar_activo && v.guardar_activo && !v.ocupada);
    assert_eq!(e.lectura.llamadas.lock().unwrap().as_slice(), ["leer minueto-bach.pdf", "sonar Piano"]);
    assert!(e.salida.registro.lock().unwrap().iter().any(|r| r == "archivo interpretacion.wav desde 0.0"));

    // el mismo instrumento suena al momento; otro instrumento no vuelve a leer la partitura
    k.tocar();
    assert!(esperar(Duration::from_secs(5), || e.salida.registro.lock().unwrap().iter().filter(|r| r.starts_with("archivo ")).count() == 2));
    k.elegir_instrumento(14);
    k.tocar();
    assert!(esperar(Duration::from_secs(5), || e.lectura.llamadas.lock().unwrap().len() == 3));
    assert_eq!(e.lectura.llamadas.lock().unwrap()[2], "sonar Violín");
    assert!(esperar(Duration::from_secs(5), || k.vista().estado.contains("con violín")));

    k.parar();
    assert_eq!(k.vista().estado, "Parado.");
    // guardar el audio dentro del programa
    let destino = rutas::datos().join("mi audio");
    *e.sist.guardar.lock().unwrap() = Some(destino.clone());
    k.guardar();
    assert!(destino.with_extension("wav").is_file());
    assert!(k.vista().estado.starts_with("Audio guardado en "));
    // abrir otra partitura olvida lo preparado
    k.abrir();
    let v = k.vista();
    assert!(!v.parar_activo && !v.guardar_activo);
}

#[test]
fn el_lector_ocupado_se_cancela_y_ofrece_los_componentes_que_faltan() {
    let _raiz = Raiz::nueva();
    let e = entorno();
    let k = &e.c.lector;
    k.abrir_de(Path::new("/tmp/partitura.pdf"));
    e.lectura.retener.store(true, Ordering::SeqCst);
    k.tocar();
    assert!(esperar(Duration::from_secs(5), || k.vista().ocupada));
    let v = k.vista();
    assert!(k.ocupada() && !v.abrir_activo && !v.instrumento_activo && !v.tocar_activo && !v.parar_activo && !v.guardar_activo);
    assert!(esperar(Duration::from_secs(5), || k.vista().estado == "Leyendo la partitura con Audiveris (≈ 20 s por página)…"));
    k.tocar(); // ya ocupado: no hay segundo hilo
    k.cancelar();
    assert_eq!(k.vista().estado, "Cancelando…");
    assert!(esperar(Duration::from_secs(5), || !k.ocupada()));
    assert_eq!(k.vista().estado, "Cancelado.");
    assert_eq!(e.lectura.llamadas.lock().unwrap().iter().filter(|l| l.starts_with("leer")).count(), 1);

    // un error de la lectura se cuenta en un diálogo
    e.lectura.retener.store(false, Ordering::SeqCst);
    *e.lectura.musescore.lock().unwrap() = None;
    let v = k.vista();
    assert!(v.ms_bajar_visible && v.ms_texto.ends_with("no está. Descárgalo para poder interpretar.") && v.ms_bajar == "Descargar MuseScore portable (195 MB)");
    k.tocar(); // falta MuseScore: se ofrece descargarlo y no se lee nada
    assert_eq!(e.c.modal.vista().titulo, "Descargar MuseScore portable");
    e.c.modal.pulsar(0, ""); // Cancelar
    assert!(!k.ocupada());
    *e.lectura.musescore.lock().unwrap() = Some("sistema".into());
    e.lectura.audiveris.store(false, Ordering::SeqCst);
    assert!(k.vista().av_bajar_visible && k.vista().ms_texto.ends_with("disponible (sistema)."));
    k.tocar(); // un PDF sin Audiveris
    assert_eq!(e.c.modal.vista().titulo, "Descargar Audiveris");
    e.c.modal.pulsar(0, "");
    k.abrir_de(Path::new("/tmp/partitura.musicxml")); // un MusicXML no lo necesita
    k.tocar();
    assert!(esperar(Duration::from_secs(5), || k.vista().estado.starts_with("Sonando")));
    // cerrar corta el sonido
    k.cerrar();
    assert_eq!(e.salida.registro.lock().unwrap().last().unwrap(), "parar");
}

#[test]
fn las_paginas_cuentan_como_ocupadas_en_proyectos() {
    let _raiz = Raiz::nueva();
    todo_instalado();
    let e = entorno();
    let carpeta = proyecto_letra("Ocupada", Some("a.wav"), None);
    e.c.letras.abrir_proyecto(&carpeta);
    *e.motor.guion.lock().unwrap() = guion_de_voz("; exec sleep 30");
    e.c.letras.transcribir();
    assert!(e.c.letras.ocupada());
    e.c.proyectos.recargar();
    e.c.proyectos.elegir(0);
    assert!(!e.c.proyectos.vista().eliminar_activo, "no se borra un proyecto mientras se transcribe");
    e.c.proyectos.eliminar();
    assert!(!e.c.modal.vista().visible);
    e.c.letras.cancelar();
    assert!(!e.c.letras.ocupada() && e.c.proyectos.vista().eliminar_activo);
}

#[test]
fn el_borrador_en_vivo_va_apareciendo_sin_ocupar_la_pagina() {
    let _raiz = Raiz::nueva();
    todo_instalado();
    let e = entorno();
    let l = &e.c.letras;
    *e.motor.guion.lock().unwrap() = guion_de_voz(&format!("{SEG1} {FIN}"));
    l.segmento_vivo(&audio_de_prueba("trozo.wav"), 0.0); // el panel de captura entrega un trozo de 8 s
    assert!(esperar(Duration::from_secs(10), || l.texto() == "[00:00.50] hola mundo"), "{}", l.texto());
    let v = l.vista();
    assert_eq!(v.nota, "Borrador en vivo: al detener se transcribirá la toma completa.");
    assert!(!l.ocupada() && !v.cancelar_activo, "un borrador no es la transcripción completa");
    assert_eq!(l.segmentos().len(), 1);
    // sin el modelo descargado no se pide nada
    std::fs::remove_file(partitura_libre::letras::archivo_modelo("small")).unwrap();
    l.segmento_vivo(&audio_de_prueba("otro.wav"), 8.0);
    assert_eq!(e.motor.pedidos.lock().unwrap().len(), 1);
}
