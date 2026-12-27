//! Maquetación: `_piezas`, `_plegar`, `_juntar_silencios`, `_medir`, `_repartir`, `_por_pagina`, `_componer` de pentagrama.py.
use super::*;
use crate::compat::redondear;
use crate::partituras::{figuras, grupos, misma_letra};
use crate::ui::fuentes::{self, Fuente};
use std::cmp::Ordering;

fn cmp(a: f64, b: f64) -> Ordering {
    a.partial_cmp(&b).unwrap_or(Ordering::Equal)
}

/// Filas de `_medir`: cada una lleva su propio «hasta dónde está ocupada».
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum Fila {
    Letra(usize),
    Acorde,
    Figura,
    Cantada,
    Nombre,
}

struct Bloque {
    grupos: Vec<Vec<usize>>,
    xs: Vec<f64>,
    ancho: f64,
    sangria: f64,
    cola: f64,
}

impl Pentagrama {
    /// (1 si el sistema lleva corchetes de 1.ª o 2.ª vez, líneas de letra de más).
    pub(crate) fn de_mas(piezas: &[Pieza]) -> (bool, usize) {
        (
            piezas.iter().any(|p| p.signo.as_ref().is_some_and(|s| s.vez.is_some())),
            piezas.iter().flat_map(|p| p.versos.keys().copied()).max().unwrap_or(0),
        )
    }

    /// (acorde_y, texto_y) del sistema: cuánto suben los acordes sobre la línea de abajo del pentagrama (por encima de
    /// la nota más aguda) y cuánto baja la letra (por debajo de la más grave). Las usan el dibujo y la maqueta.
    pub(crate) fn alturas(&self, piezas: &[Pieza]) -> (f64, f64) {
        let e = ESP * self.zoom;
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
        (acorde_y, texto_y)
    }

    /// Alto del sistema. Con un pentagrama, el que ocupa lo que lleva (antes se reservaba siempre sitio para tempo,
    /// signos y notas muy agudas, y en pantalla quedaban las líneas muy separadas); con dos, como en Python.
    pub(crate) fn alto_sistema(&self, z: f64, piezas: &[Pieza]) -> f64 {
        let (corchete, letras) = Self::de_mas(piezas);
        let si = |c: bool, v: f64| if c { v * z } else { 0.0 };
        if self.dos() {
            return (15.0 + self.separacion()) * ESP * z
                + si(self.hay_letra(), 19.0) + si(self.nombres, 30.0) + si(!self.acordes.is_empty(), 22.0)
                + si(!self.notas.is_empty(), 20.0) + 19.0 * z * letras as f64 + si(corchete, 20.0);
        }
        let (_, texto_y) = self.alturas(piezas);
        let hay_letra = self.hay_letra();
        // última línea de letra (línea base + 5 de descendentes) y nombres de las notas (dos filas de 14 y 16 de alto)
        // solo si en este sistema se canta algo (un tramo instrumental no deja el hueco de la letra)
        let canta = piezas.iter().any(|p| !p.versos.is_empty() || !p.ligada && !self.cantado(&p.col).is_empty());
        let letra = if canta { texto_y + 13.0 * z + 19.0 * z * letras as f64 + 5.0 * z } else { 0.0 };
        // los nombres van bajo la línea de la letra si la partitura tiene letra (como en el dibujo)
        let nombres = if self.nombres { texto_y + si(hay_letra, 19.0) + 19.0 * z * letras as f64 + 30.0 * z } else { 0.0 };
        self.sobre(z, piezas) + texto_y.max(letra).max(nombres) + 1.5 * ESP * z
    }

    /// De lo alto del sistema a la línea de abajo del pentagrama.
    pub(crate) fn sobre(&self, z: f64, piezas: &[Pieza]) -> f64 {
        if self.dos() {
            return 8.5 * ESP * z + if self.acordes.is_empty() { 0.0 } else { 22.0 * z } + if self.notas.is_empty() { 0.0 } else { 20.0 * z }
                + if Self::de_mas(piezas).0 { 20.0 * z } else { 0.0 };
        }
        let (acorde_y, _) = self.alturas(piezas);
        let encima = if self.acordes.is_empty() { 0.0 } else { 22.0 * z }; // el tempo y los signos van sobre los acordes
        let tempo = piezas.iter().any(|p| p.tempo.is_some() || p.rotulo.is_some());
        // las barras de repetición van en el pentagrama; encima solo el corchete de «1.ª vez»
        acorde_y + 1.5 * ESP * z + if Self::de_mas(piezas).0 { encima + 20.0 * z + ESP * z } else if tempo { encima } else { 0.0 }
    }

