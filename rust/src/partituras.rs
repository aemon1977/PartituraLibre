//! Utilidades de notas para la revisión de partituras (partituras.py), sin audio ni modelos.
//!
//! Una nota es `[inicio s, fin s, tono MIDI, intensidad]` (el tono va como f64, como lo lee JSON). Los índices y los
//! números enteros de Python (`//`, `%`, `round`) se traducen con `compat` para no cambiar nunca de resultado.
use std::cmp::Ordering;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::f64::consts::PI;
use std::path::Path;

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::compat::{clave, div_entera, modulo, orden_de_set, palabras, recortar, redondear, redondear_n};
use crate::silabas::silabas;

pub type Nota = [f64; 4];
/// [inicio, fin, texto] de una palabra reconocida.
pub type Palabra = (f64, f64, String);
/// [segundo, raíz 0–11, "" mayor | "m" menor]
pub type Acorde = (f64, i64, String);
/// [a, b, n, distintos]: los n compases desde el b suenan como los n desde el a.
pub type Repeticion = (usize, usize, usize, Vec<usize>);
pub type Resultado<T> = Result<T, Box<dyn std::error::Error>>;

pub const NOMBRES: [&str; 12] = ["Do", "Do♯", "Re", "Re♯", "Mi", "Fa", "Fa♯", "Sol", "Sol♯", "La", "La♯", "Si"];
pub const AUDIO: &str = "*.wav *.mp3 *.flac *.ogg";
pub const PARTITURAS: &str = "*.musicxml *.mxl *.xml *.mid *.midi";
pub const AVISO_BREVE: &str =
    "Detección automática y aproximada: va mejor con una melodía o un instrumento solo. Revisa siempre el resultado.";
pub const LIMITACIONES: &str = "La detección es automática y aproximada: funciona mejor con una melodía o un instrumento \
aislado. Con varios instrumentos, acordes densos o batería aparecerán notas falsas o faltarán \
notas. Revisa el resultado en la tabla o en MuseScore antes de darlo por bueno.";

pub const UNION_S: f64 = 0.06; // dos inicios más cercanos que esto son la misma nota
pub const ARMONICOS: [i64; 5] = [12, 19, 24, 28, 31]; // semitonos sobre la fundamental de los armónicos 2.º a 6.º

fn cmp(a: f64, b: f64) -> Ordering {
    a.partial_cmp(&b).unwrap_or(Ordering::Equal)
}

/// Un tempo: [segundo, pulsos/min, indicación]. La indicación `None` es un ajuste fino de quien toca (no es un
/// cambio de tempo); en JSON también se admite la forma corta [segundo, bpm].
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(from = "TempoCrudo", into = "(f64, f64, Option<String>)")]
pub struct Tempo {
    pub segundo: f64,
    pub bpm: f64,
    pub texto: Option<String>,
}

#[derive(Deserialize)]
#[serde(untagged)]
enum TempoCrudo {
    Tres(f64, f64, Option<String>),
    Dos(f64, f64),
}

impl From<TempoCrudo> for Tempo {
    fn from(c: TempoCrudo) -> Self {
        match c {
            TempoCrudo::Tres(segundo, bpm, texto) => Tempo { segundo, bpm, texto },
            TempoCrudo::Dos(segundo, bpm) => Tempo { segundo, bpm, texto: Some(String::new()) },
        }
    }
}

impl From<Tempo> for (f64, f64, Option<String>) {
    fn from(t: Tempo) -> Self {
        (t.segundo, t.bpm, t.texto)
    }
}

impl Tempo {
    pub fn new(segundo: f64, bpm: f64, texto: &str) -> Self {
        Tempo { segundo, bpm, texto: Some(texto.to_string()) }
    }
}

// ============================ trozos de audio y melodía ============================

/// Añade a `hechas` las notas de un trozo de audio sin duplicar ni partir ninguna.
///
/// El trozo empieza en `a0` (con audio de contexto antes de `c0` y después de `c1`). Solo se aceptan notas que
/// empiezan en el núcleo [c0, c1); las que ya sonaban antes sirven para alargar la nota que venía del trozo anterior.
/// `ultima` recuerda la última nota aceptada de cada tono (su índice en `hechas`).
pub fn integrar(hechas: &mut Vec<Nota>, ultima: &mut HashMap<i64, usize>, nuevas: &[Nota], a0: f64, c0: f64, c1: f64) {
    let mut orden = nuevas.to_vec();
    orden.sort_by(|a, b| a.partial_cmp(b).unwrap_or(Ordering::Equal));
    for n in orden {
        let tono = n[2] as i64;
        if let Some(&p) = ultima.get(&tono) {
            let (p0, p1) = (hechas[p][0], hechas[p][1]);
            if (p0 - n[0]).abs() <= UNION_S {
                // la misma nota vista en dos trozos
                hechas[p][1] = p1.max(n[1]);
                hechas[p][3] = hechas[p][3].max(n[3]);
                continue;
            }
            if a0 > 0.0 && n[0] <= a0 + UNION_S && p0 < n[0] && p1 >= n[0] - UNION_S {
                hechas[p][1] = p1.max(n[1]); // ya sonaba al empezar este trozo: se alarga
                continue;
            }
        }
        if c0 <= n[0] && n[0] < c1 {
            // empieza dentro del núcleo: nota nueva
            hechas.push(n);
            ultima.insert(tono, hechas.len() - 1);
        }
    }
}

pub const CORTE_S: f64 = 0.09; // una nota cantada más corta que esto es un resto de la detección, no una nota
pub const LEGATO_S: f64 = 0.2; // hueco entre dos notas cantadas por debajo del cual se unen (no se escribe silencio)

/// Reduce lo detectado en una voz aislada a UNA línea melódica, como se canta: sin notas a la vez.
/// - Cuando dos notas se pisan, gana la más intensa (la otra suele ser un armónico o un eco).
/// - Si la que gana empieza después, la anterior se acorta hasta ese punto en vez de borrarse.
/// - Los trozos de la misma nota separados por un respiro mínimo (vibrato, consonantes) se unen.
/// - Se descartan los restos más cortos que CORTE_S, y los huecos menores que LEGATO_S se cierran.
pub fn melodia(notas: &[Nota]) -> Vec<Nota> {
    let mut orden = notas.to_vec();
    orden.sort_by(|a, b| cmp(a[0], b[0]).then(cmp(-a[3], -b[3])));
    let mut linea: Vec<Nota> = vec![];
    for n in orden {
        if let Some(p) = linea.last_mut()
            && n[0] < p[1] - 1e-6
        {
            // se pisa con la anterior
            if n[3] <= p[3] {
                continue; // la anterior es más fuerte: esta sobra
            }
            if n[0] - p[0] >= CORTE_S {
                p[1] = n[0]; // la anterior se queda con su principio
            } else {
                linea.pop();
            }
        }
        if let Some(p) = linea.last_mut()
            && p[2] == n[2]
            && n[0] - p[1] <= UNION_S + 0.04
        {
            p[1] = p[1].max(n[1]);
            p[3] = p[3].max(n[3]);
            continue;
        }
        linea.push(n);
    }
    legato(&linea)
}

/// Quita los restos más cortos que CORTE_S de una línea melódica y cierra los huecos menores que LEGATO_S. No une
/// las notas seguidas del mismo tono: GAME las separa donde cambia la sílaba.
pub fn legato(linea: &[Nota]) -> Vec<Nota> {
    let mut linea: Vec<Nota> = linea.iter().filter(|n| n[1] - n[0] >= CORTE_S).copied().collect();
    for i in 1..linea.len() {
        // un respiro corto al cantar no es un silencio escrito: legato
        let hueco = linea[i][0] - linea[i - 1][1];
        if 0.0 < hueco && hueco <= LEGATO_S {
            linea[i - 1][1] = linea[i][0];
        }
    }
    linea
}

// Canciones: donde nadie canta se escribe la línea más aguda de los instrumentos (una introducción, un solo…), y se
// guarda en qué trozos es instrumental ([[segundo inicial, segundo final], …]) para no ponerles letra.
pub const SIN_VOZ_S: f64 = 4.0; // hueco sin voz a partir del cual se escriben los instrumentos (menos es un respiro)
pub const REGISTRO: f64 = 7.0; // semitonos por debajo de la línea aguda de alrededor en los que una nota aún es de ella

/// Huecos [(inicio, fin), …] de al menos SIN_VOZ_S entre las notas cantadas, también al principio y al final.
pub fn sin_voz(notas: &[Nota], hasta: f64) -> Vec<(f64, f64)> {
    let mut pares: Vec<[f64; 2]> = notas.iter().map(|n| [n[0], n[1]]).collect();
    pares.sort_by(|a, b| a.partial_cmp(b).unwrap_or(Ordering::Equal));
    pares.push([hasta, hasta]);
    let (mut salida, mut t) = (vec![], 0.0f64);
    for [a, b] in pares {
        if a - t >= SIN_VOZ_S {
            salida.push((t, a));
        }
        t = t.max(b);
    }
    salida
}

/// La melodía de varios instrumentos a la vez, aproximada: la línea más aguda. Se quitan los armónicos de otra
/// nota (parecen la más aguda), las que suenan casi siempre debajo de otra y las sueltas muy por debajo de la línea
/// (el acompañamiento, cuando ella calla).
pub fn linea_aguda(notas: &[Nota]) -> Vec<Nota> {
    let juntas = |n: &Nota, o: &Nota| (n[1].min(o[1]) - n[0].max(o[0])).max(0.0) / (n[1] - n[0]).max(1e-6);
    let mut notas: Vec<Nota> = notas
        .iter()
        .filter(|n| {
            !notas.iter().any(|o| ARMONICOS.contains(&((n[2] - o[2]) as i64)) && (n[2] - o[2]).fract() == 0.0 && n[3] < 0.75 * o[3] && juntas(n, o) >= 0.8)
        })
        .copied()
        .collect();
    notas.sort_by(|a, b| cmp(a[0], b[0]).then(cmp(-a[2], -b[2])));
    let mut agudas: Vec<Nota> = vec![];
    for n in &notas {
        let tapada: f64 = notas
            .iter()
            .filter(|o| o[2] > n[2] && o[0] < n[1] && o[1] > n[0] && o[3] >= 0.6 * n[3])
            .fold(0.0, |s, o| s + (n[1].min(o[1]) - n[0].max(o[0])));
        if tapada < 0.5 * (n[1] - n[0]) {
            agudas.push(*n);
        }
    }
    let mut linea: Vec<Nota> = vec![];
    for n in &agudas {
        let mut cerca: Vec<f64> = agudas.iter().filter(|o| (o[0] - n[0]).abs() < 4.0).map(|o| o[2]).collect();
        cerca.sort_by(|a, b| cmp(*a, *b));
        if n[2] < cerca[cerca.len() / 2] - REGISTRO {
            continue;
        }
        if let Some(ult) = linea.last_mut()
            && n[0] < ult[1]
        {
            if n[0] - ult[0] < CORTE_S {
                // casi a la vez: se queda la más aguda
                if n[2] > ult[2] {
                    *ult = *n;
                }
                continue;
            }
            ult[1] = n[0];
        }
        linea.push(*n);
    }
    legato(&linea)
}

