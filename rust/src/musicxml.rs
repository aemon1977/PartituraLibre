//! Escribir y leer MusicXML (sustituye a music21 en `workers/notas.py`). Usa `quick-xml` y `zip` (.mxl).
//!
//! API (la usa el worker de notas):
//! - [`Entrada`]: los parámetros de `escribir` de Python (notas, bpm, título, clave, nombres, letra, armadura, acordes,
//!   tempos, piano, instrumental). [`escribir`]`(&Entrada) -> String` devuelve el .musicxml completo, con el mismo
//!   contenido que el de music21: 4/4 en compases exactos, figuras y ligaduras (partidas en la barra de compás),
//!   silencios, acordes de notas simultáneas, alteraciones, letra con silabeo, nombres de nota en azul (`name="nombres"`),
//!   cifrados (`harmony`), tempos con su marca de metrónomo y su texto, rótulos «Instrumental»/«Voz», barra final y,
//!   con `piano` sin clave ni letra, dos partes (Sol y Fa) con la más corta rellena de silencios.
//!   [`Entrada::partitura`] da el modelo ([`Partitura`]) y [`Partitura::a_xml`] lo serializa.
//!   Las repeticiones (𝄆 𝄇, 1.ª y 2.ª vez, llamadas) NO se escriben: Python tampoco (solo van en el .notas.json).
//! - [`leer`]`(bytes) -> Partitura`: lee .musicxml o .mxl (zip) al mismo modelo, con las posiciones de cada nota,
//!   tempos, armadura, clave, cifrados y letra. Sirve para el Lector y para los tests.
//! - [`importar`]`(ruta) -> Importado`: lo que devuelve `notas.py::importar` (notas en segundos con el primer tempo,
//!   bpm, letra con «-», piano) para .musicxml, .mxl, .mid y .midi, más los tempos, la armadura y el compás.
use std::collections::BTreeMap;
use std::path::Path;

use quick_xml::Reader;
use quick_xml::events::Event;

use crate::compat::redondear;
use crate::partituras::{self as p, Acorde, Nota, Tempo};

pub type Resultado<T> = Result<T, Box<dyn std::error::Error>>;

/// Divisiones por negra de music21 (múltiplo de todo lo que se escribe).
const DIV: f64 = 10080.0;
const COLOR_NOMBRES: &str = "#1D5FA8";
pub const NOMBRES_ID: &str = "nombres";
const COMPOSITOR: &str = "Transcripción automática · Partitura Libre";

// ============================ modelo ============================

#[derive(Clone, Debug, PartialEq)]
pub struct Clave {
    pub signo: char,
    pub linea: u8,
    /// −1: una octava más grave (Sol 8.ª baja).
    pub octava: i8,
}

/// Un verso bajo una nota: la letra (`nombre` «1») o los nombres de nota (`nombre` «nombres»).
#[derive(Clone, Debug, PartialEq)]
pub struct Verso {
    pub numero: u8,
    pub nombre: String,
    /// single, begin, middle o end.
    pub silabico: String,
    pub texto: String,
    pub color: Option<String>,
}

/// Una nota de un acorde.
#[derive(Clone, Debug, PartialEq)]
pub struct Tono {
    pub midi: i64,
    /// Letra A–G.
    pub paso: char,
    /// Alteración escrita (`<alter>`), si la hay.
    pub alter: Option<i8>,
    pub octava: i64,
    pub velocidad: u8,
    pub lig_ini: bool,
    pub lig_fin: bool,
    /// Alteración que se dibuja (`<accidental>`): 1 sostenido, −1 bemol, 0 becuadro.
    pub mostrar: Option<i8>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Elemento {
    /// Nota o acorde. `offset` y `dur` en negras, dentro del compás.
    Nota { offset: f64, dur: f64, tonos: Vec<Tono>, tipo: String, puntos: u8, versos: Vec<Verso> },
    Silencio { offset: f64, dur: f64, tipo: Option<String>, puntos: u8, compas_entero: bool },
    /// Metrónomo (negra = bpm) y, si `texto` no está vacío, su indicación («Allegro»).
    Tempo { offset: f64, bpm: f64, texto: String },
    Texto { offset: f64, texto: String },
    /// Cifrado: raíz (letra y alteración) y «major»/«minor».
    Cifrado { offset: f64, paso: char, alter: i8, tipo: String },
}

impl Elemento {
    pub fn offset(&self) -> f64 {
        match self {
            Elemento::Nota { offset, .. }
            | Elemento::Silencio { offset, .. }
            | Elemento::Tempo { offset, .. }
            | Elemento::Texto { offset, .. }
            | Elemento::Cifrado { offset, .. } => *offset,
        }
    }

