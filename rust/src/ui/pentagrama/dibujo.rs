//! Generación de primitivas (`_pintar` y `_pintar_signo` de pentagrama.py), en unidades de hoja y en el mismo orden que Python.
use super::*;
use crate::ui::fuentes::{self, Fuente};
use crate::ui::hoja::Prim;

const G_CLAVE_SOL8: &str = "\u{e052}";
const G_CLAVE_SOL: &str = "\u{e050}";
const G_CLAVE_FA: &str = "\u{e062}";
const G_CLAVE_DO: &str = "\u{e05c}";
const G_SEGNO: &str = "\u{e047}";
const G_BEMOL: &str = "\u{e260}";
const G_BECUADRO: &str = "\u{e261}";
const G_SOSTENIDO: &str = "\u{e262}";
const G_CUATRO: &str = "\u{e084}";
const G_NEGRA: &str = "\u{e0a4}";
const G_PUNTILLO: &str = "\u{e1e7}";
// armadura en clave de Sol: (letra, octava) en el orden en que se escriben
const ARMADURA_SOSTENIDOS: [(i64, i64); 7] = [(3, 5), (0, 5), (4, 5), (1, 5), (5, 4), (2, 5), (6, 4)];
const ARMADURA_BEMOLES: [(i64, i64); 7] = [(6, 4), (2, 5), (5, 4), (1, 5), (4, 4), (0, 5), (3, 4)];

fn g_clave(c: &str) -> &'static str {
    match c {
        "sol8" => G_CLAVE_SOL8,
        "sol" => G_CLAVE_SOL,
        "fa" => G_CLAVE_FA,
        _ => G_CLAVE_DO,
    }
}

fn desplaza_clave(c: &str) -> (i64, i64) {
    match c {
        "fa" => (-2, 9),
        "do3" => (-1, 9),
        "do4" => (1, 8),
        _ => (0, 9),
    }
}

fn g_cabeza(fig: &str) -> &'static str {
    match fig {
        "redonda" => "\u{e0a2}",
        "blanca" => "\u{e0a3}",
        _ => G_NEGRA,
    }
}

fn g_corchete(fig: &str, arriba: bool) -> Option<&'static str> {
    match (fig, arriba) {
        ("corchea", true) => Some("\u{e240}"),
        ("corchea", false) => Some("\u{e241}"),
        ("semicorchea", true) => Some("\u{e242}"),
        ("semicorchea", false) => Some("\u{e243}"),
        _ => None,
    }
}

fn g_silencio(fig: &str) -> (&'static str, i64) {
    match fig {
        "redonda" => ("\u{e4e3}", 6),
        "blanca" => ("\u{e4e4}", 4),
        "negra" => ("\u{e4e5}", 4),
        "corchea" => ("\u{e4e6}", 4),
        _ => ("\u{e4e7}", 4),
    }
}

fn texto(x: f64, y: f64, t: &str, f: Fuente, px: f32, c: [u8; 3]) -> Prim {
    Prim::Texto { x: x as f32, y: y as f32, t: t.to_string(), f, px, c }
}

#[allow(clippy::too_many_arguments)]
fn caja(x: f64, y: f64, w: f64, h: f64, flags: u32, t: &str, f: Fuente, px: f32, c: [u8; 3]) -> Prim {
    Prim::TextoCaja { x: x as f32, y: y as f32, w: w as f32, h: h as f32, flags, t: t.to_string(), f, px, c }
}

fn linea(x1: f64, y1: f64, x2: f64, y2: f64, w: f64, c: [u8; 3]) -> Prim {
    Prim::Linea { x1: x1 as f32, y1: y1 as f32, x2: x2 as f32, y2: y2 as f32, w: w as f32, c }
}

fn relleno(x: f64, y: f64, w: f64, h: f64, c: [u8; 3]) -> Prim {
    Prim::Relleno { x: x as f32, y: y as f32, w: w as f32, h: h as f32, c }
}

const CENTRO: u32 = 4 | 128;