    fn piezas(&mut self) -> Vec<Pieza> {
        let n = self.notas.len();
        let pentagramas: Vec<Vec<usize>> = (if self.dos() { vec![false, true] } else { vec![false] })
            .into_iter()
            .map(|abajo| (0..n).filter(|&i| !self.dos() || self.abajo(i) == abajo).collect())
            .collect();
        let ritmos: Vec<Vec<(f64, f64, Vec<usize>)>> = pentagramas
            .iter()
            .map(|indices| {
                let sub: Vec<Nota> = indices.iter().map(|&i| self.notas[i]).collect();
                partituras::ritmo(&sub, &self.tempos).into_iter().map(|(a, b, col)| (a, b, col.into_iter().map(|i| indices[i]).collect())).collect()
            })
            .collect();
        let total = ritmos.iter().filter_map(|r| r.last()).map(|u| (u.1 / 4.0).ceil() * 4.0).fold(0.0, f64::max);
        let mut piezas: Vec<Pieza> = vec![];
        let mut ids = 0;
        let tempos = self.tempos.clone();
        let notas = self.notas.clone();
        let mut anadir = |abajo: bool, inicio: f64, final_: f64, col: &[usize]| {
            ids += 1;
            for (k, (q, fig, puntillo)) in figuras(inicio, final_, col.is_empty(), 4.0).into_iter().enumerate() {
                piezas.push(Pieza {
                    col: col.to_vec(), grupo: ids, q, compas: (q / 4.0).floor() as usize, fig, puntillo, abajo,
                    silencio: if col.is_empty() { Some(fig) } else { None }, ligada: !col.is_empty() && k > 0,
                    t: if !col.is_empty() && k == 0 { notas[col[0]][0] } else { partituras::segundos_en(q, &tempos) },
                    ..Default::default()
                });
            }
        };
        for (abajo, r) in ritmos.iter().enumerate() {
            let mut fin_previo = 0.0;
            for (inicio, final_, col) in r {
                anadir(abajo == 1, fin_previo, *inicio, &[]);
                anadir(abajo == 1, *inicio, *final_, col);
                fin_previo = *final_;
            }
            anadir(abajo == 1, fin_previo, total, &[]);
        }
        piezas.sort_by(|a, b| cmp(a.q, b.q).then(a.abajo.cmp(&b.abajo)));
        let arm = partituras::alteraciones(self.armadura);
        let (mut compas, mut estado): (Option<usize>, HashMap<(i64, i64), i64>) = (None, HashMap::new());
        for p in piezas.iter_mut() {
            if compas != Some(p.compas) {
                compas = Some(p.compas);
                estado.clear();
            }
            for &i in &p.col {
                let (letra, alt, octava) = partituras::deletrear(self.notas[i][2] as i64, self.armadura);
                p.alterada = p.alterada || (!p.ligada && alt != *estado.get(&(letra, octava)).unwrap_or(&arm.get(&letra).copied().unwrap_or(0)));
                estado.insert((letra, octava), alt);
            }
        }
        for (t, raiz, tipo) in &self.acordes {
            let q = partituras::negras_en(*t, &self.tempos) + 0.1;
            let k = piezas.iter().rposition(|p| p.q <= q).or(if piezas.is_empty() { None } else { Some(0) });
            if let Some(k) = k {
                let nombre = partituras::nombre_acorde(*raiz, tipo, self.armadura);
                piezas[k].acorde = Some(match piezas[k].acorde.take() { Some(a) => format!("{a}  {nombre}"), None => nombre });
            }
        }
        for (k, tm) in self.tempos.iter().enumerate() {
            let Some(texto) = &tm.texto else { continue };
            let q = partituras::negras_en(tm.segundo, &self.tempos) - 0.1;
            let idx = if k == 0 && !piezas.is_empty() { Some(0) } else { piezas.iter().position(|p| p.q >= q) };
            if let (Some(i), Some(marca)) = (idx, partituras::marca_tempo(tm.bpm, texto)) {
                piezas[i].tempo = Some(marca);
                piezas[i].tempo_t = tm.segundo;
            }
        }
        for (t, rotulo) in partituras::rotulos(&self.notas, &self.instrumental) {
            let q = redondear(partituras::negras_en(t, &self.tempos) * 4.0) / 4.0;
            if let Some(p) = piezas.iter_mut().find(|p| !p.col.is_empty() && !p.ligada && p.q >= q) {
                p.rotulo = Some(rotulo);
            }
        }
        let plegadas = self.plegar_piezas(piezas);
        self.juntar_silencios(plegadas)
    }