pub fn es_instrumental(t: f64, tramos: &[[f64; 2]]) -> bool {
    tramos.iter().any(|[a, b]| a - 0.01 <= t && t < *b)
}

/// [(segundo, «Instrumental» o «Voz»), …]: dónde empieza cada trozo instrumental y dónde vuelve la voz.
pub fn rotulos(notas: &[Nota], tramos: &[[f64; 2]]) -> Vec<(f64, &'static str)> {
    let mut orden = tramos.to_vec();
    orden.sort_by(|a, b| a.partial_cmp(b).unwrap_or(Ordering::Equal));
    let mut salida = vec![];
    for [a, b] in orden {
        salida.push((a, "Instrumental"));
        let vuelve = notas
            .iter()
            .filter(|n| n[0] >= b - 0.01 && !es_instrumental(n[0], tramos))
            .map(|n| n[0])
            .reduce(f64::min);
        if let Some(vuelve) = vuelve
            && !tramos.iter().any(|[c, _]| b <= *c && *c < vuelve)
        {
            salida.push((vuelve, "Voz"));
        }
    }
    salida
}

/// Las notas de la voz: de ellas salen la tonalidad y la clave (un acompañamiento que insiste en dos o tres notas
/// las cambiaría). Si no hay ninguna, todas.
pub fn cantadas(notas: &[Nota], tramos: &[[f64; 2]]) -> Vec<Nota> {
    let voz: Vec<Nota> = notas.iter().filter(|n| !es_instrumental(n[0], tramos)).copied().collect();
    if voz.is_empty() { notas.to_vec() } else { voz }
}

// ============================ letra ============================

pub const SALTO_S: f64 = 0.7; // una palabra puede tomar notas libres que empiecen hasta esto después de su final
pub const DURACION_MAX_S: f64 = 2.0; // con el canto el reconocedor adelanta el principio de las palabras: se recorta a esto
pub const LEJOS_S: f64 = 1.0; // una palabra a más de esto de cualquier nota no se canta: se queda fuera de la partitura

/// Sílabas de un texto, en orden: «no beberé» -> ["no", "be-", "be-", "ré"]. Una palabra que ya trae
/// guiones («be-be-ré») se divide por ahí: así quien escribe la letra manda sobre el silabeo automático.
pub fn unidades(texto: &str) -> Vec<String> {
    let mut salida = vec![];
    for palabra in palabras(texto) {
        let partes: Vec<String> = if palabra.trim_matches('-').contains('-') {
            palabra.split('-').filter(|p| !p.is_empty()).map(String::from).collect()
        } else {
            silabas(palabra)
        };
        let n = partes.len();
        salida.extend(partes.into_iter().enumerate().map(|(k, p)| if k + 1 < n { p + "-" } else { p }));
    }
    salida
}

/// Une sílabas: las que acaban en guion se pegan a la siguiente, las demás llevan un espacio detrás.
fn unir(unidades: &[String]) -> String {
    unidades.iter().map(|u| u.strip_suffix('-').map_or_else(|| format!("{u} "), String::from)).collect()
}

/// Lo contrario: ["be-", "ré", "sí"] -> «beré sí».
pub fn juntar(unidades: &[String]) -> String {
    recortar(&unir(unidades)).to_string()
}

/// Letra de una canción sobre su melodía: (notas, letra) con UNA SÍLABA por nota.
/// LA PARTITURA MANDA: las notas no se dividen, ni se crean, ni se quitan; la letra se adapta a ellas.
/// - Las notas de una palabra son las libres que suenan mientras se canta (con el canto el reconocedor
///   adelanta el principio de las palabras: se considera como mucho DURACION_MAX_S).
/// - Si faltan notas se toman las libres que siguen, antes de la palabra siguiente; si aún faltan, las
///   sílabas que sobran se escriben juntas en la última nota de la palabra.
/// - Notas de sobra en una palabra quedan sin texto (melisma). La letra nunca retrocede.
/// - Una palabra sin ninguna nota cerca se añade a la sílaba anterior, para no perder texto.
pub fn letra_cantada(notas: &[Nota], palabras_: &[Palabra]) -> (Vec<Nota>, Vec<String>) {
    let mut notas = notas.to_vec();
    notas.sort_by(|a, b| a.partial_cmp(b).unwrap_or(Ordering::Equal));
    let mut letra = vec![String::new(); notas.len()];
    let mut siguiente_libre = 0usize;
    let mut palabras_: Vec<&Palabra> = palabras_.iter().filter(|p| !recortar(&p.2).is_empty()).collect();
    palabras_.sort_by(|a, b| cmp(a.0, b.0).then(cmp(a.1, b.1)).then_with(|| a.2.cmp(&b.2)));
    for (k, (ini, fin, texto)) in palabras_.iter().map(|p| (p.0, p.1, &p.2)).enumerate() {
        let a = ini.max(fin - DURACION_MAX_S);
        let b = fin.max(a + 0.05);
        let proxima = palabras_.get(k + 1).map_or(f64::INFINITY, |p| p.0);
        let libres = siguiente_libre..notas.len();
        let suena = |i: usize| {
            a - 0.05 <= notas[i][0] && notas[i][0] < b
                || notas[i][1].min(b) - notas[i][0].max(a) >= 0.5 * (notas[i][1] - notas[i][0])
        };
        let mut suyas: Vec<usize> = libres.clone().filter(|&i| suena(i)).collect();
        if suyas.is_empty() && siguiente_libre > 0 {
            let ocupada = siguiente_libre - 1; // la nota con la última sílaba puesta
            if notas[ocupada][0] - 0.05 <= a && a < notas[ocupada][1] {
                // se canta mientras sigue sonando esa nota (dos palabras sobre una nota larga): la comparten
                let nuevas = unidades(texto);
                letra[ocupada] = if letra[ocupada].ends_with('-') {
                    letra[ocupada].clone() + &juntar(&nuevas)
                } else {
                    juntar(&[vec![letra[ocupada].clone()], nuevas].concat())
                };
                continue;
            }
        }
        if suyas.is_empty() {
            let cerca = libres.filter(|&i| a - LEJOS_S <= notas[i][0] && notas[i][0] <= b + LEJOS_S);
            suyas = cerca.reduce(|m, i| if (notas[i][0] - a).abs() < (notas[m][0] - a).abs() { i } else { m }).into_iter().collect();
        }
        let silabas_ = unidades(texto);
        if suyas.is_empty() {
            // sin nota: junto a la sílaba anterior
            if let Some(previa) = (0..siguiente_libre).rev().find(|&i| !letra[i].is_empty()) {
                letra[previa] = if !letra[previa].ends_with('-') {
                    juntar(&[vec![letra[previa].clone()], silabas_].concat())
                } else {
                    letra[previa].clone() + &juntar(&silabas_)
                };
            }
            continue;
        }
        let mut j = suyas[suyas.len() - 1] + 1;
        while suyas.len() < silabas_.len() && j < notas.len() && notas[j][0] < proxima - 0.1 && notas[j][0] - b <= SALTO_S {
            suyas.push(j);
            j += 1;
        }
        for (n, &i) in suyas.iter().enumerate() {
            letra[i] = silabas_.get(n).cloned().unwrap_or_default();
        }
        let ultima = suyas[suyas.len() - 1];
        if silabas_.len() > suyas.len() {
            // no caben: lo que sobra, junto en la última
            letra[ultima] = unir(&silabas_[suyas.len() - 1..silabas_.len() - 1]) + &silabas_[silabas_.len() - 1];
        }
        siguiente_libre = ultima + 1;
    }
    (notas, letra)
}

/// Letra escrita a mano: una sílaba por nota a partir de la nota `desde`. Devuelve (sílabas por nota,
/// cuántas sobraron); las que no caben se escriben juntas en la última nota.
pub fn repartir_texto(texto: &str, n_notas: usize, desde: usize) -> (Vec<String>, usize) {
    let silabas_ = unidades(texto);
    let huecos = n_notas.saturating_sub(desde);
    if huecos == 0 {
        return (vec![], silabas_.len());
    }
    let mut asignadas: Vec<String> = silabas_.iter().take(huecos).cloned().collect();
    let sobran = silabas_.len().saturating_sub(huecos);
    if sobran > 0 {
        asignadas[huecos - 1] = unir(&silabas_[huecos - 1..silabas_.len() - 1]) + &silabas_[silabas_.len() - 1];
    }
    (asignadas, sobran)
}

/// Descarta notas «fantasma»: mucho más débiles que otra simultánea de la que son un armónico.
/// Es conservador (exige casi todo el solape y menos de la mitad de intensidad).
pub fn quitar_armonicos(notas: &[Nota]) -> Vec<Nota> {
    let mut por_tono: HashMap<i64, Vec<&Nota>> = HashMap::new();
    for n in notas {
        por_tono.entry(n[2] as i64).or_default().push(n);
    }
    let es_fantasma = |g: &Nota| {
        let dur = (g[1] - g[0]).max(1e-6);
        ARMONICOS.iter().any(|d| {
            por_tono
                .get(&(g[2] as i64 - d))
                .is_some_and(|fs| fs.iter().any(|f| f[3] > 2.0 * g[3] && f[1].min(g[1]) - f[0].max(g[0]) >= 0.8 * dur))
        })
    };
    notas.iter().filter(|n| !es_fantasma(n)).copied().collect()
}

