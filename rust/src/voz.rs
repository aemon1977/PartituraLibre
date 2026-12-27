//! Voz a texto con whisper.cpp (whisper-rs) en CPU: proceso persistente (workers/voz.py).
//!
//! Uso: `voz <modelo ggml | nombre del tamaño>`; órdenes JSON por la entrada estándar, una por línea:
//!   {"id": 1, "audio": "...", "idioma": "es" | "", "cantada": false, "desfase": 0.0, "borrar": false, "palabras": false}
//! `palabras` añade a cada frase el tiempo de cada palabra. `separar` aísla antes la voz de la música con el
//! ejecutable `separar` (mismo directorio que este binario; lo escribe el módulo de separación): `separar <audio>
//! <destino.wav> <pid>`, que emite `progreso {v}`, `fin` o `error {msg}`. `guardar_voz` conserva la voz aislada.
//! `borrar` elimina el audio al terminar.
//!
//! Salida (igual que Python): `listo`, `progreso`, `idioma`, `segmento`, `fin` (con `parada`/`hasta` si se paró)
//! y `error`.
//!
//! Diferencias con faster-whisper que whisper.cpp no tiene (se documentan en el informe de la fase 3b):
//! - `vad_filter` (hablado): sin equivalente aquí; whisper.cpp tiene VAD propio pero pide un modelo Silero GGML aparte.
//! - `compute_type=int8`: los modelos GGML van en f16 (el que publica ggerganov); no hay cuantización en esta ruta.
//! - Reintentos por temperatura: `temperature_inc` es un paso, no una lista: (0, 0.4) pasa a 0, 0.4, 0.8, 1.0
//!   (en equipos modestos se desactiva, como en Python). Los umbrales de caída son el logprob (-1,0) y la entropía
//!   (2,4, en vez de la razón de compresión zlib que usa faster-whisper).
//! - `no_speech_threshold=None` (cantada): se emula con umbral 1,0, que nunca se supera.
//! - `clip_timestamps` (reescucha de huecos): se recorta el audio de cada hueco y se transcribe aparte.
//! - Segmentos: se emiten en directo, según whisper.cpp los produce (callback de segmento nuevo en bruto: el seguro de
//!   whisper-rs no da palabras ni probabilidades); la parada se atiende dentro del cálculo con la función de aborto.
//! - Tiempos por palabra: marcas de tokens de whisper.cpp (heurística), no la alineación DTW de faster-whisper.
//! - `avg_logprob`, `compression_ratio` y `no_speech_prob` se calculan de los tokens y el texto del segmento.
use std::io::{BufRead, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use flate2::Compression;
use flate2::write::ZlibEncoder;
use serde_json::{Value, json};
use whisper_rs_sys as sys;
use whisper_rs::{FullParams, SamplingStrategy, WhisperContext, WhisperContextParameters, WhisperVadParams};

use crate::compat::redondear_n;
use crate::{audio, equipo, letras, rutas, tareas};

/// Haz del equipo normal. Python usa 5; el beam search de whisper.cpp no es el de CTranslate2 y con 5 «voz-es.flac»
/// sale con 35 % de WER frente a faster-whisper (con 3 sale idéntico a ella; con 8 también falla): el caso está en el filo y 3 es
/// lo que mejor reproduce a la referencia en las pruebas (voz-es, jfk y la canción).
const HAZ: i32 = 3;
const SR: u32 = 16_000;
const MENSAJE_CARGA: &str = "Cargando el reconocedor de voz…";

fn emitir(t: &str, datos: Value) {
    let Value::Object(m) = datos else { return };
    let _ = tareas::emitir(t, m);
}

enum Fallo {
    Parada,
    Error(String),
}
fn mal(e: impl std::fmt::Display) -> Fallo { Fallo::Error(e.to_string()) }

/// Un segmento reconocido, en segundos del audio que se le dio.
struct Seg {
    inicio: f64,
    fin: f64,
    texto: String,
    palabras: Vec<(f64, f64, String)>,
    logprob: f64,
    sin_voz: f64,
    compresion: f64,
}

struct Ajustes {
    haz: i32,
    reintentos: bool,
}

/// Hilos de ggml: los de `equipo::hilos_de_calculo`, con tope de 8 (más no acelera y, con el equipo ocupado, los hilos
/// que esperan activamente frenan todo); `PARTITURA_LIBRE_HILOS` lo fija (p. ej. 4 para medir contra Python).
fn hilos() -> usize {
    std::env::var("PARTITURA_LIBRE_HILOS").ok().and_then(|v| v.parse().ok()).filter(|&n| n > 0)
        .unwrap_or_else(|| equipo::hilos_de_calculo().min(8))
}

fn compresion(texto: &str) -> f64 {
    let b = texto.as_bytes();
    let mut z = ZlibEncoder::new(Vec::new(), Compression::default());
    let _ = z.write_all(b);
    let n = z.finish().map_or(0, |v| v.len());
    if n == 0 { 0.0 } else { b.len() as f64 / n as f64 }
}

/// Una pasada de whisper.cpp sobre `muestras` (16 kHz mono); los tiempos salen sumando `base`. `vivo` ve cada segmento
/// en cuanto whisper.cpp lo produce.
#[allow(clippy::too_many_arguments)]
fn pasada(ctx: &WhisperContext, muestras: &[f32], idioma: &str, aj: &Ajustes, cantada: bool, palabras: bool, base: f64,
          contexto: bool, vad: Option<&str>, vivo: &mut dyn FnMut(&Seg)) -> Result<Vec<Seg>, Fallo> {
    let mut st = ctx.create_state().map_err(mal)?;
    // Voz cantada: decodificación voraz (mejor de 5). Con haz, whisper.cpp marca las palabras hasta 4 s fuera de
    // sitio en la canción de prueba (p90 4,3 s frente a 1,4 s) y las primeras sílabas caen antes de la primera nota.
    // (Se probó la alineación DTW de whisper.cpp: tiempos de 0,3 s, pero pierde frases enteras.)
    let mut p = FullParams::new(if aj.haz > 1 && !cantada {
        SamplingStrategy::BeamSearch { beam_size: aj.haz, patience: -1.0 }
    } else {
        SamplingStrategy::Greedy { best_of: if aj.reintentos { 5 } else { 1 } }
    });
    p.set_n_threads(hilos() as i32);
    p.set_language(Some(idioma));
    p.set_translate(false);
    p.set_no_context(!contexto); // condition_on_previous_text
    p.set_print_special(false);
    p.set_print_progress(false);
    p.set_print_realtime(false);
    p.set_print_timestamps(false);
    p.set_token_timestamps(palabras);
    p.set_suppress_blank(true);
    p.set_suppress_nst(true);
    p.set_temperature(0.0);
    p.set_temperature_inc(if aj.reintentos { 0.4 } else { 0.0 });
    p.set_no_speech_thold(if cantada { 1.0 } else { 0.6 });
    if !cantada && vad.is_some() {
        // vad_filter de faster-whisper: umbral 0,5, sin mínimo de voz, 2 s de silencio para cortar, 400 ms de margen
        let mut v = WhisperVadParams::new();
        v.set_threshold(0.5);
        v.set_min_speech_duration(0);
        v.set_min_silence_duration(2000);
        v.set_speech_pad(400);
        p.set_vad_model_path(vad);
        p.enable_vad(true);
        p.set_vad_params(v);
    }
    p.set_abort_callback_safe(|| tareas::parada_pedida(None));
    let mut segs = Vec::new();
    let mut escucha = Escucha { eot: ctx.token_eot(), base, palabras, segs: &mut segs, vivo };
    // SAFETY: `escucha` vive hasta después de `full`, que es quien llama al callback (en este mismo hilo).
    unsafe {
        p.set_new_segment_callback(Some(nuevo_segmento));
        p.set_new_segment_callback_user_data(&mut escucha as *mut Escucha as *mut std::ffi::c_void);
    }
    // Si abortó por la parada se conserva lo ya reconocido; el llamador la detecta por el aviso.
    if let Err(e) = st.full(p, muestras)
        && !tareas::parada_pedida(None)
    {
        return Err(mal(e));
    }
    Ok(segs)
}


/// Estado que el callback de whisper.cpp recibe como `user_data`.
struct Escucha<'a> {
    eot: i32,
    base: f64,
    palabras: bool,
    segs: &'a mut Vec<Seg>,
    vivo: &'a mut dyn FnMut(&Seg),
}

