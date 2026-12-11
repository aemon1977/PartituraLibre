//! PDF vectorial A4 con krilla: las mismas primitivas que la pantalla; los glifos Bravura como trazados (mismos contornos)
//! y el texto normal como texto real con la fuente subconjunto embebida.
use super::fuentes::{self, Fuente, Seg};
use super::hoja::{self, Prim, A4_ALTO, A4_ANCHO};
use krilla::color::rgb;
use krilla::geom::{PathBuilder, Point, Transform};
use krilla::num::NormalizedF32;
use krilla::page::PageSettings;
use krilla::paint::{Fill, FillRule, Stroke};
use krilla::surface::Surface;
use krilla::text::{Font, GlyphId, KrillaGlyph};
use krilla::Document;

/// 1 unidad de hoja = 0,21 mm = 0,5953 pt.
pub const PT_POR_UNIDAD: f32 = 72.0 / 25.4 * 0.21;

fn trazado(segs: &[Seg]) -> Option<krilla::geom::Path> {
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

fn trazo(c: hoja::Color, w: f32, _op: f32, dash: Option<krilla::paint::StrokeDash>) -> Stroke {
    Stroke { paint: rgb::Color::new(c[0], c[1], c[2]).into(), width: w, line_cap: krilla::paint::LineCap::Square, dash, ..Default::default() }
}

fn relleno(c: hoja::Color) -> Fill {
    Fill { paint: rgb::Color::new(c[0], c[1], c[2]).into(), opacity: NormalizedF32::ONE, rule: FillRule::NonZero }
}

/// Texto real: formado con rustybuzz (mismo ancho que en pantalla) y subconjunto de la fuente embebido; los símbolos de
/// respaldo (Bravura) van como trazado.
fn texto_real(s: &mut Surface, fuente: Fuente, t: &str, px: f32, x: f32, y: f32, c: hoja::Color) {
    s.set_fill(Some(relleno(c)));
    for tr in fuentes::formar_tramos(fuente, t, px).0 {
        if tr.f == Fuente::Bravura {
            if let Some(path) = trazado(&hoja::trazar_texto(fuente, &t[tr.texto.clone()], px, x + tr.x, y)) {
                s.draw_path(&path);
            }
            continue;
        }
        let glifos: Vec<KrillaGlyph> =
            tr.glifos.iter().map(|g| KrillaGlyph::new(GlyphId::new(g.gid as u32), g.avance_em, 0.0, 0.0, 0.0, g.rango.clone(), None)).collect();
        let font = Font::new(fuentes::bytes(tr.f).to_vec().into(), 0).expect("fuente embebida");
        s.draw_glyphs(Point::from_xy(x + tr.x, y), &glifos, font, &t[tr.texto], px, false);
    }
}

/// Una página A4 con las primitivas (unidades de hoja).
pub fn pagina_a4(doc: &mut Document, prims: &[Prim]) {
    let mut pag = doc.start_page_with(PageSettings::from_wh(A4_ANCHO * PT_POR_UNIDAD, A4_ALTO * PT_POR_UNIDAD).expect("tamaño"));
    let mut s = pag.surface();
    s.push_transform(&Transform::from_scale(PT_POR_UNIDAD, PT_POR_UNIDAD));
    for p in prims {
        match p {
            Prim::Linea { x1, y1, x2, y2, w, c } => {
                let mut b = PathBuilder::new();
                b.move_to(*x1, *y1);
                b.line_to(*x2, *y2);
                s.set_fill(None);
                s.set_stroke(Some(trazo(*c, *w, 1.0, None)));
                if let Some(path) = b.finish() {
                    s.draw_path(&path);
                }
            }
            Prim::Relleno { x, y, w, h, c } => {
                let mut b = PathBuilder::new();
                b.move_to(*x, *y);
                b.line_to(x + w, *y);
                b.line_to(x + w, y + h);
                b.line_to(*x, y + h);
                b.close();
                s.set_stroke(None);
                s.set_fill(Some(relleno(*c)));
                if let Some(path) = b.finish() {
                    s.draw_path(&path);
                }
            }
            Prim::RellenoA { x, y, w, h, c, a } => {
                let mut b = PathBuilder::new();
                b.move_to(*x, *y);
                b.line_to(x + w, *y);
                b.line_to(x + w, y + h);
                b.line_to(*x, y + h);
                b.close();
                s.set_stroke(None);
                s.set_fill(Some(Fill { opacity: NormalizedF32::new(*a as f32 / 255.0).unwrap(), ..relleno(*c) }));
                if let Some(path) = b.finish() {
                    s.draw_path(&path);
                }
            }
            Prim::Curva { p, w, c } => {
                let mut b = PathBuilder::new();
                b.move_to(p[0], p[1]);
                b.cubic_to(p[2], p[3], p[4], p[5], p[6], p[7]);
                s.set_fill(None);
                s.set_stroke(Some(trazo(*c, *w, 1.0, None)));
                if let Some(path) = b.finish() {
                    s.draw_path(&path);
                }
            }
            Prim::Elipse { x, y, rx, ry, w, c } => {
                // cuatro cúbicas (la misma aproximación del círculo que usa Qt)
                let k = 0.552_284_8;
                let mut b = PathBuilder::new();
                b.move_to(x + rx, *y);
                b.cubic_to(x + rx, y + k * ry, x + k * rx, y + ry, *x, y + ry);
                b.cubic_to(x - k * rx, y + ry, x - rx, y + k * ry, x - rx, *y);
                b.cubic_to(x - rx, y - k * ry, x - k * rx, y - ry, *x, y - ry);
                b.cubic_to(x + k * rx, y - ry, x + rx, y - k * ry, x + rx, *y);
                b.close();
                s.set_fill(Some(relleno(*c)));
                s.set_stroke(Some(trazo(*c, *w, 1.0, None)));
                if let Some(path) = b.finish() {
                    s.draw_path(&path);
                }
            }
            Prim::RectRedondeado { x, y, w, h, r, trazo: g, c, guion } => {
                let (x2, y2) = (x + w, y + h);
                let mut b = PathBuilder::new();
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
                s.set_fill(None);
                let dash = guion.then(|| krilla::paint::StrokeDash { array: vec![4.0 * g, 2.0 * g], offset: 0.0 });
                s.set_stroke(Some(trazo(*c, *g, 1.0, dash)));
                if let Some(path) = b.finish() {
                    s.draw_path(&path);
                }
            }
            Prim::Texto { x, y, t, f, px, c } => por_tipo(&mut s, *f, t, *px, *x, *y, *c),
            Prim::TextoCaja { x, y, w, h, flags, t, f, px, c } => {
                let (ox, oy) = hoja::origen_en_caja([*x, *y, *w, *h], *flags, *f, *px, fuentes::ancho(*f, t, *px));
                por_tipo(&mut s, *f, t, *px, ox, oy, *c)
            }
        }
    }
    s.pop();
    s.finish();
    pag.finish();
}

fn por_tipo(s: &mut Surface, f: Fuente, t: &str, px: f32, x: f32, y: f32, c: hoja::Color) {
    s.set_stroke(None);
    if f == Fuente::Bravura {
        if let Some(path) = trazado(&hoja::trazar_texto(f, t, px, x, y)) {
            s.set_fill(Some(relleno(c)));
            s.draw_path(&path);
        }
    } else {
        texto_real(s, f, t, px, x, y, c);
    }
}

/// PDF de una o varias páginas A4.
pub fn documento(paginas: &[Vec<Prim>]) -> Vec<u8> {
    let mut doc = Document::new();
    for p in paginas {
        pagina_a4(&mut doc, p);
    }
    doc.finish().expect("PDF")
}
