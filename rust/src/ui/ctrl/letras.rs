//! Página Letras (letras.py): voz hablada o cantada a texto editable, con marcas de tiempo y exportación.
//! Sin Slint: la interfaz lee `vista()` y llama a estos métodos. El motor de voz y las entradas de audio se inyectan
//! (`partituras::Servicios`), así que se prueba con un motor falso. Los eventos del motor llegan desde un hilo auxiliar y
//! se atienden aquí mismo (todo el estado está en un `Mutex`); la interfaz se entera por el `Aviso`.
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use serde_json::{Map, Value, json};

use super::captura::{ControlCaptura, Ganchos};
use super::modal::{Modal, Tipo};
use super::partituras::{Servicios, quedan};
use super::sistema::Sistema;
use super::{Aviso, si_externo, tomar};
use crate::exportar::{self, Segmento};
use crate::tareas::Tarea;
use crate::{config, letras, proyectos, rutas, separacion};

pub const SEGMENTO_VIVO_S: f64 = 8.0;

/// Todo lo que la interfaz necesita pintar de la página.
#[derive(Clone, Default, Debug)]
pub struct Vista {
    pub en_vivo: bool,
    pub en_vivo_activo: bool,
    pub importar_activo: bool,
    pub modelos: Vec<String>,
    pub modelo_actual: usize,
    pub modelo_activo: bool,
    pub modelo_info: String,
    pub descargar_activo: bool,
    pub idiomas: Vec<String>,
    pub idioma_actual: usize,
    pub cantada: bool,
    pub separar: bool,
    pub separar_activo: bool,
    pub separador_visible: bool,
    pub separador_activo: bool,
    pub separador_texto: String,
    pub consejo: String,
    pub toma_negrita: String,
    pub toma: String,
    pub transcribir_activo: bool,
    pub cancelar_activo: bool,
    pub oir_activo: bool,
    pub barra: f32,
    pub estado: String,
    /// 0 tenue, 1 aviso, 2 error
    pub clase_estado: i32,
    pub marcas: bool,
    pub texto: String,
    /// Sube cada vez que el programa (no el usuario) pone un texto nuevo: la interfaz lleva el cursor al final.
    pub poner_n: i32,
    pub solo_lectura: bool,
    pub nota: String,
    pub copiar_activo: bool,
    pub exportar_activo: bool,
    pub guardar_activo: bool,
    /// Texto encontrado por «Siguiente» (bytes UTF-8) y un contador que avisa a la interfaz de que hay que seleccionarlo.
    pub seleccion: (i32, i32),
    pub seleccion_n: i32,
}

struct Estado {
    proyecto: Option<PathBuf>,
    archivo: Option<String>,
    segs: Vec<Segmento>,
    /// Contenido del editor (el usuario lo cambia con `texto_editado`).
    texto: String,
    poner_n: i32,
    nota: String,
    nombre: String,
    en_vivo: bool,
    cantada: bool,
    toma_negrita: String,
    toma: String,
    estado: String,
    clase_estado: i32,
    barra: f64,
    t0: f64,
    voz: Option<Tarea>,
    /// Número del motor lanzado: la señal de cierre de uno ya sustituido no cuenta.
    generacion: u64,
    modelo_cargado: String,
    idioma_detectado: String,
    id: u64,
    final_: Option<u64>,
    vivos: HashSet<u64>,
    nuevos: Vec<Segmento>,
    separando: bool,
    carpeta_final: Option<PathBuf>,
    grababa: bool,
    // búsqueda
    buscar: String,
    pos_busqueda: usize,
    seleccion: (i32, i32),
    seleccion_n: i32,
}

#[derive(Clone)]
pub struct ControlLetras {
    e: Arc<Mutex<Estado>>,
    pub captura: ControlCaptura,
    modal: Modal,
    sistema: Arc<dyn Sistema>,
    svc: Servicios,
    aviso: Aviso,
    /// Se creó o modificó un proyecto (la lista de Proyectos y Ajustes se recargan).
    cambio: Arc<dyn Fn() + Send + Sync>,
}

fn cfg_texto(clave: &str, defecto: &str) -> String {
    config::cargar().get(clave).and_then(Value::as_str).unwrap_or(defecto).to_string()
}
fn cfg_bool(clave: &str, defecto: bool) -> bool {
    config::cargar().get(clave).and_then(Value::as_bool).unwrap_or(defecto)
}
fn cfg_poner(clave: &str, v: Value) {
    let mut a = config::cargar();
    a.insert(clave.into(), v);
    let _ = config::guardar(&a);
}