/// Callback de segmento nuevo: construye cada `Seg` (texto, tiempos, palabras y probabilidades) y lo da al momento.
unsafe extern "C" fn nuevo_segmento(ctx: *mut sys::whisper_context, st: *mut sys::whisper_state, n_new: i32, ud: *mut std::ffi::c_void) {
    use std::ffi::CStr;
    let e = unsafe { &mut *(ud as *mut Escucha) };
    let total = unsafe { sys::whisper_full_n_segments_from_state(st) };
    let texto_de = |p: *const std::ffi::c_char| if p.is_null() { String::new() } else { unsafe { CStr::from_ptr(p) }.to_string_lossy().into_owned() };
    for i in (total - n_new).max(0)..total {
        let texto = texto_de(unsafe { sys::whisper_full_get_segment_text_from_state(st, i) }).trim().to_string();
        let (mut lp, mut n, mut pals): (f64, u32, Vec<(f64, f64, String)>) = (0.0, 0, Vec::new());
        for j in 0..unsafe { sys::whisper_full_n_tokens_from_state(st, i) } {
            let d = unsafe { sys::whisper_full_get_token_data_from_state(st, i, j) };
            if d.id >= e.eot { continue; }
            lp += d.plog as f64;
            n += 1;
            if !e.palabras { continue; }
            let pieza = texto_de(unsafe { sys::whisper_full_get_token_text_from_state(ctx, st, i, j) });
            let (a, b) = (e.base + d.t0 as f64 / 100.0, e.base + d.t1 as f64 / 100.0);
            match pals.last_mut() {
                Some(w) if !pieza.starts_with(' ') => { w.2.push_str(&pieza); w.1 = b.max(w.1); }
                _ => pals.push((a, b.max(a), pieza.trim_start().to_string())),
            }
        }
        let ini = e.base + unsafe { sys::whisper_full_get_segment_t0_from_state(st, i) } as f64 / 100.0;
        let fin = e.base + unsafe { sys::whisper_full_get_segment_t1_from_state(st, i) } as f64 / 100.0;
        let pals = pals.into_iter().filter(|w| !w.2.trim().is_empty())
            .map(|(a, b, w)| (a.clamp(ini, fin), b.clamp(ini, fin), w.trim().to_string())).collect();
        let s = Seg { inicio: ini, fin, compresion: compresion(&texto), texto, palabras: pals,
            logprob: if n > 0 { lp / n as f64 } else { -10.0 },
            sin_voz: unsafe { sys::whisper_full_get_segment_no_speech_prob_from_state(st, i) } as f64 };
        (e.vivo)(&s);
        e.segs.push(s);
    }
}

