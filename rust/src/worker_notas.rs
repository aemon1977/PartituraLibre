//! Audio -> notas -> MIDI -> MusicXML (workers/notas.py). Uso: `notas '<orden JSON>'`, con `cmd` = `transcribir`, `regenerar`,
//! `importar`, `compases`, `instrumental` o `vivo` (esta última recibe un segmento por línea en la entrada estándar).
//! Protocolo (un objeto JSON por línea en la salida): `progreso {v, msg}`, `fin {...}` y `error {msg}`; `listo` y `notas` en `vivo`.
//! Todo audio se decodifica una sola vez y se reparte entre los análisis (`audio::Decodificado`).
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use serde_json::{Map, Value, json};

use crate::audio::Decodificado;
use crate::compat::redondear_n;
use crate::notas::{self, Control, TROZO_S};
use crate::partituras::{self, Acorde, Nota, Palabra, Repeticion, Tempo};
use crate::musicxml::Entrada;
use crate::salidas;
use crate::{analisis, rutas, tareas};

type R<T> = Result<T, Box<dyn std::error::Error + Send + Sync>>;

fn emitir(t: &str, datos: Value) {
    let _ = tareas::emitir(t, datos.as_object().cloned().unwrap_or_default());
}

fn prog(v: f64, msg: &str) { emitir("progreso", json!({"v": v, "msg": msg})) }

fn control<'a>() -> Control<'a> {
    Control { progreso: Some(Box::new(prog)), parar: Some(Box::new(|| tareas::parada_pedida(None))) }
}

/// `bool(o.get(clave))` de Python.
fn verdad(o: &Value, k: &str) -> bool {
    match &o[k] {
        Value::Null => false,
        Value::Bool(b) => *b,
        Value::Number(n) => n.as_f64().is_some_and(|x| x != 0.0),
        Value::String(s) => !s.is_empty(),
        Value::Array(a) => !a.is_empty(),
        Value::Object(m) => !m.is_empty(),
    }
}

/// Un tempo como lo escribía Python: entero si lo es.
fn numero(x: f64) -> Value { if x.fract() == 0.0 && x.abs() < 1e15 { json!(x as i64) } else { json!(x) } }

fn texto<'a>(o: &'a Value, k: &str) -> R<&'a str> { o[k].as_str().ok_or_else(|| format!("falta «{k}»").into()) }

/// Cada archivo de audio se decodifica una vez, aunque lo usen varios análisis.
#[derive(Default)]
struct Audios(HashMap<PathBuf, Arc<Decodificado>>);

impl Audios {
    fn de(&mut self, ruta: &str) -> R<Arc<Decodificado>> {
        if let Some(d) = self.0.get(Path::new(ruta)) { return Ok(d.clone()); }
        let d = Arc::new(Decodificado::leer(Path::new(ruta))?);
        self.0.insert(PathBuf::from(ruta), d.clone());
        Ok(d)
    }
    /// Mono a 22,05 kHz, lo que usan acordes, tempos, repeticiones y compases.
    fn mono(&mut self, ruta: &str) -> R<Arc<Vec<f32>>> { Ok(self.de(ruta)?.mono(analisis::SR)?) }
}

/// Las notas cantadas (con su letra) y las de los instrumentos (sin ella), en orden.
pub fn con_instrumental(notas: &[Nota], letra: &[String], nuevas: &[Nota]) -> (Vec<Nota>, Vec<String>) {
    let mut filas: Vec<(Nota, String)> = notas.iter().enumerate().map(|(i, n)| (*n, letra.get(i).cloned().unwrap_or_default())).collect();
    filas.extend(nuevas.iter().map(|n| (*n, String::new())));
    filas.sort_by(|a, b| a.0[0].total_cmp(&b.0[0])); // estable, como sorted()
    filas.into_iter().unzip()
}

