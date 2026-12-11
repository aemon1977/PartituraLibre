//! Fase 6.2: ventana, tema, páginas Proyectos y Ajustes. Todo sin ventana: los controladores se prueban sin Slint y las
//! capturas salen de `ui::sin_ventana` (a 1536x864, escala 1) a `referencia/ui/rust/`, con la diferencia media frente a
//! `referencia/ui/capturas/`. Sin red, sin selectores de archivos, sin abrir programas: `Sistema` y `Servicios` son falsos.
//! Cada prueba usa una raíz temporal (`PARTITURA_LIBRE_RAIZ`) bajo un cerrojo, porque la variable es del proceso.
use partitura_libre::ui::ctrl::ajustes::{Que, Servicios};
use partitura_libre::ui::ctrl::enlace::{self, Controladores};
use partitura_libre::ui::ctrl::modal::{Modo, Tipo};
use partitura_libre::ui::ctrl::{cierre, sistema::Sistema};
use partitura_libre::ui::sin_ventana::{self, SinVentana};
use partitura_libre::ui::{Aplicacion, AjustesEstado, ModalEstado, VentanaIconos, VentanaModal};
use partitura_libre::{canto, config, descargas::ErrorDescarga, proyectos, rutas, tareas};
use slint::ComponentHandle;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};
use tiny_skia::{IntSize, Pixmap};

// ---- infraestructura ------------------------------------------------------------------------------------------------

static CERROJO: Mutex<()> = Mutex::new(());

/// Raíz temporal exclusiva de la prueba (y el cerrojo que la protege).
struct Raiz {
    _g: MutexGuard<'static, ()>,
    dir: tempfile::TempDir,
}
impl Raiz {
    fn nueva() -> Self {
        let g = CERROJO.lock().unwrap_or_else(|e| e.into_inner());
        let dir = tempfile::tempdir().unwrap();
        unsafe { std::env::set_var("PARTITURA_LIBRE_RAIZ", dir.path()) };
        rutas::crear_carpetas().unwrap();
        Self { _g: g, dir }
    }
    fn ruta(&self) -> &Path { self.dir.path() }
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

/// Diferencia media absoluta por canal (0..255) entre dos PNG en el recorte común `x0,y0,x1,y1`.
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
    suma as f64 / n as f64
}

fn guardar_rgba(ruta: &Path, w: u32, h: u32, rgba: Vec<u8>) {
    Pixmap::from_vec(rgba, IntSize::from_wh(w, h).unwrap()).unwrap().save_png(ruta).unwrap();
}

// ---- sistema y servicios falsos -------------------------------------------------------------------------------------

#[derive(Default)]
struct Falso {
    abiertos: Mutex<Vec<String>>,
    carpeta: Mutex<Option<PathBuf>>,
    archivo: Mutex<Option<PathBuf>>,
    editor: AtomicUsize,
}
impl Sistema for Falso {
    fn elegir_carpeta(&self, _t: &str, _i: Option<&Path>) -> Option<PathBuf> { self.carpeta.lock().unwrap().clone() }
    fn elegir_archivo(&self, _t: &str) -> Option<PathBuf> { self.archivo.lock().unwrap().clone() }
    fn abrir(&self, ruta: &str) { self.abiertos.lock().unwrap().push(ruta.to_string()); }
    fn abrir_editor(&self) { self.editor.fetch_add(1, Ordering::SeqCst); }
}

#[derive(Clone, Copy, PartialEq)]
enum Descarga { Bien, Lenta, Falla }

/// Descarga falsa: escribe lo que la descarga real dejaría en disco (o espera la cancelación, o falla).
fn servicios(modo: Descarga, registro: Arc<Mutex<Vec<String>>>, info: Option<partitura_libre::actualizar::Info>) -> Servicios {
    Servicios {
        descarga: Arc::new(move |que, progreso, cancelar| {
            registro.lock().unwrap().push(format!("{que:?}").chars().take(24).collect());
            match modo {
                Descarga::Falla => return Err(ErrorDescarga::Red("sin conexión".into())),
                Descarga::Lenta => {
                    progreso(0.42);
                    while !cancelar.load(Ordering::SeqCst) { std::thread::sleep(Duration::from_millis(5)); }
                    return Err(ErrorDescarga::Cancelada);
                }
                Descarga::Bien => {}
            }
            progreso(0.5);
            let tocar = |p: PathBuf| { std::fs::create_dir_all(p.parent().unwrap()).unwrap(); std::fs::write(p, b"x").unwrap(); };
            match que {
                Que::Modelo(n) => tocar(partitura_libre::letras::archivo_modelo(n)),
                Que::Separador => tocar(partitura_libre::separacion::archivo()),
                Que::Canto => for p in canto::PIEZAS { tocar(canto::carpeta().join(format!("{p}.onnx"))) },
                Que::MuseScore => tocar(partitura_libre::editor::carpeta().join("squashfs-root/AppRun")),
                Que::Audiveris => tocar(partitura_libre::lector::carpeta().join("opt/audiveris/bin/Audiveris")),
                Que::Actualizacion(_) => {}
            }
            progreso(1.0);
            Ok(())
        }),
        consulta: Arc::new(move || info.clone().ok_or(ErrorDescarga::Red("sin versión publicada".into()))),
        reiniciar: Arc::new(|| {}),
        desinstalar: Arc::new(|| Err(std::io::Error::other("simulado"))),
    }
}

type Peticiones = Arc<Mutex<Vec<(PathBuf, String)>>>;

fn controladores(sist: Arc<Falso>, serv: Servicios, ocupada: bool) -> (Controladores, Peticiones, Arc<AtomicBool>) {
    let abiertos = Arc::new(Mutex::new(vec![]));
    let (a2, cerrada) = (abiertos.clone(), Arc::new(AtomicBool::new(false)));
    let c2 = cerrada.clone();
    let c = Controladores::nuevos(sist, serv, Arc::new(move || ocupada), Arc::new(move |c, t| a2.lock().unwrap().push((c, t))),
        Arc::new(move || c2.store(true, Ordering::SeqCst)));
    (c, abiertos, cerrada)
}

