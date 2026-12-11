//! Escribir y leer .mid (sustituye a pretty_midi y mido). Usa el crate `midly`.
//!
//! API:
//! - [`escribir`]`(notas, bpm, &Ajustes) -> Result<Vec<u8>>`: el .mid de `workers/notas.py::escribir` con pretty_midi:
//!   formato 1, 220 ticks por negra, pista 0 con el tempo y el compás 4/4, pista 1 con las notas (canal 0, programa 0).
//!   Las notas son `[inicio s, fin s, tono, intensidad 0-1]` en segundos reales; velocidad = `int(intensidad*127)` entre 1
//!   y 127 y duración mínima de 0,03 s (como en Python). `Ajustes::default()` hace exactamente lo de Python; los
//!   extras (`tempos`, `programa`, `letra`) son opcionales y el worker de notas no los usa.
//! - [`leer`]`(bytes) -> Leido`: todas las notas (en ticks), los tempos, el compás, la armadura y la letra.
//! - [`importar`]`(bytes) -> (notas, bpm, letra, piano)`: lo que devuelve `workers/notas.py::importar` para un .mid
//!   (music21: el primer tempo manda para todo, el tiempo se cuantiza a semicorcheas o tresillos de corchea).
use midly::num::{u4, u7, u15, u24, u28};
use midly::{Format, Header, MetaMessage, MidiMessage, Smf, Timing, TrackEvent, TrackEventKind};

use crate::partituras::Nota;

pub type Resultado<T> = Result<T, Box<dyn std::error::Error>>;

/// Ticks por negra de pretty_midi.
pub const RESOLUCION: u16 = 220;
const INTENSIDAD_LEIDA: f64 = 0.7; // las notas importadas no traen intensidad: la de Python

/// Opciones de escritura; por defecto, las de Python.
#[derive(Default, Clone)]
pub struct Ajustes<'a> {
    /// Cambios de tempo posteriores al inicial: (segundo, pulsos por minuto). Vacío: un solo tempo.
    pub tempos: &'a [(f64, f64)],
    /// Programa MIDI (0 = piano de cola).
    pub programa: u8,
    /// Letra como eventos lyric: (segundo, texto).
    pub letra: &'a [(f64, &'a str)],
}

fn microsegundos(bpm: f64) -> u32 {
    (60e6 / bpm).round() as u32
}

/// Ticks de un segundo, con el mapa de tempos (el primero empieza en 0).
fn ticks(t: f64, mapa: &[(f64, f64)]) -> u64 {
    let (mut tick, mut t0, mut bpm) = (0.0, 0.0, mapa[0].1);
    for &(s, b) in &mapa[1..] {
        if t <= s {
            break;
        }
        tick += (s - t0) * bpm / 60.0 * f64::from(RESOLUCION);
        (t0, bpm) = (s, b);
    }
    (tick + (t - t0).max(0.0) * bpm / 60.0 * f64::from(RESOLUCION)).round() as u64
}

