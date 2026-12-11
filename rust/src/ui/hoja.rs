//! Hoja de partitura: primitivas de dibujo (las de `referencia/ui/maquetacion/*.json`) y su pintado en un `Pixmap`.
//! El PDF (`pdf.rs`) consume las mismas primitivas, así que pantalla y PDF comparten contornos y colocación de texto.
use super::fuentes::{self, Fuente, Seg};
use serde_json::Value;
use slint::{Image, Rgba8Pixel, SharedPixelBuffer};
use tiny_skia::{Color as Col, FillRule, Paint, PathBuilder, Pixmap, PixmapMut, Rect, Stroke, Transform};

pub const A4_ANCHO: f32 = 1000.0;
pub const A4_ALTO: f32 = 1414.0;

pub type Color = [u8; 3];

#[derive(Clone, Debug)]
pub enum Prim {
    Linea { x1: f32, y1: f32, x2: f32, y2: f32, w: f32, c: Color },
    Relleno { x: f32, y: f32, w: f32, h: f32, c: Color },
    /// Relleno con transparencia (`a` de 0 a 255): el cursor de introducción.
    RellenoA { x: f32, y: f32, w: f32, h: f32, c: Color, a: u8 },
    /// Curva de Bézier cúbica: `p` = [x0, y0, c1x, c1y, c2x, c2y, x1, y1] (ligaduras).
    Curva { p: [f32; 8], w: f32, c: Color },
    /// Elipse rellena y con contorno del mismo color (grosor `w`).
    Elipse { x: f32, y: f32, rx: f32, ry: f32, w: f32, c: Color },
    /// Rectángulo redondeado sin relleno (marco de selección), con trazo discontinuo si `guion`.
    RectRedondeado { x: f32, y: f32, w: f32, h: f32, r: f32, trazo: f32, c: Color, guion: bool },
    /// Texto con origen en la línea base: `smufl` o texto normal.
    Texto { x: f32, y: f32, t: String, f: Fuente, px: f32, c: Color },
    /// Texto dentro de una caja (`flags` de Qt: 1 izq, 2 der, 4 centro; 128 centro vertical).
    TextoCaja { x: f32, y: f32, w: f32, h: f32, flags: u32, t: String, f: Fuente, px: f32, c: Color },
}

fn color(s: &str) -> Color {
    let n = u32::from_str_radix(s.trim_start_matches('#'), 16).unwrap_or(0);
    [(n >> 16) as u8, (n >> 8) as u8, n as u8]
}

/// Primitivas de la página `pagina` de un JSON de maquetación. Ignora (y cuenta) las curvas, elipses, etc.: el spike no las pinta.
pub fn leer(json: &Value, pagina: usize) -> (Vec<Prim>, usize) {
    let mut v = Vec::new();
    let mut omitidas = 0;
    let f32_ = |p: &Value, k: &str| p[k].as_f64().unwrap_or(0.0) as f32;
    for p in json["paginas"][pagina]["primitivas"].as_array().expect("primitivas") {
        let c = color(p["c"].as_str().unwrap_or("#000000"));
        let fuente = |p: &Value| {
            let f = &p["f"];
            (fuentes::por_familia(f[0].as_str().unwrap_or(""), f[2].as_bool().unwrap_or(false), f[3].as_bool().unwrap_or(false)), f[1].as_f64().unwrap_or(10.0) as f32)
        };
        match p["k"].as_str().unwrap_or("") {
            "linea" => v.push(Prim::Linea { x1: f32_(p, "x1"), y1: f32_(p, "y1"), x2: f32_(p, "x2"), y2: f32_(p, "y2"), w: f32_(p, "w"), c }),
            "relleno" => v.push(Prim::Relleno { x: f32_(p, "x"), y: f32_(p, "y"), w: f32_(p, "w"), h: f32_(p, "h"), c }),
            "texto" => {
                let (f, px) = fuente(p);
                v.push(Prim::Texto { x: f32_(p, "x"), y: f32_(p, "y"), t: p["t"].as_str().unwrap_or("").into(), f, px, c })
            }
            "texto_caja" => {
                let (f, px) = fuente(p);
                v.push(Prim::TextoCaja { x: f32_(p, "x"), y: f32_(p, "y"), w: f32_(p, "w"), h: f32_(p, "h"), flags: p["flags"].as_u64().unwrap_or(1) as u32, t: p["t"].as_str().unwrap_or("").into(), f, px, c })
            }
            _ => omitidas += 1,
        }
    }
    (v, omitidas)
}

