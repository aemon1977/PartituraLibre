//! Página Partituras (partituras.py): estado, edición de notas, deshacer, reproducción, análisis y exportación.
//! Sin Slint: la interfaz solo lee `vista()` y llama a estos métodos. Lo que toca el sistema se inyecta (`Servicios`:
//! salida de sonido, motores de análisis y reloj) para probarlo sin tarjeta de sonido ni modelos.
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use serde_json::{Map, Value, json};

use super::captura::{ControlCaptura, Entradas, Ganchos};
use super::modal::{Modal, Tipo};
use super::sistema::Sistema;
use super::{Aviso, tomar};
use crate::partituras::{self, Acorde, Nota, Repeticiones, Tempo};
use crate::ui::pentagrama::{Entrada, Hoja, Pentagrama};
use crate::{audio, canto, config, editor, exportar, letras, proyectos, rutas, separacion, tareas::Tarea};

pub const ATAJOS: &str = "Atajos, iguales a los de MuseScore:\n\
N: entrar o salir del modo de introducción de notas\n\
3 4 5 6 7: semicorchea, corchea, negra, blanca, redonda · punto: puntillo\n\
A B C D E F G: La Si Do Re Mi Fa Sol (en modo introducir escriben la nota; fuera de él cambian la elegida)\n\
Mayús + letra: añadir esa nota al acorde · 0: silencio\n\
↑ ↓: semitono · Ctrl + ↑ ↓: octava · ← →: nota anterior o siguiente · Mayús + ← →: mover en el tiempo\n\
Ctrl+L: escribir la letra (espacio o guion pasan a la nota siguiente) · Supr: borrar\n\
Ctrl+Z / Ctrl+Y: deshacer y rehacer · Espacio: oír · Esc: salir del modo o quitar la selección";
pub const SEGMENTO_VIVO_S: f64 = 3.0;
pub const FIGURAS: [&str; 5] = ["redonda", "blanca", "negra", "corchea", "semicorchea"];
pub const SIMBOLOS_FIGURA: [&str; 5] = ["\u{e1d2}", "\u{e1d3}", "\u{e1d5}", "\u{e1d7}", "\u{e1d9}"];

// ---- servicios inyectables -------------------------------------------------------------------------------------------

/// Salida de sonido (la real es `audio`).
pub trait Salida: Send + Sync {
    fn notas(&self, notas: &[[f64; 4]]) -> Result<(), String>;
    /// Hace sonar el archivo desde `desde` y devuelve lo que dura lo que suena.
    fn archivo(&self, ruta: &Path, desde: f64) -> Result<f64, String>;
    fn parar(&self);
}

pub struct SalidaReal;
impl Salida for SalidaReal {
    fn notas(&self, notas: &[[f64; 4]]) -> Result<(), String> { audio::reproducir(notas, 44100).map_err(|e| e.0) }
    fn archivo(&self, ruta: &Path, desde: f64) -> Result<f64, String> { audio::reproducir_archivo(ruta, desde).map_err(|e| e.0) }
    fn parar(&self) { audio::parar_reproduccion() }
}

pub type AlEvento = Box<dyn Fn(Value) + Send + Sync>;
pub type AlTerminar = Box<dyn FnOnce(i32, bool) + Send>;
/// Lanza un motor («notas» o «voz») con sus argumentos.
pub type Motor = Arc<dyn Fn(&str, Vec<String>, AlEvento, AlTerminar) -> std::io::Result<Tarea> + Send + Sync>;

/// Los binarios hermanos del ejecutable (`notas`, `voz`).
pub fn motor_real() -> Motor {
    Arc::new(|que, args, ev, fin| {
        let (programa, mut todos) = rutas::motor(que);
        todos.extend(args);
        Tarea::lanzar(&programa, &todos, None, Some(ev), Some(fin))
    })
}

#[derive(Clone)]
pub struct Servicios {
    pub salida: Arc<dyn Salida>,
    pub motor: Motor,
    /// Segundos de un reloj monótono.
    pub reloj: Arc<dyn Fn() -> f64 + Send + Sync>,
    pub entradas: Entradas,
}

impl Servicios {
    pub fn reales() -> Self {
        let t0 = std::time::Instant::now();
        Self { salida: Arc::new(SalidaReal), motor: motor_real(), reloj: Arc::new(move || t0.elapsed().as_secs_f64()), entradas: Entradas::reales() }
    }
}

// ---- estado ------------------------------------------------------------------------------------------------------------

type Version = Map<String, Value>;
type Foto = (Vec<Nota>, Vec<String>, Option<Repeticiones>, Vec<[f64; 2]>);

struct Estado {
    proyecto: Option<PathBuf>,
    version: Option<Version>,
    hist: Vec<Foto>,
    rehechos: Vec<Foto>,
    fig_nueva: &'static str,
    puntillo: bool,
    insertar: bool,
    espera: f64,
    notas: Vec<Nota>,
    letra: Vec<String>,
    acordes: Vec<Acorde>,
    tempos: Vec<Tempo>,
    repeticiones: Option<Repeticiones>,
    instrumental: Vec<[f64; 2]>,
    /// Instrumento que acompaña a la voz: segundo pentagrama, solo para ver (no se edita).
    acompanamiento: Vec<Nota>,
    piano: bool,
    bpm: f64,
    tempo: i32,
    sel: i64,
    cambios: bool,
    // vista
    clave: String,
    /// «Piano (Sol y Fa)» en el selector: la clave sigue automática y la pieza instrumental sale en dos pentagramas.
    piano_elegido: bool,
    tonalidad: Option<i32>,
    nombres: bool,
    plegar: bool,
    zoom: i32,
    panel_izq: bool,
    panel_der: bool,
    pent: Pentagrama,
    desp: f32,
    zona: (f32, f32, f32),
    // entrada
    nombre: String,
    destino: String,
    en_vivo: bool,
    e_toma: String,
    toques: Vec<f64>,
    pulso_texto: String,
    con_letra: bool,
    con_instrumental: bool,
    modelo_letra: Option<String>,
    // análisis
    tarea: Option<Tarea>,
    parando: bool,
    t0: f64,
    base_barra: f64,
    barra: f64,
    estado: String,
    clase_estado: i32,
    resultado: Option<Value>,
    sin_letra: String,
    hasta: Option<f64>,
    pendiente: Option<Accion>,
    auto: bool,
    // borrador en vivo
    vivo: Option<Tarea>,
    ultima: std::collections::HashMap<i64, usize>,
    grababa: bool,
    hubo_vivo: bool,
    // reproducción
    sonando: bool,
    pos: f64,
    duracion: f64,
    reproduccion: (f64, f64),
    fuentes: Vec<(String, Option<PathBuf>)>,
    oir: usize,
    fuente_a_mano: bool,
    arrastre: Option<Arrastre>,
}

#[derive(Clone)]
struct Arrastre { i: usize, y0: f32, pos0: i64, ultimo: i64, primero: bool, clave: String }

/// Lo que se iba a hacer cuando se pidió guardar antes (`_despues_de_guardar`).
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Accion { Importar, Nueva, Abrir }

/// Todo lo que la interfaz necesita pintar de la página.
#[derive(Clone, Default, Debug)]
pub struct Vista {
    pub nueva_activo: bool,
    pub abrir_activo: bool,
    pub guardar_texto: String,
    pub guardar_activo: bool,
    pub deshacer_activo: bool,
    pub rehacer_activo: bool,
    pub reproducir_texto: String,
    pub reproducir_activo: bool,
    pub mover_activo: bool,
    pub tiempo: String,
    pub posicion: f32,
    pub oir: Vec<String>,
    pub oir_actual: usize,
    pub reconocer_activo: bool,
    pub escribir_activo: bool,
    pub pdf_activo: bool,
    pub midi_activo: bool,
    pub xml_activo: bool,
    pub musescore_visible: bool,
    pub musescore_activo: bool,
    pub carpeta_activo: bool,
    pub panel_izq: bool,
    pub panel_der: bool,
    // barra de notas
    pub insertar: bool,
    pub insertar_activo: bool,
    pub figuras: [bool; 5],
    pub figuras_activo: bool,
    pub puntillo: bool,
    pub puntillo_activo: bool,
    pub elegida: bool,
    pub anadir_activo: bool,
    pub letra_nota: String,
    pub nombres: bool,
    // columna izquierda
    pub nombre: String,
    pub destino: String,
    pub en_vivo: bool,
    pub en_vivo_activo: bool,
    pub importar_activo: bool,
    pub toma: String,
    pub tempo: i32,
    pub tempo_activo: bool,
    pub pulso_texto: String,
    pub oir_audio_activo: bool,
    pub con_letra: bool,
    pub con_letra_activo: bool,
    pub con_letra_visible: bool,
    pub modelos: Vec<String>,
    pub modelo_actual: usize,
    pub modelo_activo: bool,
    pub modelo_info: String,
    pub canto_texto: String,
    pub canto_boton_visible: bool,
    pub canto_boton: String,
    pub canto_activo: bool,
    pub instrumental: bool,
    pub transcribir_activo: bool,
    pub cancelar_activo: bool,
    pub barra: f32,
    pub estado: String,
    pub clase_estado: i32,
    pub ias: String,
    // lista de notas
    pub filas: Vec<[String; 5]>,
    pub sel: i32,
    // pie
    pub claves: Vec<String>,
    pub clave_actual: usize,
    pub tonalidades: Vec<String>,
    pub tonalidad_actual: usize,
    pub tempo_boton_activo: bool,
    pub compases_activo: bool,
    pub instrumentos_activo: bool,
    pub plegar: bool,
    pub zoom: String,
    pub zoom_menos_activo: bool,
    pub zoom_mas_activo: bool,
}

fn reloj_texto(x: f64) -> String {
    format!("{}:{:02}", (x / 60.0).floor() as i64, (x % 60.0).floor() as i64)
}

/// «· quedan ≈ 2 min» a partir de lo hecho (`tema.quedan`).
pub fn quedan(inicio: f64, fraccion: f64, ahora: f64) -> String {
    let transcurrido = ahora - inicio;
    if fraccion < 0.05 || transcurrido < 3.0 || fraccion >= 1.0 { return String::new(); }
    let falta = transcurrido * (1.0 - fraccion) / fraccion;
    if falta < 90.0 {
        let s = crate::compat::redondear(falta / 5.0) as i64 * 5;
        format!(" · quedan ≈ {} s", if s == 0 { 5 } else { s })
    } else {
        format!(" · quedan ≈ {} min", crate::compat::redondear(falta / 60.0) as i64)
    }
}

pub fn tonalidades() -> Vec<(String, Option<i32>)> {
    let mut v = vec![("Tonalidad automática".to_string(), None)];
    for q in -6..=6i32 {
        let n = partituras::nombre_armadura(q).unwrap_or_default();
        v.push((format!("{n}{}", if q != 0 { format!("  ({} {})", q.abs(), if q > 0 { '♯' } else { '♭' }) } else { "  (sin alteraciones)".into() }), Some(q)));
    }
    v
}

impl Estado {
    fn audio(&self) -> Option<PathBuf> {
        let p = self.proyecto.as_ref()?;
        let a = proyectos::leer(p).ok()?.get("audio")?.as_str()?.to_string();
        (!a.is_empty() && p.join(&a).is_file()).then(|| p.join(a))
    }
    fn archivo(&self, clave: &str) -> Option<PathBuf> {
        let a = self.version.as_ref()?.get(clave)?.as_str().filter(|s| !s.is_empty())?;
        Some(self.proyecto.as_ref()?.join(a))
    }
    fn hay(&self) -> bool { self.version.is_some() && self.tarea.is_none() }
    fn elegida(&self) -> bool { self.hay() && self.sel >= 0 && (self.sel as usize) < self.notas.len() }
    fn bpm_ef(&self) -> f64 { if self.tempo > 0 { self.tempo as f64 } else { self.bpm } }
    fn tempos(&self) -> Vec<Tempo> { partituras::tempos_de(self.bpm_ef(), &self.tempos) }

    fn dec(&mut self, t: &str, clase: i32) { self.estado = t.into(); self.clase_estado = clase; }

    /// Lo que hace `_botones()` además de habilitar: el modo introducir se apaga sin partitura editable y el puntillo
    /// sigue a la nota elegida.
    fn botones(&mut self) {
        if !self.hay() && self.insertar { self.insertar = false; }
        if self.elegida() && !self.insertar {
            let i = self.sel as usize;
            self.puntillo = partituras::figura_y_puntillo(self.notas[i][1] - self.notas[i][0], self.bpm_ef()).1;
        }
    }