    /// `_plegar`: escribe una sola vez lo que se repite (entre 𝄆 y 𝄇 o con una llamada).
    fn plegar_piezas(&mut self, mut piezas: Vec<Pieza>) -> Vec<Pieza> {
        self.doble.clear();
        self.signos.clear();
        if !self.plegar || self.insertar || self.repeticiones.is_empty() {
            return piezas;
        }
        let mut compases: BTreeMap<usize, Vec<usize>> = BTreeMap::new();
        for (i, p) in piezas.iter().enumerate() {
            compases.entry(p.compas).or_default().push(i);
        }
        let ncomp = compases.len();
        if self.repeticiones.iter().any(|(_, b, n, _)| b + n > ncomp) {
            return piezas;
        }
        let mut detras: BTreeMap<usize, Vec<usize>> = BTreeMap::new();
        let mut fuera: std::collections::BTreeSet<usize> = Default::default();
        let mut llamadas: BTreeMap<usize, String> = BTreeMap::new();
        let mut usadas: HashMap<usize, usize> = HashMap::new();
        let repeticiones = self.repeticiones.clone();
        for (a, b, n, distintos) in &repeticiones {
            let (a, b, n) = (*a, *b, *n);
            let comunes: Vec<usize> = (0..n).filter(|k| !distintos.contains(k)).collect();
            if b == a + n {
                self.signos.entry(a).or_default().abre = true;
                self.signos.entry(b - 1).or_default().cierra = true;
                let dist: Vec<i64> = distintos.iter().map(|&d| d as i64).collect();
                for g in grupos(&dist) {
                    let g: Vec<usize> = g.into_iter().map(|k| k as usize).collect();
                    detras.insert(a + g[g.len() - 1], g.iter().map(|k| b + k).collect());
                    for (vez, desde) in [(1u8, a), (2u8, b)] {
                        for &k in &g {
                            let s = self.signos.entry(desde + k).or_default();
                            s.vez = Some(vez);
                            s.vez_ini = k == g[0];
                            s.vez_fin = k == g[g.len() - 1];
                        }
                    }
                }
            }
            fuera.extend((0..n).map(|k| b + k));
            let origen: Vec<usize> = comunes.iter().flat_map(|k| compases[&(a + k)].iter().copied()).collect();
            let notas: Vec<usize> = origen.iter().copied().filter(|&i| !piezas[i].col.is_empty() && !piezas[i].ligada).collect();
            let otras: Vec<usize> =
                comunes.iter().flat_map(|k| compases[&(b + k)].iter().copied()).filter(|&i| !piezas[i].col.is_empty() && !piezas[i].ligada).collect();
            for &pi in &otras {
                let q = piezas[pi].q - 4.0 * (b - a) as f64;
                for &i in &piezas[pi].col {
                    let mut cerca: Option<(f64, f64, usize)> = None;
                    for &o in &notas {
                        for &j in &piezas[o].col {
                            let c = ((piezas[o].q - q).abs(), (self.notas[j][2] - self.notas[i][2]).abs(), j);
                            if cerca.is_none_or(|m| cmp(c.0, m.0).then(cmp(c.1, m.1)).then(c.2.cmp(&m.2)) == Ordering::Less) {
                                cerca = Some(c);
                            }
                        }
                    }
                    self.doble.insert(i, match cerca { Some(c) if c.0 <= 2.0 => c.2 as i64, _ => -1 });
                }
            }
            let silabas = |ps: &[usize]| -> Vec<String> { ps.iter().map(|&p| self.cantado(&piezas[p].col)).filter(|t| !t.is_empty()).collect() };
            let mut linea = 0;
            if !misma_letra(&silabas(&notas), &silabas(&otras)) {
                linea = 1 + comunes.iter().map(|k| usadas.get(&(a + k)).copied().unwrap_or(0)).max().unwrap_or(0);
                for k in &comunes {
                    usadas.insert(a + k, linea);
                }
                if let Some(&primera) = notas.iter().find(|&&p| !self.cantado(&piezas[p].col).is_empty()) {
                    piezas[primera].numero.get_or_insert_with(|| "1. ".to_string());
                }
                let cm: Vec<i64> = comunes.iter().map(|&k| k as i64).collect();
                for tramo in grupos(&cm) {
                    let sitios: Vec<usize> =
                        tramo.iter().flat_map(|&k| compases[&(a + k as usize)].iter().copied()).filter(|&p| !piezas[p].ligada).collect();
                    for &pi in &otras {
                        let texto = self.cantado(&piezas[pi].col);
                        let q = piezas[pi].q - 4.0 * (b - a) as f64;
                        if !texto.is_empty() && tramo.contains(&(piezas[pi].compas as i64 - b as i64)) && !sitios.is_empty() {
                            let clave = |o: &usize| (((piezas[*o].q - q).abs() + if piezas[*o].col.is_empty() { 1.0 } else { 0.0 }), piezas[*o].q);
                            let mut sitio = sitios[0];
                            for &o in &sitios[1..] {
                                let (c, m) = (clave(&o), clave(&sitio));
                                if cmp(c.0, m.0).then(cmp(c.1, m.1)) == Ordering::Less {
                                    sitio = o;
                                }
                            }
                            let previo = piezas[sitio].versos.get(&linea).cloned().unwrap_or_default();
                            let nuevo = if previo.ends_with('-') { format!("{}{texto}", &previo[..previo.len() - 1]) } else { format!("{previo} {texto}").trim().to_string() };
                            piezas[sitio].versos.insert(linea, nuevo);
                        }
                    }
                }
                if let Some(&inicio) = origen.iter().find(|&&p| piezas[p].versos.contains_key(&linea)) {
                    let v = piezas[inicio].versos.get_mut(&linea).unwrap();
                    *v = format!("{}. {v}", linea + 1);
                }
            }
            if b != a + n {
                llamadas.insert(b, format!("Como c. {}–{}", a + 1, a + n) + &if linea > 0 { format!(" (letra {})", linea + 1) } else { String::new() });
            }
        }
        for despues in detras.values() {
            for k in despues {
                fuera.remove(k);
            }
        }
        let movidos: std::collections::BTreeSet<usize> = detras.values().flatten().copied().collect();
        let mut salida: Vec<Pieza> = vec![];
        let mut previo: i64 = -1;
        for k in 0..ncomp {
            if let Some(texto) = llamadas.get(&k) {
                let primera = &piezas[compases[&k][0]];
                salida.push(Pieza { q: primera.q, compas: k, t: primera.t, llamada: Some(texto.clone()), ..Default::default() });
            }
            if fuera.contains(&k) || movidos.contains(&k) {
                continue;
            }
            let mut lista = vec![k];
            lista.extend(detras.get(&k).cloned().unwrap_or_default());
            for c in lista {
                if c as i64 != previo + 1 {
                    for &p in &compases[&c] {
                        if piezas[p].q == 4.0 * c as f64 && piezas[p].ligada {
                            piezas[p].suelta = true;
                        }
                    }
                }
                salida.extend(compases[&c].iter().map(|&p| piezas[p].clone()));
                previo = c as i64;
            }
        }
        piezas.clear();
        if !self.doble.is_empty() {
            let doble = std::mem::take(&mut self.doble);
            self.doble = doble.into_iter().filter(|(i, _)| !salida.iter().any(|p| p.col.contains(i))).collect();
        }
        salida
    }