fn idioma_de(ctx: &WhisperContext, muestras: &[f32]) -> Result<(String, f64), Fallo> {
    let mut st = ctx.create_state().map_err(mal)?;
    let hilos = hilos();
    st.pcm_to_mel(&muestras[..muestras.len().min(30 * SR as usize)], hilos).map_err(mal)?;
    let (id, probs) = st.lang_detect(0, hilos).map_err(mal)?;
    let codigo = whisper_rs::get_lang_str(id).unwrap_or("es").to_string();
    Ok((codigo, probs.get(id as usize).copied().unwrap_or(0.0) as f64))
}

/// La separación va en su propio proceso, antes de cargar el reconocedor: los dos juntos no caben holgados en un
/// equipo con poca memoria, y al acabar el proceso el sistema recupera toda la suya.
fn separar_aparte(audio: &str, destino: &Path, id: &Value) -> Result<(), Fallo> {
    let (exe, previos) = rutas::motor("separar");
    if !exe.is_file() {
        return Err(Fallo::Error(format!("no está el separador de voz ({})", exe.display())));
    }
    let mut hijo = Command::new(exe).args(previos).arg(audio).arg(destino).arg(std::process::id().to_string())
        .stdin(Stdio::null()).stdout(Stdio::piped()).spawn().map_err(mal)?;
    let mut fallo = String::new();
    for linea in std::io::BufReader::new(hijo.stdout.take().unwrap()).lines().map_while(Result::ok) {
        if tareas::parada_pedida(None) {
            let _ = hijo.kill();
            let _ = hijo.wait();
            return Err(Fallo::Parada);
        }
        let Ok(ev) = serde_json::from_str::<Value>(&linea) else { continue };
        match ev["t"].as_str() {
            Some("progreso") => {
                let v = ev["v"].as_f64().unwrap_or(0.0);
                emitir("progreso", json!({"id": id, "v": v, "msg": format!("Separando la voz de la música… {:.0} %", v * 100.0)}));
            }
            Some("error") => fallo = ev["msg"].as_str().unwrap_or_default().to_string(),
            _ => {}
        }
    }
    let estado = hijo.wait().map_err(mal)?;
    if tareas::parada_pedida(None) { // el separador se cierra solo (código 1) al ver la parada: no es un fallo
        return Err(Fallo::Parada);
    }
    if !estado.success() || !destino.is_file() {
        return Err(Fallo::Error(if fallo.is_empty() {
            format!("el separador se cerró (código {}); suele ser falta de memoria", estado.code().unwrap_or(-1))
        } else { fallo }));
    }
    Ok(())
}

