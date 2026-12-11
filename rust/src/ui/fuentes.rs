//! Fuentes embebidas, medida y formado de texto (rustybuzz) y contornos de glifos (ttf-parser).
//! La misma fuente y el mismo formador sirven a la pantalla (tiny-skia), al PDF (krilla) y a la maquetación,
//! de modo que los anchos no dependen del sistema.
use rustybuzz::{Face, UnicodeBuffer};
use ttf_parser::{GlyphId, OutlineBuilder};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Fuente {
    Sans,
    SansNegrita,
    SansCursiva,
    Serif,
    SerifNegrita,
    Bravura,
    /// DejaVu Sans: solo el respaldo de ♯ ♭ ♩ (lo que Qt toma del sistema).
    Simbolos,
}

pub fn bytes(f: Fuente) -> &'static [u8] {
    match f {
        Fuente::Sans => include_bytes!("../../recursos/fuentes/NotoSans-Regular.ttf"),
        Fuente::SansNegrita => include_bytes!("../../recursos/fuentes/NotoSans-Bold.ttf"),
        Fuente::SansCursiva => include_bytes!("../../recursos/fuentes/NotoSans-Italic.ttf"),
        Fuente::Serif => include_bytes!("../../recursos/fuentes/NotoSerif-Regular.ttf"),
        Fuente::SerifNegrita => include_bytes!("../../recursos/fuentes/NotoSerif-Bold.ttf"),
        Fuente::Bravura => include_bytes!("../../recursos/fuentes/Bravura.otf"),
        Fuente::Simbolos => include_bytes!("../../recursos/fuentes/DejaVuSans.ttf"),
    }
}

/// Familia de `ficha-tema` / `maquetacion/*.json` (`serif`, `Sans Serif`, `Bravura`...) a fuente embebida.
/// Combinaciones que usa la app (Sans normal/cursiva/negrita, serif normal/negrita); serif cursiva y sans negrita cursiva no se usan.
pub fn por_familia(familia: &str, negrita: bool, cursiva: bool) -> Fuente {
    match (familia.to_lowercase().as_str(), negrita, cursiva) {
        ("bravura", _, _) => Fuente::Bravura,
        ("serif", false, _) => Fuente::Serif,
        ("serif", true, _) => Fuente::SerifNegrita,
        (_, true, _) => Fuente::SansNegrita,
        (_, false, true) => Fuente::SansCursiva,
        (_, false, false) => Fuente::Sans,
    }
}

const TODAS: [Fuente; 7] = [Fuente::Sans, Fuente::SansNegrita, Fuente::SansCursiva, Fuente::Serif, Fuente::SerifNegrita, Fuente::Bravura, Fuente::Simbolos];

/// Las caras de las 6 fuentes, analizadas una sola vez.
fn cara(f: Fuente) -> &'static Face<'static> {
    static CARAS: std::sync::OnceLock<Vec<Face<'static>>> = std::sync::OnceLock::new();
    let caras = CARAS.get_or_init(|| TODAS.iter().map(|&f| Face::from_slice(bytes(f), 0).expect("fuente embebida")).collect());
    &caras[TODAS.iter().position(|&t| t == f).expect("fuente")]
}

/// Glifo ya colocado: índice en la fuente y x del origen (px, desde el inicio del texto).
pub struct Colocado {
    pub gid: u16,
    pub x: f32,
    pub avance_em: f32,
    pub rango: std::ops::Range<usize>,
}

/// Forma `texto` a `px` píxeles (con kerning y ligaduras de la fuente). Devuelve los glifos y el ancho total en px.
pub fn formar(f: Fuente, texto: &str, px: f32) -> (Vec<Colocado>, f32) {
    let c = cara(f);
    let escala = px / c.units_per_em() as f32;
    let mut b = UnicodeBuffer::new();
    b.push_str(texto);
    let r = rustybuzz::shape(c, &[], b);
    let mut x = 0.0;
    let mut v = Vec::new();
    let infos = r.glyph_infos();
    for (i, (inf, pos)) in infos.iter().zip(r.glyph_positions()).enumerate() {
        let fin = infos.get(i + 1).map_or(texto.len(), |s| s.cluster as usize);
        v.push(Colocado { gid: inf.glyph_id as u16, x: x + pos.x_offset as f32 * escala, avance_em: pos.x_advance as f32 / c.units_per_em() as f32, rango: inf.cluster as usize..fin });
        x += pos.x_advance as f32 * escala;
    }
    (v, x)
}

/// Trozo de texto formado con una sola fuente, a `x` px del inicio del texto; `texto` es su rango en el texto original.
pub struct Tramo {
    pub f: Fuente,
    pub x: f32,
    pub texto: std::ops::Range<usize>,
    pub glifos: Vec<Colocado>,
}