/// Coloca cada palabra ([inicio, fin, texto]) en la nota que suena cuando empieza, o en la más
/// cercana. Devuelve una lista paralela a `notas` con el texto de cada una ("" si no lleva).
/// Si varias notas suenan a la vez, la palabra va a la más aguda (la melodía).
pub fn asignar_letra(notas: &[Nota], palabras_: &[Palabra]) -> Vec<String> {
    let mut letra = vec![String::new(); notas.len()];
    let mut orden: Vec<&Palabra> = palabras_.iter().collect();
    orden.sort_by(|a, b| cmp(a.0, b.0).then(cmp(a.1, b.1)).then_with(|| a.2.cmp(&b.2)));
    for (ini, _fin, texto) in orden {
        let distancia = |i: usize| {
            let n = &notas[i];
            if n[0] - UNION_S <= *ini && *ini <= n[1] { 0.0 } else { (ini - n[0]).abs().min((ini - n[1]).abs()) }
        };
        if notas.is_empty() || recortar(texto).is_empty() {
            continue;
        }
        let clave_de = |i: usize| (redondear_n(distancia(i), 3), -notas[i][2]);
        let i = (0..notas.len())
            .reduce(|m, i| {
                let (a, b) = (clave_de(i), clave_de(m));
                if cmp(a.0, b.0).then(cmp(a.1, b.1)) == Ordering::Less { i } else { m }
            })
            .unwrap_or(0);
        if distancia(i) <= LEJOS_S {
            letra[i] = recortar(&format!("{} {}", letra[i], recortar(texto))).to_string();
        }
    }
    letra
}

// ============================ claves, tonalidad y posición ============================

// Claves: nombre visible, grado diatónico de la línea inferior del pentagrama (Do0 = 0, un paso por
// nota natural) y posición de la línea a la que da nombre la clave (0 = línea inferior, 2 = segunda…).
pub const CLAVES: [(&str, &str, i64, i64); 5] = [
    ("sol", "Clave de Sol", 30, 2),                // línea inferior Mi4; el Sol4 está en la 2.ª línea
    ("sol8", "Clave de Sol 8ª baja (voz)", 23, 2), // suena una octava más grave: la de tenores y voces graves
    ("fa", "Clave de Fa (4.ª línea)", 18, 6),      // línea inferior Sol2; el Fa3 está en la 4.ª línea
    ("do3", "Clave de Do (3.ª línea)", 24, 4),     // línea inferior Fa3; el Do4 está en la 3.ª línea
    ("do4", "Clave de Do (4.ª línea)", 22, 6),     // línea inferior Re3; el Do4 está en la 4.ª línea
];

/// (nombre visible, grado de la línea inferior, línea de la clave). Pánico si la clave no existe (KeyError en Python).
pub fn datos_clave(clave: &str) -> (&'static str, i64, i64) {
    let c = CLAVES.iter().find(|c| c.0 == clave).unwrap_or_else(|| panic!("clave desconocida: {clave}"));
    (c.1, c.2, c.3)
}

/// Clave (Sol, Fa, Do en 3.ª o Do en 4.ª) que deja las notas dentro del pentagrama con menos líneas
/// adicionales. A igualdad se prefiere la más habitual: Sol, luego Fa, luego las de Do, que solo ganan
/// cuando ahorran claramente (instrumentos de registro medio, como la viola).
/// Con `voz` (una canción) se escribe como en los cancioneros: Sol, o Sol 8ª baja si la voz es grave.
pub fn clave_adecuada(notas: &[Nota], voz: bool) -> &'static str {
    if notas.is_empty() {
        return "sol";
    }
    let preferencia = |c: &str| match c {
        "sol" => 0.0,
        "sol8" | "fa" => 0.02,
        "do3" => 0.15,
        _ => 0.2,
    };
    let candidatas: &[&'static str] = if voz { &["sol", "sol8"] } else { &["sol", "fa", "do3", "do4"] };
    let valor = |c: &str| coste_clave(notas, c) + preferencia(c);
    candidatas.iter().copied().reduce(|m, c| if valor(c) < valor(m) { c } else { m }).unwrap()
}

/// Líneas adicionales de más (una sola es normal) por segundo de nota si todo se escribe en `clave`.
fn coste_clave(notas: &[Nota], clave: &str) -> f64 {
    let (mut total, mut duracion) = (0.0, 0.0);
    for n in notas {
        let d = (n[1] - n[0]).max(0.05);
        let pos = posicion(n[2] as i64, clave, 0).0;
        let lineas = if pos <= -2 { (-pos).div_euclid(2) } else if pos >= 10 { (pos - 8).div_euclid(2) } else { 0 };
        total += ((lineas - 1).max(0) as f64 + 0.2 * lineas.min(1) as f64) * d;
        duracion += d;
    }
    if duracion > 0.0 { total / duracion } else { 0.0 }
}

/// Si las notas sin voz se escriben como piano, en dos pentagramas (Sol y Fa): cuando ni en Sol ni en Fa caben sin
/// muchas líneas adicionales, que es lo que pasa con las dos manos del piano. Un instrumento de una sola línea
/// (flauta, violín, chelo) cabe en una. Por el sonido no se distingue un piano de otro instrumento de registro muy
/// amplio: lo que decide es el registro. Las claves de Do no cuentan: un piano de registro medio «cabe» en Do en 3.ª.
pub fn necesita_dos_claves(notas: &[Nota]) -> bool {
    // ponytail: umbral medido con el minueto de Bach (0,56 a dos manos; 0,03 y 0,00 cada mano) y escalas
    // de una línea (0,02); subirlo si un instrumento solo de registro amplio sale en dos claves.
    const UMBRAL: f64 = 0.3;
    !notas.is_empty() && ["sol", "fa"].iter().all(|c| coste_clave(notas, c) > UMBRAL)
}

const LETRA_DE: [i64; 7] = [0, 2, 4, 5, 7, 9, 11]; // Do Re Mi Fa Sol La Si
const LETRAS: [&str; 7] = ["Do", "Re", "Mi", "Fa", "Sol", "La", "Si"];
pub const ORDEN_SOSTENIDOS: [i64; 7] = [3, 0, 4, 1, 5, 2, 6]; // Fa Do Sol Re La Mi Si
pub const ORDEN_BEMOLES: [i64; 7] = [6, 2, 5, 1, 4, 0, 3]; // Si Mi La Re Sol Do Fa
const MAYORES: [&str; 13] = ["Sol♭", "Re♭", "La♭", "Mi♭", "Si♭", "Fa", "Do", "Sol", "Re", "La", "Mi", "Si", "Fa♯"]; // de -6 a 6
const MENORES: [&str; 13] = ["Mi♭", "Si♭", "Fa", "Do", "Sol", "Re", "La", "Mi", "Si", "Fa♯", "Do♯", "Sol♯", "Re♯"];
// Perfiles de Krumhansl-Kessler: cuánto «pertenece» cada grado a una tonalidad mayor y a una menor
const PERFIL_MAYOR: [f64; 12] = [6.35, 2.23, 3.48, 2.33, 4.38, 4.09, 2.52, 5.19, 2.39, 3.66, 2.29, 2.88];
const PERFIL_MENOR: [f64; 12] = [6.33, 2.68, 3.52, 5.38, 2.60, 3.53, 2.54, 4.75, 3.98, 2.69, 3.34, 3.17];

/// (posición en el pentagrama, lleva sostenido). 0 es la línea inferior, 1 el primer espacio,
/// 8 la línea superior; valores negativos o mayores de 8 necesitan líneas adicionales.
/// Con `armadura` (quintas: +n sostenidos, −n bemoles) la nota se deletrea según la tonalidad.
pub fn posicion(midi: i64, clave: &str, armadura: i32) -> (i64, bool) {
    let (letra, alteracion, octava) = deletrear(midi, armadura);
    ((octava + 1) * 7 + letra - datos_clave(clave).1 - 7, alteracion == 1)
}

/// «Re mayor / Si menor» para una armadura dada a mano (None fuera de -6..=6: KeyError en Python).
pub fn nombre_armadura(armadura: i32) -> Option<String> {
    let k = usize::try_from(armadura + 6).ok().filter(|&k| k < 13)?;
    Some(format!("{} mayor / {} menor", MAYORES[k], MENORES[k]))
}

/// {letra: +1 o −1} de una armadura (en quintas).
pub fn alteraciones(armadura: i32) -> BTreeMap<i64, i64> {
    let orden = if armadura > 0 { ORDEN_SOSTENIDOS } else { ORDEN_BEMOLES };
    let signo = if armadura > 0 { 1 } else { -1 };
    orden.iter().take(armadura.unsigned_abs() as usize).map(|&l| (l, signo)).collect()
}

/// (letra 0-6 desde Do, alteración −1/0/+1, octava) de una nota según la tonalidad: se prefiere la
/// forma que pide la armadura, luego la natural, y para las notas ajenas a la tonalidad, sostenidos en
/// tonalidades con sostenidos (o Do) y bemoles en las de bemoles.
pub fn deletrear(midi: i64, armadura: i32) -> (i64, i64, i64) {
    let (pc, arm) = (midi.rem_euclid(12), alteraciones(armadura));
    let preferida = if armadura < 0 { -1 } else { 1 };
    // min_by_key se queda con el primero si empatan, como min() de Python
    let (letra, alt) = (0..7i64)
        .flat_map(|l| [-1, 0, 1].map(|alt| (l, alt)))
        .filter(|&(l, alt)| (LETRA_DE[l as usize] + alt).rem_euclid(12) == pc)
        .min_by_key(|&(l, alt)| (arm.get(&l).copied().unwrap_or(0) != alt, alt != 0, alt != preferida))
        .expect("toda nota tiene una grafía");
    (letra, alt, (midi - alt).div_euclid(12) - 1)
}

/// (armadura en quintas, nombre) más probable para esas notas, pesando cada nota por su duración.
pub fn tonalidad(notas: &[Nota]) -> (i32, String) {
    let mut peso = [0.0f64; 12];
    for n in notas {
        peso[(n[2] as i64).rem_euclid(12) as usize] += (n[1] - n[0]).max(0.05);
    }
    if peso.iter().all(|&p| p == 0.0) {
        return (0, "Do mayor".to_string());
    }
    let correlacion = |perfil: &[f64; 12], tonica: i64| {
        let x: Vec<f64> = (0..12).map(|i| perfil[(i - tonica).rem_euclid(12) as usize]).collect();
        let suma = |v: &[f64]| v.iter().fold(0.0, |s, a| s + a);
        let (mx, mp) = (suma(&x) / 12.0, suma(&peso) / 12.0);
        let num = x.iter().zip(&peso).fold(0.0, |s, (a, b)| s + (a - mx) * (b - mp));
        let den = (x.iter().fold(0.0, |s, a| s + (a - mx) * (a - mx)) * peso.iter().fold(0.0, |s, b| s + (b - mp) * (b - mp)))
            .powf(0.5);
        if den != 0.0 { num / den } else { 0.0 }
    };
    // max de (correlación, tónica, mayor): lexicográfico
    let candidatos = (0..12).map(|t| (correlacion(&PERFIL_MAYOR, t), t, true)).chain((0..12).map(|t| (correlacion(&PERFIL_MENOR, t), t, false)));
    let (_, tonica, mayor) = candidatos
        .reduce(|m, c| if cmp(c.0, m.0).then(c.1.cmp(&m.1)).then(c.2.cmp(&m.2)) == Ordering::Greater { c } else { m })
        .unwrap();
    let relativa = if mayor { tonica } else { (tonica + 3) % 12 }; // la menor comparte armadura con su relativa mayor
    let armadura = (-6..=6i32)
        .min_by_key(|&q| ((q * 7).rem_euclid(12) as i64 != relativa, q.abs())) // min_by_key devuelve el primero si empatan
        .unwrap();
    let k = (armadura + 6) as usize;
    (armadura, if mayor { format!("{} mayor", MAYORES[k]) } else { format!("{} menor", MENORES[k]) })
}