    /// `_juntar_silencios`: varios compases seguidos en silencio, como uno con su número encima.
    fn juntar_silencios(&self, piezas: Vec<Pieza>) -> Vec<Pieza> {
        if self.insertar {
            return piezas;
        }
        let mut compases: Vec<Vec<Pieza>> = vec![];
        for p in piezas {
            match compases.last_mut() {
                Some(c) if c[0].compas == p.compas => c.push(p),
                _ => compases.push(vec![p]),
            }
        }
        // Los compases sin notas del principio (intro sin instrumentos escritos, aunque tenga acordes) no se dibujan:
        // la partitura empieza donde hay notas. Su marca de tempo pasa al primer compás que queda.
        let vacio = |c: &Vec<Pieza>| {
            c.iter().all(|p| p.silencio == Some("redonda") && p.versos.is_empty())
                && !self.signos.contains_key(&c[0].compas)
        };
        let delante = compases.iter().take_while(|c| vacio(c)).count();
        if delante < compases.len() {
            let tempo = compases[..delante].iter().flatten().rev().find(|p| p.tempo.is_some()).map(|p| (p.tempo.clone(), p.tempo_t));
            compases.drain(..delante);
            if let (Some((marca, t)), Some(p)) = (tempo, compases.first_mut().and_then(|c| c.first_mut())) {
                if p.tempo.is_none() {
                    (p.tempo, p.tempo_t) = (marca, t);
                }
            }
        }
        if !self.plegar {
            return compases.into_iter().flatten().collect();
        }
        let mut salida: Vec<Pieza> = vec![];
        let mut grupo: Vec<Vec<Pieza>> = vec![];
        let cerrar = |grupo: &mut Vec<Vec<Pieza>>, salida: &mut Vec<Pieza>| {
            if grupo.len() < 2 {
                salida.extend(grupo.drain(..).flatten());
            } else {
                let acordes: Vec<String> = grupo
                    .iter()
                    .map(|c| c[0].acorde.clone().or_else(|| c.iter().find_map(|p| p.acorde.clone())).unwrap_or_else(|| "–".into()))
                    .collect();
                let mut primera = grupo[0][0].clone();
                primera.multi = grupo.len();
                primera.fig = "";
                primera.silencio = None;
                primera.abajo = false;
                primera.acorde = if acordes.iter().any(|a| a != "–") { Some(acordes.join(" | ")) } else { None };
                salida.push(primera);
                grupo.clear();
            }
        };
        for c in compases {
            let calla = c.iter().all(|p| p.silencio == Some("redonda") && p.versos.is_empty()) && !self.signos.contains_key(&c[0].compas);
            let sigue = !grupo.is_empty()
                && c[0].compas == grupo.last().unwrap()[0].compas + 1
                && grupo.len() < MAX_SILENCIOS
                && !c.iter().any(|p| p.tempo.is_some());
            if !(calla && sigue) {
                cerrar(&mut grupo, &mut salida);
            }
            if calla { grupo.push(c) } else { salida.extend(c) }
        }
        cerrar(&mut grupo, &mut salida);
        salida
    }

