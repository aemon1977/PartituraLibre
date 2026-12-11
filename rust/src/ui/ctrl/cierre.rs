//! Cierre de la aplicación. Python dejaba el proceso vivo al cerrar la ventana: aquí se cancelan TODAS las tareas
//! (procesos hijo de análisis), se cierra el editor lanzado y se termina el proceso.
use crate::{editor, tareas};

/// Cancela las tareas en marcha y cierra los editores abiertos por la aplicación.
pub fn cerrar_motores() {
    tareas::cancelar_todas();
    editor::cerrar();
}

/// Cierra los motores y llama a `salir` (en la aplicación, `std::process::exit(0)`; en las pruebas, algo inofensivo).
pub fn cerrar_y_salir(salir: impl FnOnce()) {
    cerrar_motores();
    salir();
}
