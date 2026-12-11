//! Aísla la voz de una canción en su propio proceso (workers/separar.py). Lo lanza `voz` con `separar: true`.
//! Uso: `separar <audio> <destino.wav> <pid del proceso que lo lanza>`. Termina solo si ese proceso pide parar
//! (archivo `temp/parar-<pid>`) o deja de existir: así nunca queda trabajando huérfano.
use std::path::Path;
use std::time::Duration;

use partitura_libre::compat::redondear_n;
use partitura_libre::{separacion, tareas};
use serde_json::{Map, json};

fn emitir(t: &str, datos: serde_json::Value) {
    let m: Map<_, _> = datos.as_object().cloned().unwrap_or_default();
    let _ = tareas::emitir(t, m);
}

fn main() {
    let a: Vec<String> = std::env::args().skip(1).collect();
    let Some(padre) = a.get(2).and_then(|p| p.parse::<u32>().ok()) else {
        eprintln!("uso: separar <audio> <destino.wav> <pid del padre>");
        std::process::exit(2);
    };
    std::thread::spawn(move || { // cada medio segundo, sin esperar en ninguna tubería
        while !(tareas::parada_pedida(Some(padre)) || !tareas::vivo(padre)) {
            std::thread::sleep(Duration::from_millis(500));
        }
        std::process::exit(1);
    });
    let mut progreso = |f: f64| emitir("progreso", json!({"v": redondear_n(f, 3)}));
    match separacion::voz_a_wav(Path::new(&a[0]), Path::new(&a[1]), Some(&mut progreso)) {
        Ok(_) => emitir("fin", json!({})),
        Err(e) => {
            eprintln!("{e}");
            emitir("error", json!({"msg": e.to_string()}));
            std::process::exit(1);
        }
    }
}