pub fn escribir(notas: &[Nota], bpm: f64, ajustes: &Ajustes) -> Resultado<Vec<u8>> {
    let mut mapa: Vec<(f64, f64)> = vec![(0.0, bpm)];
    let mut extra = ajustes.tempos.to_vec();
    extra.sort_by(|a, b| a.0.total_cmp(&b.0));
    mapa.extend(extra.iter().filter(|t| t.0 > 0.0));

    let mut cero: Vec<TrackEvent> = vec![TrackEvent { delta: u28::new(0), kind: TrackEventKind::Meta(MetaMessage::TimeSignature(4, 2, 24, 8)) }];
    let mut con_tick = vec![(0u64, 0u8, MetaMessage::Tempo(u24::new(microsegundos(bpm))))];
    for &(s, b) in &mapa[1..] {
        con_tick.push((ticks(s, &mapa), 1, MetaMessage::Tempo(u24::new(microsegundos(b)))));
    }
    con_tick.sort_by_key(|e| (e.0, e.1));
    let mut previo = 0;
    cero.insert(0, TrackEvent { delta: u28::new(0), kind: TrackEventKind::Meta(con_tick[0].2) });
    for (tick, _, m) in &con_tick[1..] {
        cero.push(TrackEvent { delta: u28::new((tick - previo) as u32), kind: TrackEventKind::Meta(*m) });
        previo = *tick;
    }
    cero.push(TrackEvent { delta: u28::new(0), kind: TrackEventKind::Meta(MetaMessage::EndOfTrack) });

    // (tick, orden, evento): a igual tick, primero los fin de nota y luego los inicios
    enum Ev<'a> {
        Programa,
        Letra(&'a str),
        Fin(u8),
        Inicio(u8, u8),
    }
    let mut eventos: Vec<(u64, u8, Ev)> = vec![(0, 0, Ev::Programa)];
    for n in notas {
        let ini = ticks(n[0], &mapa);
        let fin = ticks(n[1].max(n[0] + 0.03), &mapa).max(ini + 1);
        let vel = ((n[3] * 127.0) as i64).clamp(1, 127) as u8;
        let tono = (n[2] as i64).clamp(0, 127) as u8;
        eventos.push((ini, 2, Ev::Inicio(tono, vel)));
        eventos.push((fin, 1, Ev::Fin(tono)));
    }
    for (t, texto) in ajustes.letra {
        eventos.push((ticks(*t, &mapa), 1, Ev::Letra(texto)));
    }
    eventos.sort_by_key(|e| (e.0, e.1));
    let canal = u4::new(0);
    let mut pista = vec![];
    let mut previo = 0;
    for (tick, _, e) in &eventos {
        let kind = match e {
            Ev::Programa => TrackEventKind::Midi { channel: canal, message: MidiMessage::ProgramChange { program: u7::new(ajustes.programa.min(127)) } },
            Ev::Letra(t) => TrackEventKind::Meta(MetaMessage::Lyric(t.as_bytes())),
            Ev::Fin(k) => TrackEventKind::Midi { channel: canal, message: MidiMessage::NoteOff { key: u7::new(*k), vel: u7::new(0) } },
            Ev::Inicio(k, v) => TrackEventKind::Midi { channel: canal, message: MidiMessage::NoteOn { key: u7::new(*k), vel: u7::new(*v) } },
        };
        pista.push(TrackEvent { delta: u28::new((tick - previo) as u32), kind });
        previo = *tick;
    }
    pista.push(TrackEvent { delta: u28::new(0), kind: TrackEventKind::Meta(MetaMessage::EndOfTrack) });

    let mut smf = Smf::new(Header::new(Format::Parallel, Timing::Metrical(u15::new(RESOLUCION))));
    smf.tracks = vec![cero, pista];
    let mut salida = vec![];
    smf.write_std(&mut salida)?;
    Ok(salida)
}

/// Una nota leída, en ticks.
#[derive(Clone, Debug, PartialEq)]
pub struct NotaLeida {
    pub inicio: u64,
    pub fin: u64,
    pub tono: u8,
    pub velocidad: u8,
    pub canal: u8,
    pub pista: usize,
}

#[derive(Clone, Debug, Default)]
pub struct Leido {
    /// Ticks por negra.
    pub resolucion: u16,
    /// (tick, pulsos por minuto de la negra), en orden de pista y de tick.
    pub tempos: Vec<(u64, f64)>,
    /// Compás (numerador, denominador) del primer evento de compás.
    pub compas: Option<(u8, u8)>,
    /// Armadura en quintas (+ sostenidos, − bemoles) del primer evento de armadura.
    pub armadura: Option<i8>,
    /// Notas ordenadas por inicio, tono.
    pub notas: Vec<NotaLeida>,
    /// (tick, texto) de los eventos lyric.
    pub letra: Vec<(u64, String)>,
    /// Programas MIDI usados.
    pub programas: Vec<u8>,
}