/// Las repeticiones de la partitura. Con audio (`cancion`) se comparan los sonidos; una canción cantada necesita además
/// su voz aislada: sin ella no se puede saber si se canta la misma melodía (None: sin buscar).
fn buscar_repeticiones(audios: &mut Audios, notas: &[Nota], tempos: &[Tempo], cantada: bool, cancion: Option<&str>, voz: Option<&str>)
    -> Option<Vec<Repeticion>> {
    let Some(cancion) = cancion else { return Some(partituras::repeticiones_escritas(notas, tempos)) };
    if cantada && voz.is_none() { return None; }
    prog(0.91, "Buscando las partes que se repiten");
    let hecho: R<Vec<Repeticion>> = (|| {
        let x = audios.mono(cancion)?;
        let v = if cantada { Some(audios.mono(voz.unwrap_or_default())?) } else { None };
        analisis::detectar_repeticiones(&x, notas, tempos, v.as_ref().map(|v| v.as_slice()))
    })();
    match hecho {
        Ok(r) => Some(r), // sin repeticiones la partitura sigue siendo válida: solo ocupa más
        Err(e) => {
            eprintln!("No se pudieron buscar las repeticiones: {e}");
            None
        }
    }
}

/// Lo que `escribir` recibe, además de las notas.
struct Escritura<'a> {
    carpeta: &'a str,
    nombre: &'a str,
    titulo: &'a str,
    clave: &'a str,
    nombres: bool,
    letra: &'a [String],
    armadura: Option<i32>,
    acordes: &'a [Acorde],
    tempos: &'a [Tempo],
    piano: bool,
    sobre: Option<&'a str>,
    repeticiones: Option<&'a [Repeticion]>,
    instrumental: &'a [[f64; 2]],
    acompanamiento: &'a [Nota],
}

/// Escribe nombre.notas.json, nombre.mid y nombre.musicxml sin pisar nada; con `sobre` (nombre base de una versión que ya
/// existe), la reemplaza. El MIDI suena como se tocó (segundos reales); el MusicXML lleva el ritmo de la hoja.
fn escribir(notas: &[Nota], bpm: f64, e: &Escritura) -> R<Value> {
    let tempos = partituras::tempos_de(bpm, e.tempos);
    let carpeta = Path::new(e.carpeta);
    let base = match e.sobre {
        Some(s) => carpeta.join(s),
        None => rutas::ruta_unica(carpeta, e.nombre, ".mid", &[".musicxml", ".notas.json"]).with_extension(""),
    };
    let con = |ext: &str| -> PathBuf { let mut s = base.clone().into_os_string(); s.push(ext); PathBuf::from(s) };
    let (f_notas, f_mid, f_xml) = (con(".notas.json"), con(".mid"), con(".musicxml"));
    let (p_notas, p_mid, p_xml) = (con(".notas.json.parcial"), con(".mid.parcial"), con(".musicxml.parcial"));

    let cantadas = partituras::cantadas(notas, e.instrumental);
    let armadura = e.armadura.unwrap_or_else(|| partituras::tonalidad(&cantadas).0);
    partituras::guardar_notas(&p_notas, bpm, notas, e.letra, e.acordes, &tempos, e.piano, e.repeticiones, e.instrumental, e.acompanamiento)
        .map_err(|e| e.to_string())?;
    salidas::escribir_midi(&p_mid, bpm, &[notas, e.acompanamiento].concat())?;
    prog(0.93, "Creando MusicXML");
    salidas::escribir_musicxml(&p_xml, &Entrada {
        notas, bpm, titulo: e.titulo, clave: e.clave, nombres: e.nombres, letra: e.letra, armadura: Some(armadura), acordes: e.acordes,
        tempos: &tempos, piano: e.piano, instrumental: e.instrumental, acompanamiento: e.acompanamiento,
    })?;
    for (p, f) in [(&p_notas, &f_notas), (&p_mid, &f_mid), (&p_xml, &f_xml)] {
        tareas::reemplazar(p, f)?;
    }
    let nombre = |f: &Path| f.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    Ok(json!({"midi": nombre(&f_mid), "musicxml": nombre(&f_xml), "notas": nombre(&f_notas), "bpm": numero(bpm), "n": notas.len(),
              "sobre": e.sobre.is_some(), "con_letra": e.letra.iter().filter(|t| !t.is_empty()).count(), "acordes": e.acordes.len(),
              "cambios_de_tempo": tempos.iter().skip(1).filter(|t| t.texto.is_some()).count(),
              "repeticiones": e.repeticiones.map_or(0, |r| r.len())}))
}

