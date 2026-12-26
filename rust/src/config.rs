//! Preferencias locales en config/ajustes.json (config.py). Mismo fichero y mismas claves que el programa Python;
//! las claves desconocidas se conservan y se respeta el orden (serde_json con `preserve_order`).
use std::io;
use std::path::Path;

use serde_json::{Map, Value, json};

use crate::rutas;

pub type Ajustes = Map<String, Value>;

pub fn archivo() -> std::path::PathBuf { rutas::config().join("ajustes.json") }

pub fn defecto() -> Ajustes {
    let Value::Object(m) = json!({"microfono": "", "modelo": "small", "idioma": "es", "marcas": true,
        "carpeta_proyectos": "", "musescore": "", "externos": [], "clave": "", "nombres": true, "buscar_voz": true,
        "separar": true, "actualizaciones": true, "tonalidad": null, "modelo_canto": "", "actualizar_solo": true,
        "repeticiones": true, "instrumental": true}) else { unreachable!() };
    m
}

/// Los ajustes guardados sobre los de por defecto; si el fichero falta o está roto, los de por defecto.
pub fn cargar() -> Ajustes {
    let leido = std::fs::read_to_string(archivo()).ok().and_then(|t| serde_json::from_str::<Value>(&t).ok());
    let mut a = defecto();
    if let Some(Value::Object(m)) = leido {
        a.extend(m);
    }
    a
}

pub fn guardar(ajustes: &Ajustes) -> io::Result<()> {
    escribir_json(&archivo(), &Value::Object(ajustes.clone()))
}

/// Lista de textos de `ajustes["externos"]`.
pub fn externos(a: &Ajustes) -> Vec<String> {
    a.get("externos").and_then(Value::as_array).map(|v| v.iter().filter_map(|x| x.as_str().map(String::from)).collect()).unwrap_or_default()
}

/// JSON como lo escribe Python (`indent=1`, sin escapar tildes).
pub fn a_texto(datos: &Value) -> String {
    use serde::Serialize;
    let mut buf = Vec::new();
    let mut s = serde_json::Serializer::with_formatter(&mut buf, serde_json::ser::PrettyFormatter::with_indent(b" "));
    datos.serialize(&mut s).expect("un Value siempre se serializa");
    String::from_utf8(buf).expect("JSON es UTF-8")
}

/// Escritura atómica: nunca deja un JSON a medias.
pub fn escribir_json(ruta: &Path, datos: &Value) -> io::Result<()> {
    if let Some(p) = ruta.parent() { std::fs::create_dir_all(p)?; }
    let mut nombre = ruta.file_name().unwrap_or_default().to_os_string();
    nombre.push(".parcial");
    let tmp = ruta.with_file_name(nombre);
    std::fs::write(&tmp, a_texto(datos))?;
    std::fs::rename(&tmp, ruta)
}
