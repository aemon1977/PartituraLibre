//! Spike 6.0b de la interfaz: todo sin pantalla. Deja los resultados en `referencia/ui/spike/` y los compara con `referencia/ui/`.
//! `cargo test --release --test ui_spike -- --nocapture` imprime las medidas.
use partitura_libre::ui::{self, dialogos, fuentes, fuentes::Fuente, hoja, pdf, sin_ventana::{self, SinVentana}};
use partitura_libre::{tareas, ui::Ventana};
use slint::ComponentHandle;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tiny_skia::{IntSize, Pixmap};

fn raiz() -> PathBuf { PathBuf::from(env!("CARGO_MANIFEST_DIR")) }
fn spike(n: &str) -> PathBuf {
    let d = raiz().join("referencia/ui/spike");
    std::fs::create_dir_all(&d).unwrap();
    d.join(n)
}
fn maquetacion(caso: &str) -> serde_json::Value {
    serde_json::from_slice(&std::fs::read(raiz().join(format!("referencia/ui/maquetacion/{caso}.json"))).unwrap()).unwrap()
}

fn guardar_rgba(ruta: &Path, w: u32, h: u32, rgba: Vec<u8>) {
    Pixmap::from_vec(rgba, IntSize::from_wh(w, h).unwrap()).unwrap().save_png(ruta).unwrap();
}

/// Diferencia media absoluta por canal (0..255) entre dos PNG, sobre el recorte común (`x0,y0,x1,y1`).
fn diferencia(a: &Path, b: &Path, recorte: Option<[u32; 4]>) -> f64 {
    let (a, b) = (Pixmap::load_png(a).unwrap(), Pixmap::load_png(b).unwrap());
    let [x0, y0, x1, y1] = recorte.unwrap_or([0, 0, a.width().min(b.width()), a.height().min(b.height())]);
    let (mut suma, mut n) = (0u64, 0u64);
    for y in y0..y1 {
        for x in x0..x1 {
            let (p, q) = (a.pixel(x, y).unwrap(), b.pixel(x, y).unwrap());
            suma += (p.red() as i32 - q.red() as i32).unsigned_abs() as u64
                + (p.green() as i32 - q.green() as i32).unsigned_abs() as u64
                + (p.blue() as i32 - q.blue() as i32).unsigned_abs() as u64;
            n += 3;
        }
    }
    suma as f64 / n as f64
}

// ---- 1 y 2: ventana Slint con el tema, renderizada sin pantalla, con la hoja pintada por tiny-skia (3) ----------------

fn ventana_a_png(sv: &SinVentana, escala: f32, nombre: &str) -> PathBuf {
    sv.tamano(1536, 864, escala);
    let ui = Ventana::new().unwrap();
    let (prims, _) = hoja::leer(&maquetacion("escala-nombres"), 0);
    ui.show().unwrap();
    sv.captura(); // primera pasada: calcula la disposición
    // zona derecha de la ventana (la mide Slint); hoja de 907 de ancho a 25 px del borde
    let (zw, zh) = (ui.get_ancho_hoja(), ui.get_alto_hoja());
    assert_eq!((zw, zh), (1536.0 - 543.0, 864.0 - 97.0));
    ui.set_hoja(hoja::imagen_de_hoja(&prims, zw, zh, 25.0, 22.0, 907.0, escala));
    let (w, h, datos) = sv.captura();
    assert_eq!((w, h), ((1536.0 * escala).round() as u32, (864.0 * escala).round() as u32));
    let ruta = spike(nombre);
    guardar_rgba(&ruta, w, h, datos);
    ruta
}

#[test]
fn ventana_con_tema_a_png() {
    sin_ventana::ejecutar(|sv| {
        ventana_con_tema_a_png_(sv);
    });
}
fn ventana_con_tema_a_png_(sv: &SinVentana) {
    let r1 = ventana_a_png(sv, 1.0, "ventana-1x.png");
    ventana_a_png(sv, 1.5, "ventana-1_5x.png");
    let referencia = raiz().join("referencia/ui/capturas/partituras-vacia.png");
    // cabecera (barra superior + herramientas): 97 filas
    let d = diferencia(&r1, &referencia, Some([0, 0, 1536, 49]));
    eprintln!("diferencia media con la barra superior de referencia: {d:.2} / 255");
    assert!(d < 25.0);
}