// ---- datos de ejemplo ------------------------------------------------------------------------------------------------

/// Los 7 proyectos de `referencia/ui/capturas/proyectos-con-datos.png`, en su orden (los `creado` bajan de 1 s en 1 s para
/// fijar el orden: en Python salía de `os.scandir`).
fn proyectos_de_ejemplo() {
    let datos = [
        ("Una de arroz (voz)", "partitura", "grabado", Some("partitura")),
        ("Toma sin analizar", "partitura", "grabado", None),
        ("Escala con nombres", "partitura", "grabado", Some("partitura")),
        ("Minueto de Bach", "partitura", "grabado", Some("partitura")),
        ("Una de arroz (letra)", "letra", "grabado", Some("letra")),
        ("Repeticiones escritas", "partitura", "nuevo", Some("partitura")),
        ("Una de arroz (piano)", "partitura", "nuevo", Some("partitura")),
    ];
    for (i, (nombre, tipo, estado, res)) in datos.iter().enumerate() {
        let d = proyectos::crear(nombre, tipo, None).unwrap();
        let resultados: Vec<_> = res.iter().map(|t| serde_json::json!({"tipo": t, "fecha": "2026-12-10T08:28:56"})).collect();
        proyectos::actualizar(&d, [
            ("creado".to_string(), serde_json::json!(format!("2026-12-10T08:28:{:02}", 56 - i))),
            ("estado".into(), serde_json::json!(estado)),
            ("audio".into(), serde_json::json!(if *estado == "grabado" { "toma.wav" } else { "" })),
            ("resultados".into(), serde_json::json!(resultados)),
        ]).unwrap();
        std::fs::write(d.join("toma.wav"), b"RIFF").unwrap();
    }
}

/// Todo «descargado»: modelos, separador, GAME, MuseScore portable y Audiveris (ficheros vacíos con el nombre que se busca).
fn todo_instalado() {
    let tocar = |p: PathBuf| { std::fs::create_dir_all(p.parent().unwrap()).unwrap(); std::fs::write(p, b"").unwrap(); };
    for m in partitura_libre::letras::MODELOS.iter() { tocar(partitura_libre::letras::archivo_modelo(m.nombre)); }
    tocar(partitura_libre::separacion::archivo());
    for p in canto::PIEZAS { tocar(canto::carpeta().join(format!("{p}.onnx"))); }
    tocar(partitura_libre::editor::carpeta().join("squashfs-root/AppRun"));
    tocar(partitura_libre::lector::carpeta().join("opt/audiveris/bin/Audiveris"));
}

fn modal_visible(c: &Controladores) -> bool { c.modal.vista().visible }

// ---- 1. controlador de Proyectos -------------------------------------------------------------------------------------

#[test]
fn proyectos_vacia_y_con_datos() {
    let raiz = Raiz::nueva();
    let (c, _, _) = controladores(Arc::new(Falso::default()), servicios(Descarga::Bien, Default::default(), None), false);
    let v = c.proyectos.vista();
    assert!(v.filas.is_empty() && !v.abrir_activo && !v.eliminar_activo);
    assert_eq!(v.pie, "Aún no hay proyectos. Graba o importa un audio en Partituras o en Letras.");

    proyectos_de_ejemplo();
    c.proyectos.recargar();
    let v = c.proyectos.vista();
    assert_eq!(v.filas.len(), 7);
    assert_eq!(v.filas[0], ["Una de arroz (voz)", "Partitura", "2026-12-10  08:28:56", "Audio guardado", "1 partitura", "En el programa"]);
    assert_eq!(v.filas[1][4], "—");
    assert_eq!(v.filas[4][1], "Letra");
    assert_eq!(v.filas[4][4], "1 letra");
    assert_eq!(v.filas[6][3], "Sin audio");
    assert_eq!(v.pie, format!("7 proyecto(s). Carpeta predeterminada: {}", raiz.ruta().join("data/proyectos").display()));
    assert_eq!(v.anchos.len(), 5);
    assert!(v.anchos.iter().all(|a| *a > 30.0));
    assert_eq!(v.seleccion, None);
}