    fn rango(&self) -> u8 {
        match self {
            Elemento::Texto { .. } => 0,
            Elemento::Tempo { .. } => 1,
            Elemento::Cifrado { .. } => 2,
            _ => 3,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Compas {
    pub numero: u32,
    /// Posición del compás en negras desde el principio de la parte (la calcula `leer`; al escribir no se usa).
    pub inicio: f64,
    pub duracion: f64,
    pub implicito: bool,
    pub elementos: Vec<Elemento>,
    /// Barra final (light-heavy) a la derecha.
    pub barra_final: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Parte {
    pub nombre: String,
    /// Nombres de instrumento (`instrument-name`) de la parte.
    pub instrumentos: Vec<String>,
    pub clave: Clave,
    /// Armadura en quintas.
    pub armadura: i32,
    /// Compás (pulsos, figura del pulso).
    pub compas: (u8, u8),
    pub compases: Vec<Compas>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Partitura {
    pub titulo: String,
    pub compositor: String,
    pub partes: Vec<Parte>,
}

// ============================ de las notas al modelo (lo que hacía music21) ============================

/// Los parámetros de `workers/notas.py::escribir` que van al MusicXML.
#[derive(Clone, Default)]
pub struct Entrada<'a> {
    pub notas: &'a [Nota],
    pub bpm: f64,
    pub titulo: &'a str,
    /// «sol», «sol8», «fa», «do3», «do4» o vacío (automática).
    pub clave: &'a str,
    pub nombres: bool,
    /// Texto bajo cada nota (paralela a `notas`; puede ser más corta o estar vacía).
    pub letra: &'a [String],
    pub armadura: Option<i32>,
    pub acordes: &'a [Acorde],
    pub tempos: &'a [Tempo],
    pub piano: bool,
    pub instrumental: &'a [[f64; 2]],
    /// Instrumento que acompaña a la voz: segunda parte, sin letra y con su propia clave. Vacío: una sola parte.
    pub acompanamiento: &'a [Nota],
}

/// Duraciones (en semicorcheas, 1 a 16) en que music21 parte una figura: las que caben en una sola (con hasta tres
/// puntillos) y, si no, de mayor a menor. No depende de dónde caiga dentro del compás.
const PARTIDAS: [&[i64]; 16] = [
    &[1], &[2], &[3], &[4], &[4, 1], &[6], &[7], &[8], &[8, 1], &[8, 2], &[8, 3], &[12], &[8, 4, 1], &[14], &[15], &[16],
];

/// (tipo, puntillos) de una figura simple de `n` semicorcheas.
fn forma(n: i64) -> (&'static str, u8) {
    match n {
        1 => ("16th", 0),
        2 => ("eighth", 0),
        3 => ("eighth", 1),
        4 => ("quarter", 0),
        6 => ("quarter", 1),
        7 => ("quarter", 2),
        8 => ("half", 0),
        12 => ("half", 1),
        14 => ("half", 2),
        15 => ("half", 3),
        _ => ("whole", 0),
    }
}

struct Evento {
    ini: i64,
    fin: i64,
    tonos: Vec<(i64, u8)>,
}

/// Lo que se coloca en un compás antes de deletrear: (offset, duración en semicorcheas, tonos con su intensidad).
struct Pieza {
    off: i64,
    len: i64,
    tonos: Option<Vec<(i64, u8)>>, // None: silencio
    lig_ini: bool,
    lig_fin: bool,
}

fn semis(q: f64) -> i64 {
    (q * 4.0).round() as i64
}

fn velocidad(amp: f64) -> u8 {
    ((amp * 127.0) as i64).clamp(1, 127) as u8
}

impl Entrada<'_> {
    pub fn partitura(&self) -> Partitura {
        let tempos = p::tempos_de(self.bpm, self.tempos);
        let pulsos = |t: f64| p::negras_en(t, &tempos);
        let n_voz = self.notas.len();
        let con_acomp = !self.acompanamiento.is_empty();
        let todas: Vec<Nota> = [self.notas, self.acompanamiento].concat();
        let notas: &[Nota] = &todas;
        let letra = self.letra;
        // el ritmo escrito de cada nota, en negras
        let mut escritas: Vec<(f64, f64)> = notas.iter().map(|n| (n[0] * self.bpm / 60.0, n[1] * self.bpm / 60.0)).collect();
        let dos_manos = self.piano && self.clave.is_empty() && !letra.iter().any(|l| !l.is_empty());
        let pentagramas: Vec<Vec<usize>> = if con_acomp {
            vec![(0..n_voz).collect(), (n_voz..notas.len()).collect()]
        } else {
            (if dos_manos { vec![false, true] } else { vec![false] })
                .into_iter()
                .map(|abajo| (0..notas.len()).filter(|&i| !dos_manos || ((notas[i][2] < 60.0) == abajo)).collect())
                .collect()
        };
        for indices in &pentagramas {
            let sub: Vec<Nota> = indices.iter().map(|&i| notas[i]).collect();
            for (q0, q1, col) in p::ritmo(&sub, &tempos) {
                for k in col {
                    escritas[indices[k]] = (q0, q1);
                }
            }
        }
        let cantadas = p::cantadas(self.notas, self.instrumental);
        let clave = if self.clave.is_empty() { p::clave_adecuada(&cantadas, letra.iter().any(|l| !l.is_empty())) } else { self.clave };
        let arm = self.armadura.unwrap_or_else(|| p::tonalidad(&cantadas).0);
        let con_letra = letra.iter().any(|l| !l.is_empty());

        // una parte por pentagrama con notas
        let mut partes: Vec<Parte> = vec![];
        for (idx, indices) in pentagramas.iter().enumerate().filter(|(_, i)| !i.is_empty()) {
            let mut vistos: Vec<((i64, i64), usize)> = vec![]; // sin repetir un tono a la vez (gana la última)
            for &i in indices {
                let k = (semis(escritas[i].0), notas[i][2] as i64);
                match vistos.iter_mut().find(|v| v.0 == k) {
                    Some(v) => v.1 = i,
                    None => vistos.push((k, i)),
                }
            }
            let mut eventos: Vec<Evento> = vec![];
            for (_, i) in vistos {
                let (ini, fin) = (semis(escritas[i].0), semis(escritas[i].1));
                let tono = (notas[i][2] as i64, velocidad(notas[i][3]));
                match eventos.iter_mut().find(|e| e.ini == ini && e.fin == fin) {
                    Some(e) => e.tonos.push(tono),
                    None => eventos.push(Evento { ini, fin, tonos: vec![tono] }),
                }
            }
            eventos.sort_by_key(|e| e.ini);
            for e in &mut eventos {
                e.tonos.sort();
            }
            let signo = if con_acomp && idx == 1 {
                p::clave_adecuada(self.acompanamiento, false)
            } else if dos_manos && !con_acomp {
                if idx == 0 { "sol" } else { "fa" }
            } else {
                clave
            };
            partes.push(parte_de(&eventos, signo, arm));
        }
        if con_acomp && partes.len() == 2 {
            partes[0].nombre = "Voz".into();
            partes[1].nombre = "Acompañamiento".into();
        }
        // la mano que acaba antes, en silencio hasta el final
        let largo = partes.iter().map(|p| p.compases.len()).max().unwrap_or(0);
        for parte in &mut partes {
            for c in &mut parte.compases {
                c.barra_final = false;
            }
            while parte.compases.len() < largo {
                let numero = parte.compases.len() as u32 + 1;
                parte.compases.push(Compas {
                    numero,
                    inicio: 0.0,
                    duracion: 4.0,
                    implicito: false,
                    elementos: vec![Elemento::Silencio { offset: 0.0, dur: 4.0, tipo: None, puntos: 0, compas_entero: true }],
                    barra_final: false,
                });
            }
            if let Some(c) = parte.compases.last_mut() {
                c.barra_final = true;
            }
        }
        // alteraciones visibles
        let en_armadura = p::alteraciones(arm);
        for parte in &mut partes {
            parte.armadura = arm;
            deletrear_parte(&mut parte.compases, arm, &en_armadura);
        }
        if let Some(primera) = partes.first_mut() {
            let n = primera.compases.len();
            let poner = |q: f64, e: Elemento, primera: &mut Parte| {
                let k = (q / 4.0).floor() as usize;
                if k < n {
                    let mut e = e;
                    set_offset(&mut e, q - 4.0 * k as f64);
                    primera.compases[k].elementos.push(e);
                }
            };
            for (k, t) in tempos.iter().enumerate() {
                let Some(texto) = &t.texto else { continue };
                let q = if k == 0 { 0.0 } else { redondear(pulsos(t.segundo) * 4.0) / 4.0 };
                let texto = if texto.is_empty() { p::indicacion(t.bpm).unwrap_or("").to_string() } else { texto.clone() };
                poner(q, Elemento::Tempo { offset: 0.0, bpm: redondear(t.bpm), texto }, primera);
            }
            for (t, rotulo) in p::rotulos(self.notas, self.instrumental) {
                poner(redondear(pulsos(t) * 4.0) / 4.0, Elemento::Texto { offset: 0.0, texto: rotulo.to_string() }, primera);
            }
            for (t, raiz, tipo) in self.acordes {
                let (letra_r, alt_r, _) = p::deletrear(60 + raiz, arm);
                let cifrado = Elemento::Cifrado {
                    offset: 0.0,
                    paso: char::from(b"CDEFGAB"[letra_r as usize]),
                    alter: alt_r as i8,
                    tipo: if tipo == "m" { "minor" } else { "major" }.to_string(),
                };
                poner(redondear(pulsos(*t) * 4.0) / 4.0, cifrado, primera);
            }
        }
        for parte in &mut partes {
            for c in &mut parte.compases {
                c.elementos.sort_by(|a, b| a.offset().total_cmp(&b.offset()).then(a.rango().cmp(&b.rango())));
            }
        }
        // letra y nombres de nota
        let mut libres: Vec<usize> = (0..letra.len().min(n_voz)).filter(|&i| !letra[i].is_empty()).collect();
        let mut sigue = false;
        for (num_parte, parte) in partes.iter_mut().enumerate() {
            if num_parte > 0 && con_acomp {
                libres.clear(); // la letra es de la voz, no del acompañamiento
            }
            for (k, c) in parte.compases.iter_mut().enumerate() {
                for e in &mut c.elementos {
                    let Elemento::Nota { offset, tonos, versos, .. } = e else { continue };
                    if tonos.iter().any(|t| t.lig_fin) {
                        continue; // continuación de una ligadura: sin sílaba
                    }
                    if !libres.is_empty() {
                        let q = 4.0 * k as f64 + *offset;
                        let suyas: Vec<usize> = libres
                            .iter()
                            .copied()
                            .filter(|&i| tonos.iter().any(|t| t.midi == notas[i][2] as i64) && (escritas[i].0 - q).abs() * 60.0 < 7.0)
                            .collect();
                        libres.retain(|i| !suyas.contains(i));
                        if !suyas.is_empty() {
                            let texto = suyas.iter().map(|&i| letra[i].as_str()).collect::<Vec<_>>().join(" ");
                            let continua = texto.ends_with('-');
                            let silabico = match (sigue, continua) {
                                (true, true) => "middle",
                                (true, false) => "end",
                                (false, true) => "begin",
                                (false, false) => "single",
                            };
                            versos.push(Verso {
                                numero: 1,
                                nombre: "1".into(),
                                silabico: silabico.into(),
                                texto: texto.strip_suffix('-').unwrap_or(&texto).to_string(),
                                color: None,
                            });
                            sigue = continua;
                        }
                    }
                    if self.nombres {
                        versos.push(Verso {
                            numero: if con_letra { 2 } else { 1 },
                            nombre: NOMBRES_ID.into(),
                            silabico: "single".into(),
                            texto: tonos.iter().map(|t| p::solfeo(t.midi, arm)).collect::<Vec<_>>().join(" "),
                            color: Some(COLOR_NOMBRES.into()),
                        });
                    }
                }
            }
        }
        Partitura { titulo: self.titulo.to_string(), compositor: COMPOSITOR.to_string(), partes }
    }
}

fn set_offset(e: &mut Elemento, valor: f64) {
    match e {
        Elemento::Nota { offset, .. }
        | Elemento::Silencio { offset, .. }
        | Elemento::Tempo { offset, .. }
        | Elemento::Texto { offset, .. }
        | Elemento::Cifrado { offset, .. } => *offset = valor,
    }
}

fn clave_de(nombre: &str) -> Clave {
    match nombre {
        "sol8" => Clave { signo: 'G', linea: 2, octava: -1 },
        "fa" => Clave { signo: 'F', linea: 4, octava: 0 },
        "do3" => Clave { signo: 'C', linea: 3, octava: 0 },
        "do4" => Clave { signo: 'C', linea: 4, octava: 0 },
        _ => Clave { signo: 'G', linea: 2, octava: 0 },
    }
}

/// Una parte con sus compases, sin deletrear: los eventos se parten en la barra de compás y en las figuras que caben.
fn parte_de(eventos: &[Evento], clave: &str, arm: i32) -> Parte {
    let fin = eventos.iter().map(|e| e.fin).max().unwrap_or(0);
    let n = ((fin + 15) / 16).max(1);
    let mut piezas: Vec<Vec<Pieza>> = (0..n).map(|_| vec![]).collect();
    let mut cursor = 0;
    let mut poner = |ini: i64, fin: i64, tonos: Option<&Vec<(i64, u8)>>| {
        // trozos entre barras de compás; cada uno, en las figuras de PARTIDAS; las notas, ligadas entre sí
        let mut trozos: Vec<(usize, i64, i64)> = vec![];
        let mut a = ini;
        while a < fin {
            let b = fin.min((a / 16 + 1) * 16);
            trozos.push(((a / 16) as usize, a % 16, b - a));
            a = b;
        }
        let total: usize = trozos.iter().map(|t| PARTIDAS[(t.2 - 1) as usize].len()).sum();
        let mut hecho = 0;
        for (m, mut off, len) in trozos {
            for &d in PARTIDAS[(len - 1) as usize] {
                piezas[m].push(Pieza { off, len: d, tonos: tonos.cloned(), lig_ini: hecho + 1 < total, lig_fin: hecho > 0 });
                off += d;
                hecho += 1;
            }
        }
    };
    for e in eventos {
        let ini = e.ini.max(cursor);
        if ini > cursor {
            poner(cursor, ini, None);
        }
        if e.fin > ini {
            poner(ini, e.fin, Some(&e.tonos));
        }
        cursor = cursor.max(e.fin);
    }
    if cursor < n * 16 {
        poner(cursor, n * 16, None);
    }
    let compases = piezas
        .into_iter()
        .enumerate()
        .map(|(k, ps)| {
            let elementos = ps
                .into_iter()
                .map(|z| {
                    let (tipo, puntos) = forma(z.len);
                    let (offset, dur) = (z.off as f64 / 4.0, z.len as f64 / 4.0);
                    match z.tonos {
                        None if z.len == 16 => Elemento::Silencio { offset, dur, tipo: None, puntos: 0, compas_entero: true },
                        None => Elemento::Silencio { offset, dur, tipo: Some(tipo.into()), puntos, compas_entero: false },
                        Some(ts) => Elemento::Nota {
                            offset,
                            dur,
                            tonos: ts
                                .into_iter()
                                .map(|(midi, vel)| Tono { midi, paso: 'C', alter: None, octava: 0, velocidad: vel, lig_ini: z.lig_ini, lig_fin: z.lig_fin, mostrar: None })
                                .collect(),
                            tipo: tipo.into(),
                            puntos,
                            versos: vec![],
                        },
                    }
                })
                .collect();
            Compas { numero: k as u32 + 1, inicio: 4.0 * k as f64, duracion: 4.0, implicito: false, elementos, barra_final: k as i64 == n - 1 }
        })
        .collect();
    Parte {
        nombre: "Piano".into(),
        instrumentos: vec!["Piano".into()],
        clave: clave_de(clave),
        armadura: arm,
        compas: (4, 4),
        compases,
    }
}

/// Una nota ya tratada por makeAccidentals: (letra, octava, alteración, tiene objeto alteración, se dibuja).
#[derive(Clone, Copy)]
struct Pasada {
    letra: i64,
    octava: i64,
    alt: i64,
    objeto: bool,
    dibujada: bool,
}

/// `Pitch.updateAccidentalDisplay` de music21 (cautionaryPitchClass, cautionaryNotImmediateRepeat, overrideStatus).
/// `pasado`: lo anterior de la parte; `anterior`: las notas del compás anterior. Devuelve la alteración que se dibuja.
fn alteracion_dibujada(pasado: &[Pasada], anterior: &[Pasada], letra: i64, octava: i64, alt: i64, clave: i64, otras: &[(i64, i64)]) -> Option<i64> {
    let objeto = alt != 0 || clave != 0;
    let nombre_en_armadura = alt != 0 && alt == clave;
    let paso_en_armadura = clave != 0;
    let mostrar = Some(alt);
    if otras.iter().any(|&(l, a)| l == letra && a != alt) {
        return mostrar;
    }
    let todas: Vec<Pasada> = anterior.iter().chain(pasado).copied().collect();
    if todas.is_empty() {
        return if objeto && (if alt == 0 { paso_en_armadura } else { !nombre_en_armadura }) { mostrar } else { None };
    }
    for p in pasado.iter().rev() {
        if p.letra == letra && p.octava == octava {
            if p.alt != alt {
                return mostrar;
            }
            break;
        }
    }
    let (mut sin_previa, mut decidido, mut resultado) = (false, false, None);
    for i in (0..todas.len()).rev() {
        let en_compas = i >= anterior.len();
        let continua = en_compas && todas[i..].iter().all(|q| q.letra == letra && q.octava == octava && q.alt == alt);
        if !en_compas && objeto && !nombre_en_armadura {
            return mostrar;
        }
        let q = todas[i];
        if q.letra != letra {
            continue;
        }
        let misma_octava = q.octava == octava;
        let q_natural = q.objeto && q.alt == 0;
        if continua && q.objeto && q.dibujada {
            return None;
        } else if continua && q.objeto && objeto && q.alt == alt {
            if !nombre_en_armadura && (!misma_octava || !q.dibujada) {
                sin_previa = true;
                continue;
            }
            resultado = None;
            decidido = true;
            break;
        } else if q_natural && alt == 0 {
            resultado = if continua { (paso_en_armadura && !misma_octava).then_some(0) } else { paso_en_armadura.then_some(0) };
            decidido = true;
            break;
        } else if (q.objeto && q.alt != alt && q.alt != 0 && !objeto)
            || ((!q.objeto || q.alt == 0) && objeto && alt != 0)
            || (q.objeto && objeto && q.alt != alt)
        {
            resultado = mostrar;
            decidido = true;
            break;
        } else if !q.objeto && objeto {
            resultado = if alt == 0 { paso_en_armadura.then_some(0) } else { mostrar };
            decidido = true;
            break;
        } else if !continua && q.objeto && objeto && q.alt == alt && misma_octava {
            if !q.dibujada {
                sin_previa = true;
            } else {
                return if nombre_en_armadura { None } else { mostrar };
            }
        }
    }
    if sin_previa {
        if nombre_en_armadura { None } else { mostrar }
    } else if !decidido && objeto {
        if alt == 0 { paso_en_armadura.then_some(0) } else { (!nombre_en_armadura).then_some(alt) }
    } else if !decidido && paso_en_armadura {
        Some(0)
    } else {
        resultado
    }
}

/// Deletrea cada nota según la tonalidad y decide qué alteraciones se dibujan (makeAccidentals de music21).
fn deletrear_parte(compases: &mut [Compas], arm: i32, en_armadura: &BTreeMap<i64, i64>) {
    let mut pasado: Vec<Pasada> = vec![];
    let mut anterior: Vec<Pasada> = vec![];
    for c in compases.iter_mut() {
        pasado.clear();
        let inicio = 0;
        for e in &mut c.elementos {
            let Elemento::Nota { tonos, .. } = e else { continue };
            let spelled: Vec<(i64, i64, i64)> = tonos.iter().map(|t| p::deletrear(t.midi, arm)).collect();
            for (k, t) in tonos.iter_mut().enumerate() {
                let (letra, alt, octava) = spelled[k];
                let clave = en_armadura.get(&letra).copied().unwrap_or(0);
                let otras: Vec<(i64, i64)> = spelled.iter().enumerate().filter(|(j, _)| *j != k).map(|(_, s)| (s.0, s.1)).collect();
                let mostrar = if t.lig_fin { None } else { alteracion_dibujada(&pasado, &anterior, letra, octava, alt, clave, &otras) };
                let objeto = alt != 0 || clave != 0 || mostrar.is_some();
                pasado.push(Pasada { letra, octava, alt, objeto, dibujada: mostrar.is_some() });
                t.paso = char::from(b"CDEFGAB"[letra as usize]);
                t.octava = octava;
                t.mostrar = mostrar.map(|m| m as i8);
                t.alter = (alt != 0 || clave != 0 || mostrar == Some(0)).then_some(alt as i8);
            }
        }
        anterior = pasado[inicio..].to_vec();
    }
}

/// El .musicxml completo.
pub fn escribir(e: &Entrada) -> String {
    e.partitura().a_xml()
}

// ============================ escritura ============================

fn esc(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;")
}

fn div(q: f64) -> i64 {
    (q * DIV).round() as i64
}

impl Partitura {
    pub fn a_xml(&self) -> String {
        let mut x = String::new();
        let mut l = |n: usize, s: String| {
            x.push_str(&"  ".repeat(n));
            x.push_str(&s);
            x.push('\n');
        };
        l(0, "<?xml version=\"1.0\" encoding=\"utf-8\"?>".into());
        l(0, "<!DOCTYPE score-partwise PUBLIC \"-//Recordare//DTD MusicXML 4.0 Partwise//EN\" \"http://www.musicxml.org/dtds/partwise.dtd\">".into());
        l(0, "<score-partwise version=\"4.0\">".into());
        l(1, format!("<work><work-title>{}</work-title></work>", esc(&self.titulo)));
        l(1, format!("<movement-title>{}</movement-title>", esc(&self.titulo)));
        l(1, "<identification>".into());
        l(2, format!("<creator type=\"composer\">{}</creator>", esc(&self.compositor)));
        l(2, format!("<encoding><software>PartituraLibre</software><encoding-date>{}</encoding-date></encoding>", fecha()));
        l(1, "</identification>".into());
        l(1, "<defaults><scaling><millimeters>7</millimeters><tenths>40</tenths></scaling></defaults>".into());
        l(1, "<part-list>".into());
        for (i, parte) in self.partes.iter().enumerate() {
            let id = format!("P{}", i + 1);
            l(2, format!("<score-part id=\"{id}\">"));
            l(3, format!("<part-name>{}</part-name>", esc(&parte.nombre)));
            l(3, "<part-abbreviation>Pno</part-abbreviation>".into());
            l(3, format!("<score-instrument id=\"{id}-I1\"><instrument-name>{}</instrument-name></score-instrument>", esc(parte.instrumentos.first().map_or("Piano", |s| s))));
            l(3, format!("<midi-instrument id=\"{id}-I1\"><midi-channel>1</midi-channel><midi-program>1</midi-program></midi-instrument>"));
            l(2, "</score-part>".into());
        }
        l(1, "</part-list>".into());
        for (i, parte) in self.partes.iter().enumerate() {
            l(1, format!("<part id=\"P{}\">", i + 1));
            for (k, c) in parte.compases.iter().enumerate() {
                l(2, format!("<measure number=\"{}\"{}>", c.numero, if c.implicito { " implicit=\"yes\"" } else { "" }));
                if k == 0 {
                    l(3, "<attributes>".into());
                    l(4, format!("<divisions>{}</divisions>", DIV as i64));
                    l(4, format!("<key><fifths>{}</fifths></key>", parte.armadura));
                    l(4, format!("<time><beats>{}</beats><beat-type>{}</beat-type></time>", parte.compas.0, parte.compas.1));
                    let cl = &parte.clave;
                    l(4, format!("<clef><sign>{}</sign><line>{}</line>{}</clef>", cl.signo, cl.linea, if cl.octava != 0 { format!("<clef-octave-change>{}</clef-octave-change>", cl.octava) } else { String::new() }));
                    l(3, "</attributes>".into());
                }
                let mut cursor = 0.0;
                for e in &c.elementos {
                    let desfase = |off: f64, cursor: f64| -> String {
                        if (off - cursor).abs() > 1e-9 { format!("<offset sound=\"yes\">{}</offset>", div(off - cursor)) } else { String::new() }
                    };
                    match e {
                        Elemento::Tempo { offset, bpm, texto } => {
                            let d = desfase(*offset, cursor);
                            l(3, format!("<direction><direction-type><metronome parentheses=\"no\"><beat-unit>quarter</beat-unit><per-minute>{}</per-minute></metronome></direction-type>{d}<sound tempo=\"{}\"/></direction>", *bpm as i64, *bpm as i64));
                            if !texto.is_empty() {
                                l(3, format!("<direction><direction-type><words default-y=\"45\" font-weight=\"bold\">{}</words></direction-type>{d}</direction>", esc(texto)));
                            }
                        }
                        Elemento::Texto { offset, texto } => {
                            l(3, format!("<direction><direction-type><words>{}</words></direction-type>{}</direction>", esc(texto), desfase(*offset, cursor)));
                        }
                        Elemento::Cifrado { offset, paso, alter, tipo } => {
                            let a = if *alter != 0 { format!("<root-alter>{alter}</root-alter>") } else { String::new() };
                            l(3, format!("<harmony><root><root-step>{paso}</root-step>{a}</root><kind>{tipo}</kind>{}</harmony>", desfase(*offset, cursor)));
                        }
                        Elemento::Silencio { dur, tipo, puntos, compas_entero, .. } => {
                            l(3, "<note>".into());
                            l(4, if *compas_entero { "<rest measure=\"yes\"/>".into() } else { "<rest/>".into() });
                            l(4, format!("<duration>{}</duration>", div(*dur)));
                            if let Some(t) = tipo {
                                l(4, format!("<type>{t}</type>"));
                            }
                            for _ in 0..*puntos {
                                l(4, "<dot/>".into());
                            }
                            l(3, "</note>".into());
                            cursor += dur;
                        }
                        Elemento::Nota { dur, tonos, tipo, puntos, versos, .. } => {
                            for (j, t) in tonos.iter().enumerate() {
                                l(3, format!("<note dynamics=\"{:.2}\">", f64::from(t.velocidad) * 100.0 / 90.0));
                                if j > 0 {
                                    l(4, "<chord/>".into());
                                }
                                let alter = t.alter.map_or(String::new(), |a| format!("<alter>{a}</alter>"));
                                l(4, format!("<pitch><step>{}</step>{alter}<octave>{}</octave></pitch>", t.paso, t.octava));
                                l(4, format!("<duration>{}</duration>", div(*dur)));
                                if t.lig_fin {
                                    l(4, "<tie type=\"stop\"/>".into());
                                }
                                if t.lig_ini {
                                    l(4, "<tie type=\"start\"/>".into());
                                }
                                l(4, format!("<type>{tipo}</type>"));
                                for _ in 0..*puntos {
                                    l(4, "<dot/>".into());
                                }
                                if let Some(m) = t.mostrar {
                                    l(4, format!("<accidental>{}</accidental>", match m { 1 => "sharp", -1 => "flat", _ => "natural" }));
                                }
                                if t.lig_ini || t.lig_fin {
                                    l(4, "<notations>".into());
                                    if t.lig_fin {
                                        l(5, "<tied type=\"stop\"/>".into());
                                    }
                                    if t.lig_ini {
                                        l(5, "<tied type=\"start\"/>".into());
                                    }
                                    l(4, "</notations>".into());
                                }
                                if j == 0 {
                                    for v in versos {
                                        let color = v.color.as_ref().map_or(String::new(), |c| format!(" color=\"{c}\""));
                                        l(4, format!("<lyric{color} name=\"{}\" number=\"{}\"><syllabic>{}</syllabic><text>{}</text></lyric>", esc(&v.nombre), v.numero, v.silabico, esc(&v.texto)));
                                    }
                                }
                                l(3, "</note>".into());
                            }
                            cursor += dur;
                        }
                    }
                }
                if c.barra_final {
                    l(3, "<barline location=\"right\"><bar-style>light-heavy</bar-style></barline>".into());
                }
                l(2, "</measure>".into());
            }
            l(1, "</part>".into());
        }
        l(0, "</score-partwise>".into());
        x
    }
}

fn fecha() -> String {
    chrono::Local::now().format("%Y-%m-%d").to_string()
}

// ============================ lectura ============================

#[derive(Default, Debug)]
struct Nodo {
    n: String,
    a: Vec<(String, String)>,
    t: String,
    h: Vec<Nodo>,
}

impl Nodo {
    fn hijo(&self, n: &str) -> Option<&Nodo> {
        self.h.iter().find(|x| x.n == n)
    }
    fn hijos<'a>(&'a self, n: &'a str) -> impl Iterator<Item = &'a Nodo> {
        self.h.iter().filter(move |x| x.n == n)
    }
    fn texto(&self, n: &str) -> Option<&str> {
        self.hijo(n).map(|x| x.t.trim())
    }
    fn attr(&self, k: &str) -> Option<&str> {
        self.a.iter().find(|a| a.0 == k).map(|a| a.1.as_str())
    }
    fn num(&self, n: &str) -> Option<f64> {
        self.texto(n)?.parse().ok()
    }
}

fn nodo_de(e: &quick_xml::events::BytesStart) -> Resultado<Nodo> {
    let mut nodo = Nodo { n: String::from_utf8_lossy(e.local_name().as_ref()).into_owned(), ..Default::default() };
    for a in e.attributes() {
        let a = a?;
        nodo.a.push((String::from_utf8_lossy(a.key.local_name().as_ref()).into_owned(), a.normalized_value(quick_xml::XmlVersion::Implicit1_0)?.into_owned()));
    }
    Ok(nodo)
}

fn dom(texto: &str) -> Resultado<Nodo> {
    let mut r = Reader::from_str(texto);
    let mut pila: Vec<Nodo> = vec![Nodo::default()];
    loop {
        match r.read_event()? {
            Event::Start(e) => pila.push(nodo_de(&e)?),
            Event::Empty(e) => {
                let n = nodo_de(&e)?;
                pila.last_mut().unwrap().h.push(n);
            }
            Event::End(_) => {
                let n = pila.pop().ok_or("XML mal formado")?;
                pila.last_mut().ok_or("XML mal formado")?.h.push(n);
            }
            Event::Text(t) => pila.last_mut().unwrap().t.push_str(&t.decode()?),
            Event::CData(t) => pila.last_mut().unwrap().t.push_str(&t.decode()?),
            Event::GeneralRef(g) => {
                let nombre = g.decode()?;
                let c = match nombre.as_ref() {
                    "amp" => '&',
                    "lt" => '<',
                    "gt" => '>',
                    "quot" => '"',
                    "apos" => '\'',
                    _ => g.resolve_char_ref()?.unwrap_or(' '),
                };
                pila.last_mut().unwrap().t.push(c);
            }
            Event::Eof => break,
            _ => {}
        }
    }
    let raiz = pila.pop().ok_or("XML vacío")?;
    raiz.h.into_iter().next().ok_or_else(|| "XML vacío".into())
}

const PASOS: [i64; 7] = [0, 2, 4, 5, 7, 9, 11];

fn midi_de(paso: char, alter: i64, octava: i64) -> i64 {
    (octava + 1) * 12 + PASOS[(paso as u8 - b'A' + 5) as usize % 7] + alter
}

fn texto_xml(bytes: &[u8]) -> Resultado<String> {
    if bytes.starts_with(b"PK") {
        let mut z = zip::ZipArchive::new(std::io::Cursor::new(bytes))?;
        let mut contenedor = String::new();
        let principal = match z.by_name("META-INF/container.xml") {
            Ok(mut f) => {
                std::io::Read::read_to_string(&mut f, &mut contenedor)?;
                dom(&contenedor).ok().and_then(|d| {
                    fn buscar(n: &Nodo) -> Option<String> {
                        if n.n == "rootfile" { return n.attr("full-path").map(String::from); }
                        n.h.iter().find_map(buscar)
                    }
                    buscar(&d)
                })
            }
            Err(_) => None,
        };
        let nombre = principal
            .or_else(|| z.file_names().flatten().find(|n| !n.starts_with("META-INF") && (n.ends_with(".xml") || n.ends_with(".musicxml"))).map(|n| n.into_owned()))
            .ok_or("el .mxl no contiene ninguna partitura")?;
        let mut s = String::new();
        std::io::Read::read_to_string(&mut z.by_name(&nombre)?, &mut s)?;
        return Ok(s);
    }
    Ok(String::from_utf8_lossy(bytes.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(bytes)).into_owned())
}

/// Unidad de la marca de metrónomo en negras.
fn negras_de(unidad: &str) -> f64 {
    match unidad {
        "whole" => 4.0,
        "half" => 2.0,
        "eighth" => 0.5,
        "16th" => 0.25,
        "32nd" => 0.125,
        _ => 1.0,
    }
}

/// Lee un .musicxml o un .mxl.
pub fn leer(bytes: &[u8]) -> Resultado<Partitura> {
    let raiz = dom(&texto_xml(bytes)?)?;
    if raiz.n != "score-partwise" {
        return Err("solo se leen MusicXML «partwise»".into());
    }
    let titulo = raiz.hijo("work").and_then(|w| w.texto("work-title")).or_else(|| raiz.texto("movement-title")).unwrap_or("").to_string();
    let compositor = raiz
        .hijo("identification")
        .and_then(|i| i.hijos("creator").find(|c| c.attr("type") == Some("composer")))
        .map_or(String::new(), |c| c.t.trim().to_string());
    let mut partes = vec![];
    let lista: Vec<&Nodo> = raiz.hijo("part-list").map(|l| l.hijos("score-part").collect()).unwrap_or_default();
    for (i, parte) in raiz.hijos("part").enumerate() {
        let info = lista.iter().find(|s| s.attr("id") == parte.attr("id")).or(lista.get(i));
        let nombre = info.and_then(|s| s.texto("part-name")).unwrap_or("").to_string();
        let instrumentos = info.map_or(vec![], |s| s.hijos("score-instrument").filter_map(|x| x.texto("instrument-name")).map(String::from).collect());
        partes.push(leer_parte(parte, nombre, instrumentos)?);
    }
    Ok(Partitura { titulo, compositor, partes })
}

fn leer_parte(parte: &Nodo, nombre: String, instrumentos: Vec<String>) -> Resultado<Parte> {
    let mut salida = Parte { nombre, instrumentos, clave: clave_de("sol"), armadura: 0, compas: (4, 4), compases: vec![] };
    let (mut divisiones, mut barra, mut inicio) = (1.0, 4.0, 0.0);
    let (mut vista_armadura, mut vista_clave, mut vista_compas) = (false, false, false);
    for m in parte.hijos("measure") {
        let implicito = m.attr("implicit") == Some("yes");
        let mut c = Compas {
            numero: m.attr("number").and_then(|n| n.trim_start_matches(|c: char| !c.is_ascii_digit()).parse().ok()).unwrap_or(salida.compases.len() as u32 + 1),
            inicio,
            duracion: 0.0,
            implicito,
            elementos: vec![],
            barra_final: false,
        };
        let (mut cursor, mut maximo) = (0.0f64, 0.0f64);
        let mut ultima: Option<usize> = None;
        for e in &m.h {
            match e.n.as_str() {
                "attributes" => {
                    if let Some(d) = e.num("divisions") {
                        divisiones = d.max(1.0);
                    }
                    if let (Some(f), false) = (e.hijo("key").and_then(|k| k.num("fifths")), vista_armadura) {
                        salida.armadura = f as i32;
                        vista_armadura = true;
                    }
                    if let Some(t) = e.hijo("time")
                        && let (Some(b), Some(t2)) = (t.texto("beats").and_then(|b| b.split('+').next().and_then(|b| b.parse::<u8>().ok())), t.num("beat-type"))
                    {
                        barra = t.texto("beats").unwrap_or("").split('+').filter_map(|b| b.parse::<f64>().ok()).sum::<f64>() * 4.0 / t2;
                        if !vista_compas {
                            salida.compas = (b, t2 as u8);
                            vista_compas = true;
                        }
                    }
                    if let (Some(cl), false) = (e.hijo("clef"), vista_clave) {
                        let signo = cl.texto("sign").and_then(|s| s.chars().next()).unwrap_or('G');
                        salida.clave = Clave { signo, linea: cl.num("line").unwrap_or(2.0) as u8, octava: cl.num("clef-octave-change").unwrap_or(0.0) as i8 };
                        vista_clave = true;
                    }
                }
                "note" => {
                    if e.hijo("grace").is_some() {
                        continue;
                    }
                    let dur = e.num("duration").unwrap_or(0.0) / divisiones;
                    let acorde = e.hijo("chord").is_some();
                    let tipo = e.texto("type").map(String::from);
                    let puntos = e.hijos("dot").count() as u8;
                    if e.hijo("rest").is_some() {
                        let entero = e.hijo("rest").and_then(|r| r.attr("measure")) == Some("yes");
                        c.elementos.push(Elemento::Silencio { offset: cursor, dur, tipo, puntos, compas_entero: entero });
                        ultima = None;
                    } else if let Some(pit) = e.hijo("pitch") {
                        let paso = pit.texto("step").and_then(|s| s.chars().next()).unwrap_or('C');
                        let alter = pit.num("alter");
                        let octava = pit.num("octave").unwrap_or(4.0) as i64;
                        let tiene = |t: &str| e.hijos("tie").any(|x| x.attr("type") == Some(t)) || e.hijo("notations").is_some_and(|n| n.hijos("tied").any(|x| x.attr("type") == Some(t)));
                        let tono = Tono {
                            midi: midi_de(paso, alter.unwrap_or(0.0).round() as i64, octava),
                            paso,
                            alter: alter.map(|a| a.round() as i8),
                            octava,
                            velocidad: e.attr("dynamics").and_then(|d| d.parse::<f64>().ok()).map_or(90, |d| (d * 0.9).round().clamp(1.0, 127.0) as u8),
                            lig_ini: tiene("start"),
                            lig_fin: tiene("stop"),
                            mostrar: e.texto("accidental").map(|a| match a { "sharp" => 1, "flat" => -1, _ => 0 }),
                        };
                        match (acorde, ultima) {
                            (true, Some(k)) => {
                                if let Elemento::Nota { tonos, .. } = &mut c.elementos[k] {
                                    tonos.push(tono);
                                }
                            }
                            _ => {
                                let versos = e
                                    .hijos("lyric")
                                    .map(|l| Verso {
                                        numero: l.attr("number").and_then(|n| n.parse().ok()).unwrap_or(1),
                                        nombre: l.attr("name").or(l.attr("number")).unwrap_or("1").to_string(),
                                        silabico: l.texto("syllabic").unwrap_or("single").to_string(),
                                        texto: l.hijos("text").map(|t| t.t.as_str()).collect::<String>(),
                                        color: l.attr("color").map(String::from),
                                    })
                                    .collect();
                                c.elementos.push(Elemento::Nota { offset: cursor, dur, tonos: vec![tono], tipo: tipo.unwrap_or_default(), puntos, versos });
                                ultima = Some(c.elementos.len() - 1);
                            }
                        }
                    }
                    if !acorde {
                        cursor += dur;
                        maximo = maximo.max(cursor);
                    }
                }
                "backup" => cursor -= e.num("duration").unwrap_or(0.0) / divisiones,
                "forward" => {
                    cursor += e.num("duration").unwrap_or(0.0) / divisiones;
                    maximo = maximo.max(cursor);
                }
                "direction" | "harmony" => {
                    let offset = cursor + e.num("offset").unwrap_or(0.0) / divisiones;
                    if e.n == "harmony" {
                        if let Some(r) = e.hijo("root") {
                            c.elementos.push(Elemento::Cifrado {
                                offset,
                                paso: r.texto("root-step").and_then(|s| s.chars().next()).unwrap_or('C'),
                                alter: r.num("root-alter").unwrap_or(0.0) as i8,
                                tipo: e.texto("kind").unwrap_or("major").to_string(),
                            });
                        }
                    } else {
                        let mut con_metronomo = false;
                        for dt in e.hijos("direction-type") {
                            if let Some(mt) = dt.hijo("metronome") {
                                let unidad = negras_de(mt.texto("beat-unit").unwrap_or("quarter")) * if mt.hijo("beat-unit-dot").is_some() { 1.5 } else { 1.0 };
                                if let Some(pm) = mt.num("per-minute") {
                                    c.elementos.push(Elemento::Tempo { offset, bpm: pm * unidad, texto: String::new() });
                                    con_metronomo = true;
                                }
                            }
                            for w in dt.hijos("words") {
                                let t = w.t.trim();
                                if !t.is_empty() {
                                    c.elementos.push(Elemento::Texto { offset, texto: t.to_string() });
                                }
                            }
                        }
                        if !con_metronomo && let Some(t) = e.hijo("sound").and_then(|s| s.attr("tempo")).and_then(|t| t.parse::<f64>().ok()) {
                            c.elementos.push(Elemento::Tempo { offset, bpm: t, texto: String::new() });
                        }
                    }
                }
                "barline" if e.hijo("bar-style").map(|b| b.t.trim()) == Some("light-heavy") && e.attr("location") != Some("left") => {
                    c.barra_final = true;
                }
                _ => {}
            }
        }
        c.duracion = if implicito { maximo } else { maximo.max(barra) };
        inicio += c.duracion;
        salida.compases.push(c);
    }
    Ok(salida)
}

// ============================ importar ============================

/// Lo que `notas.py::importar` saca de una partitura, y algo más para el Lector.
#[derive(Clone, Debug, Default)]
pub struct Importado {
    /// [inicio s, fin s, tono, intensidad 0,7] con el primer tempo para todo (como Python).
    pub notas: Vec<Nota>,
    pub bpm: i64,
    /// Sílaba de cada nota («be-» si la palabra sigue), vacía si no hay.
    pub letra: Vec<String>,
    pub piano: bool,
    /// Armadura en quintas, si el archivo la trae.
    pub armadura: Option<i32>,
    /// Compás (pulsos, figura).
    pub compas: Option<(u8, u8)>,
    /// Cambios de tempo: (negras desde el principio, bpm de la negra).
    pub tempos: Vec<(f64, f64)>,
}

pub fn importar_bytes(bytes: &[u8]) -> Resultado<Importado> {
    let s = leer(bytes)?;
    // (inicio, parte, orden, nota): music21 las recorre ordenadas por inicio
    let mut todas: Vec<(f64, usize, usize, &Elemento)> = vec![];
    let mut tempos: Vec<(f64, f64)> = vec![];
    for (i, parte) in s.partes.iter().enumerate() {
        for c in &parte.compases {
            for (k, e) in c.elementos.iter().enumerate() {
                match e {
                    Elemento::Nota { offset, .. } => todas.push((c.inicio + offset, i, k, e)),
                    Elemento::Tempo { offset, bpm, .. } if *bpm > 0.0 => tempos.push((c.inicio + offset, *bpm)),
                    _ => {}
                }
            }
        }
    }
    todas.sort_by(|a, b| a.0.total_cmp(&b.0));
    let primer = s.partes.iter().flat_map(|p| p.compases.iter()).flat_map(|c| c.elementos.iter()).find_map(|e| match e {
        Elemento::Tempo { bpm, .. } if *bpm > 0.0 => Some(*bpm),
        _ => None,
    });
    let bpm = primer.map_or(120, |b| redondear(b) as i64);
    let por = |q: f64| q * 60.0 / bpm as f64;
    let mut filas: Vec<(Nota, String)> = vec![];
    let mut abiertas: BTreeMap<i64, usize> = BTreeMap::new();
    for (q0, _, _, e) in todas {
        let Elemento::Nota { dur, tonos, versos, .. } = e else { continue };
        let (ini, fin) = (por(q0), por(q0) + por(*dur));
        let liga_fin = tonos.iter().find(|t| t.lig_ini || t.lig_fin).is_some_and(|t| t.lig_fin);
        for (k, t) in tonos.iter().enumerate() {
            if liga_fin && let Some(&i) = abiertas.get(&t.midi) {
                filas[i].0[1] = crate::compat::redondear_n(fin, 4);
                continue;
            }
            let cantado = versos
                .iter()
                .find(|v| v.nombre != NOMBRES_ID)
                .map(|v| format!("{}{}", v.texto, if v.silabico == "begin" || v.silabico == "middle" { "-" } else { "" }))
                .unwrap_or_default();
            filas.push((
                [crate::compat::redondear_n(ini, 4), crate::compat::redondear_n(fin, 4), t.midi as f64, 0.7],
                if k == 0 { cantado } else { String::new() },
            ));
            abiertas.insert(t.midi, filas.len() - 1);
        }
    }
    let mut orden: Vec<usize> = (0..filas.len()).collect();
    orden.sort_by(|&a, &b| {
        let (x, y) = (&filas[a].0, &filas[b].0);
        x[0].total_cmp(&y[0]).then(x[1].total_cmp(&y[1])).then(x[2].total_cmp(&y[2]))
    });
    let piano = s.partes.iter().any(|p| p.instrumentos.iter().chain([&p.nombre]).any(|n| n.to_lowercase().contains("piano")));
    Ok(Importado {
        notas: orden.iter().map(|&i| filas[i].0).collect(),
        letra: orden.iter().map(|&i| filas[i].1.clone()).collect(),
        bpm,
        piano,
        armadura: s.partes.first().map(|p| p.armadura),
        compas: s.partes.first().map(|p| p.compas),
        tempos,
    })
}

/// Importa un .musicxml, .mxl, .mid o .midi.
pub fn importar(ruta: impl AsRef<Path>) -> Resultado<Importado> {
    let ruta = ruta.as_ref();
    let bytes = std::fs::read(ruta)?;
    let ext = ruta.extension().and_then(|e| e.to_str()).unwrap_or("").to_lowercase();
    if ext == "mid" || ext == "midi" {
        let m = crate::midi::leer(&bytes)?;
        let (notas, bpm, letra, piano) = crate::midi::importar(&bytes)?;
        let negra = f64::from(m.resolucion.max(1));
        return Ok(Importado {
            notas,
            bpm,
            letra,
            piano,
            armadura: m.armadura.map(i32::from),
            compas: m.compas,
            tempos: m.tempos.iter().map(|t| (t.0 as f64 / negra, t.1)).collect(),
        });
    }
    importar_bytes(&bytes)
}