    /// (x de cada grupo, ancho total) con la misma fuente y el mismo redondeo entero que `QFontMetrics.horizontalAdvance`.
    fn medir(&self, piezas: &[Pieza], grupos: &[Vec<usize>], z: f64, sangria: f64) -> (Vec<f64>, f64) {
        let m_letra = |t: &str| fuentes::ancho_qt(Fuente::SansCursiva, t, tam(14.0, z)) as f64;
        let m_nombre = |t: &str| fuentes::ancho_qt(Fuente::Sans, t, tam(12.0, z)) as f64;
        let m_acorde = |t: &str| fuentes::ancho_qt(Fuente::SansNegrita, t, tam(15.0, z)) as f64;
        let (mut xs, mut x, mut libre): (Vec<f64>, f64, HashMap<Fila, f64>) = (vec![], sangria, HashMap::new());
        for g in grupos {
            let mut filas: Vec<(Fila, f64, f64)> = vec![];
            for &pi in g {
                let p = &piezas[pi];
                for (n, texto) in &p.versos {
                    filas.push((Fila::Letra(*n), 2.0, m_letra(texto) + 5.0 * z));
                }
                if let Some(l) = &p.llamada {
                    filas.push((Fila::Acorde, 2.0, m_acorde(l) + 8.0 * z));
                }
                filas.push((
                    Fila::Figura,
                    if p.alterada { 12.0 * z } else { 0.0 },
                    (if p.col.is_empty() { 20.0 } else { 24.0 }) * z + if p.puntillo { 5.0 * z } else { 0.0 },
                ));
                if p.multi > 0 {
                    filas.push((Fila::Figura, 0.0, 90.0 * z));
                }
                if let Some(a) = &p.acorde {
                    let ancho = m_acorde(a) + 8.0 * z;
                    filas.push((Fila::Acorde, 2.0, if p.multi > 0 { ancho.min(340.0 * z) } else { ancho }));
                }
                if !p.col.is_empty() && !p.ligada {
                    let c = self.cantado(&p.col);
                    if !c.is_empty() {
                        filas.push((Fila::Cantada, 2.0, m_letra(&(p.numero.clone().unwrap_or_default() + &c)) + 5.0 * z));
                    }
                    if self.nombres {
                        let medio = p.col.iter().take(2).map(|&i| m_nombre(&partituras::solfeo(self.notas[i][2] as i64, self.armadura))).fold(0.0, f64::max) / 2.0;
                        filas.push((Fila::Nombre, medio - 6.0 * z, medio + 9.0 * z));
                    }
                }
            }
            x = filas.iter().filter_map(|(f, izq, _)| libre.get(f).map(|l| l + izq)).fold(x, f64::max);
            xs.push(x);
            let nombres: Vec<Fila> = filas.iter().map(|f| f.0).collect();
            for f in nombres {
                libre.insert(f, x + filas.iter().filter(|u| u.0 == f).map(|u| u.2).fold(f64::MIN, f64::max));
            }
        }
        (xs, libre.values().copied().fold(f64::MIN, f64::max))
    }