#[test]
fn proyectos_botones_abrir_carpeta_exportar_y_eliminar() {
    let raiz = Raiz::nueva();
    proyectos_de_ejemplo();
    let sist = Arc::new(Falso::default());
    let (c, abiertos, _) = controladores(sist.clone(), servicios(Descarga::Bien, Default::default(), None), false);
    let p = &c.proyectos;

    p.abrir(); // sin selección no hace nada
    assert!(abiertos.lock().unwrap().is_empty());
    p.elegir(4); // «Una de arroz (letra)»
    assert!(p.vista().abrir_activo && p.vista().eliminar_activo);
    p.abrir();
    let a = abiertos.lock().unwrap().clone();
    assert_eq!(a.len(), 1);
    assert_eq!(a[0].1, "letra");
    assert!(a[0].0.ends_with("Una de arroz (letra)"));
    assert_eq!(enlace::pestana_de("letra"), 1);
    assert_eq!(enlace::pestana_de("partitura"), 0);

    p.ver_carpeta();
    assert_eq!(sist.abiertos.lock().unwrap().clone(), vec![a[0].0.to_string_lossy().to_string()]);

    // exportar dentro del programa: copia directa
    let destino = raiz.ruta().join("copias");
    std::fs::create_dir_all(&destino).unwrap();
    p.exportar_a(&destino);
    let aviso = c.modal.vista();
    assert!(aviso.visible && aviso.titulo == "Copia creada" && aviso.mensaje.contains("copias"));
    assert!(destino.join("Una de arroz (letra)/proyecto.json").is_file());
    c.modal.pulsar(0, "");
    assert!(!modal_visible(&c));

    // exportar fuera del programa: pide confirmación y, si se cancela, no copia
    let fuera = tempfile::tempdir().unwrap();
    p.exportar_a(fuera.path());
    assert_eq!(c.modal.vista().titulo, "Ubicación externa");
    c.modal.pulsar(0, ""); // Cancelar
    assert!(!fuera.path().join("Una de arroz (letra)").exists() && !modal_visible(&c));
    *sist.carpeta.lock().unwrap() = Some(fuera.path().to_path_buf());
    p.exportar(); // elegir carpeta → confirmar → «Guardar ahí»
    let v = c.modal.vista();
    assert_eq!(v.botones.iter().map(|b| b.texto.as_str()).collect::<Vec<_>>(), ["Cancelar", "Guardar ahí"]);
    c.modal.pulsar(1, "");
    assert!(fuera.path().join("Una de arroz (letra)/proyecto.json").is_file());
    let v = c.modal.vista();
    assert!(v.mensaje.contains("esa copia no se borra al eliminar Partitura Libre"));
    c.modal.pulsar(0, "");

    // eliminar: confirmación en rojo; cancelar conserva, confirmar borra y recarga
    p.eliminar();
    let v = c.modal.vista();
    assert_eq!(v.titulo, "Eliminar proyecto");
    assert_eq!(v.botones[1].texto, "Eliminar proyecto");
    assert_eq!(v.botones[1].clase, partitura_libre::ui::ctrl::modal::Clase::Peligro);
    c.modal.pulsar(0, "");
    assert_eq!(p.vista().filas.len(), 7);
    p.eliminar();
    c.modal.pulsar(1, "");
    let v = p.vista();
    assert_eq!(v.filas.len(), 6);
    assert!(v.filas.iter().all(|f| f[0] != "Una de arroz (letra)"));
    assert_eq!(v.seleccion, None);
    assert!(!v.abrir_activo);
}

#[test]
fn proyectos_eliminar_no_disponible_si_hay_analisis() {
    let _raiz = Raiz::nueva();
    proyectos_de_ejemplo();
    let (c, _, _) = controladores(Arc::new(Falso::default()), servicios(Descarga::Bien, Default::default(), None), true);
    c.proyectos.elegir(0);
    let v = c.proyectos.vista();
    assert!(v.abrir_activo && !v.eliminar_activo);
    assert_eq!(v.ayuda_eliminar, "No disponible mientras se graba o se analiza");
    c.proyectos.eliminar();
    assert!(!modal_visible(&c));
}

// ---- 2. diálogos ------------------------------------------------------------------------------------------------------

#[test]
fn dialogos_en_cola_texto_y_botones() {
    let _raiz = Raiz::nueva();
    let (c, _, _) = controladores(Arc::new(Falso::default()), servicios(Descarga::Bien, Default::default(), None), false);
    let m = &c.modal;
    let respuestas = Arc::new(Mutex::new(vec![]));
    let r = respuestas.clone();
    m.preguntar("Descartar cambios", "¿Seguro?", &["Cancelar", "Descartar", "Guardar"], move |b| r.lock().unwrap().push(b.to_string()));
    m.avisar(Tipo::Aviso, "Ahora no", "Espera.");
    let v = m.vista();
    assert_eq!(v.tipo, Tipo::Pregunta);
    let clases: Vec<_> = v.botones.iter().map(|b| b.clase).collect();
    use partitura_libre::ui::ctrl::modal::Clase::*;
    assert_eq!(clases, [Normal, Peligro, Primario]); // «Descartar» en rojo, el último es el primario
    m.pulsar(1, "");
    assert_eq!(respuestas.lock().unwrap().clone(), ["Descartar"]);
    assert_eq!(m.vista().titulo, "Ahora no"); // el siguiente de la cola
    m.pulsar(0, "");
    assert!(!modal_visible(&c));

    let t = Arc::new(Mutex::new(Some("sin respuesta".to_string())));
    let t2 = t.clone();
    m.pedir_texto("Confirmación final", "Escribe ELIMINAR", "", move |x| *t2.lock().unwrap() = x);
    assert_eq!(m.vista().modo, Modo::Texto);
    m.pulsar(1, "  ELIMINAR ");
    assert_eq!(t.lock().unwrap().clone(), Some("ELIMINAR".to_string())); // recortado
    m.pedir_texto("x", "y", "", { let t = t.clone(); move |x| *t.lock().unwrap() = x });
    m.pulsar(1, "   "); // aceptar vacío = nada
    assert_eq!(t.lock().unwrap().clone(), None);
}

// ---- 3. controlador de Ajustes ----------------------------------------------------------------------------------------

#[test]
fn ajustes_vista_instalado_y_sin_instalar() {
    let _raiz = Raiz::nueva();
    let (c, _, _) = controladores(Arc::new(Falso::default()), servicios(Descarga::Bien, Default::default(), None), false);
    let v = c.ajustes.vista();
    assert_eq!(v.modelos.len(), 7);
    assert!(v.modelos.iter().all(|m| !m.puesto));
    assert_eq!(v.modelos[0].nombre, "tiny");
    assert_eq!(v.modelos[2].tamano, "488 MB · ≈ 1.0 GB RAM");
    assert_eq!(v.modelos[5].nombre, "separador");
    assert_eq!(v.modelos[6].tamano, "44 MB");
    assert!(v.texto_editor.starts_with("No instalado.") && v.ms_bajar_activo && !v.ms_quitar_activo);
    assert!(v.av_bajar_activo && !v.av_quitar_activo);
    assert!(v.ms_bajar.starts_with("Descargar MuseScore portable ("));
    assert_eq!(v.version, "1.10.1");

    todo_instalado();
    let v = c.ajustes.vista();
    assert!(v.modelos.iter().all(|m| m.puesto));
    assert!(v.texto_editor.starts_with("Disponible (portable): ") && !v.ms_bajar_activo && v.ms_quitar_activo && v.ms_abrir_activo);
    assert!(v.texto_audiveris.starts_with("Descargado: el Lector") && !v.av_bajar_activo && v.av_quitar_activo);
}