fn palabras(o: &Value) -> Vec<Palabra> {
    o["palabras"].as_array().map(|a| a.iter().filter_map(|p| Some((p[0].as_f64()?, p[1].as_f64()?, p[2].as_str()?.to_string()))).collect()).unwrap_or_default()
}

fn compases(o: &Value, audios: &mut Audios) -> R<i32> {
    prog(0.1, "Buscando el pulso y los compases");
    let cancion = texto(o, "cancion")?;
    let Some(tempos) = notas::ajustar_compases_mono(&audios.mono(cancion)?) else {
        emitir("error", json!({"msg": "No se encontró un pulso claro de 4 tiempos por compás. La partitura no ha cambiado."}));
        return Ok(1);
    };
    prog(0.5, "Buscando los acordes");
    let acordes = if verdad(o, "acordes") {
        analisis::detectar_acordes(&audios.mono(cancion)?, &tempos, o["armadura"].as_i64().unwrap_or(0) as i32)?
    } else { vec![] };
    emitir("fin", json!({"tempos": tempos, "acordes": acordes}));
    Ok(0)
}

fn instrumental(o: &Value, audios: &mut Audios) -> R<i32> {
    prog(0.0, "Buscando los instrumentos donde nadie canta");
    let cantadas = partituras::leer_notas(texto(o, "notas")?).map_err(|e| e.to_string())?.1;
    let (nuevas, tramos) = notas::detectar_instrumental(&*audios.de(texto(o, "cancion")?)?, &cantadas, None, (0.0, 0.9), &mut control())?;
    if nuevas.is_empty() {
        emitir("error", json!({"msg": "No se encontró una melodía de los instrumentos en los huecos sin voz. La partitura no ha cambiado."}));
        return Ok(1);
    }
    let nuevas: Vec<Value> = nuevas.iter().map(|n| json!([n[0], n[1], n[2] as i64, n[3]])).collect();
    emitir("fin", json!({"nuevas": nuevas, "instrumental": tramos}));
    Ok(0)
}

/// Lo que se escribe: notas, tempo, letra y todo lo demás, venga de un audio, de una partitura o de las notas guardadas.
struct Partitura {
    notas: Vec<Nota>,
    bpm: f64,
    letra: Vec<String>,
    piano: bool,
    acordes: Vec<Acorde>,
    tempos: Vec<Tempo>,
    instrumental: Vec<[f64; 2]>,
    acompanamiento: Vec<Nota>,
    parada_en: Option<f64>,
    ia: Option<&'static str>,
}