fn modelo_elegido() -> String {
    let n = cfg_texto("modelo", "small");
    if letras::modelo(&n).is_some() { n } else { "small".into() }
}
fn modelo_listo() -> bool { letras::instalado(&modelo_elegido()) }

fn segmento_de(ev: &Value) -> Segmento {
    Segmento { inicio: ev["inicio"].as_f64(), fin: ev["fin"].as_f64(), texto: ev["texto"].as_str().unwrap_or("").to_string(),
               dudoso: Some(ev["dudoso"].as_bool().unwrap_or(false)) }
}

/// Primera aparición de `buscado` en `texto` desde el byte `desde`, sin distinguir mayúsculas (como `QPlainTextEdit.find`).
/// Devuelve (inicio, fin) en bytes.
pub fn encontrar(texto: &str, buscado: &str, desde: usize) -> Option<(usize, usize)> {
    let plano = |c: char| c.to_lowercase().next().unwrap_or(c);
    let b: Vec<char> = buscado.chars().map(plano).collect();
    if b.is_empty() { return None; }
    let cs: Vec<(usize, char)> = texto.char_indices().filter(|(i, _)| *i >= desde).collect();
    (0..cs.len()).find(|&i| cs.len() - i >= b.len() && cs[i..i + b.len()].iter().zip(&b).all(|((_, c), d)| plano(*c) == *d)).map(|i| {
        let fin = cs.get(i + b.len()).map_or(texto.len(), |(p, _)| *p);
        (cs[i].0, fin)
    })
}

impl ControlLetras {
    pub fn nuevo(modal: Modal, sistema: Arc<dyn Sistema>, svc: Servicios, aviso: Aviso, cambio: Arc<dyn Fn() + Send + Sync>) -> Self {
        let e = Arc::new(Mutex::new(Estado {
            proyecto: None, archivo: None, segs: vec![], texto: String::new(), poner_n: 0, nota: String::new(), nombre: String::new(),
            en_vivo: true, cantada: false, toma_negrita: String::new(), toma: "Ninguna toma abierta.".into(), estado: String::new(),
            clase_estado: 0, barra: 0.0, t0: 0.0, voz: None, generacion: 0, modelo_cargado: String::new(), idioma_detectado: String::new(),
            id: 0, final_: None, vivos: HashSet::new(), nuevos: vec![], separando: false, carpeta_final: None, grababa: false,
            buscar: String::new(), pos_busqueda: 0, seleccion: (0, 0), seleccion_n: 0,
        }));
        let (e1, e2) = (e.clone(), e.clone());
        let captura = ControlCaptura::nuevo("letra", modal.clone(), aviso.clone(), svc.entradas.clone(),
            Arc::new(move || tomar(&e1).nombre.trim().to_string()),
            Arc::new(|| Some(cfg_texto("carpeta_proyectos", "")).filter(|c| !c.is_empty()).map(PathBuf::from)),
            Arc::new(move || if tomar(&e2).en_vivo && modelo_listo() { SEGMENTO_VIVO_S } else { 0.0 }));
        let c = Self { e, captura, modal, sistema, svc, aviso, cambio };
        let (c1, c2, c3) = (c.clone(), c.clone(), c.clone());
        c.captura.conectar(Ganchos {
            terminada: Some(Arc::new(move |carpeta| c1.toma_lista(&carpeta))),
            segmento: Some(Arc::new(move |ruta, t0| c2.segmento_vivo(ruta, t0))),
            estado: Some(Arc::new(move || c3.al_cambiar_captura())),
        });
        c
    }

    fn avisar(&self) { self.aviso.avisar(); }

    /// Hay una grabación o una transcripción completa en curso.
    pub fn ocupada(&self) -> bool { self.captura.grabando() || tomar(&self.e).final_.is_some() }

    pub fn proyecto(&self) -> Option<PathBuf> { tomar(&self.e).proyecto.clone() }

    pub fn texto(&self) -> String { tomar(&self.e).texto.clone() }

    pub fn segmentos(&self) -> Vec<Segmento> { tomar(&self.e).segs.clone() }

    fn audio(e: &Estado) -> Option<PathBuf> {
        let p = e.proyecto.as_ref()?;
        let a = proyectos::leer(p).ok()?.get("audio").and_then(Value::as_str).filter(|a| !a.is_empty())?.to_string();
        Some(p.join(a)).filter(|r| r.is_file())
    }