fn r2(x: f64) -> f64 { redondear_n(x, 2) }

fn segmento(o: &Value, s: &Seg, desfase: f64, cantada: bool, dur: f64, v: Option<f64>) -> Value {
    let pals: Vec<Value> = s.palabras.iter().map(|(a, b, w)| json!([r2(a + desfase), r2(b + desfase), w])).collect();
    json!({"id": o["id"], "inicio": r2(s.inicio + desfase), "fin": r2(s.fin + desfase), "palabras": pals, "texto": s.texto,
           "v": v.unwrap_or_else(|| redondear_n((s.fin / dur.max(0.01)).min(1.0), 3)),
           "dudoso": cantada && s.logprob < -0.65 || letras::es_dudoso(s.logprob, s.sin_voz, s.compresion)})
}

/// Atiende una orden; devuelve `hasta` (dónde se quedó) si la paran.
fn atender(ctx: &mut Option<WhisperContext>, modelo: &Path, o: &Value, aj: &Ajustes, hasta: &mut f64) -> Result<(), Fallo> {
    let cantada = o["cantada"].as_bool().unwrap_or(false);
    let desfase = o["desfase"].as_f64().unwrap_or(0.0);
    let palabras = o["palabras"].as_bool().unwrap_or(false);
    let mut audio_ruta = o["audio"].as_str().ok_or_else(|| mal("falta «audio»"))?.to_string();
    if o["separar"].as_bool().unwrap_or(false) && rutas::motor("separar").0.is_file() {
        emitir("progreso", json!({"id": o["id"], "v": 0.0, "msg": "Separando la voz de la música…"}));
        std::fs::create_dir_all(rutas::temp()).map_err(mal)?;
        let guardar = o["guardar_voz"].as_str().filter(|g| !g.is_empty());
        let destino = guardar.map_or_else(|| rutas::temp().join(format!("voz-separada-{}.wav", std::process::id())), PathBuf::from);
        let r = separar_aparte(&audio_ruta, &destino, &o["id"]);
        audio_ruta = destino.to_string_lossy().into_owned();
        if guardar.is_none() {
            let fin = r.and_then(|_| transcribir(ctx, modelo, o, aj, hasta, &audio_ruta, cantada, desfase, palabras));
            let _ = std::fs::remove_file(&destino);
            return fin;
        }
        r?;
    }
    transcribir(ctx, modelo, o, aj, hasta, &audio_ruta, cantada, desfase, palabras)
}