/// «Do♯», «Sib»…: la nota deletreada según la tonalidad, sin octava.
pub fn solfeo(midi: i64, armadura: i32) -> String {
    let (letra, alt, _) = deletrear(midi, armadura);
    format!("{}{}", LETRAS[letra as usize], match alt { 1 => "♯", -1 => "♭", _ => "" })
}

pub fn nombre_nota(midi: i64, armadura: i32) -> String {
    format!("{}{}", solfeo(midi, armadura), deletrear(midi, armadura).2)
}

// ============================ figuras y duraciones ============================

/// (figura, lleva puntillo) más parecidos a esa duración. El puntillo (figura y media) solo se
/// usa cuando la duración coincide exactamente (una nota escrita a mano); las duraciones detectadas
/// en un audio nunca son tan exactas y se quedan en la figura simple más cercana.
pub fn figura_y_puntillo(segundos: f64, bpm: f64) -> (&'static str, bool) {
    let negras = segundos * bpm / 60.0;
    for (fig, valor) in [("blanca", 3.0), ("negra", 1.5), ("corchea", 0.75), ("semicorchea", 0.375)] {
        if (negras - valor).abs() <= 0.01 * valor {
            return (fig, true);
        }
    }
    let fig = if negras >= 2.83 {
        "redonda"
    } else if negras >= 1.41 {
        "blanca"
    } else if negras >= 0.71 {
        "negra"
    } else if negras >= 0.354 {
        "corchea"
    } else {
        "semicorchea"
    };
    (fig, false)
}

/// Figura aproximada según la duración: «redonda», «blanca», «negra», «corchea» o «semicorchea».
pub fn figura(segundos: f64, bpm: f64) -> &'static str {
    figura_y_puntillo(segundos, bpm).0
}

/// Figuras y su duración en negras. El orden es el del diccionario de Python.
pub const NEGRAS: [(&str, f64); 5] = [("redonda", 4.0), ("blanca", 2.0), ("negra", 1.0), ("corchea", 0.5), ("semicorchea", 0.25)];

/// Duración en segundos de una figura a ese tempo (pánico si la figura no existe: KeyError en Python).
pub fn segundos_de(fig: &str, bpm: f64, puntillo: bool) -> f64 {
    let negras = NEGRAS.iter().find(|f| f.0 == fig).unwrap_or_else(|| panic!("figura desconocida: {fig}")).1;
    negras * (if puntillo { 1.5 } else { 1.0 }) * 60.0 / bpm
}

/// Nota de ese nombre (C, D, E, F, G, A, B) más cercana a la de referencia: así, al escribir una
/// melodía con el teclado, cada nota cae en la octava natural respecto a la anterior. None si la letra no es de nota.
pub fn tono_cercano(letra: char, referencia: i64) -> Option<i64> {
    let base = match letra.to_ascii_uppercase() {
        'C' => 0,
        'D' => 2,
        'E' => 4,
        'F' => 5,
        'G' => 7,
        'A' => 9,
        'B' => 11,
        _ => return None,
    };
    (0..11).map(|o| o * 12 + base).filter(|&m| m <= 127).min_by_key(|&m| ((m - referencia).abs(), m))
}

/// Nota natural que corresponde a una posición del pentagrama (inversa de `posicion`).
pub fn midi_de(pos: i64, clave: &str) -> i64 {
    let grado = pos + datos_clave(clave).1;
    ((grado.div_euclid(7) + 1) * 12 + LETRA_DE[grado.rem_euclid(7) as usize]).clamp(0, 127)
}

/// Figuras que llenan exactamente de un pulso a otro (en semicorcheas), sin cruzar ninguna barra de compás:
/// [(pulso, figura, puntillo), …]. Varias seguidas de una nota van ligadas. Los silencios no llevan puntillo
/// y empiezan siempre en un múltiplo de su duración, como se escriben normalmente.
/// (Si no hay figura que quepa, Python lanzaba StopIteration: aquí se termina la lista.)
pub fn figuras(mut inicio: f64, final_: f64, silencio: bool, pulsos: f64) -> Vec<(f64, &'static str, bool)> {
    let mut valores: Vec<(f64, &'static str, bool)> = vec![];
    for (fig, v) in NEGRAS {
        for pt in [false, true] {
            if !(pt && (silencio || fig == "redonda" || fig == "semicorchea")) {
                valores.push((v * if pt { 1.5 } else { 1.0 }, fig, pt));
            }
        }
    }
    valores.sort_by(|a, b| cmp(b.0, a.0)); // reverse=True; los valores son distintos
    let mut salida = vec![];
    while final_ - inicio > 0.01 {
        let cabe = (final_ - inicio).min(pulsos - modulo(inicio, pulsos));
        let Some(&(valor, fig, pt)) = valores.iter().find(|v| v.0 <= cabe && !(silencio && modulo(modulo(inicio, pulsos), v.0) != 0.0)) else {
            break;
        };
        salida.push((inicio, fig, pt));
        inicio += valor;
    }
    salida
}

// Tempo: [[segundo, pulsos/min, indicación], …], ordenado y empezando en 0. La indicación vacía se escribe
// sola según la velocidad. Los cambios empiezan siempre al principio de un compás. El primero está en el segundo
// en que empieza el primer compás: 0 o, si los compases se han ajustado a la música, algo antes (o hasta ORIGEN_S
// después: lo que suene antes va al principio del primero). Con indicación
// None es un ajuste fino de quien toca (no es un cambio de tempo): mueve los compases, pero no se escribe.
pub const INDICACIONES: [(f64, &str); 10] = [
    (40.0, "Grave"),
    (60.0, "Largo"),
    (66.0, "Larghetto"),
    (76.0, "Adagio"),
    (108.0, "Andante"),
    (120.0, "Moderato"),
    (156.0, "Allegro"),
    (176.0, "Vivace"),
    (200.0, "Presto"),
    (1e6, "Prestissimo"),
];
pub const ORIGEN_S: f64 = 0.3; // si el primer compás suena antes de esto, empieza ahí: no hace falta uno casi vacío delante
pub const CAMBIO_TEMPO: f64 = 0.04; // un cambio de menos del 4 % es la oscilación normal de quien toca, no un cambio de tempo
pub const SECCION_TEMPO_S: f64 = 15.0; // el tempo se mide por tramos de esta duración

/// Andante, Allegro…: el nombre italiano habitual para esa velocidad. None a partir de 10⁶ (StopIteration en Python).
pub fn indicacion(bpm: f64) -> Option<&'static str> {
    INDICACIONES.iter().find(|(limite, _)| bpm < *limite).map(|(_, nombre)| *nombre)
}

/// «Andante ♩ = 99»: la indicación escrita (o la que corresponde a la velocidad) y el metrónomo.
pub fn marca_tempo(bpm: f64, texto: &str) -> Option<String> {
    let nombre = if texto.is_empty() { indicacion(bpm)? } else { texto };
    Some(format!("{nombre} ♩ = {}", redondear(bpm) as i64))
}

/// Lo escrito sobre la partitura -> (indicación, bpm): «Con brío» cambia solo el texto; «Allegro 120» o
/// «Allegro ♩ = 120», también la velocidad; «♩ = 120» o «120», solo la velocidad. Si el texto es el que ya
/// corresponde a esa velocidad, se deja automático (""). None es una excepción de Python (StopIteration, o
/// AttributeError si el texto tiene un salto de línea en medio).
pub fn leer_marca(texto: &str, bpm: f64) -> Option<(String, f64)> {
    static MARCA: std::sync::LazyLock<regex::Regex> =
        std::sync::LazyLock::new(|| regex::Regex::new(r"\A\s*(.*?)[\s♩=]*([0-9]{2,3})?\s*\z").unwrap());
    let m = MARCA.captures(texto)?;
    let nombre = m[1].trim_matches([' ', '=', '♩']);
    let mut numero = match m.get(2) {
        Some(g) => g.as_str().parse::<f64>().ok()?.clamp(20.0, 300.0),
        None => bpm,
    };
    if numero == redondear(bpm) {
        numero = bpm; // se muestra redondeado: si no se toca, no cambia
    }
    let auto = nombre == indicacion(numero)?;
    Some((if auto { String::new() } else { nombre.to_string() }, numero))
}

/// Lista de tempos completa: sin cambios, un solo tempo; con `bpm`, ese manda al principio.
pub fn tempos_de(bpm: f64, tempos: &[Tempo]) -> Vec<Tempo> {
    let mut tempos: Vec<Tempo> = tempos.to_vec();
    tempos.sort_by(|a, b| cmp(a.segundo, b.segundo));
    if tempos.first().is_none_or(|t| t.segundo > ORIGEN_S) {
        tempos.insert(0, Tempo::new(0.0, bpm, ""));
    }
    if bpm != 0.0 {
        tempos[0].bpm = bpm;
    }
    tempos
}

/// Pulsos (negras) que han pasado en el segundo t, con esos cambios de tempo.
pub fn negras_en(t: f64, tempos: &[Tempo]) -> f64 {
    let (mut q, mut t0, mut bpm) = (0.0, tempos[0].segundo, tempos[0].bpm); // el primer compás puede empezar antes del segundo 0
    for x in &tempos[1..] {
        if t <= x.segundo {
            break;
        }
        q += (x.segundo - t0) * bpm / 60.0;
        (t0, bpm) = (x.segundo, x.bpm);
    }
    (q + (t - t0) * bpm / 60.0).max(0.0)
}

/// Lo contrario de `negras_en`: el segundo en que se llega al pulso q.
pub fn segundos_en(q: f64, tempos: &[Tempo]) -> f64 {
    let (mut q0, mut t0, mut bpm) = (0.0, tempos[0].segundo, tempos[0].bpm);
    for x in &tempos[1..] {
        let qi = q0 + (x.segundo - t0) * bpm / 60.0;
        if q <= qi {
            break;
        }
        (q0, t0, bpm) = (qi, x.segundo, x.bpm);
    }
    t0 + (q - q0) * 60.0 / bpm
}