// ---- 3: glifos Bravura + pentagrama en un Pixmap ------------------------------------------------------------------------

#[test]
fn glifos_bravura_en_pixmap() {
    // clave de Sol (U+E050) y cabeza de negra (U+E0A4) sobre 5 líneas: el origen del glifo es la línea del Sol / el centro de la nota
    let g = fuentes::glifo_de(Fuente::Bravura, '\u{E050}').expect("clave de sol en Bravura");
    assert!(!fuentes::contorno(Fuente::Bravura, g, 40.0, 0.0, 0.0).is_empty());
    assert!(fuentes::glifo_de(Fuente::Bravura, '\u{E0A4}').is_some());
    let mut prims = Vec::new();
    for i in 0..5 {
        let y = 60.0 + 10.0 * i as f32;
        prims.push(hoja::Prim::Linea { x1: 10.0, y1: y, x2: 190.0, y2: y, w: 1.1, c: [0x1b, 0x24, 0x33] });
    }
    prims.push(hoja::Prim::Texto { x: 16.0, y: 90.0, t: "\u{E050}".into(), f: Fuente::Bravura, px: 40.0, c: [0x1b, 0x24, 0x33] });
    for (i, y) in [90.0, 80.0, 70.0, 60.0].into_iter().enumerate() {
        prims.push(hoja::Prim::Texto { x: 60.0 + 30.0 * i as f32, y, t: "\u{E0A4}".into(), f: Fuente::Bravura, px: 40.0, c: [0x1b, 0x24, 0x33] });
    }
    let mut pix = Pixmap::new(400, 240).unwrap();
    pix.fill(hoja::papel());
    hoja::pintar(&mut pix.as_mut(), &prims, 2.0, 0.0, 0.0);
    pix.save_png(spike("pentagrama-minimo.png")).unwrap();
    let tinta = pix.pixels().iter().filter(|p| p.red() < 128).count();
    assert!(tinta > 1500, "poca tinta: {tinta}");
}

fn primitivas_escala() -> Vec<hoja::Prim> {
    let (p, omitidas) = hoja::leer(&maquetacion("escala-nombres"), 0);
    eprintln!("escala-nombres p1: {} primitivas pintadas, {omitidas} omitidas (curvas/elipses)", p.len());
    p
}

#[test]
fn hoja_escala_nombres_a_png_frente_al_pdf_de_referencia() {
    let pix = hoja::hoja_a4(&primitivas_escala(), 827); // 100 dpi como pdftoppm
    let ruta = spike("escala-nombres-pantalla.png");
    pix.save_png(&ruta).unwrap();
    let r = raiz().join("referencia/ui/pdf/escala-nombres-1.png");
    let r = if r.exists() { r } else { raiz().join("referencia/ui/pdf/escala-nombres-01.png") };
    let d = diferencia(&ruta, &r, None);
    eprintln!("hoja en pantalla frente al PDF de Python: diferencia media {d:.2}");
    assert!(d < 12.0);
}

// ---- 4: PDF vectorial ------------------------------------------------------------------------------------------------------

#[test]
fn pdf_vectorial_a4() {
    let bytes = pdf::documento(&[primitivas_escala()]);
    let ruta = spike("escala-nombres.pdf");
    std::fs::write(&ruta, &bytes).unwrap();
    assert!(bytes.starts_with(b"%PDF-"));
    let sal = spike("escala-nombres-pdf");
    let Ok(o) = Command::new("pdftoppm").args(["-r", "100", "-png"]).arg(&ruta).arg(&sal).output() else {
        eprintln!("sin pdftoppm: se omite la conversión");
        return;
    };
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    let png = ["escala-nombres-pdf-1.png", "escala-nombres-pdf-01.png"].map(spike).into_iter().find(|p| p.exists()).expect("png del pdf");
    let r = raiz().join("referencia/ui/pdf/escala-nombres-1.png");
    let r = if r.exists() { r } else { raiz().join("referencia/ui/pdf/escala-nombres-01.png") };
    let d = diferencia(&png, &r, None);
    eprintln!("PDF Rust frente al PDF de Python: diferencia media {d:.2}");
    // vectorial de verdad: sin imágenes y con fuentes embebidas (pdfimages / pdffonts, si existen)
    if let Ok(o) = Command::new("pdfimages").arg("-list").arg(&ruta).output() {
        assert_eq!(String::from_utf8_lossy(&o.stdout).lines().count(), 2, "el PDF no debe llevar imágenes");
    }
    if let Ok(o) = Command::new("pdffonts").arg(&ruta).output() {
        let t = String::from_utf8_lossy(&o.stdout).to_string();
        eprintln!("{t}");
        assert!(t.contains("NotoSerif") && t.contains("yes"), "fuente serif no embebida");
    }
    if let Ok(o) = Command::new("pdftotext").arg(&ruta).arg("-").output() {
        assert!(String::from_utf8_lossy(&o.stdout).contains("Escala con nombres"), "el título debe ser texto real");
    }
    assert!(d < 12.0);
}

