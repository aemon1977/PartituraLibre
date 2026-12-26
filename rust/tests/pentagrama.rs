//! Fase 6.1: motor del pentagrama contra los volcados de maquetación y los PDF de Python (`referencia/ui/`).
//! `cargo test --release --test pentagrama -- --nocapture` imprime las métricas y deja los PNG de Rust en `referencia/ui/rust/`.
use partitura_libre::partituras::{self, Repeticion};
use partitura_libre::ui::hoja::Prim;
use partitura_libre::ui::pentagrama::{Entrada, Pentagrama};
use serde_json::Value;
use std::path::{Path, PathBuf};
use std::process::Command;
use tiny_skia::Pixmap;

fn raiz() -> PathBuf { PathBuf::from(env!("CARGO_MANIFEST_DIR")) }

/// (caso, título, clave, armadura, tiene ♯ o ♩ en los textos que miden compases)
const CASOS: [(&str, &str, &str, Option<i32>, bool); 5] = [
    ("minueto", "Minueto de Bach", "", None, true),
    ("cancion-voz", "Una de arroz (voz)", "", None, true),
    ("cancion-piano", "Una de arroz (piano)", "", None, true),
    ("escala-nombres", "Escala con nombres", "fa", Some(1), true),
    ("repeticiones-escritas", "Repeticiones escritas", "", Some(1), false),
];

fn montar(caso: &str) -> Pentagrama {
    let (_, titulo, clave, armadura, _) = *CASOS.iter().find(|c| c.0 == caso).unwrap();
    let ruta = raiz().join(format!("tests/datos/pentagrama/{caso}.json"));
    let (bpm, notas) = partituras::leer_notas(&ruta).unwrap();
    let tempos = partituras::leer_tempos(&ruta).unwrap();
    let reps = partituras::repeticiones_validas(partituras::leer_repeticiones(&ruta).unwrap().as_ref(), &tempos).unwrap_or_default();
    let mut p = Pentagrama::new();
    p.poner(Entrada {
        notas, bpm, clave: clave.into(), nombres: true, letra: partituras::leer_letra(&ruta).unwrap(), titulo: titulo.into(), armadura,
        acordes: partituras::leer_acordes(&ruta).unwrap(), tempos, piano: partituras::leer_piano(&ruta).unwrap(),
        repeticiones: reps as Vec<Repeticion>, instrumental: partituras::leer_instrumental(&ruta).unwrap(),
        acompanamiento: vec![],
    });
    p
}

fn referencia(caso: &str) -> Value {
    serde_json::from_slice(&std::fs::read(raiz().join(format!("referencia/ui/maquetacion/{caso}.json"))).unwrap()).unwrap()
}

fn num(p: &Value, k: &str) -> f64 { p[k].as_f64().unwrap_or(0.0) }

/// (clase, números que se comparan, texto) de una primitiva nuestra.
fn ficha(p: &Prim) -> (&'static str, Vec<f64>, String) {
    let f = |v: &[f32]| v.iter().map(|&x| x as f64).collect::<Vec<_>>();
    match p {
        Prim::Linea { x1, y1, x2, y2, .. } => ("linea", f(&[*x1, *y1, *x2, *y2]), String::new()),
        Prim::Relleno { x, y, w, h, .. } | Prim::RellenoA { x, y, w, h, .. } => ("relleno", f(&[*x, *y, *w, *h]), String::new()),
        Prim::Texto { x, y, t, .. } => ("texto", f(&[*x, *y]), t.clone()),
        Prim::TextoCaja { x, y, w, h, t, .. } => ("texto_caja", f(&[*x, *y, *w, *h]), t.clone()),
        Prim::Curva { p, .. } => ("curva", f(&[p[0], p[1], p[6], p[7]]), String::new()),
        Prim::Elipse { x, y, .. } => ("elipse", f(&[*x, *y]), String::new()),
        Prim::RectRedondeado { x, y, w, h, .. } => ("rect_redondeado", f(&[*x, *y, *w, *h]), String::new()),
    }
}

