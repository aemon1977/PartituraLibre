//! Biblioteca de proyectos (proyectos.py): una carpeta por toma, con su audio original y su proyecto.json.
use std::io;
use std::path::{Path, PathBuf};

use serde_json::{Map, Value, json};

use crate::{config, rutas};

pub const FICHA: &str = "proyecto.json";
pub type Ficha = Map<String, Value>;

fn ahora() -> String { chrono::Local::now().format("%Y-%m-%dT%H:%M:%S").to_string() }
fn texto(p: &Path) -> String { p.to_string_lossy().into_owned() }
fn mal(m: impl Into<String>) -> io::Error { io::Error::new(io::ErrorKind::InvalidData, m.into()) }

/// tipo: "partitura" o "letra". Devuelve la carpeta nueva del proyecto.
pub fn crear(nombre: &str, tipo: &str, carpeta: Option<&Path>) -> io::Result<PathBuf> {
    let base = carpeta.map(Path::to_path_buf).unwrap_or_else(rutas::proyectos);
    let nombre = if nombre.is_empty() { format!("{tipo} {}", chrono::Local::now().format("%Y-%m-%d %H.%M")) } else { nombre.to_string() };
    let d = rutas::carpeta_unica(&base, &nombre)?;
    let Value::Object(ficha) = json!({"nombre": d.file_name().unwrap_or_default().to_string_lossy(), "tipo": tipo, "creado": ahora(),
        "audio": "", "origen": "", "estado": "nuevo", "incompleta": false, "avisos": [], "resultados": []}) else { unreachable!() };
    guardar(&d, &ficha)?;
    if !rutas::dentro_de(&d, &rutas::proyectos()) {
        let mut a = config::cargar();
        let mut ext = config::externos(&a);
        ext.push(texto(&d));
        ext.sort();
        ext.dedup();
        a.insert("externos".into(), json!(ext));
        config::guardar(&a)?;
    }
    Ok(d)
}

/// Cambia el nombre de un proyecto: su carpeta y su ficha. Devuelve la carpeta nueva («-2», «-3»… si ya existe).
pub fn renombrar(carpeta: &Path, nombre: &str) -> io::Result<PathBuf> {
    let nueva = rutas::ruta_unica(carpeta.parent().unwrap_or(Path::new(".")), nombre, "", &[]);
    std::fs::rename(carpeta, &nueva)?;
    actualizar(&nueva, [("nombre".to_string(), json!(nueva.file_name().unwrap_or_default().to_string_lossy()))])?;
    let mut a = config::cargar();
    let mut ext = config::externos(&a);
    if let Some(i) = ext.iter().position(|e| *e == texto(carpeta)) {
        ext.remove(i);
        ext.push(texto(&nueva));
        ext.sort();
        ext.dedup();
        a.insert("externos".into(), json!(ext));
        config::guardar(&a)?;
    }
    Ok(nueva)
}

pub fn leer(carpeta: &Path) -> io::Result<Ficha> {
    match serde_json::from_str(&std::fs::read_to_string(carpeta.join(FICHA))?).map_err(|e| mal(e.to_string()))? {
        Value::Object(m) => Ok(m),
        _ => Err(mal("proyecto.json no es un objeto")),
    }
}

pub fn guardar(carpeta: &Path, datos: &Ficha) -> io::Result<()> {
    config::escribir_json(&carpeta.join(FICHA), &Value::Object(datos.clone()))
}

pub fn actualizar(carpeta: &Path, cambios: impl IntoIterator<Item = (String, Value)>) -> io::Result<Ficha> {
    let mut d = leer(carpeta)?;
    d.extend(cambios);
    guardar(carpeta, &d)?;
    Ok(d)
}

/// Asocia un resultado (partitura, letra…) con la toma: `archivos` son los campos extra del resultado.
pub fn anotar_resultado(carpeta: &Path, tipo: &str, archivos: Map<String, Value>) -> io::Result<Ficha> {
    let mut d = leer(carpeta)?;
    let mut r = Map::new();
    r.insert("tipo".into(), json!(tipo));
    r.insert("fecha".into(), json!(ahora()));
    r.extend(archivos);
    match d.entry("resultados").or_insert_with(|| json!([])) {
        Value::Array(v) => v.push(Value::Object(r)),
        _ => return Err(mal("«resultados» no es una lista")),
    }
    guardar(carpeta, &d)?;
    Ok(d)
}