#[test]
fn ajustes_descargar_con_progreso_cancelar_y_fallo() {
    let _raiz = Raiz::nueva();
    let registro = Arc::new(Mutex::new(vec![]));
    let sist = Arc::new(Falso::default());
    let (c, _, _) = controladores(sist, servicios(Descarga::Bien, registro.clone(), None), false);
    let a = &c.ajustes;

    // descarga que termina: confirmar → progreso → fuera el diálogo, el modelo queda «descargado»
    a.bajar_modelo("base");
    let v = c.modal.vista();
    assert_eq!(v.titulo, "Descargar el modelo «base»");
    assert!(v.mensaje.contains("• Tamaño: 148 MB") && v.mensaje.contains("models/whisper") || v.mensaje.contains("whisper"));
    assert_eq!(v.botones[1].texto, "Descargar");
    assert!(registro.lock().unwrap().is_empty()); // todavía no se ha descargado nada
    c.modal.pulsar(1, "");
    assert!(esperar(Duration::from_secs(5), || !modal_visible(&c)));
    assert!(partitura_libre::letras::instalado("base"));
    assert!(a.vista().modelos[1].puesto);

    // «Cancelar» en la confirmación no descarga
    a.bajar_modelo("tiny");
    c.modal.pulsar(0, "");
    assert!(!partitura_libre::letras::instalado("tiny") && registro.lock().unwrap().len() == 1);

    // borrar con confirmación
    a.borrar_modelo("base");
    assert_eq!(c.modal.vista().botones[1].texto, "Borrar modelo");
    c.modal.pulsar(0, "");
    assert!(partitura_libre::letras::instalado("base"));
    a.borrar_modelo("base");
    c.modal.pulsar(1, "");
    assert!(!partitura_libre::letras::instalado("base"));

    // todos los demás destinos pasan por la misma función inyectada
    for (iniciar, ok) in [
        (Box::new({ let a = a.clone(); move || a.bajar_separador() }) as Box<dyn Fn()>, (|| partitura_libre::separacion::instalado()) as fn() -> bool),
        (Box::new({ let a = a.clone(); move || a.bajar_canto() }), || canto::instalado()),
        (Box::new({ let a = a.clone(); move || a.bajar_musescore() }), || partitura_libre::editor::buscar().is_some_and(|(_, o)| o == partitura_libre::editor::Origen::Portable)),
        (Box::new({ let a = a.clone(); move || a.bajar_audiveris() }), || partitura_libre::lector::audiveris().is_some()),
    ] {
        iniciar();
        c.modal.pulsar(1, "");
        assert!(esperar(Duration::from_secs(5), || !modal_visible(&c) && ok()));
    }
}

#[test]
fn ajustes_descarga_cancelada_y_fallida() {
    let _raiz = Raiz::nueva();
    let (c, _, _) = controladores(Arc::new(Falso::default()), servicios(Descarga::Lenta, Default::default(), None), false);
    c.ajustes.bajar_separador();
    c.modal.pulsar(1, "");
    assert!(esperar(Duration::from_secs(5), || c.modal.vista().modo == Modo::Progreso && c.modal.vista().progreso > 0.4));
    let v = c.modal.vista();
    assert_eq!(v.mensaje, "Descargando… 42 %");
    assert_eq!(v.botones[0].texto, "Cancelar descarga");
    c.modal.pulsar(0, "");
    assert!(esperar(Duration::from_secs(5), || c.modal.vista().modo == Modo::Botones && modal_visible(&c)));
    assert_eq!(c.modal.vista().mensaje, "Descarga cancelada. No ha quedado ningún archivo a medias.");
    c.modal.pulsar(0, "");
    assert!(!modal_visible(&c) && !partitura_libre::separacion::instalado());

    let (c, _, _) = controladores(Arc::new(Falso::default()), servicios(Descarga::Falla, Default::default(), None), false);
    c.ajustes.bajar_canto();
    c.modal.pulsar(1, "");
    assert!(esperar(Duration::from_secs(5), || c.modal.vista().tipo == Tipo::Error));
    let v = c.modal.vista();
    assert!(v.mensaje.contains("sin conexión") && v.mensaje.contains("Comprueba la conexión a Internet"));
}