    // -- vista --------------------------------------------------------------------------------------------------------
    pub fn vista(&self) -> Vista {
        let e = tomar(&self.e);
        let trabajando = e.final_.is_some();
        let grabando = self.captura.grabando();
        let a = config::cargar();
        let modelo = modelo_elegido();
        let listo = letras::instalado(&modelo);
        let separador = separacion::instalado();
        let hay_texto = !e.texto.trim().is_empty();
        let m = letras::modelo(&modelo);
        let idioma = a.get("idioma").and_then(Value::as_str).unwrap_or("es");
        Vista {
            en_vivo: e.en_vivo,
            en_vivo_activo: !grabando,
            importar_activo: !trabajando && !grabando,
            modelos: letras::MODELOS.iter().map(|m| format!("{} — {}  [{}]", m.nombre, m.descripcion,
                if letras::instalado(m.nombre) { "descargado".to_string() } else { format!("{} MB por descargar", m.mb()) })).collect(),
            modelo_actual: letras::MODELOS.iter().position(|m| m.nombre == modelo).unwrap_or(0),
            modelo_activo: !trabajando && !grabando,
            modelo_info: m.map_or(String::new(), |m| format!("Ocupa {} MB en models/ y usa ≈ {:.1} GB de memoria al transcribir (solo CPU). {}",
                m.mb(), m.ram_mb as f64 / 1000.0, if listo { "Ya está descargado." } else { "Aún no está descargado: pulsa «Descargar modelo»." })),
            descargar_activo: !listo && !trabajando,
            idiomas: letras::IDIOMAS.iter().map(|i| i.1.to_string()).collect(),
            idioma_actual: letras::IDIOMAS.iter().position(|i| i.0 == idioma).unwrap_or(0),
            cantada: e.cantada,
            separar: a.get("separar").and_then(Value::as_bool).unwrap_or(true),
            separar_activo: separador && !trabajando,
            separador_visible: e.cantada && !separador,
            separador_activo: !trabajando,
            separador_texto: format!("Descargar separador ({} MB)", separacion::MB),
            consejo: format!("{}{}", if separador { "" } else { "Con el separador, la letra de una canción con instrumentos se entiende bastante mejor. " },
                if modelo == "large-v3" { String::new() } else {
                    format!("Para canciones, el modelo «large-v3» acierta claramente más que «{modelo}» (ocupa 3 GB y tarda unas cinco veces más).") }),
            toma_negrita: e.toma_negrita.clone(),
            toma: e.toma.clone(),
            transcribir_activo: listo && Self::audio(&e).is_some() && !trabajando && !grabando,
            cancelar_activo: trabajando,
            oir_activo: Self::audio(&e).is_some(),
            barra: (e.barra / 1000.0) as f32,
            estado: e.estado.clone(),
            clase_estado: e.clase_estado,
            marcas: a.get("marcas").and_then(Value::as_bool).unwrap_or(true),
            texto: e.texto.clone(),
            poner_n: e.poner_n,
            solo_lectura: trabajando,
            nota: e.nota.clone(),
            copiar_activo: hay_texto,
            exportar_activo: hay_texto,
            guardar_activo: hay_texto && e.proyecto.is_some() && !trabajando,
            seleccion: e.seleccion,
            seleccion_n: e.seleccion_n,
        }
    }

    // -- ajustes de la página ---------------------------------------------------------------------------------------------
    pub fn poner_nombre(&self, t: &str) { tomar(&self.e).nombre = t.to_string(); }
    pub fn poner_en_vivo(&self, si: bool) { tomar(&self.e).en_vivo = si; self.avisar(); }

    pub fn elegir_modelo(&self, i: usize) {
        if let Some(m) = letras::MODELOS.get(i) { cfg_poner("modelo", m.nombre.into()); }
        self.avisar();
    }

    pub fn elegir_idioma(&self, i: usize) {
        if let Some(l) = letras::IDIOMAS.get(i) { cfg_poner("idioma", l.0.into()); }
        self.avisar();
    }

    pub fn poner_cantada(&self, si: bool) { tomar(&self.e).cantada = si; self.avisar(); }
    pub fn poner_separar(&self, si: bool) { cfg_poner("separar", si.into()); self.avisar(); }

    pub fn descargar(&self) {
        let n = modelo_elegido();
        let Some(m) = letras::modelo(&n) else { return };
        let c = self.clone();
        let n2 = n.clone();
        self.modal.descargar(&format!("Descargar el modelo «{n}»"),
            &format!("{}.\n\n• Tamaño de la descarga: {} MB\n• Memoria al transcribir: ≈ {:.1} GB\n• Se guarda en: {}\n\nEs un modelo Whisper (licencia MIT) que se baja de \
huggingface.co. Solo hace falta Internet esta vez; después funciona sin conexión.", m.descripcion, m.mb(), m.ram_mb as f64 / 1000.0,
                letras::archivo_modelo(&n).parent().unwrap_or(Path::new("")).display()),
            Arc::new(move |p, c| letras::descargar_modelo(&n2, Some(p), Some(c)).map(|_| ())),
            move |_| { c.avisar(); (c.cambio)(); });
    }

