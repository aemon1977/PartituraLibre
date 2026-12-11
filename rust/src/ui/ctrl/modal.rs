//! Diálogos de la aplicación (tema.dialogo / pedir_texto / descarga_con_dialogo). Uno solo a la vez; los demás esperan
//! en cola. A diferencia de Python no bloquean: cada petición lleva la función que atiende la respuesta.
use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use super::{Aviso, en_hilo, tomar};
use crate::descargas::ErrorDescarga;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tipo { Info, Aviso, Error, Pregunta }

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Clase { Normal, Primario, Peligro }

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Modo { Botones, Texto, Progreso }

#[derive(Clone, Debug, PartialEq)]
pub struct Boton { pub texto: String, pub clase: Clase }

/// Lo que ve la interfaz del diálogo actual.
#[derive(Clone, Debug, PartialEq)]
pub struct Vista {
    pub visible: bool,
    pub tipo: Tipo,
    pub modo: Modo,
    pub titulo: String,
    pub mensaje: String,
    pub botones: Vec<Boton>,
    pub texto: String,
    pub progreso: f32,
}

type Respuesta = Box<dyn FnOnce(&str, &str) + Send>; // (botón pulsado, texto escrito)

struct Dialogo {
    vista: Vista,
    respuesta: Option<Respuesta>,
    cancelar: Option<Arc<AtomicBool>>,
}

#[derive(Default)]
struct Estado {
    actual: Option<Dialogo>,
    cola: VecDeque<Dialogo>,
}

/// Función de descarga: `(progreso 0..1, cancelar)`.
pub type Funcion = Arc<dyn Fn(&mut dyn FnMut(f64), &AtomicBool) -> Result<(), ErrorDescarga> + Send + Sync>;

#[derive(Clone)]
pub struct Modal {
    e: Arc<Mutex<Estado>>,
    aviso: Aviso,
}

/// «Eliminar…», «Borrar…» y «Descartar…» van en rojo; el último botón de cualquier otro diálogo es el primario.
fn botones(textos: &[&str]) -> Vec<Boton> {
    textos.iter().enumerate().map(|(i, t)| Boton {
        texto: t.to_string(),
        clase: if ["Eliminar", "Borrar", "Descartar"].iter().any(|p| t.starts_with(p)) { Clase::Peligro }
            else if i + 1 == textos.len() { Clase::Primario } else { Clase::Normal },
    }).collect()
}

impl Modal {
    pub fn nuevo(aviso: Aviso) -> Self {
        Self { e: Arc::new(Mutex::new(Estado::default())), aviso }
    }

    fn poner(&self, d: Dialogo) {
        {
            let mut e = tomar(&self.e);
            if e.actual.is_some() { e.cola.push_back(d); } else { e.actual = Some(d); }
        }
        self.aviso.avisar();
    }

    fn vista_base(tipo: Tipo, modo: Modo, titulo: &str, mensaje: &str, botones: Vec<Boton>) -> Vista {
        Vista { visible: true, tipo, modo, titulo: titulo.into(), mensaje: mensaje.into(), botones, texto: String::new(), progreso: 0.0 }
    }

    /// Mensaje con un solo botón «Aceptar» (`tema.dialogo` y `tema.error`).
    pub fn avisar(&self, tipo: Tipo, titulo: &str, mensaje: &str) {
        self.poner(Dialogo { vista: Self::vista_base(tipo, Modo::Botones, titulo, mensaje, botones(&["Aceptar"])), respuesta: None, cancelar: None });
    }

    pub fn error(&self, titulo: &str, mensaje: &str) {
        self.avisar(Tipo::Error, titulo, mensaje);
    }

    /// Pregunta con varios botones; `respuesta` recibe el texto del pulsado.
    pub fn preguntar(&self, titulo: &str, mensaje: &str, textos: &[&str], respuesta: impl FnOnce(&str) + Send + 'static) {
        self.poner(Dialogo {
            vista: Self::vista_base(Tipo::Pregunta, Modo::Botones, titulo, mensaje, botones(textos)),
            respuesta: Some(Box::new(move |b, _| respuesta(b))), cancelar: None,
        });
    }

    /// `tema.confirmar`: «no» y «si»; `respuesta(true)` si pulsa «si».
    pub fn confirmar(&self, titulo: &str, mensaje: &str, si: &str, no: &str, respuesta: impl FnOnce(bool) + Send + 'static) {
        let afirmativo = si.to_string();
        self.preguntar(titulo, mensaje, &[no, si], move |b| respuesta(b == afirmativo));
    }

