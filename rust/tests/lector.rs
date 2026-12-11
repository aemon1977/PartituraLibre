//! Lector (lector.rs) y editor (editor.rs) frente a la salida del programa Python (referencia/). Los programas
//! (Audiveris, MuseScore) se toman de PartituraLibre/runtime por enlaces simbólicos en una raíz temporal: solo se lee.
//! Los que necesitan esos programas se omiten si no están. Se serializan: MuseScore y Audiveris son pesados.
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;
use std::sync::{Mutex, OnceLock};
use std::time::Duration;

use partitura_libre::lector::{self, Error};
use partitura_libre::{editor, rutas};
use quick_xml::events::Event;
use quick_xml::Reader;

static PESADO: Mutex<()> = Mutex::new(());
static RAIZ: OnceLock<PathBuf> = OnceLock::new();

fn referencia(r: &str) -> PathBuf { PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("referencia").join(r) }
fn lector_pdf(f: &str) -> PathBuf { referencia("salidas/aparte/lector-pdf").join(f) }

/// Raíz temporal (PARTITURA_LIBRE_RAIZ) común a todos los tests, cuyo runtime/ enlaza a los programas ya descargados.
/// Devuelve false si esos programas no están.
fn raiz() -> bool {
    let origen = Path::new(env!("CARGO_MANIFEST_DIR")).join("../PartituraLibre/runtime");
    RAIZ.get_or_init(|| {
        let r = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("raiz-lector");
        let _ = std::fs::remove_dir_all(&r);
        std::fs::create_dir_all(r.join("runtime")).unwrap();
        for p in ["audiveris", "musescore"] {
            if let Ok(o) = origen.join(p).canonicalize() {
                std::os::unix::fs::symlink(o, r.join("runtime").join(p)).unwrap();
            }
        }
        unsafe { std::env::set_var("PARTITURA_LIBRE_RAIZ", &r) };
        r
    });
    lector::audiveris().is_some() && editor::buscar().is_some_and(|(_, o)| o == editor::Origen::Portable)
}

/// Estructura del XML sin formato: etiquetas con atributos ordenados y texto recortado, sin declaración ni comentarios.
fn canonico(xml: &Path) -> Vec<String> {
    let datos = std::fs::read(xml).unwrap();
    let mut r = Reader::from_reader(&datos[..]);
    let (mut v, mut texto) = (Vec::new(), String::new());
    fn vaciar(v: &mut Vec<String>, t: &mut String) {
        if !t.trim().is_empty() { v.push(t.trim().to_string()); }
        t.clear();
    }
    let etiqueta = |e: &quick_xml::events::BytesStart| {
        let mut a: Vec<String> = e.attributes().flatten()
            .map(|a| format!("{}={}", String::from_utf8_lossy(a.key.as_ref()), a.normalized_value(quick_xml::XmlVersion::Implicit1_0).unwrap())).collect();
        a.sort();
        format!("{} {}", String::from_utf8_lossy(e.name().as_ref()), a.join(" "))
    };
    loop {
        match r.read_event().unwrap() {
            Event::Eof => break,
            Event::Text(t) => texto += &t.decode().unwrap(),
            Event::GeneralRef(g) => texto.push(match &*g {
                b"lt" => '<', b"gt" => '>', b"amp" => '&', b"quot" => '"', b"apos" => '\'',
                o => g.resolve_char_ref().unwrap().unwrap_or_else(|| panic!("entidad {o:?}")),
            }),
            Event::Start(e) => { vaciar(&mut v, &mut texto); v.push(format!("<{}", etiqueta(&e))); }
            Event::Empty(e) => { vaciar(&mut v, &mut texto); v.push(format!("<{}", etiqueta(&e))); v.push(">".into()); }
            Event::End(_) => { vaciar(&mut v, &mut texto); v.push(">".into()); }
            _ => {}
        }
    }
    v
}

fn cuenta(xml: &Path, patron: &str) -> usize {
    regex::Regex::new(patron).unwrap().find_iter(&std::fs::read_to_string(xml).unwrap()).count()
}