fn ficha_ref(p: &Value) -> (String, Vec<f64>, String) {
    let k = p["k"].as_str().unwrap().to_string();
    let v = match k.as_str() {
        "linea" => vec![num(p, "x1"), num(p, "y1"), num(p, "x2"), num(p, "y2")],
        "relleno" | "texto_caja" => vec![num(p, "x"), num(p, "y"), num(p, "w"), num(p, "h")],
        "texto" | "elipse" => vec![num(p, "x"), num(p, "y")],
        "curva" => {
            let q = p["puntos"].as_array().unwrap();
            vec![q[0][1].as_f64().unwrap(), q[0][2].as_f64().unwrap(), q[3][1].as_f64().unwrap(), q[3][2].as_f64().unwrap()]
        }
        _ => vec![],
    };
    let k2 = if k == "texto" || k == "texto_caja" { p["t"].as_str().unwrap_or("").to_string() } else { String::new() };
    (k, v, k2)
}

fn estructura(p: &Pentagrama) -> Vec<Vec<usize>> {
    p.paginas.iter().map(|(primero, bases)| (0..bases.len()).map(|k| p.sistemas[primero + k].iter().filter(|q| q.signo.is_some()).count()).collect()).collect()
}

fn estructura_ref(j: &Value) -> Vec<Vec<usize>> {
    j["paginas"].as_array().unwrap().iter().map(|pg| pg["sistemas"].as_array().unwrap().iter().map(|s| s["compases"].as_array().unwrap().len()).collect()).collect()
}

/// (casan, total de referencia, total nuestras) por clase, emparejando por orden dentro de cada clase y página.
fn comparar(p: &Pentagrama, j: &Value) -> (std::collections::BTreeMap<String, [usize; 3]>, usize, usize) {
    let mut t: std::collections::BTreeMap<String, [usize; 3]> = Default::default();
    let n = j["paginas"].as_array().unwrap().len().min(p.n_paginas());
    for pg in 0..n {
        let nuestras: Vec<_> = p.pagina_prims(pg).iter().map(ficha).collect();
        let reales: Vec<_> = j["paginas"][pg]["primitivas"].as_array().unwrap().iter().map(ficha_ref).collect();
        let clases: std::collections::BTreeSet<String> = nuestras.iter().map(|f| f.0.to_string()).chain(reales.iter().map(|f| f.0.clone())).collect();
        for c in clases {
            let a: Vec<_> = nuestras.iter().filter(|f| f.0 == c).collect();
            let b: Vec<_> = reales.iter().filter(|f| f.0 == c).collect();
            let e = t.entry(c.clone()).or_default();
            e[1] += b.len();
            e[2] += a.len();
            if std::env::var("DEPURAR").is_ok() {
                for (m, n) in a.iter().zip(&b).filter(|(x, y)| !(x.2 == y.2 && x.1.len() == y.1.len() && x.1.iter().zip(&y.1).all(|(m, n)| (m - n).abs() <= 2.0))).take(6) {
                    println!("   pág {pg} {c}: nuestra {:?} {:?} / ref {:?} {:?}", m.1, m.2, n.1, n.2);
                }
            }
            e[0] += a.iter().zip(&b).filter(|(x, y)| x.2 == y.2 && x.1.len() == y.1.len() && x.1.iter().zip(&y.1).all(|(m, n)| (m - n).abs() <= 2.0)).count();
        }
    }
    let (ok, tot) = t.values().fold((0, 0), |(a, b), v| (a + v[0], b + v[1]));
    (t, ok, tot)
}

fn diferencia(a: &Path, b: &Path) -> f64 {
    let (a, b) = (Pixmap::load_png(a).unwrap(), Pixmap::load_png(b).unwrap());
    let (w, h) = (a.width().min(b.width()), a.height().min(b.height()));
    let (mut suma, mut n) = (0u64, 0u64);
    for y in 0..h {
        for x in 0..w {
            let (p, q) = (a.pixel(x, y).unwrap(), b.pixel(x, y).unwrap());
            suma += (p.red() as i32 - q.red() as i32).unsigned_abs() as u64 + (p.green() as i32 - q.green() as i32).unsigned_abs() as u64 + (p.blue() as i32 - q.blue() as i32).unsigned_abs() as u64;
            n += 3;
        }
    }
    suma as f64 / n as f64
}