    pub fn descargar_separador(&self) {
        let c = self.clone();
        self.modal.descargar("Descargar el separador de voz",
            &format!("Aísla la voz de los instrumentos antes de transcribir una canción.\n\n• Tamaño de la descarga: {} MB\n• Se guarda en: {}\n• Funciona en CPU, sin conexión.\n\n{} Se descarga de GitHub.",
                separacion::MB, separacion::carpeta().display(), separacion::CREDITO),
            Arc::new(|p, c| separacion::descargar(Some(&mut |h, t| p(if t > 0 { h as f64 / t as f64 } else { 0.0 })), Some(c)).map(|_| ())),
            move |_| { c.avisar(); (c.cambio)(); });
    }

    // -- entrada ------------------------------------------------------------------------------------------------------------
    pub fn importar(&self) {
        let Some(ruta) = self.sistema.elegir_archivo("Importar audio o vídeo") else { return };
        self.importar_de(&ruta);
    }

    pub fn importar_de(&self, ruta: &Path) {
        let nombre = { let n = tomar(&self.e).nombre.trim().to_string(); if n.is_empty() { ruta.file_stem().unwrap_or_default().to_string_lossy().to_string() } else { n } };
        let destino = Some(cfg_texto("carpeta_proyectos", "")).filter(|c| !c.is_empty()).map(PathBuf::from);
        match proyectos::crear(&nombre, "letra", destino.as_deref()).and_then(|d| proyectos::importar_audio(&d, ruta).map(|_| d)) {
            Ok(d) => {
                tomar(&self.e).nombre.clear();
                self.abrir_proyecto(&d);
                (self.cambio)();
            }
            Err(e) => self.modal.error("No se pudo importar", &format!("{e}\n\nComprueba que el archivo existe y que hay espacio libre.")),
        }
    }

    /// Al detener la grabación se transcribe la toma entera (más precisa que el borrador en vivo).
    fn toma_lista(&self, carpeta: &Path) {
        let borrador = {
            let mut e = tomar(&self.e);
            e.nombre.clear();
            e.vivos.clear(); // los borradores que lleguen tarde ya no interesan
            e.segs.clone()
        };
        self.abrir_proyecto(carpeta);
        (self.cambio)();
        if modelo_listo() {
            self.transcribir();
        } else if !borrador.is_empty() {
            self.poner(&borrador, "");
        }
    }

    fn al_cambiar_captura(&self) {
        let grabando = self.captura.grabando();
        let (empieza, vivo) = {
            let mut e = tomar(&self.e);
            let empieza = grabando && !e.grababa;
            if empieza { // empieza una toma nueva: lienzo en blanco
                e.proyecto = None;
                e.archivo = None;
                e.toma_negrita.clear();
                e.toma = "Grabando una toma nueva…".into();
            }
            e.grababa = grabando;
            (empieza, e.en_vivo)
        };
        if empieza {
            self.poner(&[], "");
            if vivo && modelo_listo() { self.asegurar_motor(); } // se va cargando mientras llega el primer segmento
        }
        self.avisar();
    }

    pub fn abrir_proyecto(&self, carpeta: &Path) {
        let ficha = match proyectos::leer(carpeta) {
            Ok(f) => f,
            Err(e) => return self.modal.error("No se pudo abrir", &format!("{e}")),
        };
        let guardadas: Vec<&Map<String, Value>> = ficha.get("resultados").and_then(Value::as_array).map(|v| v.iter().filter_map(Value::as_object).filter(|r| {
            r.get("tipo").and_then(Value::as_str) == Some("letra") && r.get("segmentos").and_then(Value::as_str).is_some_and(|s| carpeta.join(s).is_file())
        }).collect()).unwrap_or_default();
        let ultima = guardadas.last().and_then(|r| r["segmentos"].as_str()).map(String::from);
        let leidas: Vec<Segmento> = ultima.as_ref().and_then(|a| std::fs::read_to_string(carpeta.join(a)).ok())
            .and_then(|t| serde_json::from_str::<Value>(&t).ok())
            .and_then(|v| serde_json::from_value(v["segmentos"].clone()).ok()).unwrap_or_default();
        {
            let mut e = tomar(&self.e);
            e.proyecto = Some(carpeta.to_path_buf());
            e.toma_negrita = ficha.get("nombre").and_then(Value::as_str).unwrap_or("").to_string();
            let audio = ficha.get("audio").and_then(Value::as_str).filter(|a| !a.is_empty()).unwrap_or("—");
            e.toma = format!(" · audio: {audio}{}", if ficha.get("incompleta").and_then(Value::as_bool) == Some(true) { " · ⚠ toma incompleta" } else { "" });
            e.estado = ficha.get("avisos").and_then(Value::as_array).map(|v| v.iter().filter_map(Value::as_str).collect::<Vec<_>>().join(" ")).unwrap_or_default();
            e.clase_estado = 0;
            e.barra = 0.0;
            e.archivo = ultima;
        }
        self.poner(&leidas, "");
    }