// ---- 5: diálogos (solo que compilen; no se abren) -------------------------------------------------------------------------

#[test]
fn dialogos_envoltorio_compila() {
    let _ = (dialogos::abrir_archivo, dialogos::guardar_archivo);
}

// ---- 6: hilo de trabajo -> interfaz ------------------------------------------------------------------------------------------

#[test]
fn tarea_notas_a_la_interfaz_sin_bloquear() {
    sin_ventana::ejecutar(tarea_notas_a_la_interfaz_sin_bloquear_);
}
fn tarea_notas_a_la_interfaz_sin_bloquear_(sv: &SinVentana) {
    sv.tamano(800, 600, 1.0);
    let ui = Ventana::new().unwrap();
    ui.show().unwrap();
    let tmp = tempfile::tempdir().unwrap();
    let orden = serde_json::json!({"cmd": "transcribir", "audio": raiz().join("referencia/entradas/escala.wav"), "bpm": 120,
        "carpeta": tmp.path(), "nombre": "escala"});
    let env: std::collections::HashMap<String, String> =
        [("PARTITURA_LIBRE_RAIZ".into(), tmp.path().display().to_string()), ("PATH".into(), std::env::var("PATH").unwrap_or_default())].into();
    let (visto, fin) = (Arc::new(Mutex::new(Vec::<String>::new())), Arc::new(Mutex::new(None::<(i32, bool)>)));
    let (v2, f2, debil, debil2) = (visto.clone(), fin.clone(), ui.as_weak(), ui.as_weak());
    let t = tareas::Tarea::lanzar(
        Path::new(env!("CARGO_BIN_EXE_notas")),
        &[orden.to_string()],
        Some(&env),
        // hilo auxiliar: cada evento JSON pasa al hilo de la interfaz
        Some(Box::new(move |ev| {
            let (d, v) = (debil.clone(), v2.clone());
            let _ = slint::invoke_from_event_loop(move || {
                let texto = ev["msg"].as_str().map(String::from).unwrap_or_else(|| ev["t"].as_str().unwrap_or("?").into());
                v.lock().unwrap().push(texto.clone());
                if let Some(ui) = d.upgrade() {
                    ui.set_estado(texto.into());
                }
            });
        })),
        Some(Box::new(move |c, x| {
            let d = debil2.clone();
            let _ = slint::invoke_from_event_loop(move || {
                *f2.lock().unwrap() = Some((c, x));
                if let Some(ui) = d.upgrade() {
                    ui.set_estado("terminado".into());
                }
            });
        })),
    )
    .unwrap();
    let _ = t.pid;
    // el hilo principal sigue atendiendo la interfaz (aquí, contando vueltas) mientras trabaja la tarea
    let mut vueltas = 0u32;
    let acabo = sv.bombear(Duration::from_secs(60), || {
        vueltas += 1;
        fin.lock().unwrap().is_some()
    });
    assert!(acabo, "la tarea no terminó");
    assert_eq!(*fin.lock().unwrap(), Some((0, false)));
    let v = visto.lock().unwrap();
    eprintln!("eventos en la interfaz: {v:?}; vueltas del bucle: {vueltas}");
    assert!(v.len() >= 3 && v.last().unwrap() == "fin");
    assert_eq!(ui.get_estado(), "terminado");
    assert!(vueltas > 3);
}

// ---- 7: medida de texto -----------------------------------------------------------------------------------------------------

