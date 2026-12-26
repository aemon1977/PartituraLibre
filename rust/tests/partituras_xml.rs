//! MusicXML y MIDI contra las salidas de referencia del Python real (music21 y pretty_midi, referencia/).
//! La comparación es semántica: se leen los dos MusicXML con `musicxml::leer` y se comparan, por compás y posición,
//! las notas (tono, figura, puntillo, ligaduras), los silencios, las sílabas, los cifrados, los tempos, la armadura,
//! la clave y la barra final. El resumen de cada caso sale por stderr.
use std::collections::BTreeMap;
use std::path::PathBuf;

use partitura_libre::midi;
use partitura_libre::musicxml::{self, Elemento, Entrada, Partitura};
use partitura_libre::partituras as p;
use serde_json::Value;

fn raiz() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("referencia")
}

fn json(ruta: &std::path::Path) -> Value {
    serde_json::from_str(&std::fs::read_to_string(ruta).unwrap_or_else(|e| panic!("{}: {e}", ruta.display()))).unwrap()
}

/// Cuántas claves hay en las dos listas (multiconjunto): (coinciden, en la referencia, en la nuestra).
fn cruzar<K: Ord + Clone>(referencia: &[K], nuestra: &[K]) -> (usize, usize, usize) {
    let mut cuenta: BTreeMap<K, i64> = BTreeMap::new();
    for k in referencia {
        *cuenta.entry(k.clone()).or_default() += 1;
    }
    let mut bien = 0;
    for k in nuestra {
        if let Some(c) = cuenta.get_mut(k)
            && *c > 0
        {
            *c -= 1;
            bien += 1;
        }
    }
    (bien, referencia.len(), nuestra.len())
}

fn q(x: f64) -> i64 {
    (x * 4.0).round() as i64
}

#[derive(Default)]
struct Claves {
    notas: Vec<String>,
    silencios: Vec<String>,
    letra: Vec<String>,
    cifrados: Vec<String>,
    tempos: Vec<String>,
    textos: Vec<String>,
    deletreo: Vec<String>,
    alteraciones: Vec<String>,
    generales: Vec<String>,
}

fn claves(s: &Partitura) -> Claves {
    let mut c = Claves::default();
    c.generales.push(format!("partes {}", s.partes.len()));
    c.generales.push(format!("titulo {}", s.titulo));
    for (i, parte) in s.partes.iter().enumerate() {
        c.generales.push(format!("parte {i} compases {} armadura {} clave {:?} compas {:?}", parte.compases.len(), parte.armadura, parte.clave, parte.compas));
        for m in &parte.compases {
            if m.barra_final {
                c.generales.push(format!("parte {i} barra final en {}", m.numero));
            }
            for e in &m.elementos {
                let en = format!("{i}:{}@{}", m.numero, q(e.offset()));
                match e {
                    Elemento::Nota { tonos, tipo, puntos, versos, dur, .. } => {
                        let mut t: Vec<_> = tonos.iter().map(|t| (t.midi, t.lig_ini, t.lig_fin)).collect();
                        t.sort();
                        c.notas.push(format!("{en} {t:?} {tipo} {puntos} {}", q(*dur)));
                        let mut tn: Vec<_> = tonos.iter().map(|t| (t.midi, t.paso, t.alter.unwrap_or(0), t.octava)).collect();
                        tn.sort();
                        c.deletreo.push(format!("{en} {tn:?}"));
                        let mut ta: Vec<_> = tonos.iter().map(|t| (t.midi, t.mostrar)).collect();
                        ta.sort();
                        c.alteraciones.push(format!("{en} {ta:?}"));
                        for v in versos {
                            c.letra.push(format!("{en} {} {} {} {}", v.numero, v.nombre, v.silabico, v.texto));
                        }
                    }
                    Elemento::Silencio { tipo, puntos, dur, compas_entero, .. } => {
                        c.silencios.push(format!("{en} {tipo:?} {puntos} {} {compas_entero}", q(*dur)));
                    }
                    Elemento::Tempo { bpm, .. } => c.tempos.push(format!("{en} {}", bpm.round())),
                    Elemento::Texto { texto, .. } => c.textos.push(format!("{en} {texto}")),
                    Elemento::Cifrado { paso, alter, tipo, .. } => c.cifrados.push(format!("{en} {paso}{alter} {tipo}")),
                }
            }
        }
    }
    c
}

