//! Detalles de Python que Rust no hace igual: redondeo, división entera y módulo de flotantes, espacios y líneas de texto.

/// `round(x)`: al entero más cercano, y en los empates al par.
pub fn redondear(x: f64) -> f64 {
    x.round_ties_even()
}

/// `round(x, n)`: redondea el valor exacto del doble a `n` decimales (empates al par).
pub fn redondear_n(x: f64, n: usize) -> f64 {
    if !x.is_finite() {
        return x;
    }
    format!("{x:.n$}").parse().unwrap_or(x)
}

/// `a // b` con flotantes (lo mismo que hace CPython: no es `(a / b).floor()`).
pub fn div_entera(a: f64, b: f64) -> f64 {
    let resto = a % b;
    let mut div = (a - resto) / b;
    if resto != 0.0 && ((b < 0.0) != (resto < 0.0)) {
        div -= 1.0;
    }
    if div != 0.0 {
        let suelo = div.floor();
        if div - suelo > 0.5 { suelo + 1.0 } else { suelo }
    } else {
        0.0f64.copysign(a / b)
    }
}

/// `a % b` con flotantes: el resto lleva el signo de `b`.
pub fn modulo(a: f64, b: f64) -> f64 {
    let m = a % b;
    if m != 0.0 {
        if (b < 0.0) != (m < 0.0) { m + b } else { m }
    } else {
        0.0f64.copysign(b)
    }
}

/// Clave para comparar flotantes como lo hace un `set` o un `dict` de Python (`0.0 == -0.0`).
pub fn clave(x: f64) -> u64 {
    (x + 0.0).to_bits()
}

/// `str.isspace` de Python: como los espacios de Unicode, más los separadores 0x1c a 0x1f.
pub fn es_espacio(c: char) -> bool {
    c.is_whitespace() || ('\u{1c}'..='\u{1f}').contains(&c)
}

/// `str.strip()`.
pub fn recortar(s: &str) -> &str {
    s.trim_matches(es_espacio)
}

/// `str.split()`.
pub fn palabras(s: &str) -> impl Iterator<Item = &str> {
    s.split(es_espacio).filter(|p| !p.is_empty())
}

/// `str.splitlines()`.
pub fn lineas(s: &str) -> Vec<&str> {
    let (mut salida, mut ini) = (vec![], 0);
    let mut it = s.char_indices().peekable();
    while let Some((i, c)) = it.next() {
        if matches!(c, '\n' | '\r' | '\x0b' | '\x0c' | '\x1c' | '\x1d' | '\x1e' | '\u{85}' | '\u{2028}' | '\u{2029}') {
            salida.push(&s[ini..i]);
            ini = i + c.len_utf8();
            if c == '\r' && matches!(it.peek(), Some((_, '\n'))) {
                it.next();
                ini += 1;
            }
        }
    }
    if ini < s.len() {
        salida.push(&s[ini..]);
    }
    salida
}

/// El orden en que Python 3.11 recorre `set(lista)` cuando la lista son enteros pequeños y distintos (hash(n) = n):
/// no es el creciente, sino el de la tabla (n módulo su tamaño, con sus colisiones). Hace falta donde Python elige el
/// primero de varios empates al recorrer un conjunto. Reproduce `set_add_entry` y `set_table_resize` de CPython.
pub fn orden_de_set(elementos: &[usize]) -> Vec<usize> {
    const SONDEOS: usize = 9; // LINEAR_PROBES
    fn meter(tabla: &mut [Option<usize>], clave: usize) {
        let mascara = tabla.len() - 1;
        let (mut i, mut perturb) = (clave & mascara, clave);
        loop {
            let sondeos = if i + SONDEOS <= mascara { SONDEOS } else { 0 };
            if let Some(hueco) = (i..=i + sondeos).find(|&k| tabla[k].is_none()) {
                tabla[hueco] = Some(clave);
                return;
            }
            perturb >>= 5; // PERTURB_SHIFT
            i = (i * 5 + 1 + perturb) & mascara;
        }
    }
    let mut tabla: Vec<Option<usize>> = vec![None; 8];
    for (llenos, &e) in elementos.iter().enumerate().map(|(k, e)| (k + 1, e)) {
        meter(&mut tabla, e);
        let mascara = tabla.len() - 1;
        if llenos * 5 >= mascara * 3 {
            let mut nuevo = 8;
            while nuevo <= if llenos > 50_000 { llenos * 2 } else { llenos * 4 } {
                nuevo <<= 1;
            }
            let mut mayor = vec![None; nuevo];
            tabla.iter().flatten().for_each(|&k| meter(&mut mayor, k));
            tabla = mayor;
        }
    }
    tabla.into_iter().flatten().collect()
}

#[cfg(test)]
mod pruebas {
    use super::*;

    #[test]
    fn como_python() {
        assert_eq!(redondear_n(0.125, 2), 0.12);
        assert_eq!(redondear_n(0.375, 2), 0.38);
        assert_eq!(redondear_n(2.5, 0), 2.0);
        assert_eq!(redondear(3.5), 4.0);
        assert_eq!(div_entera(-7.0, 2.0), -4.0);
        assert_eq!(modulo(-7.0, 4.0), 1.0);
        assert_eq!(lineas("a\r\nb\n\nc"), ["a", "b", "", "c"]);
        assert_eq!(orden_de_set(&[5, 9, 13]), [9, 13, 5]); // list(set([...])) en Python 3.11
        assert_eq!(orden_de_set(&[3, 11, 19, 27, 35, 43]), [3, 35, 11, 43, 19, 27]);
    }
}