/// El principio del compás en que cae el segundo t (ahí se escribe un cambio de tempo).
pub fn a_compas(t: f64, tempos: &[Tempo], pulsos: f64) -> f64 {
    segundos_en(div_entera(negras_en(t, tempos) + 1e-3, pulsos) * pulsos, tempos)
}

/// Cambio de tempo desde el compás del segundo t (bpm 0: quitar el cambio de ese compás).
pub fn poner_tempo(tempos: &[Tempo], t: f64, bpm: f64, texto: &str) -> Vec<Tempo> {
    let origen = tempos[0].segundo;
    let mut previos: Vec<Tempo> = vec![tempos[0].clone()];
    previos.extend(tempos[1..].iter().filter(|x| x.segundo > origen + 1e-6).cloned());
    let inicio = a_compas(t, &previos, 4.0);
    if bpm != 0.0 {
        // el primero (hacia atrás) que ya ha empezado: el propio primero lo cumple siempre
        let vigente = previos.iter().rev().find(|x| x.segundo <= inicio + 0.01).unwrap_or(&previos[0]);
        if bpm != vigente.bpm {
            // otra velocidad: sin los ajustes finos que siguen
            let hasta = previos.iter().find(|x| x.segundo > inicio + 0.01 && x.texto.is_some()).map_or(f64::INFINITY, |x| x.segundo);
            previos.retain(|x| !(inicio + 0.01 < x.segundo && x.segundo < hasta));
        }
    }
    let mut resto: Vec<Tempo> = previos.iter().filter(|x| (x.segundo - inicio).abs() > 0.01).cloned().collect();
    if inicio < origen + 0.01 {
        // en el primer compás se cambia el tempo inicial
        return if bpm != 0.0 {
            resto.insert(0, Tempo::new(origen, bpm, texto));
            resto
        } else {
            previos
        };
    }
    if bpm != 0.0 {
        resto.push(Tempo::new(redondear_n(inicio, 3), bpm, texto));
    }
    resto.sort_by(|a, b| cmp(a.segundo, b.segundo));
    resto
}

/// Tempos de una canción a partir del tempo medido en cada tramo de `seccion_s` segundos. Solo cuentan los
/// cambios de más de CAMBIO_TEMPO que se mantienen al menos dos tramos; los dobles y mitades (error típico de
/// los detectores de pulso) se pliegan al tempo de la canción.
pub fn cambios_de_tempo(valores: &[f64], bpm: f64, seccion_s: f64) -> Vec<Tempo> {
    let plegar = |mut v: f64| {
        while v > bpm * 1.5 {
            v /= 2.0;
        }
        while v < bpm / 1.5 {
            v *= 2.0;
        }
        v
    };
    let lista: Vec<f64> = valores.iter().filter(|&&v| v > 0.0).map(|&v| plegar(v)).collect();
    let mut bpm = bpm;
    if !lista.is_empty() {
        // el tempo de la canción es el de su principio (medido en la mezcla, no el que se supuso)
        let mut primeros: Vec<f64> = lista.iter().take(3).copied().collect();
        primeros.sort_by(|a, b| cmp(*a, *b));
        bpm = redondear(primeros[primeros.len() / 2]);
    }
    let (mut tempos, mut actual) = (vec![Tempo::new(0.0, bpm, "")], bpm);
    for k in 1..lista.len().saturating_sub(1) {
        let v = redondear((lista[k] + lista[k + 1]) / 2.0);
        if lista[k..k + 2].iter().all(|x| (x - actual).abs() / actual >= CAMBIO_TEMPO) && (lista[k] - lista[k + 1]).abs() / v < CAMBIO_TEMPO {
            tempos = poner_tempo(&tempos, k as f64 * seccion_s, v, "");
            actual = v;
        }
    }
    tempos
}

/// Los compases (desde 0) donde empieza un cambio de tempo escrito (no los ajustes finos), ordenados.
pub fn compases_de_cambio(tempos: &[Tempo]) -> Vec<usize> {
    let compases: BTreeSet<usize> =
        tempos.iter().skip(1).filter(|t| t.texto.is_some()).map(|t| (redondear(negras_en(t.segundo, tempos)) as i64).div_euclid(4) as usize).collect();
    compases.into_iter().collect()
}

// ============================ rejilla de compases ============================

pub const AJUSTE_S: f64 = 0.03; // los compases se colocan con un error menor que esto
pub const MIN_PULSOS: usize = 32; // con menos no hay pulso del que fiarse

fn mediana(v: &[f64]) -> f64 {
    let mut v = v.to_vec();
    v.sort_by(|a, b| cmp(*a, *b));
    v[v.len() / 2]
}

/// (separación habitual entre pulsos: la que dura más tiempo, la separación alrededor de cada pulso).
/// None si no hay saltos.
fn velocidad(saltos: &[f64]) -> Option<(f64, Vec<f64>)> {
    let local: Vec<f64> = (0..saltos.len()).map(|k| mediana(&saltos[k.saturating_sub(4)..(k + 5).min(saltos.len())])).collect();
    let mitad = saltos.iter().fold(0.0, |s, x| s + x) / 2.0;
    let mut pares: Vec<(f64, f64)> = local.iter().copied().zip(saltos.iter().copied()).collect();
    pares.sort_by(|a, b| cmp(a.0, b.0).then(cmp(a.1, b.1)));
    let mut suma = 0.0;
    for (normal, dura) in pares {
        suma += dura;
        if suma >= mitad {
            return Some((normal, local));
        }
    }
    None
}

/// Números seguidos, juntos: [1, 2, 5] -> [[1, 2], [5]].
pub fn grupos(numeros: &[i64]) -> Vec<Vec<i64>> {
    let mut orden = numeros.to_vec();
    orden.sort();
    let mut salida: Vec<Vec<i64>> = vec![];
    for k in orden {
        match salida.last_mut() {
            Some(g) if k == g[g.len() - 1] + 1 => g.push(k),
            _ => salida.push(vec![k]),
        }
    }
    salida
}

/// Los pulsos, todos a la misma velocidad: a veces el detector cuenta una parte de la canción al doble (los pulsos
/// y las mitades). Ahí se queda uno de cada dos, los que incluyen los primeros tiempos de compás.
pub fn sin_dobles(pulsos: &[f64], primeros: &[f64]) -> Vec<f64> {
    let saltos: Vec<f64> = pulsos.windows(2).map(|w| w[1] - w[0]).collect();
    let Some((normal, local)) = velocidad(&saltos) else {
        return pulsos.to_vec();
    };
    let candidatos: Vec<i64> = (0..local.len()).filter(|&k| 0.4 < local[k] / normal && local[k] / normal < 0.625).map(|k| k as i64).collect();
    let fuertes: HashSet<u64> = primeros.iter().map(|&t| clave(t)).collect();
    let mut quitar: HashSet<usize> = HashSet::new();
    for g in grupos(&candidatos).iter().filter(|g| g.len() >= 4) {
        let dentro = g[0] as usize..g[g.len() - 1] as usize + 2;
        let cuenta = |r: usize| dentro.clone().filter(|k| k % 2 == r && fuertes.contains(&clave(pulsos[*k]))).count();
        let par = if cuenta(1) > cuenta(0) { 1 } else { 0 };
        quitar.extend(dentro.filter(|k| k % 2 != par));
    }
    pulsos.iter().enumerate().filter(|(k, _)| !quitar.contains(k)).map(|(_, &t)| t).collect()
}

/// Parte de los primeros tiempos oídos que caen al principio de un compás (a menos de un tercio de pulso).
pub fn en_su_sitio(primeros: &[f64], tempos: &[Tempo]) -> f64 {
    let cerca = primeros.iter().filter(|&&t| {
        let q = modulo(negras_en(t, tempos), 4.0);
        q.min(4.0 - q) < 0.34
    });
    cerca.count() as f64 / primeros.len() as f64
}

/// Los tempos cuyos compases de 4 caen sobre los pulsos de la música, con el primer tiempo donde suena; o None
/// si no es fiable (pocos pulsos o irregulares, o no va de 4 en 4). Primero se sigue a quien toca, pulso a pulso; si
/// no encaja casi siempre, se busca un tempo fijo para toda la canción (el detector pudo perderse en un trozo).
pub fn rejilla(pulsos: &[f64], primeros: &[f64]) -> Option<Vec<Tempo>> {
    if pulsos.len() < MIN_PULSOS || primeros.is_empty() {
        return None;
    }
    let variable = rejilla_variable(&sin_dobles(pulsos, primeros), primeros);
    let bien = variable.as_ref().map_or(0.0, |v| en_su_sitio(primeros, v));
    if bien >= 0.95 {
        return variable;
    }
    let fija = rejilla_fija(pulsos, primeros);
    let bien_fija = fija.as_ref().map_or(0.0, |f| en_su_sitio(primeros, f));
    let tempos = if bien_fija > bien { fija } else { variable };
    if bien.max(bien_fija) >= 0.8 { tempos } else { None } // si no, mejor el método anterior que unos compases falsos
}

/// Un solo tempo en el que caen casi todos los pulsos (o sus mitades, si el detector contó al doble), o None.
pub fn rejilla_fija(pulsos: &[f64], primeros: &[f64]) -> Option<Vec<Tempo>> {
    let saltos: Vec<f64> = pulsos.windows(2).map(|w| w[1] - w[0]).collect();
    let (normal, _) = velocidad(&saltos)?;
    let dura = pulsos[pulsos.len() - 1] - pulsos[0];
    // cuánto coinciden todos los pulsos en una cuadrícula de medios pulsos: la suma de exp(2πi·t/(paso/2))
    let suma = |paso: f64| {
        let (mut re, mut im) = (0.0, 0.0);
        for &t in pulsos {
            let y = 2.0 * PI * t / (paso / 2.0);
            re += y.cos();
            im += y.sin();
        }
        (re, im)
    };
    let fuerza = |paso: f64| {
        let (re, im) = suma(paso);
        re.hypot(im)
    };
    let ancho = 0.03 * normal; // ±3 %, tan fino que al final de la canción no se note
    let fino = normal * normal / dura / 16.0;
    let m = (ancho / fino) as i64;
    let mut mejor = normal;
    let mut mejor_fuerza = f64::NEG_INFINITY;
    for k in -m..=m {
        let p = normal + k as f64 * fino;
        let f = fuerza(p);
        if f > mejor_fuerza {
            (mejor, mejor_fuerza) = (p, f);
        }
    }
    let medio = mejor / 2.0;
    let (re, im) = suma(mejor);
    let origen = im.atan2(re) / (2.0 * PI) * medio;
    let cerca = pulsos.iter().filter(|&&t| (modulo(t - origen + medio / 2.0, medio) - medio / 2.0).abs() <= 0.045).count();
    if (cerca as f64) < 0.9 * pulsos.len() as f64 {
        return None;
    }
    let votos: Vec<i64> = primeros.iter().map(|&t| (redondear((t - origen) / medio) as i64).rem_euclid(8)).collect();
    let cuenta = |f: i64| votos.iter().filter(|&&v| v == f).count();
    let fase = (0..8i64).reduce(|m, f| if cuenta(f) > cuenta(m) { f } else { m }).unwrap();
    let mut inicio = origen + fase as f64 * medio;
    inicio = ORIGEN_S - modulo(ORIGEN_S - inicio, 8.0 * medio); // el compás en que empieza el audio
    let bpm = redondear_n(60.0 / mejor, 6);
    if (20.0..=300.0).contains(&bpm) && cuenta(fase) as f64 >= 0.6 * votos.len() as f64 {
        Some(vec![Tempo::new(redondear_n(inicio, 4), bpm, "")])
    } else {
        None
    }
}