pub fn leer(bytes: &[u8]) -> Resultado<Leido> {
    let smf = Smf::parse(bytes)?;
    let resolucion = match smf.header.timing {
        Timing::Metrical(t) => t.as_int(),
        Timing::Timecode(fps, sub) => (fps.as_f32() * f32::from(sub)).round() as u16, // sin negra: aproximación
    };
    let mut leido = Leido { resolucion, ..Default::default() };
    for (p, pista) in smf.tracks.iter().enumerate() {
        let mut tick = 0u64;
        let mut abiertas: Vec<(u8, u8, u64, u8)> = vec![]; // canal, tono, inicio, velocidad
        for e in pista {
            tick += u64::from(e.delta.as_int());
            match e.kind {
                TrackEventKind::Meta(MetaMessage::Tempo(us)) => leido.tempos.push((tick, 60e6 / f64::from(us.as_int()))),
                TrackEventKind::Meta(MetaMessage::TimeSignature(n, d, _, _)) => {
                    leido.compas.get_or_insert((n, 1u8 << d.min(7)));
                }
                TrackEventKind::Meta(MetaMessage::KeySignature(a, _)) => {
                    leido.armadura.get_or_insert(a);
                }
                TrackEventKind::Meta(MetaMessage::Lyric(t)) => leido.letra.push((tick, String::from_utf8_lossy(t).into_owned())),
                TrackEventKind::Midi { channel, message } => {
                    let canal = channel.as_int();
                    match message {
                        MidiMessage::ProgramChange { program } => leido.programas.push(program.as_int()),
                        MidiMessage::NoteOn { key, vel } if vel.as_int() > 0 => {
                            abiertas.push((canal, key.as_int(), tick, vel.as_int()));
                        }
                        MidiMessage::NoteOn { key, .. } | MidiMessage::NoteOff { key, .. } => {
                            // la más antigua de ese tono y canal (FIFO, como pretty_midi)
                            if let Some(i) = abiertas.iter().position(|a| a.0 == canal && a.1 == key.as_int()) {
                                let (c, k, ini, v) = abiertas.remove(i);
                                leido.notas.push(NotaLeida { inicio: ini, fin: tick, tono: k, velocidad: v, canal: c, pista: p });
                            }
                        }
                        _ => {}
                    }
                }
                _ => {}
            }
        }
        for (c, k, ini, v) in abiertas {
            leido.notas.push(NotaLeida { inicio: ini, fin: tick.max(ini), tono: k, velocidad: v, canal: c, pista: p });
        }
    }
    leido.notas.sort_by_key(|n| (n.inicio, n.tono, n.fin));
    Ok(leido)
}

fn redondear7(x: f64) -> f64 {
    (x * 1e7).round() / 1e7
}

/// `bestMatch` de music21: el múltiplo de 1/4 o de 1/3 más cercano a `objetivo` (negras), como (negras, doceavos).
/// Con `hueco` (en doceavos) prefiere el que deje menos hueco hasta el siguiente elemento.
type Candidato = ((f64, f64, f64), (f64, i64));

fn mejor_ajuste(objetivo: f64, cero_permitido: bool, hueco12: i64) -> (f64, i64) {
    let mut mejor: Option<Candidato> = None;
    for div in [4i64, 3] {
        let unidad = 1.0 / div as f64;
        let mult = (objetivo / unidad).floor();
        let (bajo, alto) = (unidad * mult, unidad * (mult + 1.0));
        let (mut k, mut error) = if bajo <= objetivo && objetivo <= bajo + unidad / 2.0 {
            (mult as i64, redondear7(objetivo - bajo))
        } else {
            (mult as i64 + 1, redondear7(alto - objetivo))
        };
        if !cero_permitido && k == 0 {
            k = 1;
            error = redondear7(objetivo - unidad).abs();
        }
        let doce = k * (12 / div);
        let resto = if (hueco12 as f64 / 12.0) % unidad == 0.0 { 0.0 } else { ((hueco12 - doce) as f64 / 12.0).max(0.0) };
        let clave = (resto, error, unidad);
        let valor = (k as f64 / div as f64, doce);
        if mejor.as_ref().is_none_or(|m| (clave.0.total_cmp(&m.0.0).then(clave.1.total_cmp(&m.0.1)).then(clave.2.total_cmp(&m.0.2))).is_lt()) {
            mejor = Some((clave, valor));
        }
    }
    mejor.unwrap().1
}