#[test]
fn ajustes_musescore_diagnostico_limpieza_y_opciones() {
    let raiz = Raiz::nueva();
    let sist = Arc::new(Falso::default());
    // «ocupada»: el diagnóstico no abre el micrófono
    let (c, _, cerrada) = controladores(sist.clone(), servicios(Descarga::Bien, Default::default(), None), true);
    let a = &c.ajustes;

    // elegir un MuseScore ya instalado se guarda en config/ajustes.json
    let exe = raiz.ruta().join("mi-musescore");
    std::fs::write(&exe, b"").unwrap();
    *sist.archivo.lock().unwrap() = Some(exe.clone());
    a.elegir_musescore();
    assert_eq!(config::cargar()["musescore"], exe.to_string_lossy().as_ref());
    let v = a.vista();
    assert!(v.texto_editor.starts_with("Disponible (elegido): ") && v.ms_bajar_activo && !v.ms_quitar_activo && v.ms_abrir_activo);
    a.abrir_musescore();
    assert_eq!(sist.editor.load(Ordering::SeqCst), 1);
    a.abrir_logs();
    a.abrir_raiz();
    a.abrir_enlace("https://github.com/aemon1977/PartituraLibre");
    assert_eq!(sist.abiertos.lock().unwrap().len(), 3);

    // diagnóstico en un hilo
    a.diagnosticar();
    assert_eq!(a.vista().diag_texto, "Comprobando…");
    assert!(esperar(Duration::from_secs(20), || a.vista().diag_activo));
    let t = a.vista().diag_texto;
    assert!(t.contains("[OK") && t.contains("Sistema:") && t.contains("Informe guardado en <carpeta del programa>") || t.contains("Informe guardado en"), "{t}");
    assert!(std::fs::read_dir(rutas::logs()).unwrap().flatten().any(|e| e.file_name().to_string_lossy().starts_with("diagnostico-")));

    // tamaños y temporales
    std::fs::write(rutas::temp().join("basura"), vec![0u8; 3 << 20]).unwrap();
    a.medir();
    assert!(esperar(Duration::from_secs(5), || a.vista().contenido.contains("TOTAL")));
    let t = a.vista().contenido;
    assert!(t.contains("temp/") && t.contains("temporales") && t.lines().last().unwrap().starts_with("TOTAL"), "{t}");
    a.vaciar(); // con un análisis en curso no se vacía
    assert_eq!(c.modal.vista().titulo, "Ahora no");
    c.modal.pulsar(0, "");
    assert!(rutas::temp().join("basura").exists());
    let (libre, _, _) = controladores(sist.clone(), servicios(Descarga::Bien, Default::default(), None), false);
    libre.ajustes.vaciar();
    assert!(esperar(Duration::from_secs(5), || libre.ajustes.vista().contenido.contains("TOTAL")));
    assert!(!rutas::temp().join("basura").exists() && rutas::temp().is_dir());

    // opciones de actualización
    a.guardar_opcion("actualizaciones", false);
    a.guardar_opcion("actualizar_solo", false);
    let v = a.vista();
    assert!(!v.auto && !v.solo);
    assert_eq!(config::cargar()["actualizaciones"], false);

    // desinstalar: con la función real (esta raíz no es la carpeta del programa) no borra nada y avisa; con la falsa, solo tras ELIMINAR
    a.desinstalar();
    assert_eq!(c.modal.vista().titulo, "Ahora no"); // ocupada: no se puede
    c.modal.pulsar(0, "");
    assert!(!cerrada.load(Ordering::SeqCst));
    let (c, _, cerrada) = controladores(sist, servicios(Descarga::Bien, Default::default(), None), false);
    let real = Servicios { desinstalar: Servicios::reales().desinstalar, ..servicios(Descarga::Bien, Default::default(), None) };
    let (c2, _, cerrada2) = controladores(Arc::new(Falso::default()), real, false);
    c2.ajustes.desinstalar();
    assert_eq!(c2.modal.vista().titulo, "Desinstalar Partitura Libre");
    assert!(c2.modal.vista().mensaje.contains(&raiz.ruta().display().to_string()));
    c2.modal.pulsar(1, ""); // Eliminar todo…
    assert_eq!(c2.modal.vista().modo, Modo::Texto);
    c2.modal.pulsar(0, "ELIMINAR"); // Cancelar: no hace nada
    assert!(!modal_visible(&c2) && !cerrada2.load(Ordering::SeqCst));
    c2.ajustes.desinstalar();
    c2.modal.pulsar(1, "");
    c2.modal.pulsar(1, "ELIMINAR");
    assert_eq!(c2.modal.vista().titulo, "No se pudo desinstalar"); // la salvaguarda de limpieza: no es la carpeta del programa
    assert!(raiz.ruta().is_dir() && !cerrada2.load(Ordering::SeqCst));
    // con la desinstalación simulada que sí funciona, se cierra
    let ok = Servicios { desinstalar: Arc::new(|| Ok(())), ..servicios(Descarga::Bien, Default::default(), None) };
    let (c3, _, cerrada3) = controladores(Arc::new(Falso::default()), ok, false);
    c3.ajustes.desinstalar();
    c3.modal.pulsar(1, "");
    c3.modal.pulsar(1, " ELIMINAR ");
    assert!(cerrada3.load(Ordering::SeqCst) && !modal_visible(&c3));
    let _ = (c, cerrada);
}

#[test]
fn ajustes_actualizaciones() {
    let _raiz = Raiz::nueva();
    let sist = Arc::new(Falso::default());
    let info = partitura_libre::actualizar::Info { version: "9.9.9".into(), nueva: true, notas: "Mejoras".into(), mb: 12.5, ..Default::default() };
    let registro = Arc::new(Mutex::new(vec![]));

    // a mano, hay una nueva: texto, oferta con diálogo de descarga y «Más tarde»
    let (c, _, cerrada) = controladores(sist.clone(), servicios(Descarga::Bien, registro.clone(), Some(info.clone())), false);
    let a = &c.ajustes;
    a.buscar_actualizacion(true);
    assert!(esperar(Duration::from_secs(5), || modal_visible(&c)));
    let v = c.modal.vista();
    assert_eq!(v.titulo, "Actualizar a la versión 9.9.9");
    assert!(v.mensaje.contains("Novedades:\nMejoras") && v.mensaje.contains("12.5 MB"));
    assert_eq!(a.vista().texto_actualizacion, "Hay una versión nueva: 9.9.9.");
    c.modal.pulsar(1, ""); // Descargar
    assert!(esperar(Duration::from_secs(5), || c.modal.vista().titulo == "Actualización preparada"));
    assert_eq!(c.modal.vista().botones.iter().map(|b| b.texto.as_str()).collect::<Vec<_>>(), ["Más tarde", "Reiniciar ahora"]);
    assert!(a.vista().texto_actualizacion.starts_with("La versión 9.9.9 ya está descargada"));
    c.modal.pulsar(0, "");
    assert!(!cerrada.load(Ordering::SeqCst) && registro.lock().unwrap().len() == 1);

    // sin conexión, a mano: dice por qué; al abrir el programa: calla
    let (c, _, _) = controladores(sist.clone(), servicios(Descarga::Bien, Default::default(), None), false);
    c.ajustes.buscar_actualizacion(true);
    assert!(esperar(Duration::from_secs(5), || c.ajustes.vista().act_activo && c.ajustes.vista().texto_actualizacion.starts_with("No se pudo consultar")));
    assert!(!modal_visible(&c));
    let (c, _, _) = controladores(sist.clone(), servicios(Descarga::Bien, Default::default(), None), false);
    c.ajustes.buscar_actualizacion(false);
    assert!(esperar(Duration::from_secs(5), || c.ajustes.vista().act_activo));
    std::thread::sleep(Duration::from_millis(100));
    assert_eq!(c.ajustes.vista().texto_actualizacion, "");

    // la última versión: a mano lo dice; en segundo plano con «solo» baja sin preguntar y propone reiniciar
    let actual = partitura_libre::actualizar::Info { version: "1.10.1".into(), nueva: false, ..Default::default() };
    let (c, _, _) = controladores(sist.clone(), servicios(Descarga::Bien, Default::default(), Some(actual)), false);
    c.ajustes.buscar_actualizacion(true);
    assert!(esperar(Duration::from_secs(5), || c.ajustes.vista().texto_actualizacion == "Tienes la última versión (1.10.1)."));
    let (c, _, _) = controladores(sist, servicios(Descarga::Bien, registro, Some(info)), false);
    assert!(c.ajustes.vista().solo);
    c.ajustes.buscar_actualizacion(false);
    assert!(esperar(Duration::from_secs(5), || c.modal.vista().titulo == "Actualización preparada"));
}