/// Regresión lineal por mínimos cuadrados de puntos (n.º de pulso, segundo): (pendiente, ordenada).
fn recta(ps: &[(i64, f64)]) -> (f64, f64) {
    let len = ps.len() as f64;
    let mx = ps.iter().map(|p| p.0).sum::<i64>() as f64 / len;
    let my = ps.iter().fold(0.0, |s, p| s + p.1) / len;
    let m = ps.iter().fold(0.0, |s, &(x, y)| s + (x as f64 - mx) * (y - my)) / ps.iter().fold(0.0, |s, &(x, _)| s + (x as f64 - mx) * (x as f64 - mx));
    (m, my - m * mx)
}

/// Como `rejilla`, siguiendo los cambios de velocidad. Los pulsos que faltan o sobran se corrigen.
/// (Con menos de dos compases de los que fiarse Python lanzaba ZeroDivisionError: aquí es None.)
pub fn rejilla_variable(pulsos: &[f64], primeros: &[f64]) -> Option<Vec<Tempo>> {
    if pulsos.len() < MIN_PULSOS {
        return None;
    }
    let saltos: Vec<f64> = pulsos.windows(2).map(|w| w[1] - w[0]).collect();
    let (mut numeros, mut raros) = (vec![Some(0i64)], 0usize); // n.º de cada pulso; None: sobra
    let mut referencia = 0usize; // último pulso bueno
    for k in 1..pulsos.len() {
        let cerca = mediana(&saltos[k.saturating_sub(9)..(k + 8).min(saltos.len())]);
        let pasos = (pulsos[k] - pulsos[referencia]) / cerca;
        raros += usize::from((pasos - 1.0).abs() > 0.25);
        if pasos < 0.6 {
            numeros.push(None);
            continue;
        }
        numeros.push(Some(numeros[referencia].unwrap_or(0) + 1.max(redondear(pasos) as i64)));
        referencia = k;
    }
    if raros as f64 > pulsos.len() as f64 * 0.1 {
        return None;
    }
    let numero_de: HashMap<u64, Option<i64>> = pulsos.iter().map(|&t| clave(t)).zip(numeros.iter().copied()).collect();
    let votos: Vec<i64> = primeros.iter().filter_map(|&t| numero_de.get(&clave(t)).copied().flatten()).collect();
    let distancias: Vec<i64> = votos.windows(2).map(|w| w[1] - w[0]).collect();
    let cuenta = |f: i64| votos.iter().filter(|&&n| n % 4 == f).count();
    let fase = (0..4i64).reduce(|m, f| if cuenta(f) > cuenta(m) { f } else { m }).unwrap();
    let multiplos = distancias.iter().filter(|&&d| d % 4 == 0).count() as f64;
    if multiplos < 0.6 * distancias.len().max(1) as f64 || (cuenta(fase) as f64) < 0.6 * votos.len() as f64 {
        return None; // 3/4, 6/8… o compases cambiantes
    }
    let puntos: Vec<(i64, f64)> = numeros.iter().zip(pulsos).filter_map(|(n, &t)| n.map(|n| (n, t))).collect();
    // (n.º de pulso, segundo) de cada principio de compás, sin el temblor de la detección
    let mut marcas: Vec<(i64, f64)> = vec![];
    let ultimo = puntos.last()?.0;
    for n in (fase..=ultimo).step_by(4) {
        let mut rectas: Vec<(f64, f64)> = vec![]; // con los pulsos de los dos lados o, si ahí cambia el tempo, de uno
        for (desde, hasta) in [(n - 8, n + 8), (n - 8, n), (n, n + 8)] {
            let vecinos: Vec<(i64, f64)> = puntos.iter().copied().filter(|p| desde <= p.0 && p.0 <= hasta).collect();
            if vecinos.len() >= 4 {
                let (m, b) = recta(&vecinos);
                let error = vecinos.iter().fold(f64::NEG_INFINITY, |e, &(k, t)| e.max((t - (m * k as f64 + b)).abs()));
                rectas.push((error, m * n as f64 + b));
            }
        }
        if let Some(primera) = rectas.first() {
            let elegida = if primera.0 <= AJUSTE_S {
                primera
            } else {
                rectas.iter().reduce(|m, r| if cmp(r.0, m.0).then(cmp(r.1, m.1)) == Ordering::Less { r } else { m }).unwrap()
            };
            marcas.push((n, elegida.1));
        }
    }
    if marcas.len() < 2 {
        return None;
    }
    let (m, b) = recta(&marcas);
    let nudos: Vec<(i64, f64)> = if marcas.iter().all(|&(n, t)| (t - (m * n as f64 + b)).abs() <= AJUSTE_S) {
        // tempo fijo
        let (p, u) = (marcas[0].0, marcas[marcas.len() - 1].0);
        vec![(p, m * p as f64 + b), (u, m * u as f64 + b)]
    } else {
        // si varía, los tramos rectos más largos que se ajustan
        let (mut nudos, mut k) = (vec![marcas[0]], 0);
        while k < marcas.len() - 1 {
            let mut siguiente = k + 1;
            for j in k + 2..marcas.len() {
                let ((n0, t0), (n1, t1)) = (marcas[k], marcas[j]);
                if marcas[k + 1..j].iter().any(|&(n, t)| (t - (t0 + (n - n0) as f64 * (t1 - t0) / (n1 - n0) as f64)).abs() > AJUSTE_S) {
                    break;
                }
                siguiente = j;
            }
            k = siguiente;
            nudos.push(marcas[k]);
        }
        nudos
    };
    let mut nudos = nudos;
    let paso = (nudos[1].1 - nudos[0].1) / (nudos[1].0 - nudos[0].0) as f64;
    if paso.is_nan() || paso <= 0.0 {
        return None; // Python se quedaría en el bucle de abajo para siempre
    }
    while nudos[0].1 > ORIGEN_S {
        // compases enteros hasta el principio del audio
        nudos[0] = (nudos[0].0 - 4, nudos[0].1 - 4.0 * paso);
    }
    let nudos: Vec<(i64, f64)> = nudos.into_iter().map(|(n, t)| (n, redondear_n(t, 4))).collect();
    let (mut tempos, mut escrito): (Vec<Tempo>, Option<f64>) = (vec![], None);
    for w in nudos.windows(2) {
        let ((n0, t0), (n1, t1)) = (w[0], w[1]);
        let bpm = redondear_n(60.0 * (n1 - n0) as f64 / (t1 - t0), 6);
        let cambia = escrito.is_none_or(|e| (bpm - e).abs() / e >= CAMBIO_TEMPO && n1 - n0 >= 32);
        if cambia {
            escrito = Some(bpm);
        }
        tempos.push(Tempo { segundo: t0, bpm, texto: cambia.then(String::new) });
    }
    tempos.iter().all(|t| (20.0..=300.0).contains(&t.bpm)).then_some(tempos)
}

/// Instante en negras, ajustado a la semicorchea.
pub fn pulso(t: f64, bpm: f64) -> f64 {
    redondear(t * bpm / 60.0 * 4.0) / 4.0
}

/// Las notas como se escriben: [[pulso inicial, pulso final, [índice, …]], …] ajustadas a la semicorchea, sin
/// solaparse. Dos seguidas que caen en la misma semicorchea se escriben una tras otra; si eso retrasa la
/// segunda más de media negra (pasaje más rápido que la semicorchea), se escribe con la anterior.
pub fn ritmo(notas: &[Nota], tempos: &[Tempo]) -> Vec<(f64, f64, Vec<usize>)> {
    let mut salida: Vec<(f64, f64, Vec<usize>)> = vec![];
    for col in columnas(notas) {
        let q = negras_en(notas[col[0]][0], tempos);
        let mut inicio = redondear(q * 4.0) / 4.0;
        let fin = redondear(col.iter().map(|&i| negras_en(notas[i][1], tempos)).reduce(f64::max).unwrap() * 4.0) / 4.0;
        if let Some(ult) = salida.last_mut()
            && inicio <= ult.0
        {
            if ult.0 + 0.25 - q > 0.5 {
                ult.1 = ult.1.max(fin);
                ult.2.extend(col);
                continue;
            }
            inicio = ult.0 + 0.25;
        }
        salida.push((inicio, fin.max(inicio + 0.25), col));
    }
    for i in 1..salida.len() {
        salida[i - 1].1 = salida[i - 1].1.min(salida[i].0);
    }
    salida
}

// Repeticiones: [a, b, n, distintos] = los n compases desde el b (desde 0) suenan como los n desde el a. Si van
// seguidos (b = a + n) se escriben una vez entre 𝄆 y 𝄇, y los `distintos` (0 a n−1), dos veces (1.ª y 2.ª vez).
// Si no, en lugar de los segundos va una llamada a los primeros. Ante la duda no se unen: solo cuesta papel.
pub const MIN_SEGUIDOS: usize = 4; // compases que debe ahorrar una repetición entre 𝄆 y 𝄇
pub const MIN_LLAMADA: usize = 8; // y los que debe tener un trozo para sustituirlo por una llamada
pub const LETRA_IGUAL: f64 = 0.85; // con un parecido menor, las dos letras son distintas y se escriben las dos