    // -- motor ---------------------------------------------------------------------------------------------------------------
    fn asegurar_motor(&self) {
        let n = modelo_elegido();
        {
            let e = tomar(&self.e);
            if e.voz.as_ref().is_some_and(Tarea::viva) && e.modelo_cargado == n { return; }
        }
        self.parar_motor();
        let numero = { let mut e = tomar(&self.e); e.modelo_cargado = n.clone(); e.generacion += 1; e.generacion };
        let (c1, c2) = (self.clone(), self.clone());
        let r = (self.svc.motor)("voz", vec![n], Box::new(move |ev| c1.evento(&ev)), Box::new(move |codigo, cancelada| c2.motor_cerrado(numero, codigo, cancelada)));
        match r {
            Ok(t) => tomar(&self.e).voz = Some(t),
            Err(err) => {
                let m = format!("No se pudo lanzar el motor de voz: {err}");
                { let mut e = tomar(&self.e); e.final_ = None; e.estado = m.clone(); e.clase_estado = 2; }
                self.modal.error("No se pudo transcribir", &m);
            }
        }
    }

    fn parar_motor(&self) {
        let t = { let mut e = tomar(&self.e); e.vivos.clear(); e.voz.take() };
        if let Some(t) = t { t.cancelar(); }
    }

    /// Pide una transcripción. La completa fija `final_` antes de lanzar el motor (sus primeros eventos pueden llegar en
    /// cuanto arranca); el borrador en vivo se apunta en `vivos` después, porque lanzar un motor nuevo vacía esa lista.
    fn pedir(&self, audio: &Path, desfase: f64, borrar: bool) -> u64 {
        let id = {
            let mut e = tomar(&self.e);
            e.id += 1;
            if !borrar { e.final_ = Some(e.id); }
            e.id
        };
        self.asegurar_motor();
        if borrar { tomar(&self.e).vivos.insert(id); }
        let (cantada, t) = { let e = tomar(&self.e); (e.cantada, e.voz.clone()) };
        let separar = cantada && cfg_bool("separar", true) && separacion::instalado() && !borrar; // el borrador en vivo no separa
        if let Some(t) = t {
            t.enviar(&json!({"id": id, "audio": audio, "idioma": cfg_texto("idioma", "es"), "cantada": cantada, "desfase": desfase, "borrar": borrar, "separar": separar}));
        }
        id
    }

    pub fn transcribir(&self) {
        let Some(audio) = Self::audio(&tomar(&self.e)) else { return };
        let ahora = (self.svc.reloj)();
        {
            let mut e = tomar(&self.e);
            e.nuevos.clear();
            e.barra = 0.0;
            e.estado = "Cargando el modelo y analizando el audio…".into();
            e.clase_estado = 0;
            e.separando = e.cantada && cfg_bool("separar", true) && separacion::instalado();
            e.t0 = ahora;
            e.carpeta_final = e.proyecto.clone();
        }
        self.pedir(&audio, 0.0, false);
        self.avisar();
    }

    /// Un trozo de la grabación en curso (`t0` = su segundo de inicio): se transcribe aparte como borrador.
    pub fn segmento_vivo(&self, ruta: &Path, t0: f64) {
        if modelo_listo() { self.pedir(ruta, t0, true); }
    }

    /// «Cancelar»: matar el proceso es la cancelación segura; se recarga al volver a usarlo. Lo reconocido hasta
    /// ahora se queda en el editor (y se puede guardar).
    pub fn cancelar(&self) {
        if tomar(&self.e).final_.is_none() { return; }
        tomar(&self.e).final_ = None;
        self.parar_motor();
        {
            let mut e = tomar(&self.e);
            e.barra = 0.0;
            e.estado = "Transcripción cancelada. El audio original se conserva.".into();
            e.clase_estado = 0;
        }
        self.avisar();
    }

