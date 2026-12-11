//! Controladores de la interfaz (fase 6.2): estado y lógica de cada página en structs de Rust que NO dependen de Slint,
//! así se prueban sin ventana. Son `Clone + Send + Sync` (estado en `Arc<Mutex<..>>`): los hilos de trabajo los usan
//! directamente y avisan a la interfaz con un `Aviso`, que `enlace` conecta con `slint::invoke_from_event_loop`.
use std::sync::{Arc, Mutex};

pub mod ajustes;
pub mod captura;
pub mod cierre;
pub mod enlace;
pub mod lector;
pub mod letras;
pub mod modal;
pub mod partituras;
pub mod proyectos;
pub mod sistema;

/// «Algo ha cambiado, repinta»: lo llama cualquier hilo y lo atiende la interfaz. Hasta que se conecta no hace nada.
#[derive(Clone, Default)]
pub struct Aviso(Arc<Mutex<Option<Notificador>>>);

type Notificador = Arc<dyn Fn() + Send + Sync>;

impl Aviso {
    pub fn conectar(&self, f: impl Fn() + Send + Sync + 'static) {
        *self.0.lock().unwrap_or_else(|e| e.into_inner()) = Some(Arc::new(f));
    }
    pub fn avisar(&self) {
        let f = self.0.lock().unwrap_or_else(|e| e.into_inner()).clone();
        if let Some(f) = f {
            f();
        }
    }
}

/// Bloqueo que sobrevive a un pánico de otro hilo (el estado de la interfaz no debe quedar inutilizable).
pub(crate) fn tomar<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// Trabajo lento fuera del hilo de la interfaz (`tema.en_hilo`): `fin` recibe el resultado, o el pánico como texto.
pub fn en_hilo<T: Send + 'static>(trabajo: impl FnOnce() -> T + Send + 'static, fin: impl FnOnce(Result<T, String>) + Send + 'static) {
    std::thread::spawn(move || {
        let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(trabajo)).map_err(|p| {
            p.downcast_ref::<String>().cloned().or_else(|| p.downcast_ref::<&str>().map(|s| s.to_string())).unwrap_or_else(|| "error interno".into())
        });
        fin(r);
    });
}

pub const AVISO_EXTERNO: &str = "La carpeta elegida está FUERA de la carpeta de Partitura Libre. Lo que guardes ahí no se borrará al eliminar el programa: tendrás que borrarlo a mano si quieres.";

/// `tema.avisar_si_externo`: sigue con `continuar` si `ruta` está dentro del programa o el usuario acepta dejarla fuera.
pub fn si_externo(modal: &modal::Modal, ruta: &std::path::Path, continuar: impl FnOnce() + Send + 'static) {
    if crate::rutas::dentro_de(ruta, &crate::rutas::raiz()) {
        continuar();
    } else {
        modal.confirmar("Ubicación externa", &format!("{AVISO_EXTERNO}\n\n{}", ruta.display()), "Guardar ahí", "Cancelar", move |si| if si { continuar(); });
    }
}