    /// `tema.pedir_texto`: `respuesta(Some(texto))` si acepta con algo escrito, `None` si cancela o lo deja vacío.
    pub fn pedir_texto(&self, titulo: &str, mensaje: &str, inicial: &str, respuesta: impl FnOnce(Option<String>) + Send + 'static) {
        let mut v = Self::vista_base(Tipo::Pregunta, Modo::Texto, titulo, mensaje, botones(&["Cancelar", "Aceptar"]));
        v.texto = inicial.into();
        self.poner(Dialogo {
            vista: v,
            respuesta: Some(Box::new(move |b, t| respuesta((b == "Aceptar" && !t.trim().is_empty()).then(|| t.trim().to_string())))),
            cancelar: None,
        });
    }

    /// `tema.descarga_con_dialogo`: pide confirmación con el detalle, descarga en un hilo mostrando el progreso (con
    /// «Cancelar descarga») y avisa del resultado. `al_acabar(true)` solo si se completó.
    pub fn descargar(&self, titulo: &str, detalle: &str, funcion: Funcion, al_acabar: impl FnOnce(bool) + Send + 'static) {
        let (m, t) = (self.clone(), titulo.to_string());
        self.confirmar(titulo, detalle, "Descargar", "Cancelar", move |si| {
            if si { m.descarga_en_marcha(&t, funcion, al_acabar); }
        });
    }

    fn descarga_en_marcha(&self, titulo: &str, funcion: Funcion, al_acabar: impl FnOnce(bool) + Send + 'static) {
        let cancelar = Arc::new(AtomicBool::new(false));
        let mut v = Self::vista_base(Tipo::Info, Modo::Progreso, titulo, "Conectando…", vec![Boton { texto: "Cancelar descarga".into(), clase: Clase::Normal }]);
        v.progreso = 0.0;
        self.poner(Dialogo { vista: v, respuesta: None, cancelar: Some(cancelar.clone()) });
        let (m, m2, t, c) = (self.clone(), self.clone(), titulo.to_string(), cancelar.clone());
        en_hilo(move || funcion(&mut |f| m2.progreso(f), &c), move |r| {
            m.cerrar_progreso();
            let ok = matches!(r, Ok(Ok(())));
            match r {
                Ok(Ok(())) => {}
                Ok(Err(ErrorDescarga::Cancelada)) => m.avisar(Tipo::Info, &t, "Descarga cancelada. No ha quedado ningún archivo a medias."),
                Ok(Err(e)) => m.error(&t, &format!("No se pudo completar la descarga.\n\n{e}\n\nComprueba la conexión a Internet y el espacio libre y vuelve a intentarlo.")),
                Err(e) => m.error(&t, &format!("La descarga falló: {e}")),
            }
            al_acabar(ok);
        });
    }

    fn progreso(&self, f: f64) {
        {
            let mut e = tomar(&self.e);
            if let Some(d) = e.actual.as_mut().filter(|d| d.vista.modo == Modo::Progreso) {
                let f = f.clamp(0.0, 1.0);
                d.vista.progreso = f as f32;
                d.vista.mensaje = format!("Descargando… {:.0} %", f * 100.0);
            }
        }
        self.aviso.avisar();
    }

    fn cerrar_progreso(&self) {
        {
            let mut e = tomar(&self.e);
            if e.actual.as_ref().is_some_and(|d| d.vista.modo == Modo::Progreso) {
                e.actual = e.cola.pop_front();
            }
        }
        self.aviso.avisar();
    }

    pub fn vista(&self) -> Vista {
        tomar(&self.e).actual.as_ref().map(|d| d.vista.clone()).unwrap_or_else(|| Vista {
            visible: false, tipo: Tipo::Info, modo: Modo::Botones, titulo: String::new(), mensaje: String::new(), botones: vec![],
            texto: String::new(), progreso: 0.0,
        })
    }

    /// El usuario pulsó el botón `i` (con `texto` en el campo, si lo hay). En el progreso, «Cancelar descarga» solo avisa
    /// al hilo (el diálogo se cierra cuando la descarga termina).
    pub fn pulsar(&self, i: usize, texto: &str) {
        let hecho = {
            let mut e = tomar(&self.e);
            let Some(d) = e.actual.as_mut() else { return };
            if let Some(c) = &d.cancelar {
                c.store(true, Ordering::SeqCst);
                d.vista.mensaje = "Cancelando…".into();
                None
            } else {
                let boton = d.vista.botones.get(i).map(|b| b.texto.clone()).unwrap_or_default();
                let r = d.respuesta.take();
                e.actual = e.cola.pop_front();
                Some((r, boton))
            }
        };
        if let Some((Some(r), boton)) = hecho {
            r(&boton, texto);
        }
        self.aviso.avisar();
    }
}