struct Resumen {
    nombre: String,
    lineas: Vec<(String, usize, usize, usize)>,
}

impl Resumen {
    fn pct(&self, que: &str) -> f64 {
        let l = self.lineas.iter().find(|l| l.0 == que).unwrap();
        if l.2 == 0 && l.3 == 0 { 100.0 } else { 100.0 * l.1 as f64 / l.2.max(l.3) as f64 }
    }
}

fn comparar(nombre: &str, referencia: &Partitura, nuestra: &Partitura) -> Resumen {
    let (r, n) = (claves(referencia), claves(nuestra));
    let mut lineas = vec![];
    for (que, a, b) in [
        ("notas", &r.notas, &n.notas),
        ("silencios", &r.silencios, &n.silencios),
        ("letra", &r.letra, &n.letra),
        ("cifrados", &r.cifrados, &n.cifrados),
        ("tempos", &r.tempos, &n.tempos),
        ("textos", &r.textos, &n.textos),
        ("generales", &r.generales, &n.generales),
        ("deletreo", &r.deletreo, &n.deletreo),
        ("alteraciones", &r.alteraciones, &n.alteraciones),
    ] {
        let (bien, x, y) = cruzar(a, b);
        lineas.push((que.to_string(), bien, x, y));
    }
    let res = Resumen { nombre: nombre.to_string(), lineas };
    eprintln!("== {}", res.nombre);
    for l in &res.lineas {
        eprintln!("   {:<13} {:>5}/{:<5} (nuestras {:<5}) {:.2} %", l.0, l.1, l.2, l.3, res.pct(&l.0));
    }
    res
}

/// Escribe desde el .notas.json con los parámetros del .orden.json y devuelve el MusicXML.
fn escribir(notas_json: &std::path::Path, orden: &Value, nombre: &str) -> String {
    let d = json(notas_json);
    let (bpm_json, notas) = p::leer_notas(notas_json).unwrap();
    let bpm = orden.get("bpm").and_then(Value::as_f64).unwrap_or(bpm_json);
    let letra = p::leer_letra(notas_json).unwrap();
    let acordes = p::leer_acordes(notas_json).unwrap();
    let tempos = p::leer_tempos(notas_json).unwrap();
    let instrumental = p::leer_instrumental(notas_json).unwrap();
    let melodia = orden.get("melodia").and_then(Value::as_bool).unwrap_or(false);
    let piano = d.get("piano").and_then(Value::as_bool).unwrap_or(false) && !melodia;
    let titulo = orden.get("titulo").and_then(Value::as_str).unwrap_or(orden["nombre"].as_str().unwrap_or(nombre)).to_string();
    let e = Entrada {
        notas: &notas,
        bpm,
        titulo: &titulo,
        clave: orden.get("clave").and_then(Value::as_str).unwrap_or(""),
        nombres: orden.get("nombres").and_then(Value::as_bool).unwrap_or(false),
        letra: &letra,
        armadura: orden.get("armadura").and_then(Value::as_i64).map(|a| a as i32),
        acordes: &acordes,
        tempos: &tempos,
        piano,
        instrumental: &instrumental,
        acompanamiento: &[],
    };
    musicxml::escribir(&e)
}

/// Con PARTITURA_XML_SALIDA=<carpeta> los tests dejan ahí los MusicXML que escriben (para abrirlos con otras herramientas).
fn guardar(nombre: &str, xml: &str) {
    if let Some(d) = std::env::var_os("PARTITURA_XML_SALIDA") {
        let d = PathBuf::from(d);
        std::fs::create_dir_all(&d).unwrap();
        std::fs::write(d.join(nombre), xml).unwrap();
    }
}

fn caso_xml(nombre: &str, carpeta: &str, base: &str, orden: &str, minimo_notas: f64) -> Resumen {
    let dir = raiz().join(carpeta);
    let notas_json = dir.join(base).join(format!("{base}.notas.json"));
    let orden_json = json(&dir.join(format!("{orden}.orden.json")));
    let ref_xml = std::fs::read(dir.join(base).join(format!("{base}.musicxml"))).unwrap();
    let ref_s = musicxml::leer(&ref_xml).unwrap();
    let xml = escribir(&notas_json, &orden_json, base);
    guardar(&format!("{}.musicxml", nombre.replace('/', "-")), &xml);
    let mia = musicxml::leer(xml.as_bytes()).unwrap();
    let res = comparar(nombre, &ref_s, &mia);
    for que in ["notas", "silencios", "letra", "cifrados", "tempos", "textos", "generales", "deletreo", "alteraciones"] {
        let minimo = if que == "notas" { minimo_notas } else { minimo_notas.max(95.0) };
        assert!(res.pct(que) >= minimo, "{nombre}: {que} {:.2} % < {minimo} %", res.pct(que));
    }
    res
}