    fn evento(&self, ev: &Value) {
        let id = ev["id"].as_u64();
        let t = ev["t"].as_str().unwrap_or("");
        let (vivo, es_final) = { let e = tomar(&self.e); (id.is_some_and(|i| e.vivos.contains(&i)), id.is_some() && id == e.final_) };
        if t == "segmento" && vivo {
            let segs = { let mut e = tomar(&self.e); e.segs.push(segmento_de(ev)); e.segs.clone() };
            self.poner(&segs, "Borrador en vivo: al detener se transcribirá la toma completa.");
        } else if (t == "fin" || t == "error") && vivo {
            if let Some(i) = id { tomar(&self.e).vivos.remove(&i); } // los WAV temporales se limpian al empezar otra grabación
        } else if !es_final {
            return;
        } else if t == "progreso" {
            let ahora = (self.svc.reloj)();
            {
                let mut e = tomar(&self.e);
                e.barra = (ev["v"].as_f64().unwrap_or(0.0) * 500.0).trunc(); // la separación ocupa la primera mitad de la barra
                let q = quedan(e.t0, e.barra / 1000.0, ahora);
                e.estado = format!("{}{q}", ev["msg"].as_str().unwrap_or(""));
                e.clase_estado = 0;
            }
        } else if t == "idioma" {
            let cod = ev["idioma"].as_str().unwrap_or("").to_string();
            let nombre = letras::IDIOMAS.iter().find(|i| i.0 == cod).map_or(cod.clone(), |i| i.1.to_string());
            let mut e = tomar(&self.e);
            e.estado = format!("Idioma: {nombre} ({:.0} % de confianza). Transcribiendo {:.0} s de audio…", ev["prob"].as_f64().unwrap_or(0.0) * 100.0, ev["dur"].as_f64().unwrap_or(0.0));
            e.idioma_detectado = cod;
        } else if t == "segmento" {
            let ahora = (self.svc.reloj)();
            let nuevos = {
                let mut e = tomar(&self.e);
                e.nuevos.push(segmento_de(ev));
                e.nuevos.sort_by(|a, b| a.inicio.partial_cmp(&b.inicio).unwrap_or(std::cmp::Ordering::Equal)); // lo reescuchado en los huecos llega al final
                let mitad = if e.separando { 500.0 } else { 0.0 };
                e.barra = (mitad + ev["v"].as_f64().unwrap_or(0.0) * (1000.0 - mitad)).trunc();
                e.nuevos.clone()
            };
            self.poner(&nuevos, "");
            let mut e = tomar(&self.e);
            let q = quedan(e.t0, e.barra / 1000.0, ahora);
            e.estado = format!("Transcribiendo… {:.0} s de audio hechos{q}", ev["fin"].as_f64().unwrap_or(0.0));
            e.clase_estado = 0;
        } else if t == "fin" {
            let (nuevos, carpeta) = { let mut e = tomar(&self.e); e.final_ = None; e.barra = 1000.0; (e.nuevos.clone(), e.carpeta_final.clone()) };
            self.poner(&nuevos, "");
            if nuevos.is_empty() {
                { let mut e = tomar(&self.e); e.estado = "No se reconoció ninguna palabra en el audio. No se ha inventado texto.".into(); e.clase_estado = 1; }
                self.modal.avisar(Tipo::Aviso, "No se reconoció ninguna palabra", "El motor no encontró voz inteligible en esta toma y no se ha inventado texto.\n\n\
• Si es una canción, marca «Voz cantada (modo de prueba)» y vuelve a pulsar «Transcribir».\n\
• Si el sonido venía de este equipo (Spotify, un vídeo…), grábalo eligiendo «Sonido del equipo» en «Entrada de audio»: por el micrófono llega flojo y con ruido.\n\
• Comprueba el idioma elegido y, si puedes, usa un modelo más preciso (medium).\n\n\
El audio original se conserva: usa «Escuchar audio» para comprobar cómo quedó.");
            } else {
                let r = match &carpeta { Some(c) => self.guardar_en(c, true).map(|_| ()), None => Ok(()) };
                let dud = nuevos.iter().filter(|s| s.dudoso == Some(true)).count();
                let mut e = tomar(&self.e);
                e.estado = match r {
                    Ok(()) => format!("Transcripción terminada y guardada: {} frases{}", nuevos.len(), if dud > 0 { format!(", {dud} marcadas con ⚠ para revisar.") } else { ".".into() }),
                    Err(err) => format!("Transcripción terminada, pero no se pudo guardar: {err}"),
                };
                e.clase_estado = 0;
            }
            (self.cambio)();
        } else if t == "error" {
            let msg = ev["msg"].as_str().unwrap_or("").to_string();
            { let mut e = tomar(&self.e); e.final_ = None; e.estado = msg.clone(); e.clase_estado = 2; }
            self.modal.error("No se pudo transcribir", &format!("{msg}\n\nEl audio original se conserva. Si el archivo es un vídeo o un formato poco común, prueba a convertirlo a WAV o MP3."));
        }
        self.avisar();
    }

