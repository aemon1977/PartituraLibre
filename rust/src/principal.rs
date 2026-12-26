//! Aplicación PartituraLibre: abre la ventana (Slint) con los controladores de `partitura_libre::ui::ctrl`.
//! Se llama «PartituraLibre» porque `limpieza::es_carpeta_del_programa` y `actualizar` buscan ese nombre.
#![allow(non_snake_case)]
#![cfg_attr(windows, windows_subsystem = "windows")] // sin consola negra al hacer doble clic
use std::sync::Arc;
use std::time::Duration;

use partitura_libre::ui::ctrl::ajustes::Servicios;
use partitura_libre::ui::ctrl::cierre;
use partitura_libre::ui::ctrl::enlace::{self, Controladores};
use partitura_libre::ui::ctrl::modal::Tipo;
use partitura_libre::ui::ctrl::sistema::SistemaReal;
use partitura_libre::ui::Aplicacion;
use partitura_libre::{config, proyectos, rutas};
use slint::ComponentHandle;

fn main() -> Result<(), slint::PlatformError> {
    // Sin medidor de MangoHud aunque la sesión lo active para todo (antes de crear hilos o la ventana).
    unsafe { std::env::set_var("DISABLE_MANGOHUD", "1") };
    // `PartituraLibre --motor notas|voz|separar …`: hace el trabajo de los motores (ver `rutas::motor`).
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.first().map(String::as_str) == Some("--motor") {
        let resto = args.get(2..).unwrap_or_default();
        std::process::exit(match args.get(1).map(String::as_str) {
            Some("notas") => partitura_libre::worker_notas::principal(resto),
            Some("voz") => partitura_libre::voz::principal(resto),
            Some("separar") => partitura_libre::separacion::proceso(resto),
            _ => { eprintln!("uso: PartituraLibre --motor notas|voz|separar …"); 2 }
        });
    }
    let _ = rutas::crear_carpetas();
    if std::env::args().any(|a| a == "--diagnostico") {
        // Como `iniciar-linux.sh --diagnostico` de Python: informe por la salida, sin ventana.
        print!("{}", partitura_libre::diagnostico::informe(&partitura_libre::diagnostico::comprobar(false)));
        return Ok(());
    }
    // Versión que `buscar_actualizacion` dejó descargada: se pone en lugar de este ejecutable y se abre la nueva.
    let exe = std::env::current_exe().unwrap_or_default();
    match partitura_libre::actualizar::aplicar() {
        Ok(v) if !v.is_empty() && partitura_libre::actualizar::abrir(&exe).is_ok() => return Ok(()),
        Err(e) => eprintln!("No se pudo aplicar la actualización: {e}"),
        _ => {}
    }
    let interrumpidas = proyectos::marcar_interrumpidos().unwrap_or(0);
    let ui = Aplicacion::new()?;
    // Wayland/X11: el escritorio busca el icono en partituralibre.desktop (ver probar-rust.sh).
    let _ = slint::set_xdg_app_id("partituralibre");
    let w = ui.as_weak();
    let c = Controladores::nuevos(
        Arc::new(SistemaReal),
        Servicios::reales(),
        Arc::new(|| false), // grabando o analizando: `nuevos` le suma lo de Partituras
        Arc::new(move |_carpeta, tipo| {
            let _ = w.upgrade_in_event_loop(move |ui| ui.invoke_pestana_elegida(enlace::pestana_de(&tipo)));
        }),
        Arc::new(|| { let _ = slint::quit_event_loop(); }),
    );
    enlace::conectar(&ui, &c);
    c.partituras.captura.cargar_micros();
    c.letras.captura.cargar_micros();
    if interrumpidas > 0 {
        c.modal.avisar(Tipo::Aviso, "Grabación recuperada", &format!("El programa se cerró mientras grababa. Se ha conservado el audio de \
{interrumpidas} toma(s) hasta el momento del corte; están en «Grabaciones / Proyectos» marcadas como interrumpidas."));
    }
    if config::cargar().get("actualizaciones").and_then(|v| v.as_bool()).unwrap_or(true) {
        let a = c.ajustes.clone();
        slint::Timer::single_shot(Duration::from_millis(2500), move || a.buscar_actualizacion(false)); // consulta discreta
    }
    ui.run()?;
    c.partituras.cerrar(); // lo grabado se guarda, nunca se descarta
    c.letras.cerrar();
    c.lector.cerrar();
    // Cerrar la ventana cancela todas las tareas y termina el proceso (la versión Python se quedaba viva).
    cierre::cerrar_y_salir(|| std::process::exit(0));
    Ok(())
}