/// Origen (x, y de línea base) de un texto en caja, como lo haría `QPainter.drawText(QRect, flags, texto)`.
pub fn origen_en_caja([x, y, w, h]: [f32; 4], flags: u32, f: Fuente, px: f32, ancho: f32) -> (f32, f32) {
    let (asc, desc) = fuentes::metricas(f, px);
    let ox = if flags & 4 != 0 { x + (w - ancho) / 2.0 } else if flags & 2 != 0 { x + w - ancho } else { x };
    let oy = if flags & 128 != 0 { y + (h - (asc + desc)) / 2.0 + asc } else if flags & 64 != 0 { y + h - desc } else { y + asc };
    (ox, oy)
}

/// Contornos de un texto formado con origen (`x`,`y`): un solo vector de segmentos.
pub fn trazar_texto(f: Fuente, texto: &str, px: f32, x: f32, y: f32) -> Vec<Seg> {
    let (tramos, _) = fuentes::formar_tramos(f, texto, px);
    tramos.iter().flat_map(|t| t.glifos.iter().flat_map(|c| fuentes::contorno(t.f, c.gid, px, x + t.x + c.x, y))).collect()
}

pub fn a_skia(segs: &[Seg]) -> Option<tiny_skia::Path> {
    let mut b = PathBuilder::new();
    for s in segs {
        match *s {
            Seg::M(x, y) => b.move_to(x, y),
            Seg::L(x, y) => b.line_to(x, y),
            Seg::Q(a, c, x, y) => b.quad_to(a, c, x, y),
            Seg::C(a, c, d, e, x, y) => b.cubic_to(a, c, d, e, x, y),
            Seg::Z => b.close(),
        }
    }
    b.finish()
}

/// Como `QPen` por defecto: terminación cuadrada.
fn trazo(w: f32) -> Stroke {
    Stroke { width: w, line_cap: tiny_skia::LineCap::Square, ..Default::default() }
}

fn pintura(c: Color) -> Paint<'static> {
    let mut p = Paint::default();
    p.set_color_rgba8(c[0], c[1], c[2], 255);
    p.anti_alias = true;
    p
}