    fn motor_cerrado(&self, numero: u64, codigo: i32, cancelada: bool) {
        {
            let mut e = tomar(&self.e);
            if cancelada || e.final_.is_none() || e.generacion != numero { return; }
            e.final_ = None;
            e.voz = None;
            e.estado = format!("El motor de voz se cerró inesperadamente (código {codigo}). Suele deberse a falta de memoria: prueba con un modelo más pequeño. Detalles en logs/motores.log.");
            e.clase_estado = 2;
        }
        let m = tomar(&self.e).estado.clone();
        self.modal.error("El motor de voz se detuvo", &m);
        self.avisar();
    }

    // -- texto -----------------------------------------------------------------------------------------------------------------
    /// Pone `segs` en el editor (`_poner`); `nota` sustituye al recuento de frases bajo el editor.
    fn poner(&self, segs: &[Segmento], nota: &str) {
        let marcas = cfg_bool("marcas", true);
        {
            let mut e = tomar(&self.e);
            e.segs = segs.to_vec();
            e.texto = letras::a_texto(segs, marcas);
            e.poner_n += 1;
            e.pos_busqueda = 0;
            let dud = segs.iter().filter(|s| s.dudoso == Some(true)).count();
            e.nota = if segs.is_empty() { String::new() } else if !nota.is_empty() { nota.to_string() } else {
                format!("{} frases{}", segs.len(), if dud > 0 { format!(" · {dud} con ⚠ (poco fiables: escúchalas y corrígelas; borra el símbolo cuando estén revisadas)") } else { String::new() })
            };
        }
        self.avisar();
    }

    /// El usuario cambió el texto del editor.
    pub fn texto_editado(&self, t: &str) {
        tomar(&self.e).texto = t.to_string();
        self.avisar();
    }

    /// Segmentos según lo que hay ahora en el editor (con las correcciones del usuario).
    fn leer_texto(&self) -> Vec<Segmento> {
        let mut e = tomar(&self.e);
        e.segs = letras::de_texto(&e.texto, &e.segs);
        e.segs.clone()
    }

    pub fn cambiar_marcas(&self, si: bool) {
        cfg_poner("marcas", si.into());
        if tomar(&self.e).final_.is_none() {
            let s = self.leer_texto();
            self.poner(&s, "");
        }
        self.avisar();
    }

    /// «Siguiente»: busca (sin distinguir mayúsculas) desde la última coincidencia y, si no hay más, desde arriba.
    pub fn buscar(&self, t: &str) {
        if t.is_empty() { return; }
        {
            let mut e = tomar(&self.e);
            e.buscar = t.to_string();
            let r = encontrar(&e.texto, t, e.pos_busqueda).or_else(|| encontrar(&e.texto, t, 0)); // vuelve a empezar desde arriba
            match r {
                Some((a, b)) => { e.pos_busqueda = b; e.seleccion = (a as i32, b as i32); e.seleccion_n += 1; }
                None => { e.pos_busqueda = 0; e.nota = format!("«{t}» no aparece en el texto."); }
            }
        }
        self.avisar();
    }

    pub fn abrir_texto(&self) {
        let Some(ruta) = self.sistema.elegir_archivo("Abrir texto") else { return };
        match std::fs::read(&ruta) {
            Ok(b) => {
                let t = String::from_utf8_lossy(&b);
                let t = t.strip_prefix('\u{feff}').unwrap_or(&t);
                self.poner(&exportar::leer(t), "");
            }
            Err(e) => self.modal.error("No se pudo abrir", &e.to_string()),
        }
    }

    /// Guarda segmentos (.letra.json) y texto (.txt) en el proyecto. Una transcripción nueva nunca pisa una letra
    /// anterior; «Guardar» actualiza la versión abierta.
    fn guardar_en(&self, carpeta: &Path, nueva: bool) -> std::io::Result<PathBuf> {
        let segs = if nueva { tomar(&self.e).nuevos.clone() } else { self.leer_texto() };
        let (archivo, es_actual) = { let e = tomar(&self.e); (e.archivo.clone(), e.proyecto.as_deref() == Some(carpeta)) };
        let (f_json, anotar) = match archivo {
            Some(a) if !nueva && es_actual => (carpeta.join(a), false),
            _ => (rutas::ruta_unica(carpeta, &carpeta.file_name().unwrap_or_default().to_string_lossy(), ".letra.json", &[".txt"]), true),
        };
        let f_txt = f_json.with_file_name(f_json.file_name().unwrap_or_default().to_string_lossy().replace(".letra.json", ".txt"));
        let (idioma, modelo, cantada) = { let e = tomar(&self.e); (e.idioma_detectado.clone(), e.modelo_cargado.clone(), e.cantada) };
        config::escribir_json(&f_json, &json!({"idioma": idioma, "modelo": modelo, "cantada": cantada, "segmentos": segs}))?;
        std::fs::write(&f_txt, exportar::txt(&segs))?;
        if anotar {
            let mut m = Map::new();
            m.insert("segmentos".into(), f_json.file_name().unwrap_or_default().to_string_lossy().to_string().into());
            m.insert("texto".into(), f_txt.file_name().unwrap_or_default().to_string_lossy().to_string().into());
            proyectos::anotar_resultado(carpeta, "letra", m)?;
        }
        if es_actual { tomar(&self.e).archivo = Some(f_json.file_name().unwrap_or_default().to_string_lossy().to_string()); }
        Ok(f_txt)
    }