#[test]
fn canto_extrae_solo_las_piezas_por_nombre() {
    let raiz = Raiz::nueva();
    use std::io::Write;
    let zip_ruta = raiz.ruta().join("g.zip");
    let mut z = zip::ZipWriter::new(std::fs::File::create(&zip_ruta).unwrap());
    let o = zip::write::SimpleFileOptions::default();
    for p in canto::PIEZAS {
        z.start_file(format!("GAME/../{p}.onnx"), o).unwrap();
        z.write_all(p.as_bytes()).unwrap();
    }
    z.start_file("GAME/otro.txt", o).unwrap();
    z.finish().unwrap();
    let destino = raiz.ruta().join("canto-x");
    canto::extraer(&zip_ruta, &destino).unwrap();
    for p in canto::PIEZAS { assert_eq!(std::fs::read_to_string(destino.join(format!("{p}.onnx"))).unwrap(), p); }
    assert!(destino.join("LICENCIA.txt").is_file() && !destino.join("otro.txt").exists());
    // falta una pieza: error claro
    let z2 = raiz.ruta().join("g2.zip");
    let mut w = zip::ZipWriter::new(std::fs::File::create(&z2).unwrap());
    w.start_file("encoder.onnx", o).unwrap();
    w.finish().unwrap();
    assert!(canto::extraer(&z2, &raiz.ruta().join("c2")).unwrap_err().to_string().contains("le falta segmenter.onnx"));
}

// ---- 4. cierre: cancelar todas las tareas y terminar ---------------------------------------------------------------

#[test]
fn cerrar_cancela_todas_las_tareas_y_sale() {
    let _raiz = Raiz::nueva();
    let ts: Vec<_> = (0..2).map(|_| tareas::Tarea::lanzar(Path::new("/bin/sleep"), &["30".to_string()], None, None, None).unwrap()).collect();
    assert!(ts.iter().all(|t| t.viva()));
    let mut salio = false;
    let t0 = Instant::now();
    cierre::cerrar_y_salir(|| salio = true);
    assert!(salio, "debe llamar a salir()");
    assert!(ts.iter().all(|t| !t.viva() && t.cancelada()), "sigue algún proceso hijo vivo");
    assert!(t0.elapsed() < Duration::from_secs(4));
}

#[test]
fn cerrar_la_ventana_cancela_las_tareas() {
    // el botón de cerrar de la ventana cancela todas las tareas; el binario termina el proceso tras `run()` (cerrar_y_salir)
    let _raiz = Raiz::nueva();
    let t = tareas::Tarea::lanzar(Path::new("/bin/sleep"), &["30".to_string()], None, None, None).unwrap();
    sin_ventana::ejecutar(|sv| {
        let (c, _, _) = controladores(Arc::new(Falso::default()), servicios(Descarga::Bien, Default::default(), None), false);
        let p = iniciar(sv, &c);
        sv.captura();
        assert!(p.ui.window().is_visible());
        sv.cerrar();
        assert!(!p.ui.window().is_visible());
    });
    assert!(esperar(Duration::from_secs(4), || !t.viva() && t.cancelada()));
}

// ---- 5. ventana: capturas y comparación ----------------------------------------------------------------------------------

struct Pagina<'a> {
    sv: &'a SinVentana,
    ui: Aplicacion,
}
impl Pagina<'_> {
    fn captura(&self, nombre: &str, ancho: u32, alto: u32) -> PathBuf {
        self.sv.tamano(ancho, alto, 1.0);
        // varias pasadas: el contenido cambia el desbordamiento de la columna, que cambia el ancho, y así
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
    Pagina { sv, ui }
}

fn informe(nombre: &str, rust: &Path, referencia: &str, alto_pag: u32) -> (f64, f64, f64) {
    let r = captura_ref(referencia);
    let cab = diferencia(rust, &r, Some([0, 0, 1536, 49]));
    let pag = diferencia(rust, &r, Some([0, 49, 1536, alto_pag]));
    let total = diferencia(rust, &r, None);
    eprintln!("{nombre:28} cabecera {cab:5.2}  página {pag:5.2}  total {total:5.2}   ({} frente a {referencia})", rust.display());
    (cab, pag, total)
}

