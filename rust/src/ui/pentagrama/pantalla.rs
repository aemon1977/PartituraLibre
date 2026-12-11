//! Pintor de pantalla: tiny-skia sobre las primitivas del motor, a la escala de la ventana y solo con lo visible
//! (como `paintEvent` de Python: las páginas que se ven y, de ellas, los sistemas cuya banda toca la zona).
use super::*;
use crate::ui::hoja::{self, Prim};
use slint::{Image, Rgba8Pixel, SharedPixelBuffer};
use tiny_skia::{Color, Paint, PixmapMut, Rect, Transform};

impl Pentagrama {
    /// Alto (px lógicos) que ocupa toda la hoja en una ventana de `ancho` px: lo que Python da a `setMinimumHeight`.
    pub fn alto_en_pantalla(&self, ancho: f64) -> f64 {
        let (v, _) = Hoja::paginas(ancho, self.n_paginas());
        v.last().map_or(0.0, |r| r[1] + r[3] + 24.0 + 2.0)
    }

    /// Pinta en `pix` (`ancho` x `alto` lógicos a `escala`) la zona del documento que empieza en `desplazamiento` (px lógicos).
    pub fn pintar_en(&self, pix: &mut PixmapMut, ancho: f32, alto: f32, desplazamiento: f32, escala: f32) {
        pix.fill(Color::from_rgba8(MESA[0], MESA[1], MESA[2], 255));
        let (rects, f) = Hoja::paginas(ancho as f64, self.n_paginas());
        let (arriba, abajo) = (desplazamiento as f64, (desplazamiento + alto) as f64);
        let k = (f * escala as f64) as f32;
        for (n, r) in rects.iter().enumerate() {
            if r[1] > abajo || r[1] + r[3] + 4.0 < arriba {
                continue;
            }
            let (dx, dy) = (r[0] as f32 * escala, (r[1] - arriba) as f32 * escala);
            let mut rect = |x: f32, y: f32, c: Color| {
                if let Some(rr) = Rect::from_xywh(x, y, r[2] as f32 * escala, r[3] as f32 * escala) {
                    let mut p = Paint::default();
                    p.set_color(c);
                    pix.fill_rect(rr, &p, Transform::identity(), None);
                }
            };
            rect(dx + 3.0 * escala, dy + 4.0 * escala, Color::from_rgba8(0, 0, 0, 70));
            rect(dx, dy, Color::from_rgba8(PAPEL[0], PAPEL[1], PAPEL[2], 255));
            let (primero, bases) = &self.paginas[n];
            let mut prims: Vec<Prim> = if n == 0 { self.cabecera_prims() } else { vec![] };
            if self.notas.is_empty() && n == 0 && !bases.is_empty() {
                prims.extend(self.vacio_prims());
            }
            for s in *primero..*primero + bases.len() {
                let [y0, y1] = self.banda(s);
                if r[1] + y1 * f >= arriba && r[1] + y0 * f <= abajo {
                    prims.extend(self.sistema_prims(s, true));
                    if let Some(l) = self.cursor.and_then(|t| self.lugar_de(t)).filter(|l| l.sistema == s) {
                        prims.extend(self.cursor_prims_en(l));
                    }
                }
            }
            prims.extend(self.pie_prims(n));
            hoja::pintar(pix, &prims, k, dx, dy);
        }
    }

    /// Como `pintar_en`, y devuelve la imagen para Slint (píxeles físicos = lógicos x `escala`).
    pub fn imagen(&self, ancho: f32, alto: f32, desplazamiento: f32, escala: f32) -> Image {
        let mut buf = SharedPixelBuffer::<Rgba8Pixel>::new((ancho * escala).round() as u32, (alto * escala).round() as u32);
        let (w, h) = (buf.width(), buf.height());
        let mut pix = PixmapMut::from_bytes(buf.make_mut_bytes(), w, h).expect("pixmap");
        self.pintar_en(&mut pix, ancho, alto, desplazamiento, escala);
        Image::from_rgba8_premultiplied(buf)
    }
}