    /// `_repartir`: los compases en sistemas sobre una cuadrícula igual en todos.
    fn repartir(&mut self, izq: f64, der: f64, z: f64) -> Vec<Vec<Pieza>> {
        let mut piezas = self.piezas();
        let izq = izq + (44.0 + self.armadura.abs() as f64 * ANCHO_ALTERACION) * z;
        let (util, margen) = (der - izq, 14.0 * z);
        let mut compases: Vec<Vec<Vec<usize>>> = vec![];
        for i in 0..piezas.len() {
            if compases.last().is_none_or(|c| piezas[c[0][0]].compas != piezas[i].compas) {
                compases.push(vec![]);
            }
            let c = compases.last_mut().unwrap();
            if let Some(g) = c.last_mut().filter(|g| piezas[g[0]].q == piezas[i].q) {
                let arriba = g[0];
                piezas[arriba].fila = if piezas[i].ligada { 0 } else { piezas[i].col.len() };
                g.push(i);
            } else {
                c.push(vec![i]);
            }
        }
        let mut bloques: Vec<Bloque> = vec![];
        for mut grupos in compases {
            let signo = self.signos.get(&piezas[grupos[0][0]].compas).cloned().unwrap_or_default();
            let mut primero = true;
            while !grupos.is_empty() {
                let mut sangria = margen + if bloques.is_empty() { 34.0 * z } else { 0.0 };
                let abre = primero && signo.abre;
                if abre {
                    sangria += 12.0 * z;
                }
                let mut cuantos = grupos.len();
                let (mut xs, mut ancho) = self.medir(&piezas, &grupos, z, sangria);
                while ancho > util && cuantos > 1 {
                    cuantos -= 1;
                    (xs, ancho) = self.medir(&piezas, &grupos[..cuantos], z, sangria);
                }
                let cierra = signo.cierra && cuantos == grupos.len();
                let cola = if cierra { 12.0 * z } else { 0.0 };
                piezas[grupos[0][0]].signo =
                    Some(Signo { abre, cierra, vez: signo.vez, vez_ini: primero && signo.vez_ini, vez_fin: cuantos == grupos.len() && signo.vez_fin });
                let resto = grupos.split_off(cuantos);
                bloques.push(Bloque { grupos, xs, ancho: ancho + cola, sangria, cola });
                grupos = resto;
                primero = false;
                if !grupos.is_empty() {
                    let ultimo = *bloques.last().unwrap().grupos.last().unwrap().last().unwrap();
                    piezas[ultimo].abierto = true;
                }
            }
        }
        let abierto = |b: &Bloque, piezas: &[Pieza]| piezas[*b.grupos.last().unwrap().last().unwrap()].abierto;
        let mut anchos: Vec<f64> = bloques.iter().map(|b| b.ancho).collect();
        anchos.sort_by(|a, b| cmp(*a, *b));
        let lineas_de = |por_linea: usize| -> Vec<Vec<(usize, usize)>> {
            let mut lineas: Vec<Vec<(usize, usize)>> = vec![];
            let mut usadas = por_linea;
            for (k, b) in bloques.iter().enumerate() {
                let mut casillas = por_linea.min(1.max((b.ancho * por_linea as f64 / util - 1e-6).ceil() as usize));
                if abierto(b, &piezas) || (k > 0 && abierto(&bloques[k - 1], &piezas)) {
                    casillas = por_linea;
                }
                if usadas + casillas > por_linea {
                    if let Some(l) = lineas.last_mut() {
                        l.last_mut().unwrap().1 += por_linea - usadas;
                    }
                    lineas.push(vec![]);
                    usadas = 0;
                }
                lineas.last_mut().unwrap().push((k, casillas));
                usadas += casillas;
            }
            lineas
        };
        let mut opciones: Vec<usize> = REGULARES
            .iter()
            .map(|r| {
                if anchos.is_empty() {
                    2
                } else {
                    let a = anchos[(anchos.len() - 1).min((anchos.len() as f64 * r) as usize)];
                    2.max(8.min((util / a).floor() as i64)) as usize
                }
            })
            .collect();
        opciones.sort();
        opciones.dedup();
        let por_linea = opciones.iter().copied().min_by_key(|&n| lineas_de(n).len()).unwrap_or(2);
        let (lineas, casilla) = (lineas_de(por_linea), util / por_linea as f64);
        let mut sistemas: Vec<Vec<Pieza>> = vec![];
        for linea in lineas {
            let mut sistema: Vec<Pieza> = vec![];
            let mut x0 = izq;
            for (n, (kb, casillas)) in linea.into_iter().enumerate() {
                let b = &bloques[kb];
                let fin = x0 + casillas as f64 * casilla;
                let escala = (casillas as f64 * casilla - b.sangria - b.cola) / (b.ancho - b.sangria - b.cola);
                let xs: Vec<f64> = b.xs.iter().map(|x| x0 + b.sangria + (x - b.sangria) * escala).collect();
                for (gi, g) in b.grupos.iter().enumerate() {
                    let x = xs[gi];
                    let siguiente = xs.get(gi + 1).copied().unwrap_or(fin);
                    for &p in g {
                        piezas[p].x = x;
                        piezas[p].ancho = siguiente - x;
                    }
                }
                let p0 = b.grupos[0][0];
                piezas[p0].barra = n > 0;
                piezas[p0].x0 = x0;
                piezas[p0].x1 = fin;
                sistema.extend(b.grupos.iter().flatten().map(|&p| piezas[p].clone()));
                x0 = fin;
            }
            sistemas.push(sistema);
        }
        if sistemas.is_empty() { vec![vec![]] } else { sistemas }
    }

    /// `_por_pagina`: [(índice del primer sistema, [y de la línea inferior, …]), …].
    fn por_pagina(&self, sistemas: &[Vec<Pieza>], z: f64) -> Vec<(usize, Vec<f64>)> {
        let mut paginas: Vec<(usize, Vec<f64>)> = vec![(0, vec![])];
        let mut y = MARGEN + CABECERA * z;
        for (s, piezas) in sistemas.iter().enumerate() {
            let alto = self.alto_sistema(z, piezas);
            if !paginas.last().unwrap().1.is_empty() && y + alto > A4_ALTO - MARGEN {
                paginas.push((s, vec![]));
                y = MARGEN;
            }
            paginas.last_mut().unwrap().1.push(y + self.sobre(z, piezas));
            y += alto;
        }
        paginas
    }

    pub(crate) fn componer(&mut self) {
        let z = self.zoom;
        self.sistemas = self.repartir(MARGEN + 34.0 * z, A4_ANCHO - MARGEN - 30.0 * z, z);
        self.paginas = self.por_pagina(&self.sistemas, z);
    }
}