    fn recordar(&mut self) {
        self.cambios = true;
        self.hist.push((self.notas.clone(), self.letra.clone(), self.repeticiones.clone(), self.instrumental.clone()));
        if self.audio().is_none() { self.repeticiones = None; } // sin audio salen de las notas escritas: se vuelven a buscar al guardar
        let n = self.hist.len();
        if n > 200 { self.hist.drain(..n - 200); }
        self.rehechos.clear();
    }

    /// Recompone la hoja con el estado actual (`_dibujar`).
    fn dibujar(&mut self) {
        let tempos = self.tempos();
        let reps = partituras::repeticiones_validas(self.repeticiones.as_ref(), &tempos).unwrap_or_default();
        self.pent.insertar = self.insertar;
        self.pent.plegar = self.plegar;
        self.pent.zoom = (self.zoom as f64 / 100.0).clamp(0.5, 2.0);
        let titulo = self.proyecto.as_ref().and_then(|p| p.file_name()).map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
        self.pent.poner(Entrada {
            notas: self.notas.clone(), bpm: self.bpm_ef(), clave: self.clave.clone(), nombres: self.nombres, letra: self.letra.clone(), titulo,
            armadura: self.tonalidad, acordes: self.acordes.clone(), tempos, piano: self.piano, repeticiones: reps, instrumental: self.instrumental.clone(),
            acompanamiento: self.acompanamiento.clone(),
        });
        self.pent.sel = self.sel;
        self.ver_nota();
    }

    /// La nota elegida queda a la vista (`ensureVisible(cx, cy, 40, h/2+10)`).
    fn ver_nota(&mut self) {
        if self.sel < 0 || self.sel as usize >= self.notas.len() { return; }
        let (ancho, alto, _) = self.zona;
        if alto <= 0.0 { return; }
        let ancho_hoja = self.ancho_hoja();
        let Some((pg, [_, y, _, h])) = self.pent.rect_de(self.sel as usize) else { return };
        let (rects, f) = Hoja::paginas(ancho_hoja as f64, self.pent.n_paginas());
        let _ = ancho;
        let top = rects[pg][1] + y * f;
        let (cy, margen) = (top + h * f / 2.0, (h * f / 2.0).floor() + 10.0);
        let (ini, fin) = (self.desp as f64, (self.desp + alto) as f64);
        if cy - margen < ini { self.desp = (cy - margen).max(0.0) as f32 } else if cy + margen > fin { self.desp = (cy + margen - alto as f64) as f32 }
        self.limitar();
    }

    /// Ancho de la hoja: el de la zona, menos la barra de desplazamiento si hace falta.
    fn ancho_hoja(&self) -> f32 {
        let (ancho, alto, _) = self.zona;
        if self.pent.alto_en_pantalla(ancho as f64) as f32 > alto { ancho - 11.0 } else { ancho }
    }
    fn alto_total(&self) -> f32 { self.pent.alto_en_pantalla(self.ancho_hoja() as f64) as f32 }
    fn limitar(&mut self) { self.desp = self.desp.clamp(0.0, (self.alto_total() - self.zona.1).max(0.0)); }

    fn poner_notas(&mut self, notas: Vec<Nota>, bpm: f64, sel: i64) {
        self.notas = notas;
        self.bpm = bpm;
        let n = self.notas.len();
        self.letra.resize(n, String::new());
        self.sel = if 0 <= sel && (sel as usize) < n { sel } else { -1 };
        if self.sel >= 0 { self.desde_nota_elegida(); }
        self.dibujar();
        self.botones();
    }

    fn desde_nota_elegida(&mut self) {
        if !self.sonando && self.sel >= 0 && (self.sel as usize) < self.notas.len() {
            self.pos = self.notas[self.sel as usize][0];
        }
    }

    fn nota_cambiada(&mut self, i: usize, recomponer: bool) {
        if recomponer {
            self.dibujar();
            self.botones();
        } else if let Some((_, _)) = self.pent.cambiar_tono(i, self.notas[i][2] as i64) {
            // solo se repinta su sistema: la imagen se vuelve a generar entera de todos modos (solo lo visible)
        }
    }

    fn fila(&self, i: usize) -> [String; 5] {
        let [ini, fin, tono, _] = self.notas[i];
        [format!("{ini:.2}"), format!("{:.2}", fin - ini), (tono as i64).to_string(), partituras::nombre_nota(tono as i64, 0), self.letra.get(i).cloned().unwrap_or_default()]
    }

    fn cantadas(&self) -> Vec<usize> {
        (0..self.notas.len()).filter(|&i| !partituras::es_instrumental(self.notas[i][0], &self.instrumental)).collect()
    }

    fn seleccion_a(&mut self, i: i64) {
        self.sel = if i >= 0 && (i as usize) < self.notas.len() { i } else { -1 };
        self.espera = 0.0;
        self.desde_nota_elegida();
        self.dibujar();
        self.botones();
    }

    fn mostrar(&mut self, v: Version) {
        let ruta = self.proyecto.clone().unwrap_or_default().join(v.get("notas").and_then(Value::as_str).unwrap_or(""));
        self.version = Some(v);
        let (bpm, notas) = partituras::leer_notas(&ruta).unwrap_or((120.0, vec![]));
        self.letra = partituras::leer_letra(&ruta).unwrap_or_default();
        self.acordes = partituras::leer_acordes(&ruta).unwrap_or_default();
        self.tempos = partituras::leer_tempos(&ruta).unwrap_or_default();
        self.piano = partituras::leer_piano(&ruta).unwrap_or(false);
        self.repeticiones = partituras::leer_repeticiones(&ruta).unwrap_or(None);
        self.instrumental = partituras::leer_instrumental(&ruta).unwrap_or_default();
        self.acompanamiento = partituras::leer_acompanamiento(&ruta).unwrap_or_default();
        self.poner_notas(notas, bpm, -1);
    }

    fn actualizar_fuentes(&mut self) {
        let elegido = if self.fuente_a_mano { self.fuentes.get(self.oir).map(|f| f.0.clone()) } else { Some("Audio original".into()) };
        let mut f: Vec<(String, Option<PathBuf>)> = vec![("Partitura".into(), None)];
        if let Some(a) = self.audio() { f.push(("Audio original".into(), Some(a))); }
        if let Some(v) = self.proyecto.as_ref().map(|p| p.join("voz aislada.wav")).filter(|v| v.is_file()) { f.push(("Voz aislada".into(), Some(v))); }
        self.oir = elegido.and_then(|e| f.iter().position(|x| x.0 == e)).unwrap_or(0);
        self.fuentes = f;
        self.pos = 0.0;
        self.duracion = self.notas.iter().map(|n| n[1]).fold(0.0, f64::max);
    }

    fn abrir_proyecto(&mut self, carpeta: &Path) {
        self.proyecto = Some(carpeta.to_path_buf());
        self.version = None;
        self.cambios = false;
        self.hist.clear();
        self.rehechos.clear();
        let d = proyectos::leer(carpeta).unwrap_or_default();
        let versiones: Vec<Version> = d.get("resultados").and_then(Value::as_array).map(|r| r.iter().filter_map(|x| x.as_object()).filter(|r| {
            r.get("tipo").and_then(Value::as_str) == Some("partitura") && r.get("notas").and_then(Value::as_str).is_some_and(|n| carpeta.join(n).is_file())
        }).cloned().collect()).unwrap_or_default();
        let marca = if d.get("incompleta").and_then(Value::as_bool) == Some(true) { "  ·  ⚠ toma incompleta" } else { "" };
        let nombre = d.get("nombre").and_then(Value::as_str).unwrap_or("");
        let audio = d.get("audio").and_then(Value::as_str).filter(|a| !a.is_empty()).unwrap_or("—");
        self.e_toma = format!("<b>{nombre}</b>  ·  audio: {audio}  ·  {} versión(es){marca}", versiones.len());
        let avisos: Vec<&str> = d.get("avisos").and_then(Value::as_array).map(|a| a.iter().filter_map(Value::as_str).collect()).unwrap_or_default();
        self.dec(&avisos.join(" "), 0);
        self.barra = 0.0;
        if let Some(v) = versiones.last() {
            self.mostrar(v.clone());
        } else {
            self.letra.clear();
            self.acordes.clear();
            self.tempos.clear();
            self.piano = false;
            self.repeticiones = None;
            self.instrumental.clear();
            self.acompanamiento.clear();
            if d.get("audio").and_then(Value::as_str).is_none_or(str::is_empty) { self.version = Some(Version::new()); } // partitura escrita a mano
            self.poner_notas(vec![], 120.0, -1);
        }
        self.actualizar_fuentes();
        self.botones();
    }
}

// ---- controlador -----------------------------------------------------------------------------------------------------------

#[derive(Clone)]
pub struct ControlPartituras {
    e: Arc<Mutex<Estado>>,
    pub captura: ControlCaptura,
    modal: Modal,
    sistema: Arc<dyn Sistema>,
    svc: Servicios,
    aviso: Aviso,
    /// Se creó o modificó un proyecto (la lista de Proyectos se recarga).
    cambio: Arc<dyn Fn() + Send + Sync>,
}