fn pngs(dir: &Path, prefijo: &str) -> Vec<PathBuf> {
    let mut v: Vec<PathBuf> = std::fs::read_dir(dir).unwrap().filter_map(|e| e.ok()).map(|e| e.path()).filter(|p| {
        let n = p.file_name().unwrap().to_string_lossy().to_string();
        n.starts_with(&format!("{prefijo}-")) && n.ends_with(".png") && n[prefijo.len() + 1..n.len() - 4].chars().all(|c| c.is_ascii_digit())
    }).collect();
    v.sort();
    v
}

#[test]
fn pentagrama_contra_python() {
    let mut resumen = vec![];
    for (caso, ..) in CASOS {
        let (p, j) = (montar(caso), referencia(caso));
        let (mia, real) = (estructura(&p), estructura_ref(&j));
        let sis_mios: usize = mia.iter().map(Vec::len).sum();
        let sis_reales: usize = real.iter().map(Vec::len).sum();
        if mia != real {
            println!("   compases por sistema: nuestro {mia:?}\n                          ref    {real:?}");
        }
        let (tabla, ok, tot) = comparar(&p, &j);
        let por_sis: Vec<usize> = mia.iter().map(Vec::len).collect();
        let por_sis_ref: Vec<usize> = real.iter().map(Vec::len).collect();
        println!("== {caso}: páginas {} (ref {}), sistemas {sis_mios} (ref {sis_reales}), sistemas/página igual: {}, compases/sistema igual: {}", mia.len(), real.len(), por_sis == por_sis_ref, mia == real);
        println!("   primitivas a ±2 px: {ok}/{tot} = {:.1} %", 100.0 * ok as f64 / tot as f64);
        for (k, v) in &tabla {
            println!("     {k:16} casan {:5} de {:5} (nuestras {})", v[0], v[1], v[2]);
        }
        // PDF Rust -> PNG y comparación visual
        let dir = raiz().join("referencia/ui/rust");
        std::fs::create_dir_all(&dir).unwrap();
        let pdf = dir.join(format!("{caso}.pdf"));
        std::fs::write(&pdf, p.pdf()).unwrap();
        for v in pngs(&dir, caso) { std::fs::remove_file(v).unwrap(); }
        assert!(Command::new("pdftoppm").args(["-r", "100", "-png"]).arg(&pdf).arg(dir.join(caso)).status().unwrap().success());
        let (rust, orig) = (pngs(&dir, caso), pngs(&raiz().join("referencia/ui/pdf"), caso));
        let difs: Vec<f64> = rust.iter().zip(&orig).map(|(a, b)| diferencia(a, b)).collect();
        let media = difs.iter().sum::<f64>() / difs.len().max(1) as f64;
        println!("   PNG: {} págs. Rust / {} ref; diferencia media {media:.2}/255 (máx. {:.2})", rust.len(), orig.len(), difs.iter().cloned().fold(0.0, f64::max));
        assert_eq!(mia, real, "{caso}: páginas, sistemas y compases por sistema");
        assert!(100.0 * ok as f64 / tot as f64 >= 99.0, "{caso}: primitivas a ±2 px");
        assert!(media <= 6.0, "{caso}: diferencia visual {media}");
        assert_eq!(rust.len(), orig.len());
        resumen.push((caso, mia == real, 100.0 * ok as f64 / tot as f64, media));
    }
    println!("{resumen:?}");
}