    pub fn guardar(&self) {
        let Some(carpeta) = self.proyecto() else { return };
        match self.guardar_en(&carpeta, false) {
            Ok(f) => { tomar(&self.e).nota = format!("Guardado en {}", f.display()); (self.cambio)(); }
            Err(e) => self.modal.error("No se pudo guardar", &format!("{e}\n\nComprueba el espacio libre y los permisos de la carpeta.")),
        }
        self.avisar();
    }

    pub fn exportar(&self) {
        let segs = self.leer_texto();
        let base = self.proyecto().map(|p| p.join(p.file_name().unwrap_or_default())).unwrap_or_else(|| rutas::datos().join("letra"));
        let nombre = format!("{}.txt", base.file_name().unwrap_or_default().to_string_lossy());
        let Some(mut ruta) = self.sistema.guardar_archivo("Exportar letra", &nombre, base.parent()) else { return };
        let ext = |r: &Path| r.extension().map(|e| format!(".{}", e.to_string_lossy().to_lowercase())).unwrap_or_default();
        if exportar::formato(&ext(&ruta)).is_none() {
            let mut n = ruta.file_name().unwrap_or_default().to_os_string();
            n.push(".txt");
            ruta.set_file_name(n);
        }
        let formato = ext(&ruta);
        let c = self.clone();
        let escribir = move |segs: Vec<Segmento>, ruta: PathBuf, formato: String| {
            let c2 = c.clone();
            si_externo(&c.modal, &ruta.clone(), move || {
                let f = exportar::formato(&formato).expect("formato conocido");
                match std::fs::write(&ruta, f(&segs)) {
                    Ok(()) => tomar(&c2.e).nota = format!("Exportado a {}", ruta.display()),
                    Err(e) => c2.modal.error("No se pudo exportar", &format!("{e}\n\nElige otra carpeta o libera espacio.")),
                }
                c2.avisar();
            });
        };
        if formato == ".txt" { return escribir(segs, ruta, formato); }
        let mayus = formato[1..].to_uppercase();
        let sin = segs.len() - exportar::con_tiempos(&segs).len();
        if sin == segs.len() {
            return self.modal.error("Faltan las marcas de tiempo", &format!("El formato {mayus} necesita tiempos y este texto no los tiene. Exporta como TXT, \
o activa «Marcas de tiempo» y escribe [mm:ss.cc] al inicio de cada línea."));
        }
        let con = exportar::con_tiempos(&segs);
        if sin > 0 {
            self.modal.confirmar("Líneas sin tiempo", &format!("{sin} línea(s) no tienen marca de tiempo y no se incluirán en el {mayus}."), "Exportar igualmente", "Cancelar",
                move |si| if si { escribir(con, ruta, formato); });
        } else {
            escribir(con, ruta, formato);
        }
    }

    pub fn abrir_audio(&self) {
        if let Some(a) = Self::audio(&tomar(&self.e)) { self.sistema.abrir(&a.to_string_lossy()); }
    }

    /// Al cerrar la ventana: lo grabado se guarda y el motor se para.
    pub fn cerrar(&self) {
        self.captura.cerrar();
        self.parar_motor();
    }
}

#[cfg(test)]
mod pruebas {
    use super::encontrar;

    #[test]
    fn busca_sin_distinguir_mayusculas_y_devuelve_bytes() {
        let t = "Hola ñandú\nOtra HOLA más";
        assert_eq!(encontrar(t, "hola", 0), Some((0, 4)));
        let (a, b) = encontrar(t, "hola", 1).unwrap();
        assert_eq!(&t[a..b], "HOLA");
        assert_eq!(encontrar(t, "ÑANDÚ", 0).map(|(a, b)| &t[a..b]), Some("ñandú"));
        assert_eq!(encontrar(t, "zzz", 0), None);
        assert_eq!(encontrar(t, "", 0), None);
    }
}
