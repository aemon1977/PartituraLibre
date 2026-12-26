//! Motor del pentagrama (pentagrama.py): maquetación independiente de quien pinte (páginas → sistemas → piezas) y
//! generación de primitivas de dibujo (`hoja::Prim`) en unidades de hoja (A4 = 1000 x 1414). Pantalla (tiny-skia)
//! y PDF (krilla) consumen la misma lista.
//!
//! Recomposición, como en Python: `poner` y `cambiar_zoom` recomponen todo; cambiar la altura de una nota al arrastrar
//! (`cambiar_tono`) no recoloca nada y devuelve la banda del sistema que hay que repintar; `recomponer` al soltar.
use crate::partituras::{self, Acorde, Nota, Repeticion, Tempo};
use std::collections::{BTreeMap, HashMap};

mod dibujo;
mod interaccion;
mod maqueta;
mod pantalla;

pub use interaccion::{Hoja, Lugar};

pub const ESP: f64 = 10.0;
pub const A4_ANCHO: f64 = 1000.0;
pub const A4_ALTO: f64 = 1414.0;
pub const MARGEN: f64 = 60.0;
pub const CABECERA: f64 = 96.0;
pub const MAX_SILENCIOS: usize = 8;
pub const REGULARES: [f64; 2] = [0.9, 0.75];
pub const ANCHO_ALTERACION: f64 = 9.0;

pub const NOMBRE: [u8; 3] = [0x1d, 0x5f, 0xa8];
pub const SONANDO: [u8; 3] = [0xd9, 0x82, 0x2b];
pub const MESA: [u8; 3] = [0x2f, 0x39, 0x48];
pub const PAPEL: [u8; 3] = [0xfd, 0xfc, 0xf7];
pub const TINTA: [u8; 3] = [0x1b, 0x24, 0x33];
pub const ELEGIDA: [u8; 3] = [0x0f, 0x9d, 0x8f];
pub const TENUE: [u8; 3] = [0x7a, 0x84, 0x94];

/// Barras de repetición y corchetes de 1.ª/2.ª vez de un compás.
#[derive(Clone, Debug, Default)]
pub struct Signo {
    pub abre: bool,
    pub cierra: bool,
    pub vez: Option<u8>,
    pub vez_ini: bool,
    pub vez_fin: bool,
}

/// Una figura o un silencio colocado (los `dict` de `_piezas`).
#[derive(Clone, Debug, Default)]
pub struct Pieza {
    pub col: Vec<usize>,
    pub grupo: usize, // identidad de la lista `col` de Python: las figuras ligadas de una misma nota
    pub q: f64,
    pub versos: BTreeMap<usize, String>,
    pub compas: usize,
    pub fig: &'static str,
    pub puntillo: bool,
    pub abajo: bool,
    pub silencio: Option<&'static str>,
    pub ligada: bool,
    pub barra: bool,
    pub t: f64,
    pub alterada: bool,
    pub acorde: Option<String>,
    pub tempo: Option<String>,
    pub tempo_t: f64,
    pub rotulo: Option<&'static str>,
    pub llamada: Option<String>,
    pub multi: usize,
    pub numero: Option<String>,
    pub fila: usize,
    pub suelta: bool,
    pub abierto: bool,
    pub signo: Option<Signo>,
    pub x: f64,
    pub ancho: f64,
    pub x0: f64,
    pub x1: f64,
}

/// Lo que `Pentagrama.poner` recibe.
#[derive(Clone, Debug)]
pub struct Entrada {
    pub notas: Vec<Nota>,
    pub bpm: f64,
    pub clave: String,
    pub nombres: bool,
    pub letra: Vec<String>,
    pub titulo: String,
    pub armadura: Option<i32>,
    pub acordes: Vec<Acorde>,
    pub tempos: Vec<Tempo>,
    pub piano: bool,
    pub repeticiones: Vec<Repeticion>,
    pub instrumental: Vec<[f64; 2]>,
    pub acompanamiento: Vec<Nota>,
}

impl Default for Entrada {
    fn default() -> Self {
        Entrada {
            notas: vec![], bpm: 120.0, clave: String::new(), nombres: true, letra: vec![], titulo: String::new(), armadura: None,
            acordes: vec![], tempos: vec![], piano: false, repeticiones: vec![], instrumental: vec![], acompanamiento: vec![],
        }
    }
}

pub struct Pentagrama {
    pub notas: Vec<Nota>,
    pub sel: i64,
    pub bpm: f64,
    pub clave: String,
    pub nombres: bool,
    pub letra: Vec<String>,
    pub acordes: Vec<Acorde>,
    pub tempos: Vec<Tempo>,
    pub instrumental: Vec<[f64; 2]>,
    pub repeticiones: Vec<Repeticion>,
    pub plegar: bool,
    pub armadura: i32,
    pub tonalidad: String,
    pub sonando: i64,
    /// Segundo por el que va la reproducción (línea naranja).
    pub cursor: Option<f64>,
    pub titulo: String,
    pub zoom: f64,
    pub insertar: bool,
    pub piano: bool,
    /// Con acompañamiento: desde esta nota (las del final de `notas`) va todo al pentagrama de abajo, solo para ver.
    pub abajo_desde: Option<usize>,
    pub clave_abajo: String,
    /// Cada sistema: sus piezas ya colocadas.
    pub sistemas: Vec<Vec<Pieza>>,
    /// Por página: y (unidades de hoja) de la línea inferior de cada sistema; el primero es el índice global.
    pub paginas: Vec<(usize, Vec<f64>)>,
    pub(crate) doble: HashMap<usize, i64>,
    pub(crate) signos: HashMap<usize, Signo>,
}