/// Anchos medidos en Qt (referencia/ui/tema/ficha-tema.md, «Tamaños preferidos»): ancho del botón menos relleno y borde.
/// «Partituras» nav 15 px: 106 - 2*18 = 70; «Aceptar» 14 px: 81 - 2*14 - 2 = 51 (normal), 84 - 2*14 = 56 (primario, negrita).
#[test]
fn medida_de_texto_rustybuzz_frente_a_qt_y_slint() {
    sin_ventana::ejecutar(medida_de_texto_);
}
fn medida_de_texto_(sv: &SinVentana) {
    for (f, t, px, qt) in [(Fuente::Sans, "Partituras", 15.0, 70.0), (Fuente::Sans, "Aceptar", 14.0, 51.0), (Fuente::SansNegrita, "Aceptar", 14.0, 56.0)] {
        let a = fuentes::ancho(f, t, px);
        eprintln!("{t:?} {px}px {f:?}: rustybuzz {a:.2}  Qt {qt}");
        assert!((a - qt).abs() <= 1.5, "{t}: {a} frente a {qt}");
    }
    // Slint con la misma fuente embebida
    sv.tamano(400, 100, 1.0);
    let m = ui::Medida::new().unwrap();
    for (f, t, px, peso) in [(Fuente::Sans, "Grabaciones / Proyectos", 15, 400), (Fuente::SansNegrita, "Partitura Libre", 18, 700), (Fuente::Serif, "Partitura sin título", 24, 400)] {
        m.set_t(t.into());
        m.set_px(px as f32);
        m.set_peso(peso);
        m.set_serif(matches!(f, Fuente::Serif));
        let slint = m.get_ancho();
        let rb = fuentes::ancho(f, t, px as f32);
        eprintln!("{t:?} {px}px: Slint {slint:.2}  rustybuzz {rb:.2}");
        assert!((slint - rb).abs() <= 1.0, "{t}: Slint {slint} frente a rustybuzz {rb}");
    }
}

/// 237 textos reales de las hojas de referencia: ancho de Qt (`referencia/ui/tema/medidas-texto-qt.json`) frente a rustybuzz.
/// Sin símbolos musicales el ancho de Qt (entero, `QFontMetrics.horizontalAdvance`) es el nuestro redondeado, con 1 px de margen;
/// con ♯ ♩ Qt usa la fuente de sustitución del sistema (DejaVu Sans aquí) y nosotros Bravura: hasta 4 px de diferencia.
#[test]
fn medida_de_texto_corpus_de_qt() {
    let j: serde_json::Value = serde_json::from_slice(&std::fs::read(raiz().join("referencia/ui/tema/medidas-texto-qt.json")).unwrap()).unwrap();
    let (mut n, mut exactos, mut max, mut max_simb) = (0, 0, 0.0f32, 0.0f32);
    for m in j["medidas"].as_array().unwrap() {
        let f = fuentes::por_familia(m["familia"].as_str().unwrap(), m["negrita"].as_bool().unwrap(), m["cursiva"].as_bool().unwrap());
        let (t, px, qt) = (m["t"].as_str().unwrap(), m["px"].as_f64().unwrap() as f32, m["ancho"].as_f64().unwrap() as f32);
        let d = (fuentes::ancho(f, t, px).round() - qt).abs();
        if t.contains(['♯', '♭', '♩', '♪']) {
            max_simb = max_simb.max(d);
        } else {
            n += 1;
            exactos += (d == 0.0) as u32;
            max = max.max(d);
        }
    }
    eprintln!("{n} textos sin símbolos: {exactos} iguales; diferencia máxima {max} px. Con símbolos: máxima {max_simb} px");
    assert!(max <= 1.0 && exactos as f32 >= 0.9 * n as f32 && max_simb <= 4.0);
}

/// Qt resuelve ♯ ♭ ♩ ♪ por sustitución de fuente (en esta máquina DejaVu Sans; en otra, otra): hay que saber qué fuente embebida los tiene.
#[test]
fn simbolos_musicales_en_las_fuentes_embebidas() {
    for ch in ['♪', '♩', '♭', '♯', '–', '·', '…', '▶', '⏪', '↑'] {
        let en: Vec<_> = [Fuente::Sans, Fuente::SansNegrita, Fuente::Serif, Fuente::SerifNegrita, Fuente::Bravura]
            .into_iter()
            .filter(|f| fuentes::glifo_de(*f, ch).is_some_and(|g| g != 0))
            .collect();
        eprintln!("U+{:04X} {ch}: {en:?}", ch as u32);
    }
}