#[allow(clippy::too_many_arguments)]
fn transcribir(ctx: &mut Option<WhisperContext>, modelo: &Path, o: &Value, aj: &Ajustes, hasta: &mut f64, ruta: &str,
               cantada: bool, desfase: f64, palabras: bool) -> Result<(), Fallo> {
    let parada = || if tareas::parada_pedida(None) { Err(Fallo::Parada) } else { Ok(()) };
    // Voz cantada: sin filtro de silencios (la música lo confunde), sin arrastrar el texto anterior (para que no
    // «rellene» versos) y sin descartar de antemano los tramos que el modelo cree sin voz: se muestran marcados
    // como dudosos, salvo los que son puro relleno.
    emitir("progreso", json!({"id": o["id"], "v": 1.0, "msg": MENSAJE_CARGA}));
    if ctx.is_none() {
        let ruta_m = modelo.to_str().ok_or_else(|| mal("ruta del modelo no válida"))?;
        *ctx = Some(WhisperContext::new_with_params(ruta_m, WhisperContextParameters::default()).map_err(mal)?);
    }
    let ctx = ctx.as_ref().unwrap();
    let muestras = audio::cargar(Path::new(ruta), Some(SR), true).map_err(mal)?.muestras;
    let dur = muestras.len() as f64 / SR as f64;
    let pedido = o["idioma"].as_str().unwrap_or("");
    let (idioma, prob) = if pedido.is_empty() { idioma_de(ctx, &muestras)? } else { (pedido.to_string(), 1.0) };
    emitir("idioma", json!({"id": o["id"], "idioma": idioma, "prob": redondear_n(prob, 3), "dur": redondear_n(dur, 3)}));

    // el detector de voz, si está, junto al modelo (models/whisper)
    let vad = modelo.with_file_name(letras::VAD.archivo).to_str().filter(|r| Path::new(r).is_file()).map(String::from);
    let mut tramos = Vec::new();
    // Como en Python, cada segmento se filtra y se emite en cuanto sale; tras la parada ya no se emite ninguno más.
    pasada(ctx, &muestras, &idioma, aj, cantada, palabras, 0.0, !cantada, vad.as_deref(), &mut |s| {
        if tareas::parada_pedida(None) { return; }
        *hasta = s.fin + desfase;
        // compresión > 2.4: el modelo se ha quedado en bucle («No, no, no…» ×100); el hueco se vuelve a escuchar
        if !s.texto.is_empty() && !(cantada && (letras::es_relleno(&s.texto, s.logprob) || s.compresion > 2.4)) {
            tramos.push((s.inicio, s.fin));
            emitir("segmento", segmento(o, s, desfase, cantada, dur, None));
        }
    })?;
    parada()?;
    // no en el borrador en vivo
    let huecos = if cantada && !o["borrar"].as_bool().unwrap_or(false) { letras::huecos(&tramos, dur) } else { vec![] };
    // Se vuelve a escuchar solo lo que quedó sin letra: cada hueco empieza su propia ventana.
    let mut nuevos = Vec::new();
    for (a, b) in huecos {
        let (i, f) = ((a * SR as f64) as usize, ((b * SR as f64) as usize).min(muestras.len()));
        // Empieza medio segundo antes de que entre la voz: con mucho silencio delante el modelo se queda en bucle.
        let i = muestras[i..f.max(i)].iter().position(|x| x.abs() > 0.02).map_or(f, |p| (i + p).saturating_sub(SR as usize / 2).max(i));
        let a = i as f64 / SR as f64;
        if f > i {
            nuevos.extend(pasada(ctx, &muestras[i..f], &idioma, aj, true, palabras, a, false, None, &mut |_| {})?);
        }
    }
    nuevos.retain(|s| !s.texto.is_empty() && !letras::es_relleno(&s.texto, s.logprob));
    let vale = letras::sin_bucles(&nuevos.iter().map(|s| (s.texto.clone(), s.compresion)).collect::<Vec<_>>());
    for (s, _) in nuevos.iter().zip(vale).filter(|(_, v)| *v) {
        parada()?;
        emitir("segmento", segmento(o, s, desfase, cantada, dur, Some(1.0)));
    }
    Ok(())
}

/// Bucle del proceso. `args`: el primero es el modelo (fichero GGML o nombre de tamaño).
pub fn principal(args: &[String]) -> i32 {
    let Some(m) = args.first() else {
        eprintln!("uso: voz <modelo ggml | tiny|base|small|medium|large-v3>");
        return 2;
    };
    let modelo = if !m.contains(['/', '\\']) && letras::modelo(m).is_some() { letras::archivo_modelo(m) } else { PathBuf::from(m) };
    let modesto = equipo::modesto(None, None);
    let aj = Ajustes { haz: if modesto { 1 } else { HAZ }, reintentos: !modesto };
    let mut ctx: Option<WhisperContext> = None; // se carga con la primera orden, después de separar la voz
    emitir("listo", json!({}));
    for linea in std::io::stdin().lock().lines().map_while(Result::ok) {
        let Ok(o) = serde_json::from_str::<Value>(&linea) else { continue };
        let _ = std::fs::remove_file(tareas::aviso_de_parar(None)); // «parar» vale para la orden en curso
        let mut hasta = 0.0;
        match atender(&mut ctx, &modelo, &o, &aj, &mut hasta) {
            Ok(()) => emitir("fin", json!({"id": o["id"]})),
            Err(Fallo::Parada) => emitir("fin", json!({"id": o["id"], "parada": true, "hasta": r2(hasta)})),
            Err(Fallo::Error(e)) => {
                eprintln!("{e}");
                emitir("error", json!({"id": o["id"], "msg": format!("No se pudo transcribir: {e}")}));
            }
        }
        if let (true, Some(a)) = (o["borrar"].as_bool().unwrap_or(false), o["audio"].as_str()) {
            let _ = std::fs::remove_file(a);
        }
    }
    0
}