impl ControlPartituras {
    pub fn nuevo(modal: Modal, sistema: Arc<dyn Sistema>, svc: Servicios, aviso: Aviso, cambio: Arc<dyn Fn() + Send + Sync>) -> Self {
        let a = config::cargar();
        let get = |k: &str| a.get(k).cloned().unwrap_or(Value::Null);
        let claves: Vec<&str> = std::iter::once("").chain(partituras::CLAVES.iter().map(|c| c.0)).collect();
        let clave = get("clave").as_str().filter(|c| claves.contains(c)).unwrap_or("").to_string();
        let piano_elegido = get("clave").as_str() == Some("piano");
        let e = Arc::new(Mutex::new(Estado {
            piano_elegido, proyecto: None, version: None, hist: vec![], rehechos: vec![], fig_nueva: "negra", puntillo: false, insertar: false, espera: 0.0,
            notas: vec![], letra: vec![], acordes: vec![], tempos: vec![], repeticiones: None, instrumental: vec![], acompanamiento: vec![], piano: false, bpm: 120.0,
            tempo: 0, sel: -1, cambios: false, clave, tonalidad: get("tonalidad").as_i64().map(|q| q as i32), nombres: get("nombres").as_bool().unwrap_or(true),
            plegar: get("repeticiones").as_bool().unwrap_or(true), zoom: get("zoom").as_i64().unwrap_or(100) as i32, panel_izq: true,
            panel_der: get("panel_notas").as_bool().unwrap_or(false), pent: Pentagrama::new(), desp: 0.0, zona: (0.0, 0.0, 1.0), nombre: String::new(),
            destino: get("carpeta_proyectos").as_str().unwrap_or("").to_string(), en_vivo: true,
            e_toma: "Ninguna toma abierta. Graba, importa un audio o abre un proyecto.".into(), toques: vec![], pulso_texto: "Marcar pulso".into(),
            con_letra: get("buscar_voz").as_bool().unwrap_or(true), con_instrumental: get("instrumental").as_bool().unwrap_or(true),
            modelo_letra: get("modelo_canto").as_str().filter(|s| !s.is_empty()).map(String::from),
            tarea: None, parando: false, t0: 0.0, base_barra: 0.0, barra: 0.0, estado: String::new(), clase_estado: 0, resultado: None,
            sin_letra: String::new(), hasta: None, pendiente: None, auto: false, vivo: None, ultima: Default::default(), grababa: false, hubo_vivo: false,
            sonando: false, pos: 0.0, duracion: 0.0, reproduccion: (0.0, 0.0), fuentes: vec![("Partitura".into(), None)], oir: 0, fuente_a_mano: false, arrastre: None,
        }));
        {
            let mut s = tomar(&e);
            s.pent.zoom = (s.zoom as f64 / 100.0).clamp(0.5, 2.0);
            s.pent.plegar = s.plegar;
            s.dibujar();
        }
        let (e1, e2, e3) = (e.clone(), e.clone(), e.clone());
        let captura = ControlCaptura::nuevo("partitura", modal.clone(), aviso.clone(), svc.entradas.clone(),
            Arc::new(move || tomar(&e1).nombre.trim().to_string()),
            Arc::new(move || { let d = tomar(&e2).destino.clone(); (!d.is_empty()).then(|| PathBuf::from(d)) }),
            Arc::new(move || { let s = tomar(&e3); if s.en_vivo && instalado_notas() { SEGMENTO_VIVO_S } else { 0.0 } }));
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

    /// Hay una grabación o un análisis en curso (Proyectos no puede borrar ni abrir otro).
    pub fn ocupada(&self) -> bool { self.captura.grabando() || tomar(&self.e).tarea.is_some() }

    pub fn proyecto(&self) -> Option<PathBuf> { tomar(&self.e).proyecto.clone() }

    // -- vista --------------------------------------------------------------------------------------------------------------
    pub fn vista(&self) -> Vista {
        let e = tomar(&self.e);
        let analizando = e.tarea.is_some();
        let grabando = self.captura.grabando();
        let audio = e.audio().is_some();
        let hay = e.hay();
        let modelo = config::cargar().get("modelo").and_then(Value::as_str).unwrap_or("small").to_string();
        let instalado_modelo = letras::instalado(&modelo);
        let (puestos, actual_m, info) = modelos_de_letra(&e);
        let elegida = e.elegida();
        let guardada = hay && e.version.as_ref().and_then(|v| v.get("midi")).and_then(Value::as_str).is_some_and(|s| !s.is_empty());
        let editando = elegida && !e.insertar;
        let fig = if editando { partituras::figura(e.notas[e.sel as usize][1] - e.notas[e.sel as usize][0], e.bpm_ef()) } else { e.fig_nueva };
        let notas = !e.notas.is_empty();
        let exe = editor::buscar().is_some();
        let dur = e.duracion;
        let t = if e.sonando { (self_ahora(&e, &self.svc) ).min(dur) } else { e.pos };
        let cv = e.con_letra;
        Vista {
            nueva_activo: !analizando && !grabando,
            abrir_activo: !analizando && !grabando,
            guardar_texto: if e.cambios { "● Guardar" } else { "Guardar" }.into(),
            guardar_activo: hay && notas,
            deshacer_activo: hay && !e.hist.is_empty(),
            rehacer_activo: hay && !e.rehechos.is_empty(),
            reproducir_texto: if e.sonando { "⏸" } else { "▶" }.into(),
            reproducir_activo: notas && !grabando,
            mover_activo: notas && !grabando,
            tiempo: format!("{} / {}", reloj_texto(t), reloj_texto(dur)),
            posicion: if dur > 0.0 { (t / dur).clamp(0.0, 1.0) as f32 } else { 0.0 },
            oir: e.fuentes.iter().map(|f| f.0.clone()).collect(),
            oir_actual: e.oir,
            reconocer_activo: hay && notas && audio && instalado_modelo,
            escribir_activo: hay && notas,
            pdf_activo: hay && notas,
            midi_activo: guardada,
            xml_activo: guardada,
            musescore_visible: exe,
            musescore_activo: guardada,
            carpeta_activo: e.proyecto.is_some(),
            panel_izq: e.panel_izq,
            panel_der: e.panel_der,
            insertar: e.insertar,
            insertar_activo: hay,
            figuras: std::array::from_fn(|k| FIGURAS[k] == fig),
            figuras_activo: hay,
            puntillo: e.puntillo,
            puntillo_activo: hay,
            elegida,
            anadir_activo: hay,
            letra_nota: if elegida { e.letra.get(e.sel as usize).cloned().unwrap_or_default() } else { String::new() },
            nombres: e.nombres,
            nombre: e.nombre.clone(),
            destino: format!("Se guardará en: {}{}", if e.destino.is_empty() { rutas::proyectos().display().to_string() } else { e.destino.clone() },
                if e.destino.is_empty() || rutas::dentro_de(Path::new(&e.destino), &rutas::raiz()) { "" } else { "  (fuera del programa: no se borra con él)" }),
            en_vivo: e.en_vivo,
            en_vivo_activo: !grabando,
            importar_activo: !analizando && !grabando,
            toma: e.e_toma.clone(),
            tempo: e.tempo,
            tempo_activo: !analizando,
            pulso_texto: e.pulso_texto.clone(),
            oir_audio_activo: audio,
            con_letra: cv,
            con_letra_activo: !analizando && instalado_modelo,
            con_letra_visible: true,
            modelos: puestos,
            modelo_actual: actual_m,
            modelo_activo: !analizando,
            modelo_info: info,
            canto_texto: format!("Notas de la voz con {}", if canto::instalado() { "GAME." } else { "Basic Pitch." }),
            canto_boton_visible: cv && !canto::instalado(),
            canto_boton: format!("Mejorar las notas de la voz: GAME ({} MB)", canto::MB),
            canto_activo: !analizando && !grabando,
            instrumental: e.con_instrumental,
            transcribir_activo: audio && !analizando && !grabando,
            cancelar_activo: analizando,
            barra: (e.barra / 1000.0) as f32,
            estado: e.estado.clone(),
            clase_estado: e.clase_estado,
            ias: ias(&e),
            filas: (0..e.notas.len()).map(|i| e.fila(i)).collect(),
            sel: e.sel as i32,
            claves: std::iter::once("Clave automática".to_string()).chain(partituras::CLAVES.iter().map(|c| c.1.to_string()))
                .chain(std::iter::once("Piano (Sol y Fa)".to_string())).collect(),
            clave_actual: if e.piano_elegido { partituras::CLAVES.len() + 1 } else {
                std::iter::once("").chain(partituras::CLAVES.iter().map(|c| c.0)).position(|c| c == e.clave).unwrap_or(0) },
            tonalidades: tonalidades().into_iter().map(|t| t.0).collect(),
            tonalidad_actual: tonalidades().iter().position(|t| t.1 == e.tonalidad).unwrap_or(0),
            tempo_boton_activo: hay && notas,
            compases_activo: hay && notas && audio && !grabando,
            instrumentos_activo: hay && audio && !grabando && e.letra.iter().any(|l| !l.is_empty()) && e.instrumental.is_empty(),
            plegar: e.plegar,
            zoom: format!("{} % · {} hoja{}", e.zoom, e.pent.n_paginas(), if e.pent.n_paginas() != 1 { "s" } else { "" }),
            zoom_menos_activo: true,
            zoom_mas_activo: true,
        }
    }

    // -- la hoja ---------------------------------------------------------------------------------------------------------------
    /// Tamaño (px lógicos) de la zona de la hoja y factor de escala de la ventana.
    pub fn set_zona(&self, ancho: f32, alto: f32, escala: f32) {
        let mut e = tomar(&self.e);
        if e.zona == (ancho, alto, escala) { return; }
        e.zona = (ancho, alto, escala);
        e.limitar();
        e.ver_nota();
    }

    /// (imagen de la zona, alto del documento, desplazamiento)
    pub fn imagen(&self) -> (slint::Image, f32, f32) {
        let e = tomar(&self.e);
        let (ancho, alto, escala) = e.zona;
        if ancho <= 0.0 || alto <= 0.0 { return (slint::Image::default(), 0.0, 0.0); }
        (e.pent.imagen(e.ancho_hoja(), alto, e.desp, escala), e.alto_total(), e.desp)
    }

    /// La hoja tal cual se pinta desde el principio, sin zona ni barra (las capturas de «hoja»).
    pub fn hoja(&self, ancho: f32, alto: f32) -> slint::Image { tomar(&self.e).pent.imagen(ancho, alto, 0.0, 1.0) }

    pub fn desplazar(&self, delta: f32) { let mut e = tomar(&self.e); e.desp += delta; e.limitar(); drop(e); self.avisar(); }
    pub fn desplazar_a(&self, desp: f32) { let mut e = tomar(&self.e); e.desp = desp; e.limitar(); drop(e); self.avisar(); }

    /// Pulsación del ratón en la hoja (`x`, `y` de la zona): elige la nota y empieza un arrastre, o inserta en modo introducir.
    pub fn pulsar_hoja(&self, x: f32, y: f32) {
        let mut e = tomar(&self.e);
        e.arrastre = None;
        let (rects, f) = Hoja::paginas(e.ancho_hoja() as f64, e.pent.n_paginas());
        let y_doc = y as f64 + e.desp as f64;
        let Some(pg) = rects.iter().position(|r| y_doc >= r[1] - 12.0 && y_doc <= r[1] + r[3] + 12.0) else { return };
        let (hx, hy) = ((x as f64 - rects[pg][0]) / f, (y_doc - rects[pg][1]) / f);
        if let Some(i) = e.pent.nota_en(pg, hx, hy) {
            let clave = e.pent.clave_nota(i).to_string();
            let pos0 = partituras::posicion(e.notas[i][2] as i64, &clave, e.pent.armadura).0;
            e.arrastre = Some(Arrastre { i, y0: y, pos0, ultimo: 0, primero: true, clave });
            drop(e);
            self.elegir(i as i64);
        } else if e.insertar {
            let ins = e.pent.insercion_en(pg, hx, hy);
            drop(e);
            if let Some((tras, tono)) = ins { self.insertar(tras, tono); }
        }
    }

    /// Arrastrar una nota arriba o abajo cambia su altura, un paso por línea o espacio.
    pub fn mover_hoja(&self, y: f32) {
        let mut e = tomar(&self.e);
        let Some(mut a) = e.arrastre.clone() else { return };
        let (_, f) = Hoja::paginas(e.ancho_hoja() as f64, e.pent.n_paginas());
        let paso = crate::ui::pentagrama::ESP * e.pent.zoom * f / 2.0;
        let pasos = crate::compat::redondear((a.y0 - y) as f64 / paso) as i64;
        if pasos == a.ultimo { return; }
        a.ultimo = pasos;
        let tono = partituras::midi_de(a.pos0 + pasos, &a.clave);
        if e.hay() && a.i < e.notas.len() && e.notas[a.i][2] as i64 != tono {
            if a.primero { e.recordar(); }
            e.notas[a.i][2] = tono as f64;
            let _ = e.pent.cambiar_tono(a.i, tono); // no se recoloca nada: solo se repinta
        }
        a.primero = false;
        e.arrastre = Some(a);
        drop(e);
        self.avisar();
    }

    /// Al soltar se recalculan las zonas sensibles con la altura final.
    pub fn soltar_hoja(&self) {
        let mut e = tomar(&self.e);
        if e.arrastre.take().is_some_and(|a| a.ultimo != 0) { e.dibujar(); e.botones(); }
        drop(e);
        self.avisar();
    }

    /// Una tecla sobre la hoja, con las mismas teclas que MuseScore (`Pentagrama.TECLAS` y `keyPressEvent`).
    pub fn tecla(&self, texto: &str, ctrl: bool, mayus: bool) -> bool {
        let Some(mut c) = texto.chars().next() else { return false };
        if ctrl && (1..=26).contains(&(c as u32)) { c = (b'a' + c as u8 - 1) as char; }
        let base = match c {
            '\u{f700}' => Some("arriba"), '\u{f701}' => Some("abajo"), '\u{f702}' => Some("anterior"), '\u{f703}' => Some("siguiente"),
            '\u{7f}' | '\u{8}' => Some("borrar"), '\u{1b}' => Some("escape"), ' ' => Some("reproducir"), '0' => Some("silencio"), '.' => Some("puntillo"),
            _ if c.eq_ignore_ascii_case(&'n') => Some("modo"),
            _ => None,
        };
        let m = c.to_ascii_lowercase();
        let letra = ('a'..='g').contains(&m);
        let accion: Option<String> = if ctrl && m == 'l' { Some("letra".into()) }
            else if ctrl && (letra || matches!(base, Some("modo" | "silencio" | "puntillo"))) { None }
            else if letra { Some(format!("{}{}", if mayus { "acorde:" } else { "nota:" }, m.to_ascii_uppercase())) }
            else if let Some(f) = "34567".find(c).map(|k| ["semicorchea", "corchea", "negra", "blanca", "redonda"][k]) { Some(format!("fig:{f}")) }
            else if ctrl && m == 'z' { Some(if mayus { "rehacer" } else { "deshacer" }.into()) }
            else if ctrl && m == 'y' { Some("rehacer".into()) }
            else if ctrl && base == Some("arriba") { Some("octava+".into()) }
            else if ctrl && base == Some("abajo") { Some("octava-".into()) }
            else if mayus && base == Some("anterior") { Some("antes".into()) }
            else if mayus && base == Some("siguiente") { Some("despues".into()) }
            else { base.map(String::from) };
        match accion { Some(a) => { self.atajo(&a); true } None => false }
    }

    // -- teclas y edición ----------------------------------------------------------------------------------------------------
    fn editar<R>(&self, f: impl FnOnce(&mut Estado) -> R) -> R {
        let r = { let mut e = tomar(&self.e); let r = f(&mut e); e.botones(); r };
        self.avisar();
        r
    }

    pub fn elegir(&self, i: i64) { self.editar(|e| e.seleccion_a(i)) }

    pub fn atajo(&self, accion: &str) {
        let (sel, n) = { let e = tomar(&self.e); (e.sel, e.notas.len() as i64) };
        match accion {
            "anterior" | "siguiente" => if n > 0 { self.elegir((sel + if accion == "siguiente" { 1 } else { -1 }).clamp(0, n - 1)) },
            "modo" => if tomar(&self.e).hay() { let m = !tomar(&self.e).insertar; self.modo_insertar(m) },
            "escape" => if tomar(&self.e).insertar { self.modo_insertar(false) } else { self.elegir(-1) },
            a if a.starts_with("fig:") => if tomar(&self.e).hay() { self.figura(&a[4..]) },
            a if a.starts_with("nota:") || a.starts_with("acorde:") => if tomar(&self.e).hay() { self.tecla_nota(a.chars().last().unwrap(), a.starts_with("acorde:")) },
            "silencio" => self.silencio(),
            "puntillo" => { let p = !tomar(&self.e).puntillo; self.editar(|e| e.puntillo = p); self.puntillo() }
            "reproducir" => if tomar(&self.e).notas.is_empty() { } else { self.reproducir() },
            "deshacer" => self.deshacer(false),
            "rehacer" => self.deshacer(true),
            "letra" => {} // el campo de letra toma el foco desde la interfaz
            a => if tomar(&self.e).elegida() || tomar(&self.e).hay() {
                match a {
                    "arriba" => self.mover(1), "abajo" => self.mover(-1), "octava+" => self.mover(12), "octava-" => self.mover(-12),
                    "borrar" => self.borrar(), "antes" => self.desplazar_nota(-1), "despues" => self.desplazar_nota(1), _ => {}
                }
            },
        }
    }

    pub fn modo_insertar(&self, si: bool) {
        self.editar(|e| {
            if si && !e.hay() { return; }
            e.insertar = si;
            if si { e.puntillo = false; }
            e.dibujar();
        })
    }

    pub fn figura(&self, fig: &str) {
        let fig = FIGURAS.iter().find(|f| **f == fig).copied().unwrap_or("negra");
        self.editar(|e| {
            e.fig_nueva = fig;
            if !e.elegida() || e.insertar { return; }
            let i = e.sel as usize;
            e.recordar();
            e.notas[i][1] = e.notas[i][0] + partituras::segundos_de(fig, e.bpm_ef(), e.puntillo);
            e.nota_cambiada(i, true);
        })
    }

    /// Botón o tecla del puntillo (el estado del conmutador ya cambió: `atajo` lo cambia antes).
    pub fn puntillo(&self) {
        self.editar(|e| {
            if e.elegida() && !e.insertar {
                let i = e.sel as usize;
                let bpm = e.bpm_ef();
                let (fig, tiene) = partituras::figura_y_puntillo(e.notas[i][1] - e.notas[i][0], bpm);
                e.recordar();
                e.notas[i][1] = e.notas[i][0] + partituras::segundos_de(fig, bpm, !tiene);
                e.nota_cambiada(i, true);
            }
        })
    }

    pub fn alternar_puntillo(&self) {
        let (insertando, elegida) = { let e = tomar(&self.e); (e.insertar, e.elegida()) };
        if elegida && !insertando { self.puntillo() } else { self.editar(|e| e.puntillo = !e.puntillo) }
    }

    pub fn mover(&self, semitonos: i64) {
        self.editar(|e| if e.elegida() {
            let i = e.sel as usize;
            e.recordar();
            e.notas[i][2] = (e.notas[i][2] as i64 + semitonos).clamp(0, 127) as f64;
            e.nota_cambiada(i, true);
        })
    }

    pub fn desplazar_nota(&self, semicorcheas: i64) {
        self.editar(|e| if e.sel >= 0 && (e.sel as usize) < e.notas.len() {
            let i = e.sel as usize;
            e.recordar();
            let paso = semicorcheas as f64 * 15.0 / e.bpm_ef();
            let n = e.notas[i];
            let ini = (n[0] + paso).max(0.0);
            e.notas[i][0] = ini;
            e.notas[i][1] = ini + (n[1] - n[0]);
            e.nota_cambiada(i, true);
        })
    }

    pub fn anadir(&self) {
        self.editar(|e| {
            if !e.hay() { return; }
            let i = e.sel;
            let base = if i >= 0 && (i as usize) < e.notas.len() { e.notas[i as usize] } else { [0.0, 0.0, 60.0, 0.7] };
            e.recordar();
            let p = (i + 1) as usize;
            e.notas.insert(p, [base[1], base[1] + 0.5, base[2], 0.7]);
            e.letra.insert(p, String::new());
            e.sel = p as i64;
            e.dibujar();
        })
    }

    pub fn borrar(&self) {
        self.editar(|e| if e.hay() && e.sel >= 0 && (e.sel as usize) < e.notas.len() {
            let i = e.sel as usize;
            e.recordar();
            e.notas.remove(i);
            if i < e.letra.len() { e.letra.remove(i); }
            e.sel = (i.min(e.notas.len().saturating_sub(1)) as i64).min(e.notas.len() as i64 - 1);
            e.dibujar();
        })
    }

    pub fn insertar(&self, tras: i64, tono: i64) {
        self.editar(|e| {
            if !e.hay() { return; }
            e.recordar();
            let inicio = if tras >= 0 && (tras as usize) < e.notas.len() { e.notas[tras as usize][1] } else { 0.0 } + e.espera;
            let dur = partituras::segundos_de(e.fig_nueva, e.bpm_ef(), e.puntillo);
            let espera = e.espera;
            for n in e.notas.iter_mut().filter(|n| n[0] >= inicio - 1e-6) { // lo que venía después se desplaza sin encimarse
                n[0] += dur + espera;
                n[1] += dur + espera;
            }
            if let Some(r) = e.repeticiones.as_mut().filter(|_| e.notas.iter().any(|n| n[0] >= inicio - 1e-6)) { r.tramos.clear(); }
            let corre = dur + espera;
            for t in e.instrumental.iter_mut() {
                *t = if t[0] >= inicio - 1e-6 { [t[0] + corre, t[1] + corre] } else if t[1] > inicio + 1e-6 { [t[0], t[1] + corre] } else { *t };
            }
            e.espera = 0.0;
            let p = (tras + 1) as usize;
            e.notas.insert(p, [inicio, inicio + dur, tono as f64, 0.7]);
            e.letra.insert(p, String::new());
            let (notas, bpm) = (e.notas.clone(), e.bpm);
            e.poner_notas(notas, bpm, p as i64);
        })
    }

    fn tecla_nota(&self, letra: char, acorde: bool) {
        let (sel, insertar, n) = { let e = tomar(&self.e); (e.sel, e.insertar, e.notas.len() as i64) };
        let tono = partituras::tono_cercano(letra, if sel >= 0 && sel < n { tomar(&self.e).notas[sel as usize][2] as i64 } else { 67 });
        let Some(tono) = tono else { return };
        if !insertar {
            self.editar(|e| if e.elegida() {
                let i = e.sel as usize;
                e.recordar();
                e.notas[i][2] = tono as f64;
                e.nota_cambiada(i, true);
            });
        } else if acorde && sel >= 0 {
            self.editar(|e| {
                let i = sel as usize;
                e.recordar();
                let n = e.notas[i];
                e.notas.insert(i + 1, [n[0], n[1], tono as f64, 0.7]);
                e.letra.insert(i + 1, String::new());
                e.sel = i as i64 + 1;
                e.dibujar();
            });
        } else {
            self.insertar(sel, tono);
        }
    }

    fn silencio(&self) {
        self.editar(|e| if e.insertar {
            e.espera += partituras::segundos_de(e.fig_nueva, e.bpm_ef(), e.puntillo);
            let t = format!("Silencio anotado: la próxima nota empezará {:.2} s después de la elegida.", e.espera);
            e.dec(&t, 0);
        })
    }

    pub fn deshacer(&self, rehacer: bool) {
        self.editar(|e| {
            if !e.hay() { return; }
            let foto = (e.notas.clone(), e.letra.clone(), e.repeticiones.clone(), e.instrumental.clone());
            let origen = if rehacer { e.rehechos.pop() } else { e.hist.pop() };
            let Some((notas, letra, reps, instr)) = origen else { return };
            if rehacer { e.hist.push(foto) } else { e.rehechos.push(foto) }
            e.letra = letra;
            e.repeticiones = reps;
            e.instrumental = instr;
            let (sel, bpm) = (e.sel.min(notas.len() as i64 - 1), e.bpm);
            e.cambios = true;
            e.poner_notas(notas, bpm, sel);
        })
    }

    /// Edición de una celda de la lista: 0 inicio, 1 duración, 2 MIDI, 4 letra.
    pub fn celda_editada(&self, i: usize, col: usize, texto: &str) {
        self.editar(|e| {
            if i >= e.notas.len() { return; }
            e.recordar();
            if col == 4 {
                e.letra[i] = texto.trim().to_string();
            } else if let Ok(v) = texto.replace(',', ".").trim().parse::<f64>() {
                let n = &mut e.notas[i];
                match col {
                    0 => { let ini = v.max(0.0); n[1] = ini + (n[1] - n[0]); n[0] = ini; }
                    1 => n[1] = n[0] + v.max(0.03),
                    2 => n[2] = (v as i64).clamp(0, 127) as f64,
                    _ => {}
                }
            }
            e.nota_cambiada(i, true);
        })
    }

    pub fn letra_editada(&self, texto: &str) {
        self.editar(|e| {
            let i = e.sel;
            if i >= 0 && (i as usize) < e.letra.len() && e.letra[i as usize] != texto.trim() {
                e.recordar();
                e.letra[i as usize] = texto.trim().to_string();
                e.nota_cambiada(i as usize, true);
            }
        })
    }

    /// Espacio o guion en el campo de letra: confirma y pasa a la nota siguiente. Devuelve el texto de la siguiente.
    pub fn letra_siguiente(&self, texto: &str, guion: bool) -> String {
        let t = if guion && !texto.trim().is_empty() { format!("{}-", texto.trim()) } else { texto.to_string() };
        self.letra_editada(&t);
        let (i, n) = { let e = tomar(&self.e); (e.sel, e.notas.len() as i64) };
        if i + 1 < n {
            self.elegir(i + 1);
            return tomar(&self.e).letra[(i + 1) as usize].clone();
        }
        t
    }

    // -- ajustes de vista -----------------------------------------------------------------------------------------------------
    fn guardar_ajuste(clave: &str, v: Value) {
        let mut a = config::cargar();
        a.insert(clave.into(), v);
        let _ = config::guardar(&a);
    }

    pub fn elegir_clave(&self, i: usize) {
        let piano = i == partituras::CLAVES.len() + 1;
        let c = if i == 0 || piano { "" } else { partituras::CLAVES.get(i - 1).map_or("", |c| c.0) };
        Self::guardar_ajuste("clave", if piano { "piano" } else { c }.into());
        self.editar(|e| { e.clave = c.into(); e.piano_elegido = piano; e.dibujar(); })
    }
    pub fn elegir_tonalidad(&self, i: usize) {
        let q = tonalidades().get(i).and_then(|t| t.1);
        Self::guardar_ajuste("tonalidad", q.map_or(Value::Null, |q| q.into()));
        self.editar(|e| { e.tonalidad = q; e.dibujar(); })
    }
    pub fn poner_nombres(&self, si: bool) {
        Self::guardar_ajuste("nombres", si.into());
        self.editar(|e| { e.nombres = si; e.dibujar(); })
    }
    pub fn poner_plegar(&self, si: bool) {
        Self::guardar_ajuste("repeticiones", si.into());
        self.editar(|e| { e.plegar = si; e.dibujar(); })
    }
    pub fn zoom(&self, paso: i32) {
        let z = self.editar(|e| { e.zoom = (e.zoom + paso).clamp(50, 200); e.dibujar(); e.zoom });
        Self::guardar_ajuste("zoom", z.into());
    }
    pub fn panel_izq(&self, si: bool) { self.editar(|e| e.panel_izq = si) }
    pub fn panel_der(&self, si: bool) {
        Self::guardar_ajuste("panel_notas", si.into());
        self.editar(|e| e.panel_der = si)
    }
    pub fn poner_nombre(&self, t: &str) { tomar(&self.e).nombre = t.to_string(); }
    pub fn poner_en_vivo(&self, si: bool) { self.editar(|e| e.en_vivo = si) }
    pub fn poner_tempo(&self, v: i32) { self.editar(|e| { e.tempo = v.clamp(0, 240); e.dibujar(); }) }
    pub fn poner_con_letra(&self, si: bool) { Self::guardar_ajuste("buscar_voz", si.into()); self.editar(|e| e.con_letra = si) }
    pub fn poner_instrumental(&self, si: bool) { Self::guardar_ajuste("instrumental", si.into()); self.editar(|e| e.con_instrumental = si) }
    pub fn elegir_modelo_letra(&self, i: usize) {
        let m = letras::MODELOS.iter().filter(|m| letras::instalado(m.nombre)).nth(i).map(|m| m.nombre.to_string());
        Self::guardar_ajuste("modelo_canto", m.clone().map_or("".into(), Value::from));
        self.editar(|e| e.modelo_letra = m)
    }

    pub fn elegir_destino(&self) {
        let ini = { let e = tomar(&self.e); if e.destino.is_empty() { rutas::proyectos() } else { PathBuf::from(&e.destino) } };
        let Some(c) = self.sistema.elegir_carpeta("Carpeta donde guardar las tomas", Some(&ini)) else { return };
        let externa = !rutas::dentro_de(&c, &rutas::raiz());
        let this = self.clone();
        let poner = move || {
            let d = if c == rutas::proyectos() { String::new() } else { c.to_string_lossy().to_string() };
            Self::guardar_ajuste("carpeta_proyectos", d.clone().into());
            this.editar(|e| e.destino = d);
        };
        if externa {
            self.modal.confirmar("Ubicación externa", super::proyectos::AVISO_EXTERNO, "Guardar ahí", "Cancelar", move |si| if si { poner() });
        } else {
            poner();
        }
    }

    // -- tempo a mano --------------------------------------------------------------------------------------------------------------
    /// «Marcar pulso»: cada pulsación es un pulso; con 4 o más seguidas se fija el tempo. `ahora` en segundos.
    pub fn marcar_pulso(&self) {
        let ahora = (self.svc.reloj)();
        self.editar(|e| {
            if e.toques.last().is_some_and(|u| ahora - u > 2.5) { e.toques.clear(); }
            e.toques.push(ahora);
            let n = e.toques.len();
            if n > 12 { e.toques.drain(..n - 12); }
            if e.toques.len() < 4 {
                e.pulso_texto = format!("Marcar pulso ({}/4)", e.toques.len());
                return;
            }
            let mut inter: Vec<f64> = e.toques.windows(2).map(|w| w[1] - w[0]).collect();
            inter.sort_by(|a, b| a.partial_cmp(b).unwrap());
            let bpm = crate::compat::redondear(60.0 / inter[inter.len() / 2]) as i32;
            e.tempo = bpm.clamp(30, 240);
            e.pulso_texto = format!("Marcar pulso · {}", e.tempo);
            e.dibujar();
        })
    }

    /// «Tempo…»: «Allegro 120», «Con brío»… desde el compás de la nota elegida (o el del principio).
    pub fn editar_tempo(&self) {
        let (inicial, vigente) = {
            let e = tomar(&self.e);
            let tempos = e.tempos();
            let t = if e.elegida() { e.notas[e.sel as usize][0] } else { tempos[0].segundo };
            let ini = partituras::a_compas(t, &tempos, 4.0);
            let v = tempos.iter().rev().find(|x| x.segundo <= ini + 0.01).unwrap_or(&tempos[0]).clone();
            (partituras::marca_tempo(v.bpm, v.texto.as_deref().unwrap_or("")).unwrap_or_default(), (ini, v))
        };
        let (c, inicial2) = (self.clone(), inicial.clone());
        self.modal.pedir_texto("Tempo", "Escribe la indicación y, si quieres, la velocidad: «Con brío», «Allegro 120». Para quitar un cambio de tempo, deja solo la velocidad del tempo anterior.", &inicial, move |r| {
            let Some(texto) = r else { return };
            if texto == inicial2 { return; }
            let (ini, v) = vigente;
            let (nombre, bpm) = partituras::leer_marca(&texto, v.bpm).unwrap_or((String::new(), v.bpm));
            c.editar(|e| {
                let tempos = e.tempos();
                e.tempos = partituras::poner_tempo(&tempos, ini, bpm, &nombre);
                e.cambios = true;
                if ini <= tempos[0].segundo + 0.01 && bpm == bpm.trunc() { e.tempo = bpm as i32; }
                e.dibujar();
                let m = format!("Tempo: {}. Pulsa «Guardar» para escribirlo en el MusicXML.", partituras::marca_tempo(bpm, &nombre).unwrap_or_default());
                e.dec(&m, 0);
            });
        });
    }

    /// «Escribir letra…»: se reparte en sílabas, una por nota, sin tocar las notas.
    pub fn escribir_letra(&self) {
        let (inicial, desde) = {
            let e = tomar(&self.e);
            (partituras::juntar(&e.letra.iter().filter(|t| !t.is_empty()).cloned().collect::<Vec<_>>()), e.sel.max(0) as usize)
        };
        let c = self.clone();
        self.modal.pedir_texto("Escribir la letra", "Escribe o pega la letra: se divide sola en sílabas y se pone una bajo cada nota, desde la elegida (o la primera). \
Con guiones puedes marcar otra división («be-be-ré»).", &inicial, move |r| {
            let Some(texto) = r else { return };
            c.editar(|e| {
                let suyas: Vec<usize> = e.cantadas().into_iter().filter(|&i| i >= desde).collect();
                let (asignadas, sobran) = partituras::repartir_texto(&texto, suyas.len(), 0);
                e.recordar();
                for (i, t) in suyas.iter().zip(&asignadas) { e.letra[*i] = t.clone(); }
                if desde == 0 { for i in e.cantadas().into_iter().skip(asignadas.len()) { e.letra[i].clear(); } }
                let (notas, bpm) = (e.notas.clone(), e.bpm);
                e.poner_notas(notas, bpm, desde as i64);
                let m = format!("Letra puesta bajo {} nota(s){} Pulsa «Guardar» para guardarla en el MusicXML.", asignadas.len(),
                    if sobran > 0 { format!("; sobraban {sobran} sílaba(s), escritas juntas en la última.") } else { ".".into() });
                e.dec(&m, 0);
            });
        });
    }

    // -- reproducción ----------------------------------------------------------------------------------------------------------------
    pub fn reproducir(&self) {
        let r = {
            let mut e = tomar(&self.e);
            if e.sonando {
                e.pos = self_ahora(&e, &self.svc);
                self.svc.salida.parar();
                e.sonando = false;
                Ok(())
            } else if e.notas.is_empty() {
                Ok(())
            } else {
                let desde = e.pos;
                let ruta = e.fuentes.get(e.oir).and_then(|f| f.1.clone());
                let r = match ruta {
                    Some(r) => self.svc.salida.archivo(&r, desde).map(|d| desde + d),
                    None => {
                        let n: Vec<[f64; 4]> = e.notas.iter().filter(|n| n[1] > desde).map(|n| [n[0] - desde, n[1] - desde, n[2], n[3]]).collect();
                        self.svc.salida.notas(&n).map(|()| e.notas.iter().map(|n| n[1]).fold(0.0, f64::max) + 0.4)
                    }
                };
                match r {
                    Ok(d) => { e.duracion = d; e.sonando = true; e.reproduccion = ((self.svc.reloj)(), desde); Ok(()) }
                    Err(m) => Err(m),
                }
            }
        };
        if let Err(m) = r { self.modal.error("No se pudo reproducir", &m); }
        self.avisar();
    }

    /// ⏹: para y vuelve al principio.
    pub fn detener(&self) {
        {
            let mut e = tomar(&self.e);
            if e.sonando { self.svc.salida.parar(); e.sonando = false; }
            e.pos = 0.0;
            e.pent.cursor = None;
            e.pent.sonando = -1;
        }
        self.avisar();
    }

    /// Lleva la partitura al segundo `t` (cursor, nota sonando, vista que acompaña).
    pub fn seguir_a(&self, t: f64) {
        self.colocar(t);
        self.avisar();
    }

    /// Cursor, nota que suena y desplazamiento en `t`, sin repintar (`seguir_a` repinta todo; el reloj, solo la hoja).
    fn colocar(&self, t: f64) {
        {
            let mut e = tomar(&self.e);
            let i = e.notas.iter().position(|n| n[0] <= t && t < n[1]).map_or(-1, |i| i as i64);
            e.pent.sonando = e.pent.escrita(i);
            e.pent.cursor = Some(t);
            if let Some(l) = e.pent.lugar_de(t) {
                let (ancho_hoja, alto) = (e.ancho_hoja() as f64, e.zona.1 as f64);
                let n_pag = e.pent.n_paginas();
                let (rects, f) = Hoja::paginas(ancho_hoja, n_pag);
                let pg = e.pent.paginas.iter().rposition(|(p, _)| *p <= l.sistema).unwrap_or(0);
                let y = rects[pg][1] + e.pent.base(l.sistema) * f;
                let (ini, fin) = (e.desp as f64, e.desp as f64 + alto);
                if y - 60.0 * f < ini { e.desp = (y - 60.0 * f).max(0.0) as f32 } else if y + 20.0 * f > fin { e.desp = (y + 20.0 * f - alto) as f32 }
                e.limitar();
            }
        }
    }

    /// Cada 40 ms mientras suena. True: hay que repintar la hoja, el tiempo y la barra (y nada más: repintar todo el
    /// programa 25 veces por segundo, con Ajustes leyendo el disco, saturaba equipos modestos y la hoja se quedaba atrás).
    pub fn tic(&self) -> bool {
        let (suena, t, dur) = { let e = tomar(&self.e); (e.sonando, self_ahora(&e, &self.svc), e.duracion) };
        if !suena { return false; }
        if t >= dur {
            { let mut e = tomar(&self.e); self.svc.salida.parar(); e.sonando = false; e.pos = 0.0; }
            self.detener();
            return false;
        }
        self.colocar(t);
        true
    }

    /// (tiempo, posición) del reproductor, como en la vista.
    pub fn reloj_de_reproduccion(&self) -> (String, f32) {
        let e = tomar(&self.e);
        let dur = e.duracion;
        let t = if e.sonando { self_ahora(&e, &self.svc).min(dur) } else { e.pos };
        (format!("{} / {}", reloj_texto(t), reloj_texto(dur)), if dur > 0.0 { (t / dur).clamp(0.0, 1.0) as f32 } else { 0.0 })
    }

    pub fn sonando(&self) -> bool { tomar(&self.e).sonando }

    pub fn saltar(&self, ratio: f64) {
        let sonaba = { let mut e = tomar(&self.e); e.pos = (ratio.clamp(0.0, 1.0) * e.duracion).max(0.0); e.sonando };
        self.reanudar(sonaba);
    }

    pub fn saltar_segundos(&self, s: f64) {
        let sonaba = {
            let mut e = tomar(&self.e);
            let base = if e.sonando { self_ahora(&e, &self.svc) } else { e.pos };
            e.pos = (base + s).min((e.duracion - 0.5).max(0.0)).max(0.0);
            e.sonando
        };
        self.reanudar(sonaba);
    }

    fn reanudar(&self, sonaba: bool) {
        if sonaba {
            { let mut e = tomar(&self.e); self.svc.salida.parar(); e.sonando = false; }
            self.reproducir();
        } else {
            let p = tomar(&self.e).pos;
            self.seguir_a(p);
        }
    }

    pub fn elegir_fuente(&self, i: usize) {
        let sonaba = { let mut e = tomar(&self.e); e.oir = i.min(e.fuentes.len().saturating_sub(1)); e.fuente_a_mano = true; e.sonando };
        if sonaba { self.reproducir(); self.reproducir(); }
        self.avisar();
    }

    // -- abrir, crear, importar ---------------------------------------------------------------------------------------------------------
    pub fn abrir_proyecto(&self, carpeta: &Path) {
        { tomar(&self.e).abrir_proyecto(carpeta); }
        self.avisar();
    }

    /// Guardar, no guardar o cancelar antes de perder lo editado. True si se puede seguir ya.
    fn descartar_o_guardar(&self, despues: Accion) -> bool {
        let (sucio, nombre) = {
            let e = tomar(&self.e);
            (e.cambios && e.proyecto.is_some() && !e.notas.is_empty() && e.tarea.is_none(),
             e.proyecto.as_ref().and_then(|p| p.file_name()).map(|n| n.to_string_lossy().to_string()).unwrap_or_default())
        };
        if !sucio { return true; }
        let c = self.clone();
        self.modal.preguntar("Cambios sin guardar", &format!("«{nombre}» tiene cambios que aún no se han guardado."), &["Cancelar", "No guardar", "Guardar"], move |r| match r {
            "No guardar" => { tomar(&c.e).cambios = false; c.hacer(despues); }
            "Guardar" => { tomar(&c.e).pendiente = Some(despues); c.regenerar(); }
            _ => {}
        });
        false
    }

    fn hacer(&self, a: Accion) {
        match a { Accion::Importar => self.importar(), Accion::Nueva => self.nueva(), Accion::Abrir => self.abrir_existente() }
    }

    /// El nombre lo pone quien crea la partitura: el escrito en «Nombre de la toma» o el que se pide ahora.
    fn nombre_para(&self, propuesto: &str, siguiente: impl FnOnce(String) + Send + 'static) {
        let escrito = tomar(&self.e).nombre.trim().to_string();
        let c = self.clone();
        let con_nombre = move |nombre: String| {
            let base = { let d = tomar(&c.e).destino.clone(); if d.is_empty() { rutas::proyectos() } else { PathBuf::from(d) } };
            let existente = base.join(&nombre);
            if existente.join(proyectos::FICHA).is_file() {
                let c2 = c.clone();
                c.modal.preguntar("Ya existe", &format!("Ya hay una partitura llamada «{nombre}»."), &["Cancelar", "Crear otra con número", "Abrir la que existe"], move |r| match r {
                    "Abrir la que existe" => { tomar(&c2.e).nombre.clear(); c2.abrir_proyecto(&existente); (c2.cambio)(); }
                    "Crear otra con número" => siguiente(nombre),
                    _ => {}
                });
            } else {
                siguiente(nombre);
            }
        };
        if escrito.is_empty() {
            self.modal.pedir_texto("Nombre de la partitura", "¿Cómo se llama esta partitura?", propuesto, move |r| if let Some(n) = r { con_nombre(n) });
        } else {
            con_nombre(escrito);
        }
    }

    pub fn importar(&self) {
        if !self.descartar_o_guardar(Accion::Importar) { return; }
        let Some(ruta) = self.sistema.elegir_archivo("Importar audio") else { return };
        self.importar_de(ruta);
    }

    pub fn importar_de(&self, ruta: PathBuf) {
        let c = self.clone();
        let propuesto = ruta.file_stem().unwrap_or_default().to_string_lossy().to_string();
        self.nombre_para(&propuesto, move |nombre| {
            let destino = { let d = tomar(&c.e).destino.clone(); (!d.is_empty()).then(|| PathBuf::from(d)) };
            let r = proyectos::crear(&nombre, "partitura", destino.as_deref()).and_then(|d| proyectos::importar_audio(&d, &ruta).map(|_| d));
            match r {
                Ok(d) => {
                    { let mut e = tomar(&c.e); e.tempo = 0; e.auto = instalado_notas(); }
                    c.toma_lista(&d);
                }
                Err(e) => c.modal.error("No se pudo importar", &format!("{e}\n\nComprueba que el archivo existe y que hay espacio libre.")),
            }
        });
    }

    fn toma_lista(&self, carpeta: &Path) {
        tomar(&self.e).nombre.clear();
        self.abrir_proyecto(carpeta);
        (self.cambio)();
        let auto = { let mut e = tomar(&self.e); let a = e.auto && e.audio().is_some(); if a { e.auto = false; } a };
        if auto { self.transcribir(); }
    }

    pub fn nueva(&self) {
        if !self.descartar_o_guardar(Accion::Nueva) { return; }
        let c = self.clone();
        self.nombre_para("Partitura nueva", move |nombre| {
            let destino = { let d = tomar(&c.e).destino.clone(); (!d.is_empty()).then(|| PathBuf::from(d)) };
            match proyectos::crear(&nombre, "partitura", destino.as_deref()) {
                Ok(d) => {
                    c.editar(|e| {
                        e.nombre.clear();
                        e.abrir_proyecto(&d);
                        e.version = Some(Version::new()); // abierta y editable, aún sin archivos guardados
                        e.insertar = true;
                        e.dibujar();
                        e.dec("Partitura en blanco: con «Introducir» activado, haz clic en el pentagrama para escribir notas.", 0);
                    });
                    (c.cambio)();
                }
                Err(e) => c.modal.error("No se pudo crear la partitura", &format!("{e}\n\nElige otra carpeta de destino.")),
            }
        });
    }

    pub fn abrir_existente(&self) {
        if !self.descartar_o_guardar(Accion::Abrir) { return; }
        let Some(ruta) = self.sistema.elegir_archivo("Abrir partitura") else { return };
        self.abrir_existente_de(ruta);
    }

    pub fn abrir_existente_de(&self, ruta: PathBuf) {
        let c = self.clone();
        let propuesto = ruta.file_stem().unwrap_or_default().to_string_lossy().to_string();
        self.nombre_para(&propuesto, move |nombre| {
            let destino = { let d = tomar(&c.e).destino.clone(); (!d.is_empty()).then(|| PathBuf::from(d)) };
            let r = proyectos::crear(&nombre, "partitura", destino.as_deref()).and_then(|d| {
                let ext = ruta.extension().map(|e| format!(".{}", e.to_string_lossy().to_lowercase())).unwrap_or_default();
                let copia = rutas::ruta_unica(&d, &format!("original {}", ruta.file_stem().unwrap_or_default().to_string_lossy()), &ext, &[]);
                std::fs::copy(&ruta, &copia).map(|_| (d, copia))
            });
            match r {
                Ok((d, copia)) => {
                    c.abrir_proyecto(&d);
                    (c.cambio)();
                    let mut orden = json!({"cmd": "importar", "partitura": copia, "carpeta": d, "nombre": d.file_name().unwrap_or_default().to_string_lossy()});
                    c.notacion(&mut orden);
                    c.lanzar(orden, "Leyendo la partitura…", false);
                }
                Err(e) => c.modal.error("No se pudo abrir", &format!("{e}\n\nComprueba que el archivo existe y que hay espacio libre.")),
            }
        });
    }

    fn notacion(&self, orden: &mut Value) {
        let e = tomar(&self.e);
        orden["clave"] = if e.clave.is_empty() { Value::Null } else { json!(e.clave) };
        orden["nombres"] = json!(e.nombres);
        orden["piano"] = json!(e.piano_elegido);
        orden["armadura"] = json!(e.tonalidad);
    }

    // -- borrador en vivo ------------------------------------------------------------------------------------------------------------------
    fn al_cambiar_captura(&self) {
        let grabando = self.captura.grabando();
        let (empieza, termina) = { let e = tomar(&self.e); (grabando && !e.grababa, !grabando && e.grababa) };
        if empieza {
            let vivo = { let e = tomar(&self.e); e.en_vivo && instalado_notas() };
            {
                let mut e = tomar(&self.e);
                e.hubo_vivo = vivo;
                e.proyecto = None;
                e.version = None;
                e.ultima.clear();
                e.letra.clear(); e.acordes.clear(); e.tempos.clear(); e.repeticiones = None; e.instrumental.clear(); e.acompanamiento.clear();
                e.poner_notas(vec![], 120.0, -1);
                e.e_toma = "Grabando una toma nueva…".into();
                let m = if vivo { "Preparando el borrador en vivo: las primeras notas tardan unos segundos." } else { "" };
                e.dec(m, 0);
            }
            if vivo {
                let c = self.clone();
                let t = (self.svc.motor)("notas", vec![json!({"cmd": "vivo"}).to_string()], Box::new(move |ev| c.notas_vivas(ev)), Box::new(|_, _| {}));
                tomar(&self.e).vivo = t.ok();
            }
        } else if termina {
            let mut e = tomar(&self.e);
            if let Some(v) = e.vivo.take() { v.cancelar(); }
            e.auto = e.hubo_vivo;
        }
        tomar(&self.e).grababa = grabando;
        self.avisar();
    }

    fn segmento_vivo(&self, ruta: &Path, t0: f64) {
        let ok = tomar(&self.e).vivo.as_ref().is_some_and(|v| v.enviar(&json!({"audio": ruta, "desfase": t0})));
        if !ok { let _ = std::fs::remove_file(ruta); }
    }

    fn notas_vivas(&self, ev: Value) {
        if ev["t"] != "notas" || !self.captura.grabando() { return; }
        let nuevas: Vec<Nota> = serde_json::from_value(ev["notas"].clone()).unwrap_or_default();
        let desfase = ev["desfase"].as_f64().unwrap_or(0.0);
        self.editar(|e| {
            let mut notas = std::mem::take(&mut e.notas);
            let mut ultima = std::mem::take(&mut e.ultima);
            partituras::integrar(&mut notas, &mut ultima, &nuevas, desfase, desfase, f64::INFINITY);
            e.ultima = notas.iter().enumerate().map(|(i, n)| (n[2] as i64, i)).collect();
            e.poner_notas(notas, 120.0, -1);
            let m = format!("Borrador en vivo: {} notas. Al detener se creará la partitura definitiva.", e.notas.len());
            e.dec(&m, 0);
            let (ancho, alto, _) = e.zona;
            let _ = ancho;
            e.desp = (e.alto_total() - alto).max(0.0); // la vista acompaña a lo último que se escribe
        });
    }

    // -- análisis ---------------------------------------------------------------------------------------------------------------------------------
    /// `seguir`: es el segundo paso de un análisis (la barra continúa desde el 40 %).
    fn lanzar(&self, orden: Value, mensaje: &str, seguir: bool) {
        let carpeta = tomar(&self.e).proyecto.clone();
        let (c, c2) = (self.clone(), self.clone());
        let carpeta2 = carpeta.clone();
        let mut e = tomar(&self.e);
        if !seguir { e.t0 = (self.svc.reloj)(); }
        e.base_barra = if seguir { 400.0 } else { 0.0 };
        e.parando = false;
        e.barra = e.base_barra;
        e.dec(mensaje, 0);
        e.resultado = None;
        let t = (self.svc.motor)("notas", vec![orden.to_string()], Box::new(move |ev| c.evento(ev)),
                                 Box::new(move |codigo, cancelada| c2.fin(codigo, cancelada, carpeta2)));
        match t {
            Ok(t) => e.tarea = Some(t),
            Err(err) => { let m = format!("No se pudo lanzar el motor de partituras: {err}"); e.dec(&m, 2); }
        }
        drop(e);
        let _ = carpeta;
        self.avisar();
    }

    fn evento(&self, ev: Value) {
        {
            let mut e = tomar(&self.e);
            match ev["t"].as_str() {
                Some("progreso") => {
                    e.barra = e.base_barra + ev["v"].as_f64().unwrap_or(0.0) * (1000.0 - e.base_barra);
                    let m = format!("{}{}", ev["msg"].as_str().unwrap_or(""), quedan(e.t0, e.barra / 1000.0, (self.svc.reloj)()));
                    e.dec(&m, 0);
                }
                Some("fin") | Some("error") => e.resultado = Some(ev),
                _ => {}
            }
        }
        self.avisar();
    }

    pub fn transcribir(&self) { self.transcribir_con(true) }

    /// `buscar_voz` falso: notas de todo el audio aunque la casilla esté marcada (se canceló la descarga del separador).
    fn transcribir_con(&self, buscar_voz: bool) {
        let modelo = config::cargar().get("modelo").and_then(Value::as_str).unwrap_or("small").to_string();
        let (audio, carpeta, nombre, tempo, con_letra, con_letra_ok, instr) = {
            let e = tomar(&self.e);
            (e.audio(), e.proyecto.clone(), e.proyecto.as_ref().and_then(|p| p.file_name()).map(|n| n.to_string_lossy().to_string()).unwrap_or_default(),
             e.tempo, e.con_letra && buscar_voz, e.con_letra && buscar_voz && letras::instalado(&modelo), e.con_instrumental)
        };
        let (Some(audio), Some(carpeta)) = (audio, carpeta) else { return };
        let mut orden = json!({"cmd": "transcribir", "audio": audio, "acordes_de": audio, "carpeta": carpeta, "nombre": nombre, "bpm": (tempo > 0).then_some(tempo)});
        self.notacion(&mut orden);
        if con_letra_ok {
            if !separacion::instalado() {
                let c = self.clone();
                return self.modal.descargar("Hace falta el separador de voz", &format!("Para escribir la melodía que se CANTA (y no la de los instrumentos) primero hay que aislar la voz.\n\n\
• Descarga: {} MB, una sola vez, a models/separacion\n• {}\n\nSi es una pieza solo instrumental, cancela: las notas saldrán de todo el audio.",
                    separacion::MB, separacion::CREDITO),
                    Arc::new(|p, c| separacion::descargar(Some(&mut |a, b| p(if b > 0 { a as f64 / b as f64 } else { 0.0 })), Some(c)).map(|_| ())),
                    move |ok| c.transcribir_con(ok));
            }
            let voz = rutas::ruta_unica(&carpeta, "voz aislada", ".wav", &[]);
            let c = self.clone();
            let orden2 = orden.clone();
            return self.reconocer_letra("Paso 1 de 2 · ", Some(voz.clone()), Box::new(move |palabras, aviso| {
                let mut orden2 = orden2.clone();
                orden2["palabras"] = json!(palabras);
                { tomar(&c.e).sin_letra = aviso; }
                let hasta = tomar(&c.e).hasta;
                if hasta.is_some() {
                    if palabras.is_empty() || !voz.is_file() {
                        let _ = std::fs::remove_file(&voz);
                        c.editar(|e| { e.parando = false; e.hasta = None; e.dec("Parado antes de reconocer la letra: no había nada que conservar. El audio original se conserva.", 0); });
                        return;
                    }
                    orden2["hasta"] = json!(hasta);
                }
                if !palabras.is_empty() && voz.is_file() { // canción: la melodía se saca de la voz aislada, no de la mezcla
                    orden2["audio"] = json!(voz);
                    orden2["melodia"] = json!(true);
                    orden2["instrumental"] = json!(instr);
                    return c.lanzar(orden2.clone(), "Paso 2 de 2 · Escribiendo la melodía de la voz…", true);
                }
                let _ = std::fs::remove_file(&voz); // sin nada cantado no es una canción: notas de todo el audio
                tomar(&c.e).sin_letra = "No se oye letra cantada: las notas salen de todo el audio, como en una pieza instrumental.".into();
                c.lanzar(orden2.clone(), "Paso 2 de 2 · Detectando las notas…", true);
            }));
        }
        if con_letra && let Some(m) = letras::modelo(&modelo) {
            let c = self.clone();
            return self.modal.descargar("Hace falta el modelo de letra", &format!("Para saber si se CANTA y escribir la letra bajo las notas hace falta el modelo Whisper «{}» ({}).\n\n\
• Descarga: {} MB, una sola vez, de huggingface.co\n• Después funciona sin conexión\n\nSi es una pieza solo instrumental, cancela: las notas saldrán de todo el audio.",
                m.nombre, m.descripcion, m.mb()),
                Arc::new(move |p, c| letras::descargar_modelo(m.nombre, Some(p), Some(c)).map(|_| ())),
                move |ok| c.transcribir_con(ok));
        }
        if con_letra {
            tomar(&self.e).sin_letra = "No se ha buscado si se canta porque no hay ningún modelo de voz: notas de todo el audio. Para la melodía cantada con su letra, descarga uno en Ajustes o en Letras y vuelve a pulsar «Detectar notas y crear partitura».".into();
        }
        self.lanzar(orden, "Preparando el análisis…", false);
    }

    /// «Reconocer letra» del menú: añade la letra a la partitura abierta sin volver a detectar las notas.
    pub fn poner_letra(&self) {
        let c = self.clone();
        self.reconocer_letra("", None, Box::new(move |palabras, aviso| {
            c.editar(|e| {
                e.barra = if palabras.is_empty() { 0.0 } else { 1000.0 };
                if palabras.is_empty() {
                    e.dec(if aviso.is_empty() { "No se reconoció ninguna palabra en el audio." } else { &aviso }, 0);
                    return;
                }
                e.recordar();
                let suyas = e.cantadas();
                let notas: Vec<Nota> = suyas.iter().map(|&i| e.notas[i]).collect();
                let puesta = partituras::asignar_letra(&notas, &palabras);
                let mut letra = vec![String::new(); e.notas.len()];
                for (i, t) in suyas.iter().zip(puesta) { letra[*i] = t; }
                e.letra = letra;
                let (n, bpm, sel) = (e.notas.clone(), e.bpm, e.sel);
                e.poner_notas(n, bpm, sel);
                let con = e.letra.iter().filter(|t| !t.is_empty()).count();
                let m = if con > 0 { format!("Letra colocada bajo {con} nota(s). Corrígela si hace falta y pulsa «Guardar» para escribirla en el MusicXML.") }
                        else { "Se reconoció texto, pero ninguna palabra coincide en el tiempo con las notas.".into() };
                e.dec(&m, 0);
            });
        }));
    }

    /// Voz a texto con el tiempo de cada palabra. Al terminar llama a `al_acabar(palabras, aviso)`.
    fn reconocer_letra(&self, paso: &str, guardar_voz: Option<PathBuf>, al_acabar: Box<dyn Fn(Vec<partituras::Palabra>, String) + Send + Sync>) {
        let a = config::cargar();
        let (carpeta, audio) = { let e = tomar(&self.e); (e.proyecto.clone(), e.audio()) };
        let (Some(carpeta), Some(audio)) = (carpeta, audio) else { return };
        let modelo = { let e = tomar(&self.e); e.modelo_letra.clone() }.unwrap_or_else(|| letras::para_canto(a.get("modelo").and_then(Value::as_str).unwrap_or("small"), None));
        let idioma = a.get("idioma").and_then(Value::as_str).unwrap_or("es").to_string();
        let paso = paso.to_string();
        let frases: Arc<Mutex<Vec<Value>>> = Arc::default();
        let fallo: Arc<Mutex<Vec<String>>> = Arc::default();
        let terminado = Arc::new(std::sync::atomic::AtomicBool::new(false));
        {
            let mut e = tomar(&self.e);
            e.t0 = (self.svc.reloj)();
            e.barra = 0.0;
            e.dec(&format!("{paso}Reconociendo la letra (voz a texto)…"), 0);
        }
        let (c, c2, p2) = (self.clone(), self.clone(), paso.clone());
        let (fr, fa, te) = (frases.clone(), fallo.clone(), terminado.clone());
        let (carpeta2, modelo2, idioma2) = (carpeta.clone(), modelo.clone(), idioma.clone());
        let al_acabar = Arc::new(al_acabar);
        let al2 = al_acabar.clone();
        let ev = move |ev: Value| {
            match ev["t"].as_str() {
                Some("progreso") => c.editar(|e| {
                    e.barra = ev["v"].as_f64().unwrap_or(0.0) * 200.0;
                    let m = format!("{p2}{}{}", ev["msg"].as_str().unwrap_or(""), quedan(e.t0, e.barra / 1000.0, (c.svc.reloj)()));
                    e.dec(&m, 0);
                }),
                Some("segmento") => c.editar(|e| {
                    fr.lock().unwrap().push(ev.clone());
                    e.barra = 200.0 + ev["v"].as_f64().unwrap_or(0.0) * 200.0;
                    let t: String = ev["texto"].as_str().unwrap_or("").chars().take(60).collect();
                    let m = format!("{p2}Letra: «{t}»{}", quedan(e.t0, e.barra / 1000.0, (c.svc.reloj)()));
                    e.dec(&m, 0);
                }),
                Some("error") => fa.lock().unwrap().push(ev["msg"].as_str().unwrap_or("").to_string()),
                _ => {}
            }
            if matches!(ev["t"].as_str(), Some("fin") | Some("error")) && !te.swap(true, std::sync::atomic::Ordering::SeqCst) {
                let tarea = { let mut e = tomar(&c.e); e.hasta = if ev["parada"].as_bool() == Some(true) { ev["hasta"].as_f64() } else { None }; e.parando = false; e.tarea.take() };
                if let Some(t) = tarea { t.cancelar(); }
                let mut frases = fr.lock().unwrap().clone();
                if !frases.is_empty() {
                    frases.sort_by(|a, b| a["inicio"].as_f64().partial_cmp(&b["inicio"].as_f64()).unwrap());
                    let segs: Vec<exportar::Segmento> = frases.iter().map(|f| exportar::Segmento {
                        inicio: f["inicio"].as_f64(), fin: f["fin"].as_f64(), texto: f["texto"].as_str().unwrap_or("").to_string(), dudoso: f["dudoso"].as_bool() }).collect();
                    let nombre = carpeta2.file_name().unwrap_or_default().to_string_lossy().to_string();
                    let f_json = rutas::ruta_unica(&carpeta2, &nombre, ".letra.json", &[".txt"]);
                    let f_txt = f_json.with_file_name(f_json.file_name().unwrap().to_string_lossy().replace(".letra.json", ".txt"));
                    let _ = config::escribir_json(&f_json, &json!({"idioma": idioma2, "modelo": modelo2, "cantada": true, "segmentos": segs}));
                    let _ = std::fs::write(&f_txt, exportar::txt(&segs));
                    let mut m = Map::new();
                    m.insert("segmentos".into(), f_json.file_name().unwrap().to_string_lossy().to_string().into());
                    m.insert("texto".into(), f_txt.file_name().unwrap().to_string_lossy().to_string().into());
                    let _ = proyectos::anotar_resultado(&carpeta2, "letra", m);
                }
                let palabras: Vec<partituras::Palabra> = frases.iter().flat_map(|f| serde_json::from_value::<Vec<partituras::Palabra>>(f["palabras"].clone()).unwrap_or_default()).collect();
                let aviso = fa.lock().unwrap().first().cloned().unwrap_or_else(|| if frases.is_empty() { "No se reconoció ninguna palabra, así que no hay letra que colocar.".into() } else { String::new() });
                c.avisar();
                al2(palabras, aviso);
            }
        };
        let fin = move |codigo: i32, cancelada: bool| {
            if terminado.load(std::sync::atomic::Ordering::SeqCst) { return; } // terminó bien y ya se pasó al segundo paso
            {
                let mut e = tomar(&c2.e);
                e.tarea = None;
                let m = if cancelada { "Análisis cancelado. El audio original se conserva.".to_string() } else {
                    format!("El motor de voz se cerró inesperadamente (código {codigo}); suele ser falta de memoria. Prueba un modelo más pequeño en Letras o desmarca «Añadir la letra».") };
                e.dec(&m, if cancelada { 0 } else { 2 });
            }
            c2.avisar();
        };
        let r = (self.svc.motor)("voz", vec![modelo.clone()], Box::new(ev), Box::new(fin));
        match r {
            Ok(t) => {
                let mut o = json!({"id": 1, "audio": audio, "idioma": idioma, "cantada": true, "palabras": true,
                    "separar": separacion::instalado() && (guardar_voz.is_some() || a.get("separar").and_then(Value::as_bool).unwrap_or(true))});
                if let Some(v) = &guardar_voz { o["guardar_voz"] = json!(v); }
                t.enviar(&o);
                tomar(&self.e).tarea = Some(t);
            }
            Err(err) => { let m = format!("No se pudo lanzar el motor de voz: {err}"); tomar(&self.e).dec(&m, 2); }
        }
        self.avisar();
    }

    /// «Guardar»: escribe las notas y regenera el MusicXML y el MIDI (con el worker).
    pub fn regenerar(&self) {
        let (edicion, orden) = {
            let e = tomar(&self.e);
            let (Some(proyecto), true) = (e.proyecto.clone(), !e.notas.is_empty()) else { return };
            let _ = std::fs::create_dir_all(rutas::temp());
            let edicion = rutas::temp().join("edicion.notas.json");
            let tempos = e.tempos();
            let reps = partituras::repeticiones_validas(e.repeticiones.as_ref(), &tempos);
            let _ = partituras::guardar_notas(&edicion, e.bpm_ef(), &e.notas, &e.letra, &e.acordes, &tempos, e.piano, reps.as_deref(), &e.instrumental, &e.acompanamiento);
            let mut voces: Vec<PathBuf> = std::fs::read_dir(&proyecto).map(|d| d.flatten().map(|x| x.path()).filter(|p| {
                p.file_name().is_some_and(|n| { let n = n.to_string_lossy(); n.starts_with("voz aislada") && n.ends_with(".wav") })
            }).collect()).unwrap_or_default();
            voces.sort_by_key(|p| std::fs::metadata(p).and_then(|m| m.modified()).ok());
            let sobre = e.version.as_ref().and_then(|v| v.get("notas")).and_then(Value::as_str).filter(|n| n.len() > 11).map(|n| n[..n.len() - ".notas.json".len()].to_string());
            let orden = json!({"cmd": "regenerar", "cancion": e.audio().map(|a| a.to_string_lossy().to_string()).unwrap_or_default(),
                "voz": voces.last().map(|v| v.to_string_lossy().to_string()).unwrap_or_default(), "notas": edicion, "carpeta": proyecto, "sobre": sobre,
                "nombre": proyecto.file_name().unwrap_or_default().to_string_lossy(), "bpm": (e.tempo > 0).then_some(e.tempo)});
            (edicion, orden)
        };
        let _ = edicion;
        let mut orden = orden;
        self.notacion(&mut orden);
        self.lanzar(orden, "Guardando…", false);
    }

    pub fn ajustar_compases(&self) {
        let orden = {
            let e = tomar(&self.e);
            let Some(a) = e.audio() else { return };
            let armadura = e.tonalidad.unwrap_or_else(|| partituras::tonalidad(&partituras::cantadas(&e.notas, &e.instrumental)).0);
            json!({"cmd": "compases", "cancion": a, "acordes": !e.acordes.is_empty(), "armadura": armadura})
        };
        self.lanzar(orden, "Buscando el pulso y los compases…", false);
    }

    pub fn anadir_instrumental(&self) {
        let orden = {
            let e = tomar(&self.e);
            let Some(a) = e.audio() else { return };
            let _ = std::fs::create_dir_all(rutas::temp());
            let edicion = rutas::temp().join("edicion.notas.json");
            let _ = partituras::guardar_notas(&edicion, e.bpm, &e.notas, &[], &[], &[], false, None, &[], &[]);
            json!({"cmd": "instrumental", "cancion": a, "notas": edicion})
        };
        self.lanzar(orden, "Buscando los instrumentos donde nadie canta…", false);
    }

    /// «Parar (conserva lo hecho)»: la primera vez para y conserva; la segunda cancela del todo.
    pub fn cancelar(&self) {
        let t = tomar(&self.e).tarea.clone();
        let Some(t) = t else { return };
        let parando = tomar(&self.e).parando;
        if !parando && t.parar() {
            self.editar(|e| { e.parando = true; e.dec("Parando: se conserva lo hecho hasta ahora… (pulsa otra vez para cancelar del todo)", 0); });
            return;
        }
        self.editar(|e| e.dec("Cancelando…", 0));
        t.cancelar();
    }

    fn fin(&self, codigo: i32, cancelada: bool, carpeta: Option<PathBuf>) {
        let (r, actual) = {
            let mut e = tomar(&self.e);
            e.tarea = None;
            e.parando = false;
            e.hasta = None;
            (e.resultado.take(), e.proyecto == carpeta)
        };
        if let Some(c) = &carpeta { crate::tareas::limpiar_parciales(c); }
        let mut error: Option<String> = None;
        if cancelada {
            tomar(&self.e).dec("Análisis cancelado. El audio original se conserva.", 0);
        } else if let Some(r) = r.as_ref().filter(|r| r["t"] == "fin") {
            if r.get("nuevas").is_some() { // «Añadir instrumentos»
                if actual {
                    self.editar(|e| {
                        e.barra = 1000.0;
                        e.recordar();
                        let nuevas: Vec<Nota> = serde_json::from_value(r["nuevas"].clone()).unwrap_or_default();
                        let mut filas: Vec<(Nota, String)> = e.notas.iter().cloned().zip(e.letra.iter().cloned()).chain(nuevas.iter().map(|n| (*n, String::new()))).collect();
                        filas.sort_by(|a, b| a.0[0].partial_cmp(&b.0[0]).unwrap());
                        e.letra = filas.iter().map(|f| f.1.clone()).collect();
                        e.instrumental = serde_json::from_value(r["instrumental"].clone()).unwrap_or_default();
                        if e.repeticiones.as_ref().is_some_and(|r| !r.tramos.is_empty()) { e.repeticiones = None; }
                        let bpm = e.bpm;
                        e.poner_notas(filas.into_iter().map(|f| f.0).collect(), bpm, -1);
                        let m = format!("Añadidas {} notas de los instrumentos donde nadie canta (aproximadas: revísalas). Tus notas y la letra no han cambiado. Pulsa «Guardar» para conservarlas, o deshaz para quitarlas.", nuevas.len());
                        e.dec(&m, 0);
                    });
                }
            } else if r.get("tempos").is_some() { // «Ajustar compases»
                if actual {
                    self.editar(|e| {
                        e.barra = 1000.0;
                        e.tempos = serde_json::from_value(r["tempos"].clone()).unwrap_or_default();
                        e.bpm = e.tempos.first().map_or(e.bpm, |t| t.bpm);
                        if let Some(a) = serde_json::from_value::<Vec<Acorde>>(r["acordes"].clone()).ok().filter(|a| !a.is_empty()) { e.acordes = a; }
                        e.tempo = 0;
                        e.cambios = true;
                        e.dibujar();
                        let m = format!("Compases ajustados a la música: {}. Pulsa «Guardar» para conservarlos y buscar las repeticiones; si no te convencen, vuelve a abrir la partitura sin guardar.",
                            partituras::marca_tempo(e.bpm, "").unwrap_or_default());
                        e.dec(&m, 0);
                    });
                }
            } else if let Some(c) = &carpeta { // transcribir, regenerar o importar
                let mut v = Map::new();
                for k in ["midi", "musicxml", "notas", "bpm", "ia"] { if let Some(x) = r.get(k) { v.insert(k.into(), x.clone()); } }
                if r["sobre"].as_bool() == Some(true) {
                    if let Ok(mut d) = proyectos::leer(c) {
                        if let Some(rs) = d.get_mut("resultados").and_then(Value::as_array_mut) {
                            for res in rs.iter_mut().filter(|x| x["tipo"] == "partitura" && x["notas"] == r["notas"]) {
                                if let Some(o) = res.as_object_mut() {
                                    o.extend(v.clone());
                                    o.insert("fecha".into(), chrono::Local::now().format("%Y-%m-%dT%H:%M:%S").to_string().into());
                                }
                            }
                        }
                        let _ = proyectos::guardar(c, &d);
                    }
                } else {
                    let _ = proyectos::anotar_resultado(c, "partitura", v);
                }
                if let Some(a) = self.fin_guardado(r, c, actual) { error = Some(a); }
                (self.cambio)();
            }
        } else {
            let motivo = r.as_ref().and_then(|r| r["msg"].as_str().map(String::from)).unwrap_or_else(|| format!("El motor de partituras se cerró inesperadamente (código {codigo}). Mira logs/motores.log o ejecuta el Diagnóstico en Ajustes."));
            tomar(&self.e).dec(&motivo, 2);
            self.modal.error("No se pudo completar", &format!("{motivo}\n\nEl audio original se conserva en el proyecto."));
        }
        let _ = error;
        self.avisar();
    }

    fn fin_guardado(&self, r: &Value, carpeta: &Path, actual: bool) -> Option<String> {
        if !actual { tomar(&self.e).barra = 1000.0; return None; }
        let (despues, aviso) = {
            let mut e = tomar(&self.e);
            e.barra = 1000.0;
            e.abrir_proyecto(carpeta);
            let aviso = std::mem::take(&mut e.sin_letra);
            let m = if r["sobre"].as_bool() == Some(true) {
                format!("Guardada: {}, {} y sus notas.", r["musicxml"].as_str().unwrap_or(""), r["midi"].as_str().unwrap_or(""))
            } else {
                let h = r["hasta"].as_f64().unwrap_or(0.0);
                let parada = if r["parada"].as_bool() == Some(true) { format!("Parado a los {}:{:02}: se conserva lo hecho hasta ahí. ", (h / 60.0) as i64, (h % 60.0) as i64) } else { String::new() };
                format!("{parada}Partitura creada: {} notas a {} pulsos/min{} → {} y {}. Revísala a la derecha. {aviso}", r["n"], crate::compat::redondear(r["bpm"].as_f64().unwrap_or(0.0)) as i64,
                    if r["con_letra"].as_i64().unwrap_or(0) > 0 { format!(", {} con letra", r["con_letra"]) } else { String::new() },
                    r["musicxml"].as_str().unwrap_or(""), r["midi"].as_str().unwrap_or(""))
            };
            e.dec(&m, 0);
            (e.pendiente.take(), aviso)
        };
        let _ = aviso;
        if let Some(a) = despues { self.hacer(a); }
        None
    }

    // -- exportar ----------------------------------------------------------------------------------------------------------------------------------
    pub fn exportar_pdf(&self) {
        let (base, pdf) = {
            let e = tomar(&self.e);
            if e.notas.is_empty() { return; }
            let base = e.proyecto.as_ref().map(|p| p.join(p.file_name().unwrap_or_default())).unwrap_or_else(|| rutas::datos().join("partitura"));
            (base, e.pent.pdf())
        };
        let nombre = format!("{}.pdf", base.file_name().unwrap_or_default().to_string_lossy());
        let Some(ruta) = self.sistema.guardar_archivo("Exportar PDF", &nombre, base.parent()) else { return };
        let n = tomar(&self.e).pent.n_paginas();
        match std::fs::write(&ruta, pdf) {
            Ok(()) => self.editar(|e| { let m = format!("PDF guardado ({n} página{}) en {}", if n != 1 { "s" } else { "" }, ruta.display()); e.dec(&m, 0); }),
            Err(err) => self.modal.error("No se pudo exportar el PDF", &format!("{err}\n\nElige otra carpeta o libera espacio.")),
        }
    }

    /// «MIDI…» y «MusicXML…»: copia del archivo guardado de la versión.
    pub fn copiar(&self, clave: &str) {
        let Some(origen) = tomar(&self.e).archivo(clave) else { return };
        let nombre = origen.file_name().unwrap_or_default().to_string_lossy().to_string();
        let Some(destino) = self.sistema.guardar_archivo("Guardar una copia", &nombre, Some(&rutas::datos())) else { return };
        if let Err(err) = std::fs::copy(&origen, &destino) {
            self.modal.error("No se pudo guardar", &format!("{err}\n\nElige otra carpeta o libera espacio."));
        }
    }

    pub fn abrir_musescore(&self) {
        let x = tomar(&self.e).archivo("musicxml");
        if !editor::abrir(x.as_deref()).unwrap_or(false) {
            self.modal.error("MuseScore no disponible", "No se encontró MuseScore. Descárgalo en Ajustes (versión portable).");
        }
    }

    pub fn ver_carpeta(&self) {
        if let Some(p) = self.proyecto() { self.sistema.abrir(&p.to_string_lossy()); }
    }

    pub fn atajos(&self) { self.modal.avisar(Tipo::Info, "Atajos de teclado", ATAJOS); }

    pub fn abrir_audio(&self) {
        if let Some(a) = tomar(&self.e).audio() { self.sistema.abrir(&a.to_string_lossy()); }
    }

    pub fn bajar_canto(&self) {
        let c = self.clone();
        self.modal.descargar("Descargar GAME (notas de la voz)", &canto::detalle(),
            Arc::new(|p, c| canto::descargar(Some(&mut |a, b| p(if b > 0 { a as f64 / b as f64 } else { 0.0 })), Some(c)).map(|_| ())),
            move |_| c.avisar());
    }

    /// Al cerrar la ventana: lo grabado se guarda, el borrador y el sonido se paran.
    pub fn cerrar(&self) {
        self.captura.cerrar();
        if let Some(v) = tomar(&self.e).vivo.take() { v.cancelar(); }
        if tomar(&self.e).sonando { self.detener(); }
    }
}

fn self_ahora(e: &Estado, svc: &Servicios) -> f64 {
    let (inicio, desde) = e.reproduccion;
    desde + (svc.reloj)() - inicio
}

fn instalado_notas() -> bool { true } // el worker de notas es un binario más: siempre está (Python: lanzar.instalado("partituras"))

fn modelos_de_letra(e: &Estado) -> (Vec<String>, usize, String) {
    let a = config::cargar();
    let base = a.get("modelo").and_then(Value::as_str).unwrap_or("small").to_string();
    let recomendado = letras::para_canto(&base, None);
    let puestos: Vec<&letras::Modelo> = letras::MODELOS.iter().filter(|m| letras::instalado(m.nombre)).collect();
    let nombres: Vec<String> = puestos.iter().map(|m| {
        let nota = if m.nombre == recomendado { "  (recomendado en este equipo)" } else if matches!(m.nombre, "large-v3" | "medium") && crate::equipo::modesto(None, None) { "  (muy lento en este equipo)" } else { "" };
        format!("{}{nota}", m.nombre)
    }).collect();
    let elegido = e.modelo_letra.clone().unwrap_or(recomendado);
    let actual = puestos.iter().position(|m| m.nombre == elegido).unwrap_or(0);
    let sep = if separacion::instalado() { "separa la voz de los instrumentos" } else { "sin separador de voz (se pedirá al empezar)" };
    let info = puestos.get(actual).map_or("No hay ningún modelo de voz descargado: descárgalo en la sección Letras.".to_string(), |m| format!("{}. Se {sep}.", m.descripcion));
    (nombres, actual, info)
}

fn ias(e: &Estado) -> String {
    if e.version.is_none() || e.notas.is_empty() || e.audio().is_none() { return String::new(); }
    let ajustados = e.tempos().first().is_some_and(|t| t.segundo != 0.0); // solo los de Beat This! no empiezan justo en el segundo 0
    let mut v = vec![];
    if let Some(ia) = e.version.as_ref().and_then(|v| v.get("ia")).and_then(Value::as_str).filter(|s| !s.is_empty()) { v.push(format!("Notas: {ia}")); }
    v.push(format!("Compases: {}", if ajustados { "Beat This!" } else { "sin Beat This!" }));
    v.join("  ·  ")
}