fn transcribir(o: &Value, audios: &mut Audios) -> R<Result<Partitura, &'static str>> {
    let audio = texto(o, "audio")?;
    let dec = audios.de(audio)?;
    prog(0.0, "Cargando el motor Basic Pitch");
    let melodia = verdad(o, "melodia");
    let trozo_s = o["trozo_s"].as_f64().unwrap_or(TROZO_S);
    let hasta = o["hasta"].as_f64();
    let mut ctl = control();
    let (mut notas, estimado, final_, ia) = if melodia {
        notas::detectar_canto(&dec, Path::new(audio), trozo_s, hasta, &mut ctl, &analisis::estimar_bpm)?
    } else {
        let (n, b, f) = notas::detectar_dec(&dec, trozo_s, None, hasta, (0.0, 0.9), "Analizado", &mut ctl, &analisis::estimar_bpm)?;
        (n, b, f, "Basic Pitch")
    };
    let parada = tareas::parada_pedida(None) || o["hasta"].as_f64().is_some();
    let fijo = verdad(o, "bpm");
    let mut bpm = if fijo { o["bpm"].as_f64().unwrap_or(0.0) } else { estimado as f64 };
    let mut tramos = vec![];
    let mut letra: Vec<String>;
    let mut acompanamiento = vec![];
    if melodia { // voz aislada: una sola línea, como se canta, y una sílaba por nota
        (notas, letra) = partituras::letra_cantada(&notas, &palabras(o));
        // ¿Suena algo más que la voz? Entonces va en su propio pentagrama, debajo de la voz.
        if !notas.is_empty() && let Some(mezcla) = o["acordes_de"].as_str().filter(|s| !s.is_empty()) {
            prog(0.84, "Buscando si hay instrumentos además de la voz");
            let (x, voz) = (audios.mono(mezcla)?, audios.mono(audio)?);
            if let Some(resto) = notas::resto_sin_voz(&x, &voz) {
                acompanamiento = notas::detectar_acompanamiento(&resto, analisis::SR, (0.84, 0.87), &mut ctl)?;
                if let Some(f) = parada.then_some(final_) { acompanamiento.retain(|n| n[0] < f); }
            }
        }
        if !notas.is_empty() && acompanamiento.is_empty() && verdad(o, "instrumental") && verdad(o, "acordes_de") {
            let hecho: R<_> = (|| {
                let cancion = audios.de(texto(o, "acordes_de")?)?;
                notas::detectar_instrumental(&cancion, &notas, parada.then_some(final_), (0.85, 0.87), &mut ctl)
            })();
            match hecho {
                Ok((nuevas, t)) => {
                    (notas, letra) = con_instrumental(&notas, &letra, &nuevas);
                    tramos = t;
                }
                Err(e) => eprintln!("No se pudieron escribir los instrumentos: {e}"), // sin ellas la partitura sigue siendo válida
            }
        }
    } else {
        letra = partituras::asignar_letra(&notas, &palabras(o));
    }
    let mut tempos = partituras::tempos_de(bpm, &[]);
    if !notas.is_empty() && !fijo { // tempo automático: también sus cambios a lo largo de la canción
        prog(0.88, "Midiendo el tempo");
        let musica = o["acordes_de"].as_str().filter(|s| !s.is_empty()).unwrap_or(audio);
        let x = audios.mono(musica)?;
        let medidos = match notas::ajustar_compases_mono(&x).filter(|t| !t.is_empty()) {
            Some(t) => t,
            None => analisis::detectar_tempos(&x, bpm as i64),
        };
        tempos = medidos.into_iter().filter(|t| t.segundo < final_).collect();
        bpm = tempos.first().ok_or("no queda ningún tempo antes del final analizado")?.bpm;
    }
    let mut acordes = vec![];
    if !notas.is_empty() && verdad(o, "acordes_de") {
        prog(0.9, "Buscando los acordes");
        let armadura = match o["armadura"].as_i64() {
            Some(a) => a as i32,
            None => partituras::tonalidad(&partituras::cantadas(&notas, &tramos)).0,
        };
        acordes = analisis::detectar_acordes(&audios.mono(texto(o, "acordes_de")?)?, &tempos, armadura)?;
        acordes.retain(|a| a.0 < final_);
    }
    if notas.is_empty() && parada {
        return Ok(Err("Parado antes de analizar nada: no había nada que conservar. El audio original se conserva."));
    }
    if notas.is_empty() {
        return Ok(Err("No se detectó ninguna nota. Comprueba que el audio tiene una melodía audible; la grabación original se conserva."));
    }
    Ok(Ok(Partitura {
        piano: !melodia && partituras::necesita_dos_claves(&notas), notas, bpm, letra, acordes, tempos, instrumental: tramos, acompanamiento,
        parada_en: parada.then_some(final_), ia: Some(ia),
    }))
}

fn regenerar(o: &Value) -> R<Partitura> {
    let ruta = texto(o, "notas")?;
    let e = |e: Box<dyn std::error::Error>| e.to_string();
    let (bpm_guardado, notas) = partituras::leer_notas(ruta).map_err(e)?;
    let bpm = if verdad(o, "bpm") { o["bpm"].as_f64().unwrap_or(0.0) } else { bpm_guardado };
    Ok(Partitura {
        notas, bpm, letra: partituras::leer_letra(ruta).map_err(e)?, piano: partituras::leer_piano(ruta).map_err(e)?,
        acordes: partituras::leer_acordes(ruta).map_err(e)?, tempos: partituras::leer_tempos(ruta).map_err(e)?,
        instrumental: partituras::leer_instrumental(ruta).map_err(e)?, acompanamiento: partituras::leer_acompanamiento(ruta).map_err(e)?,
        parada_en: None, ia: None,
    })
}