/// Como `formar`, pero los caracteres que la fuente no tiene (♯ ♭ ♩ ♪...) se toman de DejaVu Sans embebida: es la que Qt
/// encuentra en el sistema de la referencia, y así el resultado no depende de la máquina.
pub fn formar_tramos(f: Fuente, texto: &str, px: f32) -> (Vec<Tramo>, f32) {
    let (principal, respaldo) = (cara(f), cara(Fuente::Simbolos));
    let falta = |c: char| f != Fuente::Bravura && f != Fuente::Simbolos && principal.glyph_index(c).is_none() && respaldo.glyph_index(c).is_some();
    let mut tramos = Vec::new();
    let mut x = 0.0;
    let mut inicio = 0;
    let chars: Vec<(usize, char)> = texto.char_indices().collect();
    for (i, &(_, c)) in chars.iter().enumerate() {
        let ultimo = i + 1 == chars.len();
        let corte = chars.get(i + 1).map(|&(_, d)| falta(d) != falta(c));
        if ultimo || corte == Some(true) {
            let fin = chars.get(i + 1).map_or(texto.len(), |&(p, _)| p);
            
            let usada = if falta(c) { Fuente::Simbolos } else { f };
            let (glifos, ancho) = formar(usada, &texto[inicio..fin], px);
            tramos.push(Tramo { f: usada, x, texto: inicio..fin, glifos });
            x += ancho;
            inicio = fin;
        }
    }
    (tramos, x)
}

/// Ancho en px del texto formado, con respaldo de Bravura (lo que usará `_medir` de la maquetación).
pub fn ancho(f: Fuente, texto: &str, px: f32) -> f32 {
    formar_tramos(f, texto, px).1
}

/// `QFontMetrics.horizontalAdvance`: el ancho de `ancho`, redondeado al píxel entero (lo que decide los compases por sistema).
/// Qt suma los avances de cada glifo truncados a 1/64 px (26.6) y redondea el total (0 diferencias en los 237 textos medidos
/// de `medidas-texto-qt.json`).
pub fn ancho_qt(f: Fuente, texto: &str, px: f32) -> f32 {
    let (tramos, _) = formar_tramos(f, texto, px);
    tramos.iter().flat_map(|t| t.glifos.iter()).map(|g| (g.avance_em * px * 64.0).floor() / 64.0).sum::<f32>().round()
}

/// (ascendente, descendente) en px, de `hhea`: lo que Qt usa en Linux para centrar texto en una caja.
pub fn metricas(f: Fuente, px: f32) -> (f32, f32) {
    let c = cara(f);
    let e = px / c.units_per_em() as f32;
    (c.ascender() as f32 * e, -(c.descender() as f32) * e)
}

pub fn glifo_de(f: Fuente, ch: char) -> Option<u16> {
    cara(f).glyph_index(ch).map(|g| g.0)
}

/// Segmento de contorno en unidades de la fuente, eje Y hacia arriba.
#[derive(Clone, Copy, Debug)]
pub enum Seg {
    M(f32, f32),
    L(f32, f32),
    Q(f32, f32, f32, f32),
    C(f32, f32, f32, f32, f32, f32),
    Z,
}

struct Recoge(Vec<Seg>);
impl OutlineBuilder for Recoge {
    fn move_to(&mut self, x: f32, y: f32) { self.0.push(Seg::M(x, y)) }
    fn line_to(&mut self, x: f32, y: f32) { self.0.push(Seg::L(x, y)) }
    fn quad_to(&mut self, a: f32, b: f32, x: f32, y: f32) { self.0.push(Seg::Q(a, b, x, y)) }
    fn curve_to(&mut self, a: f32, b: f32, c: f32, d: f32, x: f32, y: f32) { self.0.push(Seg::C(a, b, c, d, x, y)) }
    fn close(&mut self) { self.0.push(Seg::Z) }
}

/// Contorno del glifo `gid` de la fuente, ya en píxeles/unidades de hoja: origen en (`x`,`y`), Y hacia abajo, tamaño `px`.
pub fn contorno(f: Fuente, gid: u16, px: f32, x: f32, y: f32) -> Vec<Seg> {
    let c: &ttf_parser::Face = cara(f);
    let mut r = Recoge(Vec::new());
    if c.outline_glyph(GlyphId(gid), &mut r).is_none() {
        return Vec::new();
    }
    let s = px / c.units_per_em() as f32;
    let (fx, fy) = (move |a: f32| x + a * s, move |b: f32| y - b * s);
    r.0.into_iter()
        .map(|g| match g {
            Seg::M(a, b) => Seg::M(fx(a), fy(b)),
            Seg::L(a, b) => Seg::L(fx(a), fy(b)),
            Seg::Q(a, b, c, d) => Seg::Q(fx(a), fy(b), fx(c), fy(d)),
            Seg::C(a, b, c, d, e, g2) => Seg::C(fx(a), fy(b), fx(c), fy(d), fx(e), fy(g2)),
            Seg::Z => Seg::Z,
        })
        .collect()
}