impl Pentagrama {
    /// La nota de la hoja que representa a la nota `i` (con repeticiones, la escrita que suena igual).
    pub fn escrita(&self, mut i: i64) -> i64 {
        for _ in &self.repeticiones {
            if i >= 0 {
                i = self.doble.get(&(i as usize)).copied().unwrap_or(i);
            }
        }
        i
    }

    fn sans(&self) -> Fuente {
        Fuente::Sans
    }

    /// Título y datos de la primera página.
    pub fn cabecera_prims(&self) -> Vec<Prim> {
        let z = self.zoom;
        let (pl, pt, pw) = (MARGEN, MARGEN, A4_ANCHO - 2.0 * MARGEN);
        let (izq, der) = (pl + 34.0 * z, pl + pw - 30.0 * z);
        let titulo = if self.titulo.is_empty() { "Partitura sin título" } else { &self.titulo };
        let sub = if self.piano {
            format!("Piano · clave de Sol y Fa  ·  {}", self.tonalidad)
        } else if self.abajo_desde.is_some() {
            format!("Voz y acompañamiento  ·  {}", self.tonalidad)
        } else if self.notas.is_empty() {
            partituras::datos_clave(&self.clave).0.to_string()
        } else {
            format!("{}  ·  {}", partituras::datos_clave(&self.clave).0, self.tonalidad)
        };
        vec![
            caja(pl, pt + 22.0 * z, pw, 34.0 * z, CENTRO, titulo, Fuente::Serif, tam(24.0, z), TINTA),
            caja(izq, pt + 60.0 * z, der - izq, 18.0 * z, 2, "Partitura Libre", Fuente::Serif, tam(11.0, z), TINTA),
            caja(izq, pt + 60.0 * z, der - izq, 18.0 * z, 1, &sub, Fuente::Serif, tam(11.0, z), TINTA),
        ]
    }

    /// «n / total» al pie de la página.
    pub fn pie_prims(&self, n: usize) -> Vec<Prim> {
        vec![caja(MARGEN, A4_ALTO - 46.0, A4_ANCHO - 2.0 * MARGEN, 16.0, CENTRO, &format!("{} / {}", n + 1, self.paginas.len()), self.sans(), tam(10.0, 1.0), TENUE)]
    }

    /// Todo lo de la página `n` (A4 completa) para el PDF.
    pub fn pagina_prims(&self, n: usize) -> Vec<Prim> {
        let mut v = if n == 0 { self.cabecera_prims() } else { vec![] };
        let (primero, bases) = &self.paginas[n];
        for s in *primero..*primero + bases.len() {
            v.extend(self.sistema_prims(s, false));
        }
        v.extend(self.pie_prims(n));
        v
    }

    /// Mensaje de la hoja vacía (solo en pantalla).
    pub fn vacio_prims(&self) -> Vec<Prim> {
        let z = self.zoom;
        let base = self.paginas.first().and_then(|p| p.1.first()).copied().unwrap_or(0.0);
        vec![caja(
            MARGEN + 34.0 * z, base + 5.0 * ESP * z, A4_ANCHO - 2.0 * MARGEN - 64.0 * z, 40.0 * z, CENTRO,
            "Graba o importa un audio, o pulsa «Introducir» y haz clic en el pentagrama para escribir notas.", self.sans(), tam(13.0, z), TENUE,
        )]
    }

    /// Línea naranja de la reproducción en el segundo `t`, si está en la hoja.
    pub fn cursor_prims(&self, t: f64) -> Vec<Prim> {
        self.lugar_de(t).map_or(vec![], |l| self.cursor_prims_en(l))
    }

    pub(crate) fn cursor_prims_en(&self, l: Lugar) -> Vec<Prim> {
        let (z, e, base) = (self.zoom, ESP * self.zoom, self.base(l.sistema));
        vec![linea(l.x, base - 11.0 * e / 2.0 - 8.0 * e / 2.0, l.x, base + if self.dos() { self.separacion() + 3.0 } else { 3.0 } * e, (2.4 * z).max(2.0), SONANDO)]
    }