/// Pinta `prims` (unidades de hoja) en `pix` con `k` píxeles por unidad, desplazado (`dx`,`dy`) px.
pub fn pintar(pix: &mut PixmapMut, prims: &[Prim], k: f32, dx: f32, dy: f32) {
    let t = Transform::from_row(k, 0.0, 0.0, k, dx, dy);
    for p in prims {
        match p {
            Prim::Linea { x1, y1, x2, y2, w, c } => {
                let mut b = PathBuilder::new();
                b.move_to(*x1, *y1);
                b.line_to(*x2, *y2);
                if let Some(path) = b.finish() {
                    pix.stroke_path(&path, &pintura(*c), &trazo(*w), t, None);
                }
            }
            Prim::RellenoA { x, y, w, h, c, a } => {
                if let Some(r) = Rect::from_xywh(*x, *y, *w, *h) {
                    let mut p = pintura(*c);
                    p.set_color_rgba8(c[0], c[1], c[2], *a);
                    pix.fill_rect(r, &p, t, None);
                }
            }
            Prim::Curva { p, w, c } => {
                let mut b = PathBuilder::new();
                b.move_to(p[0], p[1]);
                b.cubic_to(p[2], p[3], p[4], p[5], p[6], p[7]);
                if let Some(path) = b.finish() {
                    pix.stroke_path(&path, &pintura(*c), &trazo(*w), t, None);
                }
            }
            Prim::Elipse { x, y, rx, ry, w, c } => {
                if let Some(path) = Rect::from_xywh(x - rx, y - ry, 2.0 * rx, 2.0 * ry).and_then(PathBuilder::from_oval) {
                    pix.fill_path(&path, &pintura(*c), FillRule::Winding, t, None);
                    pix.stroke_path(&path, &pintura(*c), &trazo(*w), t, None);
                }
            }
            Prim::RectRedondeado { x, y, w, h, r, trazo: g, c, guion } => {
                let mut b = PathBuilder::new();
                let (x2, y2) = (x + w, y + h);
                b.move_to(x + r, *y);
                b.line_to(x2 - r, *y);
                b.quad_to(x2, *y, x2, y + r);
                b.line_to(x2, y2 - r);
                b.quad_to(x2, y2, x2 - r, y2);
                b.line_to(x + r, y2);
                b.quad_to(*x, y2, *x, y2 - r);
                b.line_to(*x, y + r);
                b.quad_to(*x, *y, x + r, *y);
                b.close();
                if let Some(path) = b.finish() {
                    let mut st = trazo(*g);
                    if *guion {
                        st.dash = tiny_skia::StrokeDash::new(vec![4.0 * g, 2.0 * g], 0.0);
                    }
                    pix.stroke_path(&path, &pintura(*c), &st, t, None);
                }
            }
            Prim::Relleno { x, y, w, h, c } => {
                if let Some(r) = Rect::from_xywh(*x, *y, *w, *h) {
                    pix.fill_rect(r, &pintura(*c), t, None);
                }
            }
            Prim::Texto { x, y, t: txt, f, px, c } => rellenar(pix, &trazar_texto(*f, txt, *px, *x, *y), *c, t),
            Prim::TextoCaja { x, y, w, h, flags, t: txt, f, px, c } => {
                let (ox, oy) = origen_en_caja([*x, *y, *w, *h], *flags, *f, *px, fuentes::ancho(*f, txt, *px));
                rellenar(pix, &trazar_texto(*f, txt, *px, ox, oy), *c, t)
            }
        }
    }
}

fn rellenar(pix: &mut PixmapMut, segs: &[Seg], c: Color, t: Transform) {
    if let Some(path) = a_skia(segs) {
        pix.fill_path(&path, &pintura(c), FillRule::Winding, t, None);
    }
}

pub fn papel() -> Col { Col::from_rgba8(0xfd, 0xfc, 0xf7, 255) }
pub fn mesa() -> Col { Col::from_rgba8(0x2f, 0x39, 0x48, 255) }

/// Hoja A4 completa de `ancho_px` píxeles de ancho sobre papel `#fdfcf7`.
pub fn hoja_a4(prims: &[Prim], ancho_px: u32) -> Pixmap {
    let k = ancho_px as f32 / A4_ANCHO;
    let mut pix = Pixmap::new(ancho_px, (A4_ALTO * k).round() as u32).expect("pixmap");
    pix.fill(papel());
    pintar(&mut pix.as_mut(), prims, k, 0.0, 0.0);
    pix
}

/// Zona de la ventana (`ancho` x `alto` lógicos) con la mesa y la hoja de `ancho_hoja` lógicos a (`x`,`y`), pintada
/// directamente en un `SharedPixelBuffer` a la escala de la ventana: así la imagen sale 1:1 con los píxeles físicos.
pub fn imagen_de_hoja(prims: &[Prim], ancho: f32, alto: f32, x: f32, y: f32, ancho_hoja: f32, escala: f32) -> Image {
    let mut buf = SharedPixelBuffer::<Rgba8Pixel>::new((ancho * escala).round() as u32, (alto * escala).round() as u32);
    let (w, h) = (buf.width(), buf.height());
    let mut pix = PixmapMut::from_bytes(buf.make_mut_bytes(), w, h).expect("pixmap");
    pix.fill(mesa());
    let k = ancho_hoja * escala / A4_ANCHO;
    if let Some(r) = Rect::from_xywh(x * escala, y * escala, ancho_hoja * escala, A4_ALTO * k) {
        let mut p = Paint::default();
        p.set_color(papel());
        pix.fill_rect(r, &p, Transform::identity(), None);
    }
    pintar(&mut pix, prims, k, x * escala, y * escala);
    Image::from_rgba8_premultiplied(buf)
}