/// Repeticiones de una partitura de `total` compases, de la que más ahorra a la que menos y sin encimarse.
/// `igual(i, j)` dice si dos compases son la misma música; los de `sin_unir` (cambios de tempo) no se tocan.
pub fn elegir_repeticiones(total: usize, igual: impl Fn(usize, usize) -> bool, sin_unir: &[usize]) -> Vec<Repeticion> {
    let sin_unir: BTreeSet<usize> = sin_unir.iter().copied().collect();
    let lista: Vec<Vec<usize>> =
        (0..total).map(|i| (i + 1..total).filter(|j| !sin_unir.contains(&i) && !sin_unir.contains(j) && igual(i, *j)).collect()).collect();
    let iguales: Vec<BTreeSet<usize>> = lista.iter().map(|f| f.iter().copied().collect()).collect();
    // Python recorre estos conjuntos en el orden de su tabla, y de él depende cuál gana en un empate
    let recorrido: Vec<Vec<usize>> = lista.iter().map(|f| orden_de_set(f)).collect();
    // (compases que ahorra, -distintos, -a, repetición)
    let mut seguidas: Vec<(i64, i64, i64, Repeticion)> = vec![];
    for n in MIN_SEGUIDOS..=total / 2 {
        for a in 0..(total + 1).saturating_sub(2 * n) {
            if !iguales[a].contains(&(a + n)) || sin_unir.range(a..a + 2 * n).next().is_some() {
                continue; // empieza igual; el final puede cambiar (1.ª y 2.ª casilla)
            }
            let distintos: Vec<usize> = (0..n).filter(|k| !iguales[a + k].contains(&(a + n + k))).collect();
            let comunes = grupos(&(0..n).filter(|k| !distintos.contains(k)).map(|k| k as i64).collect::<Vec<_>>());
            if n - distintos.len() >= MIN_SEGUIDOS && distintos.len() <= n / 4 && comunes.iter().map(Vec::len).min().unwrap_or(0) >= 2 {
                seguidas.push(((n - distintos.len()) as i64, -(distintos.len() as i64), -(a as i64), (a, a + n, n, distintos)));
            }
        }
    }
    // Compases que no se pueden volver a usar: los comunes de una 𝄆 𝄇 (sí sirven de origen a una llamada), los que no
    // se escriben o cambian en la 2.ª vez, y los que son origen de una llamada.
    let (mut elegidas, mut escritos, mut quitados, mut origenes) = (vec![], HashSet::new(), HashSet::new(), HashSet::new());
    loop {
        // cada vez, la que más compases ahorra; si empatan, 𝄆 𝄇. Solo cambia la mejor si otra la supera del todo.
        let mut mejor: Option<(Vec<i64>, Repeticion)> = None;
        let mut proponer = |clave: Vec<i64>, r: Repeticion| {
            if mejor.as_ref().is_none_or(|m| clave > m.0) {
                mejor = Some((clave, r));
            }
        };
        let en_uso = |k: usize, e: &HashSet<usize>, q: &HashSet<usize>, o: &HashSet<usize>| e.contains(&k) || q.contains(&k) || o.contains(&k);
        for (ahorro, menos_distintos, menos_a, r) in &seguidas {
            if !(r.0..r.0 + 2 * r.2).any(|k| en_uso(k, &escritos, &quitados, &origenes)) {
                proponer(vec![*ahorro, 1, *menos_distintos, *menos_a], r.clone());
            }
        }
        for a in 0..total {
            for &b in &recorrido[a] {
                let mut n = 0; // sin llegar a b: seguidas son las de arriba, y se dibujan con 𝄆 𝄇
                while b + n < total
                    && a + n + 1 < b
                    && iguales[a + n].contains(&(b + n))
                    && !quitados.contains(&(a + n))
                    && !en_uso(b + n, &escritos, &quitados, &origenes)
                    && (n == 0 || escritos.contains(&(a + n)) == escritos.contains(&a))
                {
                    n += 1;
                }
                if n >= MIN_LLAMADA {
                    // la llamada ocupa un compás
                    proponer(vec![n as i64 - 1, 0, 0, -(a as i64)], (a, b, n, vec![]));
                }
            }
        }
        let Some((_, (a, b, n, distintos))) = mejor else {
            elegidas.sort_by_key(|r: &Repeticion| r.1);
            return elegidas;
        };
        elegidas.push((a, b, n, distintos.clone()));
        if b == a + n {
            escritos.extend((a..b).filter(|k| !distintos.iter().any(|d| a + d == *k)));
            quitados.extend(distintos.iter().map(|k| a + k).chain(b..b + n));
        } else {
            origenes.extend(a..a + n);
            quitados.extend(b..b + n);
        }
    }
}

/// Repeticiones de una partitura sin audio (escrita a mano o importada): solo compases exactamente iguales.
/// (El `letra` de Python no se usaba y no está.)
pub fn repeticiones_escritas(notas: &[Nota], tempos: &[Tempo]) -> Vec<Repeticion> {
    // compás -> cada nota que suena en él: (desde, hasta, tono), sin recortar; un conjunto
    let mut escrito: BTreeMap<i64, Vec<[f64; 3]>> = BTreeMap::new();
    for n in notas {
        let (a, b) = (redondear(negras_en(n[0], tempos) * 4.0) / 4.0, redondear(negras_en(n[1], tempos) * 4.0) / 4.0);
        let hasta = (-div_entera(-b.max(a + 0.25), 4.0)) as i64;
        for k in div_entera(a, 4.0) as i64..hasta {
            let nota = [(a - 4.0 * k as f64).max(-1.0), (b - 4.0 * k as f64).min(5.0), n[2]]; // −1 y 5: viene de antes o sigue
            let compas = escrito.entry(k).or_default();
            if !compas.contains(&nota) {
                compas.push(nota);
            }
        }
    }
    let total = escrito.keys().next_back().map_or(0, |k| *k as usize + 1);
    let mismo = |i: usize, j: usize| match (escrito.get(&(i as i64)), escrito.get(&(j as i64))) {
        (Some(x), Some(y)) => x.len() == y.len() && x.iter().all(|e| y.contains(e)),
        _ => false,
    };
    elegir_repeticiones(total, mismo, &compases_de_cambio(tempos))
}

/// ¿Es el mismo texto, salvo errores de reconocimiento? (listas de sílabas)
pub fn misma_letra(una: &[String], otra: &[String]) -> bool {
    let limpio = |s: &[String]| -> Vec<char> { s.concat().to_lowercase().chars().filter(|c| c.is_alphanumeric()).collect() };
    let (una, otra) = (limpio(una), limpio(otra));
    otra.is_empty() || parecido(&una, &otra) >= LETRA_IGUAL
}

/// `difflib.SequenceMatcher(None, a, b, autojunk=False).ratio()`: 2·(letras en común) / (letras de las dos).
fn parecido(a: &[char], b: &[char]) -> f64 {
    let mut b2j: HashMap<char, Vec<usize>> = HashMap::new();
    for (j, c) in b.iter().enumerate() {
        b2j.entry(*c).or_default().push(j);
    }
    // el trozo común más largo (el primero en a, y en b, si empatan) dentro de a[alo..ahi] y b[blo..bhi]
    let mas_largo = |alo: usize, ahi: usize, blo: usize, bhi: usize| {
        let (mut besti, mut bestj, mut bestsize) = (alo, blo, 0);
        let mut j2len: HashMap<usize, usize> = HashMap::new();
        for (i, c) in a.iter().enumerate().take(ahi).skip(alo) {
            let mut nuevo: HashMap<usize, usize> = HashMap::new();
            for &j in b2j.get(c).map_or(&[][..], |v| v.as_slice()) {
                if j < blo {
                    continue;
                }
                if j >= bhi {
                    break;
                }
                let k = j.checked_sub(1).and_then(|p| j2len.get(&p)).copied().unwrap_or(0) + 1;
                nuevo.insert(j, k);
                if k > bestsize {
                    (besti, bestj, bestsize) = (i + 1 - k, j + 1 - k, k);
                }
            }
            j2len = nuevo;
        }
        (besti, bestj, bestsize)
    };
    let (mut pendientes, mut iguales) = (vec![(0, a.len(), 0, b.len())], 0);
    while let Some((alo, ahi, blo, bhi)) = pendientes.pop() {
        let (i, j, k) = mas_largo(alo, ahi, blo, bhi);
        if k > 0 {
            iguales += k;
            if alo < i && blo < j {
                pendientes.push((alo, i, blo, j));
            }
            if i + k < ahi && j + k < bhi {
                pendientes.push((i + k, ahi, j + k, bhi));
            }
        }
    }
    let largo = a.len() + b.len();
    if largo > 0 { 2.0 * iguales as f64 / largo as f64 } else { 1.0 }
}

/// Número de compás (desde 0) en el que cae un instante, con el inicio ajustado a la semicorchea.
pub fn compas(inicio: f64, bpm: f64, pulsos: f64) -> i64 {
    div_entera(redondear(inicio * bpm / 60.0 * 4.0) / 4.0, pulsos) as i64
}

/// Agrupa las notas que suenan a la vez (acordes): [[índice, …], …] en orden de inicio.
pub fn columnas(notas: &[Nota]) -> Vec<Vec<usize>> {
    let mut orden: Vec<usize> = (0..notas.len()).collect();
    orden.sort_by(|&a, &b| cmp(notas[a][0], notas[b][0]).then(cmp(notas[a][2], notas[b][2])));
    let mut cols: Vec<Vec<usize>> = vec![];
    for i in orden {
        match cols.last_mut() {
            Some(c) if notas[i][0] - notas[c[0]][0] <= UNION_S => c.push(i),
            _ => cols.push(vec![i]),
        }
    }
    cols
}

// ============================ acordes ============================

// Tríadas mayores y menores (los que se escriben en un cancionero). Cada trozo de audio se
// compara con sus plantillas; los de la tonalidad ganan ante la duda y un acorde suelto de un solo
// trozo entre dos iguales se toma por ruido (en la canción, casi siempre es una nota de paso).
pub const INTERVALOS_ACORDE: [(&str, [usize; 3]); 2] = [("", [0, 4, 7]), ("m", [0, 3, 7])];
pub const DE_LA_TONALIDAD: f64 = 0.06; // ventaja de los acordes de la tonalidad
pub const PARECIDO_MIN: f64 = 0.6; // por debajo no se escribe acorde (silencio, ruido o un solo instrumento)
pub const SILENCIO: f64 = 0.08; // un trozo con menos energía que esto (respecto a la mediana) no lleva acorde