    /// Primitivas del sistema global `s`. `pantalla`: nota elegida y sonando en color, cursor de introducción.
    pub fn sistema_prims(&self, s: usize, pantalla: bool) -> Vec<Prim> {
        let mut v: Vec<Prim> = vec![];
        let piezas = &self.sistemas[s];
        let base = self.base(s);
        let (z, e) = (self.zoom, ESP * self.zoom);
        let (izq, der) = (MARGEN + 34.0 * z, A4_ANCHO - MARGEN - 30.0 * z);
        let total = self.sistemas.len();
        let sel = if pantalla { self.escrita(self.sel) } else { -1 };
        let sonando = if pantalla { self.sonando } else { -1 };
        let grosor = (1.1 * z).max(1.0);
        let f_acorde = (Fuente::SansNegrita, tam(15.0, z));
        let f_tempo = (Fuente::SerifNegrita, tam(13.0, z));
        let f_nombre = (Fuente::Sans, tam(12.0, z));
        let f_peque = (Fuente::Sans, tam(10.0, z));
        let musica = (Fuente::Bravura, crate::compat::redondear(4.0 * e) as f32);
        let hay_letra = self.hay_letra();
        let arm = partituras::alteraciones(self.armadura);
        let ancho_arm = self.armadura.abs() as f64 * ANCHO_ALTERACION * z;
        let ancho = 1.18 * e;
        let y = |pos: f64| base - pos * e / 2.0;
        let ultimo = s == total - 1;
        let fin = if !ultimo || piezas.is_empty() { der } else { der.min(piezas[piezas.len() - 1].x + piezas[piezas.len() - 1].ancho) };
        let sep = self.separacion() * e;
        let claves: Vec<(&str, f64)> = if self.dos() {
            let (arriba, abajo) = self.claves_dos();
            vec![(arriba, base), (abajo, base + sep)]
        } else {
            vec![(self.clave.as_str(), base)]
        };
        if self.dos() {
            v.push(linea(izq - 8.0 * z, base - 8.0 * e, izq - 8.0 * z, base + sep, grosor, TINTA));
            v.push(linea(izq - 8.0 * z, base - 8.0 * e, izq, base - 8.0 * e, grosor, TINTA));
            v.push(linea(izq - 8.0 * z, base + sep, izq, base + sep, grosor, TINTA));
        }
        for &(clave, bs) in &claves {
            let ys = |pos: f64| bs - pos * e / 2.0;
            for l in 0..5 {
                v.push(linea(izq, ys(2.0 * l as f64), fin, ys(2.0 * l as f64), grosor, TINTA));
            }
            v.push(linea(izq, ys(0.0), izq, ys(8.0), grosor, TINTA));
            if ultimo {
                v.push(linea(fin - 5.0 * z, ys(0.0), fin - 5.0 * z, ys(8.0), grosor, TINTA));
                v.push(relleno(fin - 2.5 * z, ys(8.0), 2.5 * z, 4.0 * e, TINTA));
            } else if !piezas[piezas.len() - 1].abierto {
                v.push(linea(fin, ys(0.0), fin, ys(8.0), grosor, TINTA));
            }
            v.push(texto(izq + 8.0 * z, ys(partituras::datos_clave(clave).2 as f64), g_clave(clave), musica.0, musica.1, TINTA));
            if self.armadura != 0 {
                let orden = if self.armadura > 0 { &ARMADURA_SOSTENIDOS } else { &ARMADURA_BEMOLES };
                for (k, &(letra, octava)) in orden.iter().take(self.armadura.unsigned_abs() as usize).enumerate() {
                    let (desplaza, maximo) = desplaza_clave(clave);
                    let mut pos = octava * 7 + letra - 30 + desplaza;
                    pos = if pos > maximo { pos - 7 } else if pos < -1 { pos + 7 } else { pos };
                    let g = if self.armadura > 0 { G_SOSTENIDO } else { G_BEMOL };
                    v.push(texto(izq + 40.0 * z + k as f64 * ANCHO_ALTERACION * z, ys(pos as f64), g, musica.0, musica.1, TINTA));
                }
            }
        }
        if s == 0 {
            v.push(texto(izq + 46.0 * z + ancho_arm, y(6.0), G_CUATRO, musica.0, musica.1, TINTA));
            v.push(texto(izq + 46.0 * z + ancho_arm, y(2.0), G_CUATRO, musica.0, musica.1, TINTA));
        } else if !piezas.is_empty() {
            v.push(texto(izq + 2.0, y(8.0) - 6.0 * z, &(piezas[0].compas + 1).to_string(), f_peque.0, f_peque.1, TENUE));
        }
        let graves: Vec<i64> = piezas
            .iter()
            .filter(|p| p.silencio.is_none() && !(self.abajo_desde.is_some() && p.abajo))
            .flat_map(|p| p.col.iter().map(|&i| partituras::posicion(self.notas[i][2] as i64, self.clave_nota(i), self.armadura).0))
            .collect();
        let texto_y = if self.piano {
            14.5 * e
        } else {
            let y = (graves.iter().map(|&q| 0.5 - (q.max(-10)) as f64 / 2.0).fold(1.4, f64::max) + 1.0) * e;
            if self.abajo_desde.is_some() { y.min(6.5 * e) } else { y } // que no pise el pentagrama del acompañamiento
        };
        let acorde_y = 10.5f64.min(graves.iter().map(|&q| q.min(17) as f64 / 2.0 + 1.7).fold(6.2, f64::max)) * e;
        let letras = Self::de_mas(piezas).1;
        let mut compas_actual: Option<usize> = None;
        let mut estado: std::collections::HashMap<(i64, i64), i64> = Default::default();
        let mut ligaduras: std::collections::HashMap<(usize, usize), (f64, usize)> = Default::default();
        let sobre_acordes = if self.acordes.is_empty() { 0.0 } else { 22.0 * z };
        for p in piezas {
            let (x, col) = (p.x, &p.col);
            if let Some(t) = &p.tempo {
                v.push(texto(x - 2.0, base - acorde_y - sobre_acordes, t, f_tempo.0, f_tempo.1, TINTA));
            }
            if let Some(r) = p.rotulo {
                let desp = p.tempo.as_ref().map_or(0.0, |t| fuentes::ancho_qt(f_tempo.0, t, f_tempo.1) as f64 + 14.0 * z);
                v.push(texto(x - 2.0 + desp, base - acorde_y - sobre_acordes, r, Fuente::SansCursiva, tam(14.0, z), TINTA));
            }
            if let Some(a) = &p.acorde {
                let cabe = p.ancho / 1f64.max(fuentes::ancho_qt(f_acorde.0, a, f_acorde.1) as f64 + 4.0 * z);
                let px = if p.multi > 0 && cabe < 1.0 { 6f32.max((f_acorde.1 as f64 * cabe).trunc() as f32) } else { f_acorde.1 };
                v.push(texto(x - 2.0, base - acorde_y, a, f_acorde.0, px, TINTA));
            }
            if compas_actual != Some(p.compas) {
                compas_actual = Some(p.compas);
                estado.clear();
            }
            if p.barra {
                for &(_, bs) in &claves {
                    v.push(linea(p.x0, bs, p.x0, bs - 4.0 * e, grosor, TINTA));
                }
            }
            if let Some(sg) = &p.signo {
                self.signo_prims(&mut v, p, sg, &claves, base - acorde_y - (if self.acordes.is_empty() { 0.0 } else { 22.0 } + 20.0) * z, e, z, grosor);
            }
            for (n, t) in &p.versos {
                v.push(texto(x - 2.0, base + texto_y + 13.0 * z + 19.0 * z * *n as f64, t, Fuente::SansCursiva, tam(14.0, z), TINTA));
            }
            if let Some(l) = &p.llamada {
                v.push(texto(x - 2.0, base - acorde_y, l, f_acorde.0, f_acorde.1, TINTA));
                for &(_, bs) in &claves {
                    v.push(texto((x + p.x1) / 2.0 - e, bs - 0.5 * e, G_SEGNO, musica.0, musica.1, TINTA));
                }
                continue;
            }
            if p.multi > 0 {
                for &(_, bs) in &claves {
                    let (medio, fin_x) = (bs - 2.0 * e, p.x1 - 14.0 * z);
                    v.push(relleno(x, medio - 0.3 * e, fin_x - x, 0.6 * e, TINTA));
                    for xb in [x, fin_x] {
                        v.push(linea(xb, medio - e, xb, medio + e, (1.6 * z).max(1.0), TINTA));
                    }
                    v.push(caja(x, bs - 6.0 * e, fin_x - x, 1.8 * e, CENTRO, &p.multi.to_string(), f_acorde.0, f_acorde.1, TINTA));
                }
                continue;
            }
            if let Some(sil) = p.silencio {
                let (simbolo, pos) = g_silencio(sil);
                v.push(texto(x, y(pos as f64) + if p.abajo { sep } else { 0.0 }, simbolo, musica.0, musica.1, TINTA));
                continue;
            }
            let cantado = if p.ligada || self.cantado(col).is_empty() { String::new() } else { p.numero.clone().unwrap_or_default() + &self.cantado(col) };
            if !cantado.is_empty() {
                let canta_ya = pantalla && col.iter().any(|&i| i as i64 == sonando);
                let f = if canta_ya { Fuente::SansNegrita } else { Fuente::SansCursiva };
                v.push(texto(x - 2.0, base + texto_y + 13.0 * z, &cantado, f, tam(14.0, z), if canta_ya { SONANDO } else { TINTA }));
            }
            for (k, &i) in col.iter().enumerate() {
                let tono = self.notas[i][2] as i64;
                let clave_nota = self.clave_nota(i);
                let base_nota = base + if self.dos() && self.abajo(i) { sep } else { 0.0 };
                let yn = |pos: i64| base_nota - pos as f64 * e / 2.0;
                let pos = partituras::posicion(tono, clave_nota, self.armadura).0.clamp(-10, 17);
                let (letra_n, alt, octava) = partituras::deletrear(tono, self.armadura);
                let vigente = *estado.get(&(letra_n, octava)).unwrap_or(&arm.get(&letra_n).copied().unwrap_or(0));
                estado.insert((letra_n, octava), alt);
                let color = if i as i64 == sel { ELEGIDA } else if i as i64 == sonando && pantalla { SONANDO } else { TINTA };
                let mut extra = -2;
                while extra > pos - 1 {
                    v.push(linea(x - 5.0 * z, yn(extra), x + ancho + 5.0 * z, yn(extra), grosor, color));
                    extra -= 2;
                }
                let mut extra = 10;
                while extra <= pos {
                    v.push(linea(x - 5.0 * z, yn(extra), x + ancho + 5.0 * z, yn(extra), grosor, color));
                    extra += 2;
                }
                v.push(texto(x, yn(pos), g_cabeza(p.fig), musica.0, musica.1, color));
                if alt != vigente && !p.ligada {
                    let g = match alt { 1 => G_SOSTENIDO, -1 => G_BEMOL, _ => G_BECUADRO };
                    v.push(texto(x - 1.15 * e, yn(pos), g, musica.0, musica.1, color));
                }
                let arriba = pos < 4;
                if p.ligada && !p.suelta {
                    let defecto = izq + 60.0 * z + ancho_arm;
                    let (x0, s0) = ligaduras.get(&(p.grupo, i)).copied().unwrap_or((defecto, s));
                    let x0 = if s0 == s { x0 } else { defecto };
                    let signo = if arriba { 0.9 } else { -0.9 };
                    let yl = yn(pos) + signo * e;
                    v.push(Prim::Curva {
                        p: [(x0 + ancho + 2.0 * z) as f32, yl as f32, (x0 + ancho + 8.0 * z) as f32, (yl + signo * e) as f32, (x - 6.0 * z) as f32, (yl + signo * e) as f32, (x - z) as f32, yl as f32],
                        w: grosor as f32,
                        c: color,
                    });
                }
                ligaduras.insert((p.grupo, i), (x, s));
                if p.puntillo {
                    v.push(texto(x + ancho + 3.0 * z, yn(if pos % 2 != 0 { pos } else { pos + 1 }), G_PUNTILLO, musica.0, musica.1, color));
                }
                if p.fig != "redonda" {
                    let xp = if arriba { x + ancho - 0.6 } else { x + 0.6 };
                    let punta = yn(pos) + if arriba { -3.4 } else { 3.4 } * e;
                    v.push(linea(xp, yn(pos), xp, punta, grosor, color));
                    if let Some(g) = g_corchete(p.fig, arriba) {
                        v.push(texto(xp - 0.5, punta, g, musica.0, musica.1, color));
                    }
                }
                if i as i64 == sel {
                    v.push(Prim::RectRedondeado {
                        x: (x - 6.0 * z) as f32, y: (yn(pos) - 1.1 * e) as f32, w: (ancho + 12.0 * z) as f32, h: (2.2 * e) as f32, r: 3.0, trazo: 1.0, c: ELEGIDA, guion: true,
                    });
                    if pantalla && self.insertar {
                        v.push(Prim::RellenoA { x: (x + p.ancho - 6.0 * z) as f32, y: y(9.0) as f32, w: (5.0 * z) as f32, h: (5.0 * e) as f32, c: ELEGIDA, a: 90 });
                    }
                }
                let k = k + p.fila;
                if self.nombres && k < 2 && !p.ligada && !(self.abajo_desde.is_some() && p.abajo) {
                    let c = if i as i64 == sel { color } else { NOMBRE };
                    let yb = base + texto_y + if hay_letra { 19.0 * z } else { 0.0 } + 19.0 * z * letras as f64 + 14.0 * z * k as f64;
                    v.push(caja(x - 20.0 * z, yb, ancho + 40.0 * z, 16.0 * z, CENTRO, &partituras::solfeo(tono, self.armadura), f_nombre.0, f_nombre.1, c));
                }
            }
        }
        v
    }