impl Default for Pentagrama {
    fn default() -> Self {
        Pentagrama {
            notas: vec![], sel: -1, bpm: 120.0, clave: "sol".into(), nombres: true, letra: vec![], acordes: vec![],
            tempos: partituras::tempos_de(120.0, &[]), instrumental: vec![], repeticiones: vec![], plegar: true, armadura: 0,
            tonalidad: "Do mayor".into(), sonando: -1, cursor: None, titulo: String::new(), zoom: 1.0, insertar: false, piano: false, abajo_desde: None, clave_abajo: "fa".into(),
            sistemas: vec![], paginas: vec![], doble: HashMap::new(), signos: HashMap::new(),
        }
    }
}

impl Pentagrama {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn poner(&mut self, e: Entrada) {
        let any_letra = e.letra.iter().any(|l| !l.is_empty());
        self.bpm = if e.bpm == 0.0 { 120.0 } else { e.bpm };
        self.nombres = e.nombres;
        self.acordes = e.acordes;
        self.repeticiones = e.repeticiones;
        self.instrumental = e.instrumental;
        self.letra = e.letra;
        self.tempos = partituras::tempos_de(self.bpm, &e.tempos);
        let cantadas = partituras::cantadas(&e.notas, &self.instrumental);
        self.clave = if e.clave.is_empty() { partituras::clave_adecuada(&cantadas, any_letra).to_string() } else { e.clave };
        self.titulo = e.titulo;
        self.piano = e.piano && !e.notas.is_empty() && !any_letra && e.acompanamiento.is_empty();
        let con_acomp = !e.notas.is_empty() && !e.acompanamiento.is_empty();
        self.abajo_desde = con_acomp.then_some(e.notas.len());
        self.clave_abajo = if con_acomp { partituras::clave_adecuada(&e.acompanamiento, false).to_string() } else { "fa".into() };
        let (det_arm, det_nombre) = partituras::tonalidad(&cantadas);
        self.armadura = e.armadura.unwrap_or(det_arm);
        self.tonalidad = if e.armadura.is_none() { det_nombre } else { partituras::nombre_armadura(self.armadura).unwrap_or_default() };
        self.notas = if con_acomp { [e.notas, e.acompanamiento].concat() } else { e.notas };
        self.componer();
    }

    pub fn cambiar_zoom(&mut self, zoom: f64) {
        self.zoom = zoom.clamp(0.5, 2.0);
        self.componer();
    }

    pub fn modo_insertar(&mut self, si: bool) {
        self.insertar = si;
        if !self.repeticiones.is_empty() {
            self.componer();
        }
    }

    pub fn plegar_repeticiones(&mut self, si: bool) {
        self.plegar = si;
        self.componer();
    }

    pub fn recomponer(&mut self) {
        self.componer();
    }

    pub(crate) fn cantado(&self, col: &[usize]) -> String {
        col.iter().filter_map(|&i| self.letra.get(i).filter(|l| !l.is_empty()).map(String::as_str)).collect::<Vec<_>>().join(" ")
    }

    pub(crate) fn hay_letra(&self) -> bool {
        self.letra.iter().any(|l| !l.is_empty())
    }

    /// En piano, las notas bajo Do central se escriben en el pentagrama de la mano izquierda; con acompañamiento,
    /// las del instrumento van abajo con su propia clave.
    pub fn clave_nota(&self, i: usize) -> &str {
        if self.abajo_desde.is_some() {
            if self.abajo(i) { &self.clave_abajo } else { &self.clave }
        } else if self.piano {
            if self.notas[i][2] < 60.0 { "fa" } else { "sol" }
        } else {
            &self.clave
        }
    }

    /// Dos pentagramas por sistema: piano (Sol y Fa) o voz y acompañamiento.
    pub fn dos(&self) -> bool {
        self.piano || self.abajo_desde.is_some()
    }

    /// Si la nota `i` va en el pentagrama de abajo.
    pub fn abajo(&self, i: usize) -> bool {
        match self.abajo_desde {
            Some(d) => i >= d,
            None => self.piano && self.notas[i][2] < 60.0,
        }
    }

    /// Distancia (en espacios) entre las líneas inferiores de los dos pentagramas. Con acompañamiento queda sitio en
    /// medio para la letra y los nombres de la voz.
    pub fn separacion(&self) -> f64 {
        if self.abajo_desde.is_some() { 20.0 } else { 13.0 }
    }

    /// (clave de arriba, clave de abajo) con dos pentagramas.
    pub fn claves_dos(&self) -> (&str, &str) {
        if self.abajo_desde.is_some() { (&self.clave, &self.clave_abajo) } else { ("sol", "fa") }
    }

    pub(crate) fn pagina_de(&self, s: usize) -> usize {
        self.paginas.iter().rposition(|(primero, _)| *primero <= s).unwrap_or(0)
    }

    pub fn n_paginas(&self) -> usize {
        self.paginas.len()
    }

    /// y (unidades de hoja) de la línea inferior del sistema global `s`.
    pub fn base(&self, s: usize) -> f64 {
        let (primero, bases) = &self.paginas[self.pagina_de(s)];
        bases[s - primero]
    }
}

/// `round(px * z)` de Python (empates al par), con el mínimo de 8 px de `_fuente`.
pub(crate) fn tam(px: f64, z: f64) -> f32 {
    crate::compat::redondear(px * z).max(8.0) as f32
}

impl Pentagrama {
    /// PDF A4 vectorial y multipágina con todas las páginas (el segundo pintor; lo usa la exportación de la app).
    pub fn pdf(&self) -> Vec<u8> {
        let paginas: Vec<Vec<crate::ui::hoja::Prim>> = (0..self.paginas.len()).map(|n| self.pagina_prims(n)).collect();
        crate::ui::pdf::documento(&paginas)
    }
}