/// Copia el archivo original al proyecto (sin pisar nada) y lo deja asociado.
pub fn importar_audio(carpeta: &Path, origen: &Path) -> io::Result<PathBuf> {
    let stem = origen.file_stem().unwrap_or_default().to_string_lossy();
    let ext = origen.extension().map(|e| format!(".{}", e.to_string_lossy().to_lowercase())).unwrap_or_default();
    let destino = rutas::ruta_unica(carpeta, &stem, &ext, &[]);
    std::fs::copy(origen, &destino)?;
    actualizar(carpeta, [("audio".into(), json!(destino.file_name().unwrap_or_default().to_string_lossy())),
        ("origen".into(), json!("importado")), ("estado".into(), json!("grabado"))])?;
    Ok(destino)
}

fn buscar_fichas(dir: &Path, salida: &mut Vec<PathBuf>) {
    let Ok(rd) = std::fs::read_dir(dir) else { return };
    for e in rd.flatten() {
        let Ok(t) = e.file_type() else { continue };
        if t.is_dir() {
            buscar_fichas(&e.path(), salida);
        } else if e.file_name() == FICHA {
            salida.push(dir.to_path_buf());
        }
    }
}

/// [(carpeta, ficha)] de los más recientes a los más antiguos.
pub fn listar() -> Vec<(PathBuf, Ficha)> {
    let mut carpetas = vec![];
    buscar_fichas(&rutas::proyectos(), &mut carpetas); // también en subcarpetas
    carpetas.extend(config::externos(&config::cargar()).into_iter().map(PathBuf::from).filter(|p| p.join(FICHA).is_file()));
    let mut vistas = std::collections::HashSet::new();
    carpetas.retain(|c| vistas.insert(c.clone()));
    let mut salida: Vec<_> = carpetas.into_iter().filter_map(|c| leer(&c).ok().map(|f| (c, f))).collect();
    let creado = |f: &Ficha| f.get("creado").and_then(Value::as_str).unwrap_or("").to_string();
    salida.sort_by_key(|x| std::cmp::Reverse(creado(&x.1))); // estable: los empates conservan el orden
    salida
}

/// Tras un cierre inesperado, las tomas que se estaban grabando quedan señaladas para revisión.
pub fn marcar_interrumpidos() -> io::Result<usize> {
    let mut n = 0;
    for (c, d) in listar() {
        if d.get("estado").and_then(Value::as_str) == Some("grabando") {
            let mut avisos = d.get("avisos").and_then(Value::as_array).cloned().unwrap_or_default();
            avisos.push(json!("La grabación se interrumpió; se conserva el audio hasta el corte."));
            actualizar(&c, [("estado".into(), json!("interrumpida")), ("incompleta".into(), json!(true)), ("avisos".into(), Value::Array(avisos))])?;
            n += 1;
        }
    }
    Ok(n)
}

pub fn eliminar(carpeta: &Path) -> io::Result<()> {
    if !carpeta.join(FICHA).is_file() {
        return Err(mal(format!("{} no es un proyecto de Partitura Libre", carpeta.display())));
    }
    std::fs::remove_dir_all(carpeta)
}

fn copiar_dir(o: &Path, d: &Path) -> io::Result<()> {
    std::fs::create_dir_all(d)?;
    for e in std::fs::read_dir(o)? {
        let e = e?;
        let destino = d.join(e.file_name());
        if e.file_type()?.is_dir() { copiar_dir(&e.path(), &destino)?; } else { std::fs::copy(e.path(), destino)?; }
    }
    Ok(())
}

/// Copia el proyecto completo a otra carpeta. La copia NO se borra con el programa.
pub fn exportar(carpeta: &Path, destino: &Path) -> io::Result<PathBuf> {
    let nombre = carpeta.file_name().unwrap_or_default().to_string_lossy();
    let r = rutas::ruta_unica(destino, &nombre, "", &[]);
    copiar_dir(carpeta, &r)?;
    Ok(r)
}