#[test]
fn xml_sinteticos() {
    for (nombre, carpeta, base, orden) in [
        ("minueto", "salidas/notas", "minueto", "minueto"),
        ("escala", "salidas/notas", "escala", "escala"),
        ("escala-nombres", "salidas/notas", "escala-nombres", "escala-nombres"),
        ("voz-game", "salidas/notas", "voz-game", "voz-game"),
        ("voz-game-tempo-auto", "salidas/notas", "voz-game-tempo-auto", "voz-game-tempo-auto"),
    ] {
        let r = caso_xml(nombre, carpeta, base, orden, 100.0);
        for que in ["deletreo", "tempos", "generales"] {
            assert!(r.pct(que) >= 100.0, "{nombre}: {que}");
        }
    }
}

#[test]
fn xml_regenerar() {
    // regenerar escribe «minueto-regen»: el .notas.json de partida es el del minueto
    let dir = raiz().join("salidas/notas");
    let orden = json(&dir.join("regenerar.orden.json"));
    let ref_s = musicxml::leer(&std::fs::read(dir.join("regenerar/minueto-regen.musicxml")).unwrap()).unwrap();
    let xml = escribir(&dir.join("minueto/minueto.notas.json"), &orden, "minueto-regen");
    guardar("regenerar.musicxml", &xml);
    let res = comparar("regenerar", &ref_s, &musicxml::leer(xml.as_bytes()).unwrap());
    for que in ["notas", "silencios", "letra", "cifrados", "tempos", "textos", "generales", "deletreo"] {
        assert!(res.pct(que) >= 100.0, "regenerar: {que} {:.2} %", res.pct(que));
    }
}

#[test]
fn xml_cancion() {
    for base in ["piano", "voz"] {
        let r = caso_xml(&format!("cancion/{base}"), "cancion/salidas/notas", base, base, 98.0);
        eprintln!("   (alteraciones dibujadas: {:.2} %)", r.pct("alteraciones"));
    }
}

fn nota_mid(m: &midi::Leido) -> Vec<(u8, i64, i64)> {
    m.notas.iter().map(|n| (n.tono, n.inicio as i64, n.fin as i64)).collect()
}

#[test]
fn midi_como_pretty_midi() {
    let r = raiz();
    for (carpeta, base, orden) in [
        ("salidas/notas", "minueto", "minueto"),
        ("salidas/notas", "escala", "escala"),
        ("salidas/notas", "voz-game", "voz-game"),
        ("cancion/salidas/notas", "piano", "piano"),
        ("cancion/salidas/notas", "voz", "voz"),
    ] {
        let dir = r.join(carpeta);
        let notas_json = dir.join(base).join(format!("{base}.notas.json"));
        let (bpm, notas) = p::leer_notas(&notas_json).unwrap();
        let o = json(&dir.join(format!("{orden}.orden.json")));
        let bpm = o.get("bpm").and_then(Value::as_f64).unwrap_or(bpm);
        let mio = midi::leer(&midi::escribir(&notas, bpm, &midi::Ajustes::default()).unwrap()).unwrap();
        let referencia = midi::leer(&std::fs::read(dir.join(base).join(format!("{base}.mid"))).unwrap()).unwrap();
        assert_eq!(mio.resolucion, referencia.resolucion);
        assert_eq!(mio.compas, referencia.compas);
        assert_eq!(mio.tempos.len(), referencia.tempos.len());
        assert!((mio.tempos[0].1 - referencia.tempos[0].1).abs() < 1e-3, "{base}: tempo {:?} / {:?}", mio.tempos, referencia.tempos);
        assert_eq!(mio.programas, referencia.programas);
        let (a, b) = (nota_mid(&referencia), nota_mid(&mio));
        assert_eq!(a.len(), b.len(), "{base}: número de notas");
        // mismas notas: tono e inicio y fin a ±1 tick
        let mut mal = 0;
        for (x, y) in a.iter().zip(&b) {
            if x.0 != y.0 || (x.1 - y.1).abs() > 1 || (x.2 - y.2).abs() > 1 {
                mal += 1;
            }
        }
        eprintln!("== midi {base}: {} notas, {mal} fuera de ±1 tick, tempo {:.3}", a.len(), mio.tempos[0].1);
        assert_eq!(mal, 0, "{base}");
        let mut velocidades = referencia.notas.iter().map(|n| n.velocidad).collect::<Vec<_>>();
        let mut nuestras = mio.notas.iter().map(|n| n.velocidad).collect::<Vec<_>>();
        velocidades.sort();
        nuestras.sort();
        assert_eq!(velocidades, nuestras, "{base}: velocidades");
    }
}