/// (notas, bpm, letra, piano) como `workers/notas.py::importar`. Las notas, en segundos con el primer tempo.
pub fn importar(bytes: &[u8]) -> Resultado<(Vec<Nota>, i64, Vec<String>, bool)> {
    let m = leer(bytes)?;
    let bpm = m.tempos.first().map_or(120.0, |t| t.1);
    let bpm = if bpm > 0.0 { crate::compat::redondear(bpm) as i64 } else { 120 };
    let negra = f64::from(m.resolucion.max(1));
    // como music21: por pista, las notas casi simultáneas con el mismo final forman un acorde (con el final de la
    // última), y se cuantiza el inicio y la duración mirando dónde empieza el siguiente elemento
    let tolerancia = negra / 4.0;
    let mut filas: Vec<(Nota, String)> = vec![];
    let pistas: std::collections::BTreeSet<usize> = m.notas.iter().map(|n| n.pista).collect();
    for pista in pistas {
        let notas: Vec<&NotaLeida> = m.notas.iter().filter(|n| n.pista == pista).collect();
        let mut hecha = vec![false; notas.len()];
        let mut elementos: Vec<(f64, f64, Vec<u8>)> = vec![]; // inicio, duración (negras), tonos
        for i in 0..notas.len() {
            if hecha[i] {
                continue;
            }
            let mut grupo = vec![i];
            for j in i + 1..notas.len() {
                if (notas[j].inicio as f64 - notas[i].inicio as f64).abs() >= tolerancia {
                    break;
                }
                if (notas[j].fin as f64 - notas[i].fin as f64).abs() > tolerancia {
                    continue;
                }
                grupo.push(j);
                hecha[j] = true;
            }
            let ultima = notas[*grupo.last().unwrap()];
            elementos.push((
                notas[i].inicio as f64 / negra,
                ultima.fin.saturating_sub(ultima.inicio) as f64 / negra,
                grupo.iter().map(|&g| notas[g].tono).collect(),
            ));
        }
        elementos.sort_by(|a, b| a.0.total_cmp(&b.0));
        for (k, (inicio, dur, tonos)) in elementos.iter().enumerate() {
            let (ini, ini12) = mejor_ajuste(*inicio, true, 0);
            let siguiente = elementos[k + 1..].iter().map(|e| mejor_ajuste(e.0, true, 0)).find(|m| m.0 > ini);
            let hueco = siguiente.map_or(0, |m| m.1 - ini12);
            let (dur, _) = mejor_ajuste(*dur, false, hueco);
            let s = |q: f64| crate::compat::redondear_n(q * 60.0 / bpm as f64, 4);
            let fin = ini * 60.0 / bpm as f64 + dur * 60.0 / bpm as f64;
            for t in tonos {
                filas.push(([s(ini), crate::compat::redondear_n(fin, 4), f64::from(*t), INTENSIDAD_LEIDA], String::new()));
            }
        }
    }
    filas.sort_by(|a, b| a.0[0].total_cmp(&b.0[0]).then(a.0[1].total_cmp(&b.0[1])).then(a.0[2].total_cmp(&b.0[2])));
    let piano = m.programas.iter().any(|&p| p <= 5);
    let (notas, letra) = filas.into_iter().unzip();
    Ok((notas, bpm, letra, piano))
}
