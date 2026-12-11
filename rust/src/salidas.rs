//! Lectura y escritura de MIDI y MusicXML que necesita el worker de notas (`worker_notas`): lo que en Python hacían
//! pretty_midi y music21. Módulo fino sobre `midi` y `musicxml`.
use std::path::Path;

use crate::midi::{self, Ajustes};
use crate::musicxml::{self, Entrada, Importado};
use crate::partituras::Nota;

type R<T> = Result<T, Box<dyn std::error::Error + Send + Sync>>;

/// `.mid` como `pretty_midi.PrettyMIDI(initial_tempo=bpm)` con un instrumento: notas en segundos reales.
pub fn escribir_midi(ruta: &Path, bpm: f64, notas: &[Nota]) -> R<()> {
    let bytes = midi::escribir(notas, bpm, &Ajustes::default()).map_err(|e| e.to_string())?;
    Ok(std::fs::write(ruta, bytes)?)
}

/// `.musicxml` con el ritmo, la letra, los acordes y los tempos de la hoja (ver `musicxml::Entrada`).
pub fn escribir_musicxml(ruta: &Path, e: &Entrada) -> R<()> {
    Ok(std::fs::write(ruta, musicxml::escribir(e))?)
}

/// Lee un MusicXML, MXL o MIDI: notas, tempo, letra y si es de piano.
pub fn leer_partitura(ruta: &Path) -> R<Importado> {
    Ok(musicxml::importar(ruta).map_err(|e| e.to_string())?)
}