#[test]
fn midi_con_tempos_y_letra() {
    let notas: Vec<p::Nota> = vec![[0.0, 0.5, 60.0, 0.5], [1.0, 1.5, 62.0, 0.9]];
    let ajustes = midi::Ajustes { tempos: &[(1.0, 60.0)], programa: 24, letra: &[(0.0, "la")] };
    let m = midi::leer(&midi::escribir(&notas, 120.0, &ajustes).unwrap()).unwrap();
    assert_eq!(m.tempos.len(), 2);
    assert_eq!(m.letra, vec![(0, "la".to_string())]);
    assert_eq!(m.programas, vec![24]);
    // a 120 bpm el segundo 1 son 2 negras = 440 ticks
    assert_eq!(m.notas[1].inicio, 440);
}

fn importado_json(d: &Value) -> (Vec<p::Nota>, i64, Vec<String>, bool) {
    let notas: Vec<p::Nota> = serde_json::from_value(d["notas"].clone()).unwrap();
    let letra: Vec<String> = serde_json::from_value(d["letra"].clone()).unwrap();
    (notas, d["bpm"].as_i64().unwrap(), letra, d["piano"].as_bool().unwrap())
}

fn comparar_importado(nombre: &str, ruta: PathBuf, esperado: &Value, solo_con_duracion: bool, minimo: f64) {
    let (notas_e, bpm_e, letra_e, piano_e) = importado_json(esperado);
    let mut filas: Vec<(p::Nota, String)> = notas_e.into_iter().zip(letra_e).collect();
    if solo_con_duracion {
        // Python (music21) trata los cifrados como notas de duración 0: no se reproducen
        filas.retain(|f| f.0[1] > f.0[0]);
    }
    let i = musicxml::importar(&ruta).unwrap_or_else(|e| panic!("{nombre}: {e}"));
    let clave = |n: &p::Nota, l: &str| format!("{} {} {} {l}", (n[0] * 1000.0).round() as i64 / 2, (n[1] * 1000.0).round() as i64 / 2, n[2]);
    let a: Vec<String> = filas.iter().map(|f| clave(&f.0, &f.1)).collect();
    let b: Vec<String> = i.notas.iter().zip(&i.letra).map(|(n, l)| clave(n, l)).collect();
    // el redondeo a 4 decimales puede caer a uno u otro lado de un mismo milisegundo: se compara por tono y a ±1 ms
    let tonos = |v: &[(p::Nota, String)]| v.iter().map(|f| (f.0[2] as i64, f.0[0], f.0[1], f.1.clone())).collect::<Vec<_>>();
    let ref_t = tonos(&filas);
    let mia_t: Vec<_> = i.notas.iter().zip(&i.letra).map(|(n, l)| (n[2] as i64, n[0], n[1], l.clone())).collect();
    let mut bien = 0;
    let mut usadas = vec![false; mia_t.len()];
    for r in &ref_t {
        if let Some(k) = (0..mia_t.len()).find(|&k| !usadas[k] && mia_t[k].0 == r.0 && (mia_t[k].1 - r.1).abs() < 2e-3 && (mia_t[k].2 - r.2).abs() < 2e-3 && mia_t[k].3 == r.3) {
            usadas[k] = true;
            bien += 1;
        }
    }
    for (k, r) in ref_t.iter().enumerate() {
        if !mia_t.iter().any(|m| m.0 == r.0 && (m.1 - r.1).abs() < 2e-3 && (m.2 - r.2).abs() < 2e-3 && m.3 == r.3) && k < 400 {
            eprintln!("   falta en la nuestra: {r:?}");
        }
    }
    for (k, m) in mia_t.iter().enumerate() {
        if !usadas[k] {
            eprintln!("   sobra en la nuestra: {m:?}");
        }
    }
    let pct = 100.0 * bien as f64 / ref_t.len().max(mia_t.len()).max(1) as f64;
    eprintln!("== importar {nombre}: {bien}/{} notas iguales (nuestras {}), {pct:.2} %, bpm {} / {bpm_e}, piano {} / {piano_e}", ref_t.len(), mia_t.len(), i.bpm, i.piano);
    let _ = (a, b);
    assert_eq!(i.bpm, bpm_e, "{nombre}: bpm");
    assert_eq!(i.piano, piano_e, "{nombre}: piano");
    assert!(pct >= minimo, "{nombre}: {pct:.2} % < {minimo} %");
    if let Some(arm) = esperado.get("armadura").and_then(Value::as_i64) {
        assert_eq!(i.armadura, Some(arm as i32), "{nombre}: armadura");
    }
}

