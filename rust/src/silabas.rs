//! División en sílabas del español, para repartir la letra de una canción entre las notas (silabas.py).

const FUERTES: &str = "aeoáéóíú"; // í y ú con tilde rompen el diptongo
const DEBILES: &str = "iuü";
const INSEPARABLES: [&str; 18] =
    ["pr", "br", "tr", "dr", "cr", "gr", "fr", "kr", "pl", "bl", "cl", "gl", "fl", "kl", "ch", "ll", "rr", "tl"];

fn es_vocal_letra(c: char) -> bool {
    FUERTES.contains(c) || DEBILES.contains(c)
}

/// ¿Es vocal la letra i? (la y solo al final de palabra; la u de qu/gue/gui es muda: cuenta como consonante).
fn vocal(p: &[char], i: usize) -> bool {
    let c = p[i];
    if c == 'y' {
        return i == p.len() - 1 && i > 0;
    }
    if c == 'u' && i > 0 && "qg".contains(p[i - 1]) && i + 1 < p.len() && "eéií".contains(p[i + 1]) {
        return false;
    }
    es_vocal_letra(c)
}

fn hiato(a: char, b: char) -> bool {
    (FUERTES.contains(a) && FUERTES.contains(b))
        || ("íú".contains(a) && es_vocal_letra(b))
        || ("íú".contains(b) && es_vocal_letra(a))
}

/// `\w` de Python: letras, números y «_».
fn de_palabra(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

/// 'beberé' -> ["be", "be", "ré"]. Conserva mayúsculas y signos pegados (¿Cuántas -> ["¿Cuán", "tas"]).
pub fn silabas(palabra: &str) -> Vec<String> {
    // r"^([^\w]*)(.*?)([^\w]*)$": signos delante, el núcleo hasta la última letra, signos detrás
    let c: Vec<char> = palabra.chars().collect();
    let ini = c.iter().position(|&x| de_palabra(x)).unwrap_or(c.len());
    let fin = c.iter().rposition(|&x| de_palabra(x)).map_or(ini, |k| k + 1);
    let antes: String = c[..ini].iter().collect();
    let nucleo: Vec<char> = c[ini..fin].to_vec();
    let despues: String = c[fin..].iter().collect();
    let p: Vec<char> = nucleo.iter().collect::<String>().to_lowercase().chars().collect();
    if p.is_empty() || !(0..p.len()).any(|i| vocal(&p, i)) {
        return vec![palabra.to_string()];
    }
    // núcleos vocálicos: tramos de vocales, partidos por los hiatos
    let mut nucleos = vec![];
    let mut i = 0;
    while i < p.len() {
        if vocal(&p, i) {
            let mut j = i;
            while j + 1 < p.len() && vocal(&p, j + 1) && !hiato(p[j], p[j + 1]) {
                j += 1;
            }
            nucleos.push((i, j));
            i = j + 1;
        } else {
            i += 1;
        }
    }
    let mut cortes = vec![];
    for w in nucleos.windows(2) {
        let (fin, ini) = (w[0].1, w[1].0);
        let mut unidades: Vec<String> = vec![]; // consonantes entre dos núcleos («gu»/«qu» con u muda cuentan como una)
        for &ch in &p[fin + 1..ini] {
            match unidades.last_mut() {
                Some(u) if ch == 'u' && (u == "q" || u == "g") => u.push(ch),
                _ => unidades.push(ch.to_string()),
            }
        }
        let junta = |u: &[String]| u.iter().filter_map(|x| x.chars().next()).collect::<String>();
        let k = match unidades.len() {
            0 | 1 => 0,
            2 => usize::from(!INSEPARABLES.contains(&junta(&unidades).as_str())),
            3 if INSEPARABLES.contains(&junta(&unidades[1..]).as_str()) => 1,
            3 => 2,
            _ => 2,
        };
        cortes.push(fin + 1 + unidades[..k].iter().map(|u| u.chars().count()).sum::<usize>());
    }
    let mut limites = vec![0];
    limites.extend(&cortes);
    limites.push(nucleo.len());
    let mut partes: Vec<String> = limites.windows(2).map(|w| nucleo[w[0]..w[1]].iter().collect()).collect();
    // Python hace `partes[0], partes[-1] = antes + partes[0], partes[-1] + despues`: con una sola sílaba las dos
    // asignaciones caen en el mismo sitio y gana la segunda, así que los signos de delante se pierden («-a» -> «a»).
    let ultima = partes.len() - 1;
    let (primera, final_) = (antes + &partes[0], partes[ultima].clone() + &despues);
    partes[0] = primera;
    partes[ultima] = final_;
    partes
}
