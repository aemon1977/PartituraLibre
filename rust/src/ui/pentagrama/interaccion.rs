//! Hit-testing, cursor de reproducción y repintado parcial (la parte de ratón de pentagrama.py, sin la interacción).
//! Las coordenadas son de hoja (1000 x 1414) dentro de la página `pagina`.
use super::*;

/// Dónde está un instante: sistema global y x de hoja.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Lugar {
    pub sistema: usize,
    pub x: f64,
}

/// Rectángulos de hoja en la ventana como `_componer` de Python: [x, y, ancho, alto] de cada página, con su escala (píxeles por unidad).
pub struct Hoja;

impl Hoja {
    pub fn paginas(ancho_ventana: f64, n_paginas: usize) -> (Vec<[f64; 4]>, f64) {
        let f = (ancho_ventana - 52.0).max(500.0) / A4_ANCHO;
        let mut arriba = 22.0;
        let mut v = vec![];
        for _ in 0..n_paginas {
            v.push([26.0, arriba, A4_ANCHO * f, A4_ALTO * f]);
            arriba += A4_ALTO * f + 24.0;
        }
        (v, f)
    }
}

impl Pentagrama {
    /// Pulso en que está escrito lo que suena en el segundo `t` (en una repetición, el de la primera vez).
    fn pulso_escrito(&self, t: f64) -> f64 {
        let mut q = partituras::negras_en(t, &self.tempos);
        if !self.doble.is_empty() || !self.signos.is_empty() {
            for _ in &self.repeticiones {
                for (a, b, n, distintos) in &self.repeticiones {
                    let k = (q / 4.0).floor() as i64 - *b as i64;
                    if 0 <= k && k < *n as i64 && !distintos.contains(&(k as usize)) {
                        q -= 4.0 * (*b - *a) as f64;
                    }
                }
            }
        }
        q
    }

    /// (sistema, x) del instante `t`, interpolando hasta la figura o el compás siguientes.
    pub fn lugar_de(&self, t: f64) -> Option<Lugar> {
        let q = self.pulso_escrito(t);
        let mut anterior: Option<(usize, &Pieza)> = None;
        for (s, piezas) in self.sistemas.iter().enumerate() {
            for p in piezas.iter().filter(|p| p.llamada.is_none()) {
                if p.q <= q + 1e-6 && anterior.is_none_or(|(_, a)| p.q >= a.q) {
                    anterior = Some((s, p));
                }
            }
        }
        let (s, p) = anterior?;
        let fin = self.sistemas[s..(s + 2).min(self.sistemas.len())]
            .iter()
            .flatten()
            .filter(|o| o.compas == p.compas && o.q > p.q)
            .map(|o| o.q)
            .fold(f64::INFINITY, f64::min);
        let fin = if fin.is_finite() { fin } else { 4.0 * (p.compas + p.multi.max(1)) as f64 };
        Some(Lugar { sistema: s, x: p.x + p.ancho * ((q - p.q) / (fin - p.q)).min(1.0) })
    }

    /// Franja de hoja [y0, y1] de un sistema (con sus notas más agudas y graves y su texto): lo que hay que repintar.
    pub fn banda(&self, s: usize) -> [f64; 2] {
        let (z, piezas) = (self.zoom, &self.sistemas[s]);
        let y0 = self.base(s) - self.sobre(z, piezas) - ESP * z;
        [y0, y0 + self.alto_sistema(z, piezas) + 2.0 * ESP * z]
    }

    /// (página, sistema) de la nota `i` (la escrita que la representa).
    pub fn sistema_de_nota(&self, i: usize) -> Option<(usize, usize)> {
        let i = self.escrita(i as i64);
        let s = self.sistemas.iter().position(|ps| ps.iter().any(|p| p.col.contains(&(i as usize))))?;
        Some((self.pagina_de(s), s))
    }

    /// Cambia la altura de una nota al arrastrarla sin recolocar nada (solo se repinta su sistema): devuelve (página, banda).
    pub fn cambiar_tono(&mut self, i: usize, tono: i64) -> Option<(usize, [f64; 2])> {
        self.notas[i][2] = tono as f64;
        let (pg, s) = self.sistema_de_nota(i)?;
        Some((pg, self.banda(s)))
    }

