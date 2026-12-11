//! Página «Grabaciones / Proyectos» (proyectos.py): la lista de tomas, sus botones y el pie.
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use serde_json::Value;

use super::modal::Modal;
use super::sistema::Sistema;
use super::{Aviso, tomar};
use crate::proyectos::{self, Ficha};
use crate::rutas;
use crate::ui::fuentes::{self, Fuente};

pub const COLUMNAS: [&str; 6] = ["Nombre", "Tipo", "Fecha", "Audio", "Resultados", "Ubicación"];

pub const AVISO_EXTERNO: &str = "La carpeta elegida está FUERA de la carpeta de Partitura Libre. Lo que guardes ahí \
no se borrará al eliminar el programa: tendrás que borrarlo a mano si quieres.";

fn estado_de(clave: &str) -> &str {
    match clave {
        "nuevo" => "Sin audio", "grabando" => "Grabando…", "grabado" => "Audio guardado", "interrumpida" => "⚠ Interrumpida", otro => otro,
    }
}

fn texto<'a>(d: &'a Ficha, clave: &str) -> &'a str {
    d.get(clave).and_then(Value::as_str).unwrap_or("")
}

/// `str.capitalize()` de Python: primera letra en mayúscula y el resto en minúscula.
fn capitalizar(t: &str) -> String {
    let mut c = t.chars();
    c.next().map(|p| p.to_uppercase().chain(c.flat_map(char::to_lowercase)).collect()).unwrap_or_default()
}

/// Las seis columnas de una fila de la tabla.
pub fn fila(carpeta: &Path, d: &Ficha) -> [String; 6] {
    let n = |t: &str| d.get("resultados").and_then(Value::as_array).map_or(0, |v| v.iter().filter(|r| r["tipo"] == t).count());
    let res = ["partitura", "letra"].iter().filter(|t| n(t) > 0).map(|t| format!("{} {t}{}", n(t), if n(t) > 1 { "s" } else { "" })).collect::<Vec<_>>().join(", ");
    let estado = texto(d, "estado");
    let audio = format!("{}{}", estado_de(estado), if d.get("incompleta").and_then(Value::as_bool) == Some(true) && estado == "grabado" { "  ⚠ incompleta" } else { "" });
    let nombre = carpeta.file_name().unwrap_or_default().to_string_lossy();
    [
        d.get("nombre").and_then(Value::as_str).unwrap_or(&nombre).to_string(),
        capitalizar(texto(d, "tipo")),
        texto(d, "creado").replace('T', "  "),
        audio,
        if res.is_empty() { "—".into() } else { res },
        if rutas::dentro_de(carpeta, &rutas::raiz()) { "En el programa".into() }
            else { format!("Externa: {}", carpeta.parent().unwrap_or(Path::new("")).display()) },
    ]
}

/// Anchos de las columnas 1.. como `ResizeToContents` de Qt: lo más ancho entre la cabecera (negrita, relleno 6+6, más 3 de Qt) y las
/// celdas (relleno 3+3), más 1 de rejilla. Se miden con la fuente embebida.
pub fn anchos(filas: &[[String; 6]]) -> Vec<f32> {
    (1..6).map(|c| {
        let cab = fuentes::ancho(Fuente::SansNegrita, COLUMNAS[c], 14.0) + 15.0; // 6+6 de relleno y 3 que añade la cabecera de Qt
        let max = filas.iter().map(|f| fuentes::ancho(Fuente::Sans, &f[c], 14.0) + 6.0).fold(0.0, f32::max);
        cab.max(max).ceil() + 1.0
    }).collect()
}

#[derive(Clone, Debug, PartialEq)]
pub struct Vista {
    pub filas: Vec<[String; 6]>,
    pub anchos: Vec<f32>,
    pub seleccion: Option<usize>,
    pub pie: String,
    pub abrir_activo: bool,
    pub eliminar_activo: bool,
    pub ayuda_eliminar: &'static str,
}

#[derive(Default)]
struct Estado {
    lista: Vec<(PathBuf, Ficha)>,
    seleccion: Option<usize>,
}

#[derive(Clone)]
pub struct ControlProyectos {
    e: Arc<Mutex<Estado>>,
    modal: Modal,
    sistema: Arc<dyn Sistema>,
    ocupada: Arc<dyn Fn() -> bool + Send + Sync>,
    /// «Abrir»: se emite (carpeta, tipo); la ventana cambia a la pestaña que toca.
    al_abrir: Arc<dyn Fn(PathBuf, String) + Send + Sync>,
    aviso: Aviso,
}

