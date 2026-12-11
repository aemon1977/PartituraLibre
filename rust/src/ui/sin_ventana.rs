//! Plataforma Slint sin pantalla: renderizador por software + cola de eventos propia.
//! Sirve para las pruebas visuales (`captura`) y para probar `invoke_from_event_loop` (`bombear`).
//! `set_platform` solo se puede llamar una vez por proceso y los componentes de Slint son de un solo hilo: `ejecutar` lleva
//! cada trabajo a un único hilo de interfaz (creado la primera vez) y espera su resultado, así que sirve desde cualquier test.
use slint::platform::software_renderer::{MinimalSoftwareWindow, RepaintBufferType};
use slint::platform::{EventLoopProxy, Platform, WindowAdapter, WindowEvent};
use slint::{EventLoopError, PhysicalSize, PlatformError};
use std::cell::RefCell;
use std::rc::Rc;
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

type Tarea = Box<dyn FnOnce() + Send>;

struct Proxy(Sender<Option<Tarea>>); // None = salir
impl EventLoopProxy for Proxy {
    fn quit_event_loop(&self) -> Result<(), EventLoopError> {
        self.0.send(None).map_err(|_| EventLoopError::EventLoopTerminated)
    }
    fn invoke_from_event_loop(&self, t: Tarea) -> Result<(), EventLoopError> {
        self.0.send(Some(t)).map_err(|_| EventLoopError::EventLoopTerminated)
    }
}

struct Plataforma {
    ventana: Rc<MinimalSoftwareWindow>,
    tx: Sender<Option<Tarea>>,
}
impl Platform for Plataforma {
    fn create_window_adapter(&self) -> Result<Rc<dyn WindowAdapter>, PlatformError> {
        Ok(self.ventana.clone())
    }
    fn new_event_loop_proxy(&self) -> Option<Box<dyn EventLoopProxy>> {
        Some(Box::new(Proxy(self.tx.clone())))
    }
}

/// Entorno sin pantalla del hilo actual: llámalo una vez antes de crear componentes.
pub struct SinVentana {
    ventana: Rc<MinimalSoftwareWindow>,
    rx: RefCell<Receiver<Option<Tarea>>>,
}

impl SinVentana {
    fn nuevo() -> Self {
        let ventana = MinimalSoftwareWindow::new(RepaintBufferType::NewBuffer);
        let (tx, rx) = std::sync::mpsc::channel();
        slint::platform::set_platform(Box::new(Plataforma { ventana: ventana.clone(), tx })).expect("plataforma ya fijada en este hilo");
        Self { ventana, rx: RefCell::new(rx) }
    }

    /// Tamaño lógico `ancho` x `alto` con ese factor de escala (la imagen sale de `ancho*escala` x `alto*escala` px).
    pub fn tamano(&self, ancho: u32, alto: u32, escala: f32) {
        self.ventana.dispatch_event(WindowEvent::ScaleFactorChanged { scale_factor: escala });
        self.ventana.set_size(PhysicalSize::new((ancho as f32 * escala).round() as u32, (alto as f32 * escala).round() as u32));
    }

    /// El usuario pulsa el botón de cerrar de la ventana.
    pub fn cerrar(&self) {
        self.ventana.dispatch_event(WindowEvent::CloseRequested);
    }

    /// Imagen RGBA de la ventana (la ventana debe estar mostrada: `componente.show()`).
    pub fn captura(&self) -> (u32, u32, Vec<u8>) {
        slint::platform::update_timers_and_animations();
        let b = self.ventana.take_snapshot().expect("captura");
        (b.width(), b.height(), b.as_bytes().to_vec())
    }

    /// Atiende las tareas de `invoke_from_event_loop` hasta que `hecho()` o pase `limite`. Devuelve si se cumplió.
    pub fn bombear(&self, limite: Duration, mut hecho: impl FnMut() -> bool) -> bool {
        let fin = Instant::now() + limite;
        let rx = self.rx.borrow();
        while Instant::now() < fin {
            if let Ok(Some(t)) = rx.recv_timeout(Duration::from_millis(10)) {
                t();
            }
            slint::platform::update_timers_and_animations();
            if hecho() {
                return true;
            }
        }
        false
    }
}

type Trabajo = Box<dyn FnOnce(&SinVentana) + Send>;
static HILO: OnceLock<Mutex<Sender<Trabajo>>> = OnceLock::new();

/// Ejecuta `f` en el hilo de interfaz sin pantalla y devuelve cuando termina; un pánico de `f` se reenvía al llamante.
/// Los componentes Slint se crean y se sueltan dentro de `f` (comparten la misma ventana).
pub fn ejecutar(f: impl FnOnce(&SinVentana) + Send + 'static) {
    let cola = HILO.get_or_init(|| {
        let (tx, rx) = channel::<Trabajo>();
        std::thread::spawn(move || {
            let sv = SinVentana::nuevo();
            for t in rx {
                t(&sv);
            }
        });
        Mutex::new(tx)
    });
    let (fin, espera) = channel();
    let trabajo: Trabajo = Box::new(move |sv| {
        let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| f(sv)));
        let _ = fin.send(r);
    });
    cola.lock().unwrap_or_else(|e| e.into_inner()).send(trabajo).expect("hilo de interfaz");
    if let Err(p) = espera.recv().expect("hilo de interfaz") {
        std::panic::resume_unwind(p);
    }
}