    /// Zona de la nota (para llevar la vista hasta ella): (página, [x, y, ancho, alto]).
    pub fn rect_de(&self, i: usize) -> Option<(usize, [f64; 4])> {
        let (pg, s) = self.sistema_de_nota(i)?;
        let i = self.escrita(i as i64) as usize;
        let p = self.sistemas[s].iter().find(|p| p.col.contains(&i))?;
        let e = ESP * self.zoom;
        Some((pg, [p.x - 40.0, self.base(s) - 9.0 * e, 120.0, 16.0 * e]))
    }

    /// Zona sensible de cada nota de la página: (x, y, ancho, alto, índice). Es la `_cajas` de Python.
    pub fn cajas(&self, pagina: usize) -> Vec<([f64; 4], usize)> {
        let (z, e) = (self.zoom, ESP * self.zoom);
        let (primero, bases) = &self.paginas[pagina];
        let mut v = vec![];
        for (k, base) in bases.iter().enumerate() {
            for p in &self.sistemas[primero + k] {
                for &i in &p.col {
                    if self.abajo_desde.is_some_and(|d| i >= d) {
                        continue; // el acompañamiento solo se ve: no se elige ni se edita
                    }
                    let clave = self.clave_nota(i);
                    let pos = partituras::posicion(self.notas[i][2] as i64, clave, self.armadura).0.clamp(-10, 17) as f64;
                    let base_nota = base + if self.dos() && self.abajo(i) { self.separacion() * e } else { 0.0 };
                    v.push(([p.x - 6.0 * z, base_nota - pos * e / 2.0 - e, 1.18 * e + 12.0 * z, 2.0 * e], i));
                }
            }
        }
        v
    }

    /// Qué nota hay en el punto (`x`, `y`) de la página.
    pub fn nota_en(&self, pagina: usize, x: f64, y: f64) -> Option<usize> {
        self.cajas(pagina).into_iter().find(|([a, b, w, h], _)| x >= *a && x <= a + w && y >= *b && y <= b + h).map(|(_, i)| i)
    }

    /// (sistema global, posición en el pentagrama, clave) más cercanos a esa altura (`_sistema_en`).
    pub fn posicion_en(&self, pagina: usize, y: f64) -> Option<(usize, i64, String)> {
        let e = ESP * self.zoom;
        let (primero, bases) = &self.paginas[pagina];
        let k = (0..bases.len()).min_by(|&a, &b| (bases[a] - 2.0 * e - y).abs().partial_cmp(&(bases[b] - 2.0 * e - y).abs()).unwrap())?;
        let mut base = bases[k];
        let redondo = |d: f64| crate::compat::redondear(d / (e / 2.0)) as i64;
        if self.abajo_desde.is_some() && y > base + 2.5 * e {
            return None; // debajo de la voz: ahí solo está el acompañamiento, que no se edita
        }
        if self.piano && y > base + 2.5 * e {
            base += 13.0 * e;
            return Some((primero + k, redondo(base - y), "fa".into()));
        }
        Some((primero + k, redondo(base - y), if self.piano { "sol".into() } else { self.clave.clone() }))
    }

    /// Tono MIDI (nota natural) que corresponde a esa altura, con su posición y clave: `partituras::midi_de(pos, clave)`.
    pub fn tono_en(&self, pagina: usize, y: f64) -> Option<(i64, i64, String)> {
        let (_, pos, clave) = self.posicion_en(pagina, y)?;
        Some((partituras::midi_de(pos, &clave), pos, clave))
    }

    /// Modo introducir: (nota tras la que va, o -1 al principio; tono) para un clic en (`x`, `y`).
    pub fn insercion_en(&self, pagina: usize, x: f64, y: f64) -> Option<(i64, i64)> {
        let (s, pos, clave) = self.posicion_en(pagina, y)?;
        if !(-10..=17).contains(&pos) {
            return None;
        }
        let antes = (0..=s).flat_map(|k| self.sistemas[k].iter().map(move |p| (k, p))).rfind(|(k, p)| !p.col.is_empty() && (*k < s || p.x <= x));
        Some((antes.map_or(-1, |(_, p)| *p.col.last().unwrap() as i64), partituras::midi_de(pos, &clave)))
    }
}