#[test]
fn con_instrumento_como_python() {
    let tmp = tempfile::tempdir().unwrap();
    for (ins, ref_) in [("Trompeta", "instrumento-trompeta.musicxml"), ("Piano", "instrumento-piano.musicxml")] {
        let salida = lector::con_instrumento(&lector_pdf("leida.musicxml"), ins, &tmp.path().join(ref_)).unwrap();
        assert_eq!(canonico(&salida), canonico(&lector_pdf(ref_)), "{ins}");
    }
    assert!(matches!(lector::con_instrumento(&lector_pdf("leida.musicxml"), "Kazoo", &tmp.path().join("x.xml")), Err(Error::Fallo(_))));
}

#[test]
fn con_instrumento_quita_letra_y_completa_partes() {
    let tmp = tempfile::tempdir().unwrap();
    let (e, s) = (tmp.path().join("e.xml"), tmp.path().join("s.xml"));
    std::fs::write(&e, r#"<?xml version="1.0"?><score-partwise><part-list>
      <score-part id="P1"><part-name print-object="no">X &amp; Y</part-name><midi-instrument id="a"><midi-program>1</midi-program></midi-instrument></score-part>
      <score-part id="P2"/></part-list>
      <part id="P1"><measure><note><lyric><text>la</text></lyric></note></measure></part></score-partwise>"#).unwrap();
    lector::con_instrumento(&e, "Flauta", &s).unwrap();
    let t = std::fs::read_to_string(&s).unwrap();
    assert!(!t.contains("lyric") && !t.contains("midi"), "{t}");
    assert!(t.contains(r#"<part-name print-object="no">Flute</part-name>"#), "{t}");
    assert!(t.contains(r#"<score-instrument id="P1-I1"><instrument-name>Flute</instrument-name><instrument-sound>wind.flutes.flute</instrument-sound>"#), "{t}");
    // P2 llegó vacía: se rellena
    assert!(t.contains(r#"<score-part id="P2"><part-name>Flute</part-name><score-instrument id="P2-I1">"#), "{t}");
}

#[test]
fn a_musicxml_de_punta_a_punta() {
    if !raiz() { return println!("omitido: faltan Audiveris o MuseScore en PartituraLibre/runtime") }
    let _g = PESADO.lock().unwrap_or_else(|e| e.into_inner());
    let tmp = tempfile::tempdir().unwrap();
    let mut pasos = Vec::new();
    let mut avisar = |t: &str| pasos.push(t.to_string());
    let xml = lector::a_musicxml(&referencia("entradas/datos/minueto-bach.pdf"), tmp.path(), None, Some(&mut avisar)).unwrap();
    assert_eq!(pasos.len(), 2, "{pasos:?}");
    let ref_ = lector_pdf("leida.musicxml");
    let (c, n) = (cuenta(&xml, "<measure[ >]"), cuenta(&xml, "<note[ >]"));
    println!("compases {c} notas {n} (referencia {} y {})", cuenta(&ref_, "<measure[ >]"), cuenta(&ref_, "<note[ >]"));
    assert!(c > 0 && n > 0);
    assert_eq!(c, cuenta(&ref_, "<measure[ >]"));
    assert_eq!(n, cuenta(&ref_, "<note[ >]"));
    assert_eq!(cuenta(&xml, "<note[ >]"), cuenta(&xml, "<pitch>") + cuenta(&xml, "<rest[ />]"));
}

#[test]
fn sonar_da_un_wav() {
    if !raiz() { return println!("omitido: faltan Audiveris o MuseScore en PartituraLibre/runtime") }
    let _g = PESADO.lock().unwrap_or_else(|e| e.into_inner());
    let tmp = tempfile::tempdir().unwrap();
    let wav = lector::sonar(&lector_pdf("leida.musicxml"), "Violín", tmp.path(), None).unwrap();
    let b = std::fs::read(&wav).unwrap();
    println!("WAV de {} bytes", b.len());
    assert!(b.len() > 100_000 && &b[..4] == b"RIFF" && &b[8..12] == b"WAVE");
}

#[test]
fn cancelar_corta_el_programa() {
    raiz();
    let cancelar = AtomicBool::new(true);
    let orden = ["sleep".into(), "30".into()];
    let e: HashMap<String, String> = std::env::vars().collect();
    assert!(matches!(lector::ejecutar(&orden, &e, Some(&cancelar), Duration::from_secs(60)), Err(Error::Cancelado)));
}

#[test]
fn ejecutar_recoge_salida_y_errores() {
    let e: HashMap<String, String> = std::env::vars().collect();
    let sh = |c: &str| ["sh".into(), "-c".into(), c.into()];
    raiz();
    assert_eq!(lector::ejecutar(&sh("echo hola; echo mal >&2"), &e, None, Duration::from_secs(30)).unwrap().trim(), "hola\nmal");
    let err = lector::ejecutar(&sh("echo detalle; exit 3"), &e, None, Duration::from_secs(30)).unwrap_err().to_string();
    assert!(err.contains("código 3") && err.contains("detalle"), "{err}");
    let err = lector::ejecutar(&sh("sleep 30"), &e, None, Duration::from_millis(300)).unwrap_err().to_string();
    assert!(err.contains("no terminó"), "{err}");
    assert!(std::fs::read_to_string(rutas::logs().join("motores.log")).unwrap().contains("echo hola"));
}

#[test]
fn descargas_y_versiones_sin_red() {
    assert_eq!(editor::VERSION, "4.7.5");
    assert_eq!(lector::VERSION, "5.11.0");
    let (ms, av) = (&editor::PORTABLE, &lector::AUDIVERIS);
    if rutas::WINDOWS {
        assert_eq!(ms.url, "https://github.com/musescore/MuseScore/releases/download/v4.7.5/MuseScore-Studio-4.7.5.260831071-x86_64.paf.exe");
        assert_eq!((ms.mb, ms.sha256), (139, "1f482f572edac911bf61a8fd2e7844b1a010c05b1a1bf611955c57c2c40eb4fa"));
        assert_eq!(av.url, "https://github.com/Audiveris/audiveris/releases/download/5.11.0/Audiveris-5.11.0-windowsConsole-x86_64.msi");
        assert_eq!((av.mb, av.sha256), (85, "5f1b4e96a12c53c7da426814b76e599363c4181e291855996e0a6878dda95f71"));
    } else {
        assert_eq!(ms.url, "https://github.com/musescore/MuseScore/releases/download/v4.7.5/MuseScore-Studio-4.7.5.260831071-x86_64.AppImage");
        assert_eq!((ms.mb, ms.sha256), (195, "a31b2da2dbcc2191bcc98beb7be5c15f2f517bedb3444def96fe3088b74d3a1e"));
        assert_eq!(av.url, "https://github.com/Audiveris/audiveris/releases/download/5.11.0/Audiveris-5.11.0-ubuntu22.04-x86_64.deb");
        assert_eq!((av.mb, av.sha256), (78, "ae714594f40e54b1a4951fc3f914f08ae38fe5d07b7f2283b1a904fdb6e0a318"));
    }
    for p in [ms, av] {
        assert_eq!(p.sha256.len(), 64);
        assert!(p.sha256.bytes().all(|b| b.is_ascii_hexdigit()));
    }
    assert_eq!(lector::INSTRUMENTOS.len(), 35);
    assert!(lector::INSTRUMENTOS.iter().all(|i| !i.0.is_empty() && !i.1.is_empty() && !i.2.is_empty()));
    assert!(lector::es_imagen(Path::new("a/B.PDF")) && lector::es_imagen(Path::new("x.jpeg")) && !lector::es_imagen(Path::new("x.mxl")));
}

#[test]
fn paquete_deb_se_descomprime() {
    raiz();
    let tmp = tempfile::tempdir().unwrap();
    // ar con dos miembros (el primero de tamaño impar, con relleno) para probar miembro_ar sin dpkg
    let mut ar = b"!<arch>\n".to_vec();
    for (n, c) in [("control.tar.zst", &b"abc"[..]), ("data.tar.zst", &b"datos"[..])] {
        ar.extend(format!("{:<16}{:<12}{:<6}{:<6}{:<8}{:<10}`\n", format!("{n}/"), 0, 0, 0, 100644, c.len()).bytes());
        ar.extend(c);
        if c.len() % 2 == 1 { ar.push(b'\n'); }
    }
    let deb = tmp.path().join("p.deb");
    std::fs::write(&deb, &ar).unwrap();
    let m = lector::miembro_ar(&deb, "data.tar").unwrap();
    assert_eq!(std::fs::read(m).unwrap(), b"datos");
    std::fs::write(&deb, b"no es un ar").unwrap();
    assert!(lector::miembro_ar(&deb, "data.tar").is_err());
}