impl ControlProyectos {
    pub fn nuevo(modal: Modal, sistema: Arc<dyn Sistema>, ocupada: Arc<dyn Fn() -> bool + Send + Sync>,
                 al_abrir: Arc<dyn Fn(PathBuf, String) + Send + Sync>, aviso: Aviso) -> Self {
        let c = Self { e: Arc::new(Mutex::new(Estado::default())), modal, sistema, ocupada, al_abrir, aviso };
        c.recargar();
        c
    }

    pub fn recargar(&self) {
        {
            let mut e = tomar(&self.e);
            e.lista = proyectos::listar();
            e.seleccion = None; // QTableWidget.setRowCount deja sin fila actual
        }
        self.aviso.avisar();
    }

    pub fn vista(&self) -> Vista {
        let e = tomar(&self.e);
        let filas: Vec<[String; 6]> = e.lista.iter().map(|(c, d)| fila(c, d)).collect();
        let hay = e.seleccion.is_some();
        let ocupada = (self.ocupada)();
        Vista {
            anchos: anchos(&filas),
            pie: if filas.is_empty() { "Aún no hay proyectos. Graba o importa un audio en Partituras o en Letras.".into() }
                else { format!("{} proyecto(s). Carpeta predeterminada: {}", filas.len(), rutas::proyectos().display()) },
            filas, seleccion: e.seleccion, abrir_activo: hay, eliminar_activo: hay && !ocupada,
            ayuda_eliminar: if ocupada { "No disponible mientras se graba o se analiza" } else { "" },
        }
    }

    pub fn elegir(&self, i: usize) {
        {
            let mut e = tomar(&self.e);
            e.seleccion = (i < e.lista.len()).then_some(i);
        }
        self.aviso.avisar();
    }

    fn elegida(&self) -> Option<(PathBuf, Ficha)> {
        let e = tomar(&self.e);
        e.seleccion.and_then(|i| e.lista.get(i).cloned())
    }

    pub fn abrir(&self) {
        if let Some((c, d)) = self.elegida() {
            (self.al_abrir)(c, d.get("tipo").and_then(Value::as_str).unwrap_or("partitura").to_string());
        }
    }

    pub fn ver_carpeta(&self) {
        if let Some((c, _)) = self.elegida() {
            self.sistema.abrir(&c.to_string_lossy());
        }
    }

    /// «Exportar copia a…»: pide la carpeta y sigue en `exportar_a`.
    pub fn exportar(&self) {
        if self.elegida().is_none() { return; }
        if let Some(destino) = self.sistema.elegir_carpeta("Carpeta donde copiar el proyecto", Some(&rutas::datos())) {
            self.exportar_a(&destino);
        }
    }

    /// Copia el proyecto elegido a `destino`; si queda fuera de la carpeta del programa, antes pide confirmación.
    pub fn exportar_a(&self, destino: &Path) {
        let Some((carpeta, _)) = self.elegida() else { return };
        let (c, destino) = (self.clone(), destino.to_path_buf());
        if rutas::dentro_de(&destino, &rutas::raiz()) {
            c.copiar(&carpeta, &destino);
        } else {
            self.modal.confirmar("Ubicación externa", &format!("{AVISO_EXTERNO}\n\n{}", destino.display()), "Guardar ahí", "Cancelar", move |si| {
                if si { c.copiar(&carpeta, &destino); }
            });
        }
    }

    fn copiar(&self, carpeta: &Path, destino: &Path) {
        match proyectos::exportar(carpeta, destino) {
            Ok(copia) => self.modal.avisar(super::modal::Tipo::Info, "Copia creada", &format!("El proyecto se ha copiado a:\n{}\n\n{}", copia.display(),
                if rutas::dentro_de(&copia, &rutas::raiz()) { "" } else { "Recuerda: esa copia no se borra al eliminar Partitura Libre." })),
            Err(e) => self.modal.error("No se pudo exportar", &format!("{e}\n\nElige otra carpeta o libera espacio.")),
        }
    }

    /// «Eliminar…»: confirmación y borrado.
    pub fn eliminar(&self) {
        let Some((carpeta, d)) = self.elegida() else { return };
        if (self.ocupada)() { return; }
        let (c, carpeta2) = (self.clone(), carpeta.clone());
        self.modal.confirmar("Eliminar proyecto", &format!("Se borrará «{}» con su audio original y todos sus resultados:\n{}\n\nNo se puede deshacer.",
            d.get("nombre").and_then(Value::as_str).unwrap_or(""), carpeta.display()), "Eliminar proyecto", "Cancelar", move |si| {
            if !si { return; }
            if let Err(e) = proyectos::eliminar(&carpeta2) {
                c.modal.error("No se pudo eliminar", &e.to_string());
            }
            c.recargar();
        });
    }
}