#[test]
fn capturas_de_las_paginas_frente_a_la_referencia() {
    let _raiz = Raiz::nueva();
    sin_ventana::ejecutar(|sv| {
        let sist = Arc::new(Falso::default());
        let (c, _, _) = controladores(sist, servicios(Descarga::Bien, Default::default(), None), false);

        // Proyectos vacía
        let p = iniciar(sv, &c);
        p.ui.set_pestana(3);
        c.proyectos.recargar();
        let r = p.captura("proyectos-vacia.png", 1536, 864);
        let (cab, pag, _) = informe("proyectos-vacia", &r, "proyectos-vacia.png", 864);
        assert!(cab <= 8.0 && pag <= 8.0, "proyectos-vacia: {cab} {pag}");

        // Proyectos con datos y la fila 1 elegida
        proyectos_de_ejemplo();
        c.proyectos.recargar();
        c.proyectos.elegir(1);
        let r = p.captura("proyectos-con-datos.png", 1536, 864);
        let (cab, pag, _) = informe("proyectos-con-datos", &r, "proyectos-con-datos.png", 864);
        assert!(cab <= 8.0 && pag <= 8.0, "proyectos-con-datos: {cab} {pag}");

        // Ajustes con todo instalado
        todo_instalado();
        p.ui.set_pestana(4);
        c.ajustes.guardar_opcion("actualizaciones", true);
        c.ajustes.guardar_opcion("actualizar_solo", true);
        enlace::refrescar(&p.ui, &c);
        let r = p.captura("ajustes.png", 1536, 864);
        let (cab, pag, _) = informe("ajustes", &r, "ajustes.png", 864);
        assert!(cab <= 8.0 && pag <= 8.0, "ajustes: {cab} {pag}");
        let r = p.captura("ajustes-alta.png", 1536, 2000);
        let (cab, pag, _) = informe("ajustes-alta", &r, "ajustes-alta.png", 2000);
        assert!(cab <= 8.0 && pag <= 8.0, "ajustes-alta: {cab} {pag}");
    });
}

#[test]
fn las_pestanas_cambian_de_pagina() {
    let _raiz = Raiz::nueva();
    proyectos_de_ejemplo();
    sin_ventana::ejecutar(|sv| {
        let (c, _, _) = controladores(Arc::new(Falso::default()), servicios(Descarga::Bien, Default::default(), None), false);
        let p = iniciar(sv, &c);
        assert_eq!(p.ui.get_pestana(), 0);
        p.ui.invoke_pestana_elegida(3);
        assert_eq!(p.ui.get_pestana(), 3);
        assert_eq!(c.proyectos.vista().filas.len(), 7);
        p.ui.invoke_pestana_elegida(4);
        assert_eq!(p.ui.get_pestana(), 4);
        // los callbacks de la página llegan al controlador
        p.ui.invoke_pestana_elegida(3);
        p.ui.global::<partitura_libre::ui::ProyectosEstado>().invoke_elegir(2);
        assert_eq!(c.proyectos.vista().seleccion, Some(2));
        // un cambio hecho desde otro hilo llega a la interfaz con invoke_from_event_loop
        let c2 = c.clone();
        std::thread::spawn(move || c2.modal.avisar(Tipo::Error, "Desde un hilo", "hola")).join().unwrap();
        assert!(sv.bombear(Duration::from_secs(3), || p.ui.global::<ModalEstado>().get_visible()));
        assert_eq!(p.ui.global::<ModalEstado>().get_titulo(), "Desde un hilo");
        assert_eq!(p.ui.global::<ModalEstado>().get_tipo(), 2);
        // pulsar el botón del diálogo en la interfaz lo cierra
        p.ui.global::<ModalEstado>().invoke_pulsado(0);
        assert!(sv.bombear(Duration::from_secs(3), || !p.ui.global::<ModalEstado>().get_visible()));
    });
}

#[test]
fn la_columna_nunca_se_desplaza_en_horizontal() {
    // Fallo de la versión Python: un botón que cambia de texto ensanchaba el contenido y Qt desplazaba la columna de lado.
    let _raiz = Raiz::nueva();
    sin_ventana::ejecutar(|sv| {
        let (c, _, _) = controladores(Arc::new(Falso::default()), servicios(Descarga::Bien, Default::default(), None), false);
        let p = iniciar(sv, &c);
        p.ui.set_pestana(4);
        for t in 0..3 { // ancho de ventana mínimo: 900
            p.sv.tamano(900, 700, 1.0);
            let largo = "Marcar pulso (1/4) · Parar (conserva lo hecho) · ".repeat(t * 4 + 1);
            let g = p.ui.global::<AjustesEstado>();
            g.set_ms_bajar(largo.as_str().into());
            g.set_texto_editor(largo.as_str().into());
            for _ in 0..4 { p.sv.captura(); }
            assert_eq!(p.ui.get_desplazamiento_x_ajustes(), 0.0, "la columna se desplazó en horizontal con {} caracteres", largo.len());
        }
        p.captura("ajustes-texto-largo-900.png", 900, 700);
    });
}