#[test]
fn importar_midi_minueto_bach() {
    let r = raiz();
    let esperado = json(&r.join("salidas/notas/importar-mid/minueto-bach.notas.json"));
    let mut e = esperado.clone();
    e["letra"] = Value::Array(vec![Value::String(String::new()); esperado["notas"].as_array().unwrap().len()]);
    e["piano"] = Value::Bool(false);
    comparar_importado("minueto-bach.mid", r.join("entradas/datos/minueto-bach.mid"), &e, false, 100.0);
    let i = musicxml::importar(r.join("entradas/datos/minueto-bach.mid")).unwrap();
    assert_eq!(i.compas, Some((3, 4)));
    assert_eq!(i.armadura, Some(1));
}

#[test]
fn importar_midi_fuera_de_rejilla() {
    let d = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/datos");
    let oraculo = json(&d.join("importar-oraculo.json"));
    comparar_importado("fuera-de-rejilla.mid", d.join("fuera-de-rejilla.mid"), &oraculo["fuera"], false, 100.0);
}

#[test]
fn importar_musicxml_como_python() {
    // Diferencia conocida (97 % en el minueto): Python trata cada cifrado como una nota de duración 0 y, si su tono
    // coincide con el de una nota ligada abierta, alarga el cifrado en vez de la nota y la deja partida en dos. Aquí
    // las ligadas se unen siempre y los cifrados no son notas. Las entradas «*-sin-cifrados» del oráculo son el mismo
    // `importar` de Python saltándose los cifrados (100 %); las demás son su salida tal cual (con ese fallo).
    let r = raiz();
    let oraculo = json(&PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/datos/importar-oraculo.json"));
    for (clave, ruta, minimo) in [
        ("escala-nombres", "salidas/notas/escala-nombres/escala-nombres.musicxml", 100.0),
        ("minueto-sin-cifrados", "salidas/notas/minueto/minueto.musicxml", 100.0),
        ("piano-sin-cifrados", "cancion/salidas/notas/piano/piano.musicxml", 100.0),
        ("voz-sin-cifrados", "cancion/salidas/notas/voz/voz.musicxml", 100.0),
        ("minueto", "salidas/notas/minueto/minueto.musicxml", 97.0),
        ("piano", "cancion/salidas/notas/piano/piano.musicxml", 98.0),
        ("voz", "cancion/salidas/notas/voz/voz.musicxml", 95.0),
        ("leida", "salidas/aparte/lector-pdf/leida.musicxml", 100.0),
        ("mxl", "salidas/aparte/lector-pdf/partitura.mxl", 100.0),
        ("trompeta", "salidas/aparte/lector-pdf/instrumento-trompeta.musicxml", 100.0),
    ] {
        comparar_importado(clave, r.join(ruta), &oraculo[clave], true, minimo);
    }
}

#[test]
fn leer_xml_de_music21() {
    let r = raiz();
    let s = musicxml::leer(&std::fs::read(r.join("cancion/salidas/notas/voz/voz.musicxml")).unwrap()).unwrap();
    assert_eq!(s.partes.len(), 1);
    assert_eq!(s.partes[0].armadura, 2);
    assert_eq!(s.partes[0].clave.octava, -1);
    assert_eq!(s.partes[0].compases.len(), 73);
    assert!(s.partes[0].compases.last().unwrap().barra_final);
    let cifrados = s.partes[0].compases.iter().flat_map(|c| c.elementos.iter()).filter(|e| matches!(e, Elemento::Cifrado { .. })).count();
    assert_eq!(cifrados, 82);
}