#[test]
fn hit_testing() {
    let p = montar("repeticiones-escritas");
    let e = 10.0 * p.zoom;
    let (mut probadas, mut naturales) = (0, 0);
    for ([x, y, w, h], i) in p.cajas(0) {
        let hit = p.nota_en(0, x + w / 2.0, y + h / 2.0).unwrap();
        // si hay notas solapadas (acordes) puede salir otra; en esta melodía debe ser la misma
        assert_eq!(hit, i);
        probadas += 1;
        // la altura del centro de la cabeza devuelve el tono de la nota si es natural
        let tono = p.notas[i][2] as i64;
        if partituras::deletrear(tono, p.armadura).1 == 0 && (-10..=17).contains(&partituras::posicion(tono, &p.clave, p.armadura).0) {
            let (t, _, _) = p.tono_en(0, y + e).unwrap();
            assert_eq!(t, tono, "nota {i}");
            naturales += 1;
        }
    }
    println!("hit-testing: {probadas} notas, {naturales} tonos naturales comprobados");
    assert!(probadas > 40 && naturales > 10);
    assert_eq!(p.nota_en(0, 5.0, 5.0), None);
    // clic en introducir: tras la nota que queda a la izquierda
    let ([x, y, w, h], i) = p.cajas(0)[10];
    let (antes, _) = p.insercion_en(0, x + w + 1.0, y + h / 2.0).unwrap();
    assert_eq!(antes, i as i64);
}

#[test]
fn incremental_y_pantalla() {
    use std::time::Instant;
    let mut p = montar("cancion-piano");
    // Python: al arrastrar una nota solo se repinta la banda de su sistema y no se recoloca nada
    let antes = estructura(&p);
    let (pg, banda) = p.cambiar_tono(100, p.notas[100][2] as i64 + 2).unwrap();
    assert_eq!(antes, estructura(&p));
    let (b0, b1) = (banda[0], banda[1]);
    assert!(b1 - b0 > 100.0 && b1 - b0 < 600.0 && pg < p.n_paginas());
    p.recomponer();
    // pantalla: solo lo visible
    let dir = raiz().join("referencia/ui/rust");
    for escala in [1.0f32, 1.5] {
        let (ancho, alto) = (968.0f32, 700.0f32);
        let total = p.alto_en_pantalla(ancho as f64) as f32;
        let t = Instant::now();
        let img = p.imagen(ancho, alto, 0.0, escala);
        let uno = t.elapsed();
        let t = Instant::now();
        let mut y = 0.0;
        while y < total { let _ = p.imagen(ancho, alto, y, escala); y += alto; }
        let todo = t.elapsed();
        let (w, h) = (img.size().width, img.size().height);
        assert_eq!((w, h), ((ancho * escala).round() as u32, (alto * escala).round() as u32));
        println!("pantalla {escala}x: una vista {:.1} ms; recorrer las {} vistas de las 17 páginas {:.0} ms ({:.1} ms por vista)", uno.as_secs_f64() * 1e3, (total / alto).ceil(), todo.as_secs_f64() * 1e3, todo.as_secs_f64() * 1e3 / (total / alto).ceil() as f64);
        let mut buf = vec![0u8; (w * h * 4) as usize];
        p.pintar_en(&mut tiny_skia::PixmapMut::from_bytes(&mut buf, w, h).unwrap(), ancho, alto, 1500.0, escala);
        Pixmap::from_vec(buf, tiny_skia::IntSize::from_wh(w, h).unwrap()).unwrap().save_png(dir.join(format!("pantalla-piano-{escala}x.png"))).unwrap();
    }
    // maquetar y exportar la canción de piano
    for z in [1.0, 1.5] {
        let t = Instant::now();
        let mut q = montar("cancion-piano");
        let montar_t = t.elapsed();
        q.cambiar_zoom(z);
        let t = Instant::now();
        q.recomponer();
        let comp = t.elapsed();
        let t = Instant::now();
        let n: usize = (0..q.n_paginas()).map(|k| q.pagina_prims(k).len()).sum();
        let prims = t.elapsed();
        let t = Instant::now();
        let pdf = q.pdf();
        println!("piano zoom {z}: {} págs.; poner (maquetar con notas, tempos...) {:.0} ms; recomponer {:.0} ms; {n} primitivas {:.0} ms; PDF {:.0} ms ({} KB)", q.n_paginas(), montar_t.as_secs_f64() * 1e3, comp.as_secs_f64() * 1e3, prims.as_secs_f64() * 1e3, t.elapsed().as_secs_f64() * 1e3, pdf.len() / 1024);
    }
}