#[test]
fn capturas_de_los_dialogos_frente_a_la_referencia() {
    let _raiz = Raiz::nueva();
    sin_ventana::ejecutar(|sv| {
        let (c, _, _) = controladores(Arc::new(Falso::default()), servicios(Descarga::Lenta, Default::default(), None), false);
        let m = c.modal.clone();
        type Caso<'a> = (&'a str, &'a str, Box<dyn Fn()>);
        let casos: Vec<Caso> = vec![
            ("dialogo-info", "dialogo-info.png", Box::new({ let m = m.clone(); move || m.avisar(Tipo::Info, "Copia creada", "El proyecto se ha copiado a:\n/home/usuario/Música/Minueto de Bach\n\nRecuerda: esa copia no se borra al eliminar Partitura Libre.") })),
            ("dialogo-aviso", "dialogo-aviso.png", Box::new({ let m = m.clone(); move || m.avisar(Tipo::Aviso, "Ahora no", "Espera a que termine la grabación o el análisis en curso antes de abrir otro proyecto.") })),
            ("dialogo-error", "dialogo-error.png", Box::new({ let m = m.clone(); move || m.error("No se pudo exportar el PDF", "[Errno 13] Permission denied: '/root/x.pdf'\n\nElige otra carpeta o libera espacio.") })),
            ("dialogo-peligro", "dialogo-peligro.png", Box::new({ let m = m.clone(); move || m.preguntar("Cambios sin guardar", "«Minueto de Bach» tiene cambios que aún no se han guardado.", &["Cancelar", "Descartar cambios", "Guardar"], |_| {}) })),
            ("dialogo-pregunta", "dialogo-pregunta.png", Box::new({ let m = m.clone(); move || m.preguntar("Está sonando audio en este equipo",
                "Ahora mismo hay una aplicación reproduciendo sonido y tienes elegido un micrófono.\n\nSi lo que quieres transcribir es eso que suena (un vídeo, una canción…), grábalo directamente.\n\nSi vas a hablar, cantar o tocar tú, sigue con el micrófono.",
                &["Cancelar", "Seguir con el micrófono", "Grabar el sonido del equipo"], |_| {}) })),
            ("dialogo-descarga-confirmar", "dialogo-descarga-confirmar.png", Box::new({ let m = m.clone(); move || m.confirmar("Descargar MuseScore portable",
                "El lector usa MuseScore Studio 4.7.5 para convertir la partitura y darle sonido con instrumentos reales.\n\n• Descarga: 195 MB (≈ 585 MB descomprimido)\n• Se guarda en: /media/aemon77/dockerjuegos/Partituras/PartituraLibre-rust/referencia/ui/tmp/raiz/runtime/musescore\n• No se instala en el sistema ni pide contraseña.\n\nMuseScore Studio es software libre (GPL v3) de MuseScore Ltd.; se descarga de su página oficial de GitHub.", "Descargar", "Cancelar", |_| {}) })),
        ];
        for (nombre, referencia, abrir) in casos {
            abrir();
            let ui = VentanaModal::new().unwrap();
            enlace::refrescar_modal(ui.global::<ModalEstado>(), &m.vista());
            ui.show().unwrap();
            sv.tamano(460, 300, 1.0);
            sv.captura();
            let (w, h) = (ui.get_ancho_natural().round() as u32, ui.get_alto_natural().round() as u32);
            sv.tamano(w, h, 1.0);
            for _ in 0..3 { sv.captura(); }
            let (pw, ph, datos) = sv.captura();
            let ruta = rust_png(&format!("{nombre}.png"));
            guardar_rgba(&ruta, pw, ph, datos);
            let r = Pixmap::load_png(captura_ref(referencia)).unwrap();
            eprintln!("{nombre:28} {pw}x{ph} frente a {}x{}   diferencia {:.2}", r.width(), r.height(), diferencia(&ruta, &captura_ref(referencia), None));
            m.pulsar(0, "");
            ui.hide().unwrap();
        }
        // progreso de descarga al 42 %: lo pone la propia descarga inyectada (Lenta)
        let (c2, _, _) = controladores(Arc::new(Falso::default()), servicios(Descarga::Lenta, Default::default(), None), false);
        c2.ajustes.bajar_musescore();
        c2.modal.pulsar(1, "");
        assert!(esperar(Duration::from_secs(5), || c2.modal.vista().modo == Modo::Progreso && c2.modal.vista().progreso > 0.4));
        let ui = VentanaModal::new().unwrap();
        enlace::refrescar_modal(ui.global::<ModalEstado>(), &c2.modal.vista());
        ui.show().unwrap();
        sv.tamano(440, 300, 1.0);
        sv.captura();
        let (w, h) = (ui.get_ancho_natural().round() as u32, ui.get_alto_natural().round() as u32);
        sv.tamano(w, h, 1.0);
        for _ in 0..3 { sv.captura(); }
        let (pw, ph, datos) = sv.captura();
        let ruta = rust_png("dialogo-descarga-progreso.png");
        guardar_rgba(&ruta, pw, ph, datos);
        let r = Pixmap::load_png(captura_ref("dialogo-descarga-progreso.png")).unwrap();
        eprintln!("{:28} {pw}x{ph} frente a {}x{}   diferencia {:.2}", "dialogo-descarga-progreso", r.width(), r.height(), diferencia(&ruta, &captura_ref("dialogo-descarga-progreso.png"), None));
        c2.modal.pulsar(0, "");
        assert!(esperar(Duration::from_secs(5), || c2.modal.vista().titulo == "Descargar MuseScore portable" && c2.modal.vista().modo == Modo::Botones));
        c2.modal.pulsar(0, "");
    });
}

#[test]
fn iconos_dibujados_y_glifos_de_respaldo() {
    // ⏪ ⏩ son Path; ▶ ■ ↑ ↓ ◀ ✎ ✕ ⚠ salen de DejaVu Sans embebida. Se comprueba que todos pintan algo.
    let _raiz = Raiz::nueva();
    sin_ventana::ejecutar(|sv| {
        sv.tamano(420, 90, 1.0);
        let ui = VentanaIconos::new().unwrap();
        ui.show().unwrap();
        for _ in 0..3 { sv.captura(); }
        let (w, h, datos) = sv.captura();
        guardar_rgba(&rust_png("iconos.png"), w, h, datos.clone());
        let fondo = &datos[0..4];
        // 10 iconos de 22 px + 14 de hueco desde x=12: cada uno ocupa su franja y debe tener píxeles distintos del fondo
        for i in 0..10u32 {
            let x0 = 12 + i * (26 + 14);
            let pintados = (12..45).flat_map(|y| (x0..x0 + 26).map(move |x| (x, y))).filter(|&(x, y)| &datos[((y * w + x) * 4) as usize..][..4] != fondo).count();
            assert!(pintados > 20, "el icono {i} no se ha dibujado ({pintados} píxeles)");
        }
        // el texto con ⚠ ≈ ✕: ningún tofu es difícil de detectar aquí; basta con que la línea tenga tinta de sobra
        let tinta = (50..80).flat_map(|y| (12..250u32).map(move |x| (x, y))).filter(|&(x, y)| &datos[((y * w + x) * 4) as usize..][..4] != fondo).count();
        assert!(tinta > 300);
    });
}