fn trabajar(o: &Value) -> R<i32> {
    let cmd = texto(o, "cmd")?;
    let mut audios = Audios::default();
    match cmd {
        "vivo" => return notas::en_vivo(std::io::stdin().lock(), &mut std::io::stdout().lock()),
        "compases" => return compases(o, &mut audios),
        "instrumental" => return instrumental(o, &mut audios),
        _ => {}
    }
    let transcribe = cmd == "transcribir";
    let p = match cmd {
        "transcribir" => match transcribir(o, &mut audios)? {
            Ok(p) => p,
            Err(msg) => {
                emitir("error", json!({"msg": msg}));
                return Ok(1);
            }
        },
        "importar" => {
            prog(0.2, "Leyendo la partitura");
            let i = salidas::leer_partitura(Path::new(texto(o, "partitura")?))?;
            if i.notas.is_empty() {
                emitir("error", json!({"msg": "Ese archivo no contiene notas que se puedan editar."}));
                return Ok(1);
            }
            Partitura { notas: i.notas, bpm: i.bpm as f64, letra: i.letra, piano: i.piano, acordes: vec![], tempos: vec![],
                        instrumental: vec![], acompanamiento: vec![], parada_en: None, ia: None }
        }
        _ => regenerar(o)?,
    };
    let tempos_completos = partituras::tempos_de(p.bpm, &p.tempos);
    let guardadas = if cmd == "regenerar" {
        partituras::leer_repeticiones(texto(o, "notas")?).map_err(|e| e.to_string())?
    } else { None };
    let repeticiones = match partituras::repeticiones_validas(guardadas.as_ref(), &tempos_completos) {
        Some(r) => Some(r),
        None => {
            let (cantada, cancion, voz) = if transcribe {
                let audio = texto(o, "audio")?;
                (verdad(o, "melodia"), Some(o["acordes_de"].as_str().filter(|s| !s.is_empty()).unwrap_or(audio)),
                 if verdad(o, "melodia") { Some(audio) } else { o["voz"].as_str() })
            } else {
                (p.letra.iter().any(|t| !t.is_empty()), o["cancion"].as_str().filter(|s| !s.is_empty()), o["voz"].as_str())
            };
            buscar_repeticiones(&mut audios, &p.notas, &tempos_completos, cantada, cancion, voz)
        }
    };
    let nombre = texto(o, "nombre")?;
    let mut fin = escribir(&p.notas, p.bpm, &Escritura {
        carpeta: texto(o, "carpeta")?, nombre, titulo: o["titulo"].as_str().unwrap_or(nombre), clave: o["clave"].as_str().unwrap_or(""),
        nombres: verdad(o, "nombres"), letra: &p.letra, armadura: o["armadura"].as_i64().map(|a| a as i32), acordes: &p.acordes,
        tempos: &p.tempos, piano: p.piano, sobre: if cmd == "regenerar" { o["sobre"].as_str().filter(|s| !s.is_empty()) } else { None },
        repeticiones: repeticiones.as_deref(), instrumental: &p.instrumental, acompanamiento: &p.acompanamiento,
    })?;
    let m: &mut Map<String, Value> = fin.as_object_mut().expect("objeto");
    if let Some(f) = p.parada_en {
        m.insert("parada".into(), json!(true));
        m.insert("hasta".into(), json!(redondear_n(f, 1)));
    }
    if let Some(ia) = p.ia { m.insert("ia".into(), json!(ia)); }
    emitir("fin", fin);
    Ok(0)
}

/// Punto de entrada del proceso: `args[0]` es la orden en JSON.
pub fn principal(args: &[String]) -> i32 {
    let Some(o) = args.first().and_then(|a| serde_json::from_str::<Value>(a).ok()) else {
        eprintln!("uso: notas '<orden JSON>'");
        return 2;
    };
    let _ = std::fs::create_dir_all(rutas::temp());
    match trabajar(&o) {
        Ok(c) => c,
        Err(e) => {
            eprintln!("{e}");
            emitir("error", json!({"msg": format!("Falló la conversión: {e}")}));
            1
        }
    }
}