    #[allow(clippy::too_many_arguments)]
    fn signo_prims(&self, v: &mut Vec<Prim>, p: &Pieza, sg: &Signo, claves: &[(&str, f64)], y_vez: f64, e: f64, z: f64, grosor: f64) {
        let (x0, x1) = (p.x0, p.x1);
        for (hay, x, hacia) in [(sg.abre, x0, 1.0), (sg.cierra, x1, -1.0)] {
            if !hay {
                continue;
            }
            for &(_, base) in claves {
                v.push(relleno(x.min(x + hacia * 4.0 * z), base - 4.0 * e, 4.0 * z, 4.0 * e, TINTA));
                v.push(linea(x + hacia * 7.0 * z, base, x + hacia * 7.0 * z, base - 4.0 * e, grosor, TINTA));
                for alto in [1.5, 2.5] {
                    v.push(Prim::Elipse { x: (x + hacia * 11.0 * z) as f32, y: (base - alto * e) as f32, rx: (0.18 * e) as f32, ry: (0.18 * e) as f32, w: grosor as f32, c: TINTA });
                }
            }
        }
        if let Some(vez) = sg.vez {
            v.push(linea(x0 + if sg.vez_ini { 2.0 * z } else { 0.0 }, y_vez, x1 - if sg.vez_fin { 2.0 * z } else { 0.0 }, y_vez, grosor, TINTA));
            if sg.vez_ini {
                v.push(linea(x0 + 2.0 * z, y_vez, x0 + 2.0 * z, y_vez + 14.0 * z, grosor, TINTA));
                v.push(texto(x0 + 7.0 * z, y_vez + 13.0 * z, &format!("{vez}.ª vez"), Fuente::Sans, tam(12.0, z), TINTA));
            }
            if sg.vez_fin {
                v.push(linea(x1 - 2.0 * z, y_vez, x1 - 2.0 * z, y_vez + 14.0 * z, grosor, TINTA));
            }
        }
    }
}