/// (raíz 0–11, "" mayor | "m" menor) que mejor explica un cromagrama de 12 valores, o None.
pub fn acorde(croma: &[f64], armadura: i32) -> Option<(i64, &'static str)> {
    let norma = croma.iter().fold(0.0, |s, c| s + c * c).powf(0.5);
    if norma == 0.0 {
        return None;
    }
    let tonica = (armadura * 7).rem_euclid(12) as i64;
    let diatonico = |raiz: i64, tipo: &str| {
        let grados: [i64; 3] = if tipo.is_empty() { [0, 5, 7] } else { [2, 4, 9] };
        grados.iter().any(|d| (tonica + d) % 12 == raiz)
    };
    let parecido = |raiz: i64, tipo: &str, intervalos: &[usize; 3]| {
        let suma = intervalos.iter().fold(0.0, |s, i| s + croma[(raiz as usize + i) % 12]);
        suma / (norma * 3f64.powf(0.5)) + if diatonico(raiz, tipo) { DE_LA_TONALIDAD } else { 0.0 }
    };
    let mut mejor: Option<(f64, i64, &'static str)> = None;
    for raiz in 0..12 {
        for (tipo, intervalos) in &INTERVALOS_ACORDE {
            let tipo: &'static str = tipo;
            let p = parecido(raiz, tipo, intervalos);
            if mejor.is_none_or(|m| p > m.0) {
                mejor = Some((p, raiz, tipo));
            }
        }
    }
    mejor.filter(|m| m.0 >= PARECIDO_MIN).map(|m| (m.1, m.2))
}

/// Acordes de una canción a partir de un cromagrama por trozo (`trozo_s` segundos cada uno, desde 0):
/// [[segundo, raíz, tipo], …] solo donde cambia el acorde.
pub fn acordes(cromas: &[Vec<f64>], trozo_s: f64, armadura: i32) -> Vec<Acorde> {
    let suma = |c: &[f64]| c.iter().fold(0.0, |s, x| s + x);
    let mut energias: Vec<f64> = cromas.iter().map(|c| suma(c)).collect();
    energias.sort_by(|a, b| cmp(*a, *b));
    let mediana = if energias.is_empty() { 0.0 } else { energias[energias.len() / 2] };
    let mut lista: Vec<Option<(i64, &str)>> =
        cromas.iter().map(|c| if suma(c) > SILENCIO * mediana { acorde(c, armadura) } else { None }).collect();
    for k in 1..lista.len().saturating_sub(1) {
        // uno suelto entre dos iguales: ruido
        if lista[k - 1] == lista[k + 1] && lista[k] != lista[k - 1] && lista[k - 1].is_some() {
            lista[k] = lista[k - 1];
        }
    }
    let (mut salida, mut previo) = (vec![], None);
    for (k, a) in lista.iter().enumerate() {
        if let Some((raiz, tipo)) = a
            && a != &previo
        {
            salida.push((redondear_n(k as f64 * trozo_s, 3), *raiz, tipo.to_string()));
        }
        previo = *a;
    }
    salida
}

/// «Do», «Lam», «Fa♯m», «Si♭»: la raíz, deletreada según la tonalidad, y «m» si es menor.
pub fn nombre_acorde(raiz: i64, tipo: &str, armadura: i32) -> String {
    solfeo(60 + raiz, armadura) + tipo
}

/// Todo lo que es una nota, en una línea: «Sol4 · negra con puntillo · empieza en 1,20 s · dura 0,75 s · «sol»».
pub fn descripcion(nota: &Nota, bpm: f64, letra: &str) -> String {
    let [ini, fin, tono, _] = *nota;
    let (fig, puntillo) = figura_y_puntillo(fin - ini, bpm);
    let mut partes = vec![
        nombre_nota(tono as i64, 0),
        format!("{fig}{}", if puntillo { " con puntillo" } else { "" }),
        format!("empieza en {ini:.2} s").replace('.', ","),
        format!("dura {:.2} s", fin - ini).replace('.', ","),
    ];
    if !letra.is_empty() {
        partes.push(format!("«{letra}»"));
    }
    partes.join(" · ")
}

// ============================ el .notas.json ============================

/// Lo guardado sobre las repeticiones: con qué tempos ([segundo, bpm]) se buscaron y los tramos.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct Repeticiones {
    pub tempos: Vec<[f64; 2]>,
    pub tramos: Vec<Repeticion>,
}

fn leer_json(ruta: &Path) -> Resultado<Value> {
    Ok(serde_json::from_str(&std::fs::read_to_string(ruta)?)?)
}

/// El valor de una clave, o el de por defecto si falta o es null (`d.get(clave) or …`).
fn opcional<T: serde::de::DeserializeOwned + Default>(d: &Value, clave: &str) -> Resultado<T> {
    match d.get(clave) {
        None | Some(Value::Null) => Ok(T::default()),
        Some(v) => Ok(serde_json::from_value(v.clone())?),
    }
}

fn bpm_de(d: &Value) -> f64 {
    d.get("bpm").and_then(Value::as_f64).unwrap_or(120.0)
}

/// (bpm, [[inicio, fin, tono, intensidad], …])
pub fn leer_notas(ruta: impl AsRef<Path>) -> Resultado<(f64, Vec<Nota>)> {
    let d = leer_json(ruta.as_ref())?;
    let notas = serde_json::from_value(d.get("notas").ok_or("falta «notas»")?.clone())?;
    Ok((bpm_de(&d), notas))
}

/// Texto bajo cada nota (lista paralela a las notas), o lista vacía si la partitura no lleva letra.
pub fn leer_letra(ruta: impl AsRef<Path>) -> Resultado<Vec<String>> {
    opcional(&leer_json(ruta.as_ref())?, "letra")
}

/// Tempos guardados con la partitura ([[segundo, bpm, indicación], …]); sin cambios, el tempo único.
pub fn leer_tempos(ruta: impl AsRef<Path>) -> Resultado<Vec<Tempo>> {
    let d = leer_json(ruta.as_ref())?;
    Ok(tempos_de(bpm_de(&d), &opcional::<Vec<Tempo>>(&d, "tempos")?))
}

/// [[segundo, raíz, tipo], …] guardados con la partitura (lista vacía si no lleva acordes).
pub fn leer_acordes(ruta: impl AsRef<Path>) -> Resultado<Vec<Acorde>> {
    opcional(&leer_json(ruta.as_ref())?, "acordes")
}

/// Lo guardado sobre las repeticiones, o None si no se han buscado (ver `repeticiones_validas`).
pub fn leer_repeticiones(ruta: impl AsRef<Path>) -> Resultado<Option<Repeticiones>> {
    opcional(&leer_json(ruta.as_ref())?, "repeticiones")
}

/// Las repeticiones guardadas, o None si no hay o se buscaron con otros tempos (los compases serían otros).
pub fn repeticiones_validas(guardadas: Option<&Repeticiones>, tempos: &[Tempo]) -> Option<Vec<Repeticion>> {
    let g = guardadas?;
    let actuales: Vec<[f64; 2]> = tempos.iter().map(|t| [t.segundo, t.bpm]).collect();
    (g.tempos == actuales).then(|| g.tramos.clone())
}

/// Trozos en los que las notas son de los instrumentos y no de la voz: [[inicio, fin], …]
/// Notas del instrumento que acompaña a la voz (segundo pentagrama, sin letra). Vacío si se canta sola o no se canta.
pub fn leer_acompanamiento(ruta: impl AsRef<Path>) -> Resultado<Vec<Nota>> {
    opcional(&leer_json(ruta.as_ref())?, "acompanamiento")
}

pub fn leer_instrumental(ruta: impl AsRef<Path>) -> Resultado<Vec<[f64; 2]>> {
    opcional(&leer_json(ruta.as_ref())?, "instrumental")
}

/// Si la versión debe mostrarse como piano en dos pentagramas.
pub fn leer_piano(ruta: impl AsRef<Path>) -> Resultado<bool> {
    Ok(leer_json(ruta.as_ref())?.get("piano").and_then(Value::as_bool).unwrap_or(false))
}

/// Escribe el .notas.json (UTF-8, igual que el de Python: el de Python se lee aquí y este se lee allí).
/// Las notas van ordenadas, con el inicio y el fin a 4 decimales y el tono entero.
#[allow(clippy::too_many_arguments)]
pub fn guardar_notas(
    ruta: impl AsRef<Path>,
    bpm: f64,
    notas: &[Nota],
    letra: &[String],
    acordes: &[Acorde],
    tempos: &[Tempo],
    piano: bool,
    repeticiones: Option<&[Repeticion]>,
    instrumental: &[[f64; 2]],
    acompanamiento: &[Nota],
) -> Resultado<()> {
    let mut letra = letra.to_vec();
    letra.resize(letra.len().max(notas.len()), String::new());
    // sorted(([a, b, tono, v], letra)): por los cuatro números y, si empatan, por la letra
    let mut filas: Vec<([f64; 2], i64, f64, &String)> =
        notas.iter().enumerate().map(|(i, n)| ([redondear_n(n[0], 4), redondear_n(n[1], 4)], n[2] as i64, n[3], &letra[i])).collect();
    filas.sort_by(|x, y| cmp(x.0[0], y.0[0]).then(cmp(x.0[1], y.0[1])).then(x.1.cmp(&y.1)).then(cmp(x.2, y.2)).then_with(|| x.3.cmp(y.3)));
    let mut datos = serde_json::Map::new();
    datos.insert("bpm".into(), json!(bpm));
    datos.insert("notas".into(), filas.iter().map(|f| json!([f.0[0], f.0[1], f.1, f.2])).collect());
    if letra.iter().any(|l| !l.is_empty()) {
        datos.insert("letra".into(), filas.iter().map(|f| json!(f.3)).collect());
    }
    if !acordes.is_empty() {
        datos.insert("acordes".into(), json!(acordes));
    }
    if !tempos.is_empty() && (tempos.len() > 1 || tempos[0].segundo != 0.0 || tempos[0].texto.as_deref().is_some_and(|t| !t.is_empty())) {
        datos.insert("tempos".into(), json!(tempos));
    }
    if piano {
        datos.insert("piano".into(), json!(true));
    }
    if !instrumental.is_empty() {
        let redondeado: Vec<[f64; 2]> = instrumental.iter().map(|[a, b]| [redondear_n(*a, 4), redondear_n(*b, 4)]).collect();
        datos.insert("instrumental".into(), json!(redondeado));
    }
    if !acompanamiento.is_empty() {
        let mut filas: Vec<Value> = acompanamiento.iter().map(|n| json!([redondear_n(n[0], 4), redondear_n(n[1], 4), n[2] as i64, n[3]])).collect();
        filas.sort_by(|a, b| cmp(a[0].as_f64().unwrap_or(0.0), b[0].as_f64().unwrap_or(0.0)));
        datos.insert("acompanamiento".into(), Value::Array(filas));
    }
    if let Some(tramos) = repeticiones {
        // [] también se guarda: ya se buscaron y no hay
        let tempos_ = tempos_de(bpm, tempos).iter().map(|t| [t.segundo, t.bpm]).collect();
        datos.insert("repeticiones".into(), json!(Repeticiones { tempos: tempos_, tramos: tramos.to_vec() }));
    }
    std::fs::write(ruta, serde_json::to_string(&Value::Object(datos))?)?;
    Ok(())
}
