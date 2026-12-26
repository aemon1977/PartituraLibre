//! Ejecuta contra las funciones Rust los casos generados con el Python real (referencia/puros/*.json).
//! Cada caso es {"fn", "args", "kwargs", "salida"} o {"fn", "args", "kwargs", "excepcion"} (y "args_despues" si la
//! función muta sus argumentos). Se compara con tolerancia de 1e-9 (relativa o absoluta) en los números.
//! El resumen por función se escribe en stderr para que salga aunque el test pase (cargo captura stdout).
use std::collections::{BTreeMap, HashMap};
use std::io::Write;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::{Path, PathBuf};

use partitura_libre::exportar::{self, Segmento};
use partitura_libre::partituras::{self as p, Acorde, Nota, Palabra, Repeticion, Repeticiones, Tempo};
use partitura_libre::{canto, silabas};
use serde::de::DeserializeOwned;
use serde_json::{Map, Value, json};

/// Casos que no se pueden pasar, con el motivo: (módulo, función, cuántos, motivo). Vacío: se pasan todos.
/// El test exige que fallen exactamente esos y ninguno más.
const DOCUMENTADOS: &[(&str, &str, usize, &str)] = &[];

// ---- argumentos ----------------------------------------------------------------------------------------------

struct Llamada<'a> {
    args: &'a [Value],
    kw: &'a Map<String, Value>,
}

impl Llamada<'_> {
    /// Argumento obligatorio (posicional).
    fn a<T: DeserializeOwned>(&self, i: usize) -> T {
        serde_json::from_value(self.args[i].clone()).unwrap_or_else(|e| panic!("argumento {i}: {e}"))
    }

    /// Argumento con valor por defecto: posicional o por nombre.
    fn o<T: DeserializeOwned>(&self, i: usize, nombre: &str) -> Option<T> {
        let v = self.args.get(i).or_else(|| self.kw.get(nombre))?;
        Some(serde_json::from_value(v.clone()).unwrap_or_else(|e| panic!("argumento {nombre}: {e}")))
    }
}

/// Resultado de una función: Ok(valor) o Err(nombre de la excepción de Python).
type Salida = Result<Value, &'static str>;

fn v<T: serde::Serialize>(x: T) -> Salida {
    Ok(serde_json::to_value(x).unwrap())
}

/// Una función que en Python lanza StopIteration devuelve None.
fn parada<T: serde::Serialize>(x: Option<T>) -> Salida {
    x.map_or(Err("StopIteration"), v)
}

fn pares_en(tmp: &Path, contenido: &str) -> PathBuf {
    let ruta = tmp.join("n.json");
    std::fs::write(&ruta, contenido).unwrap();
    ruta
}

fn carpeta_temporal(modulo: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("partitura-puros-{}-{modulo}", std::process::id()));
    std::fs::create_dir_all(&d).unwrap();
    d
}

// ---- despachador por nombre ----------------------------------------------------------------------------------

fn ejecutar(modulo: &str, fn_: &str, c: &Llamada, tmp: &Path) -> (Salida, Option<Value>) {
    match modulo {
        "partituras" => (casos_partituras(fn_, c, tmp), None),
        "silabas" => (v(silabas::silabas(&c.a::<String>(0))), None),
        "exportar" => casos_exportar(fn_, c),
        "canto" => (v(canto::tramos(&c.a::<Vec<f64>>(0))), None),
        _ => unreachable!(),
    }
}

fn casos_exportar(fn_: &str, c: &Llamada) -> (Salida, Option<Value>) {
    match fn_ {
        "txt" | "srt" | "vtt" | "lrc" => {
            let f = exportar::formato(&format!(".{fn_}")).unwrap();
            (v(f(&c.a::<Vec<Segmento>>(0))), None)
        }
        "leer" => (v(exportar::leer(&c.a::<String>(0))), None),
        "completar_tiempos" => {
            let mut segs: Vec<Segmento> = c.a(0);
            exportar::completar_tiempos(&mut segs);
            (v(&segs), Some(serde_json::to_value(&segs).unwrap()))
        }
        "con_tiempos" => (v(exportar::con_tiempos(&c.a::<Vec<Segmento>>(0))), None),
        "_hms" => (v(exportar::hms(c.a(0), &c.a::<String>(1))), None),
        _ => panic!("función sin despachar: {fn_}"),
    }
}

fn casos_partituras(fn_: &str, c: &Llamada, tmp: &Path) -> Salida {
    let notas = || c.a::<Vec<Nota>>(0);
    match fn_ {
        "deletrear" => v(p::deletrear(c.a(0), c.o(1, "armadura").unwrap_or(0))),
        "nombre_armadura" => v(p::nombre_armadura(c.a(0))),
        "alteraciones" => v(p::alteraciones(c.a(0))),
        "solfeo" => v(p::solfeo(c.a(0), c.o(1, "armadura").unwrap_or(0))),
        "nombre_nota" => v(p::nombre_nota(c.a(0), c.o(1, "armadura").unwrap_or(0))),
        "posicion" => v(p::posicion(c.a(0), &c.a::<String>(1), c.o(2, "armadura").unwrap_or(0))),
        "midi_de" => v(p::midi_de(c.a(0), &c.a::<String>(1))),
        "tonalidad" => v(p::tonalidad(&notas())),
        "clave_adecuada" => v(p::clave_adecuada(&notas(), c.o(1, "voz").unwrap_or(false))),
        "figura_y_puntillo" => v(p::figura_y_puntillo(c.a(0), c.a(1))),
        "figura" => v(p::figura(c.a(0), c.a(1))),
        "segundos_de" => v(p::segundos_de(&c.a::<String>(0), c.a(1), c.o(2, "puntillo").unwrap_or(false))),
        "tono_cercano" => parada(p::tono_cercano(c.a::<String>(0).chars().next().unwrap(), c.o(1, "referencia").unwrap_or(67))),
        "figuras" => v(p::figuras(c.a(0), c.a(1), c.o(2, "silencio").unwrap_or(false), c.o(3, "pulsos").unwrap_or(4.0))),
        "pulso" => v(p::pulso(c.a(0), c.a(1))),
        "indicacion" => parada(p::indicacion(c.a(0))),
        "marca_tempo" => parada(p::marca_tempo(c.a(0), &c.o::<String>(1, "texto").unwrap_or_default())),
        "leer_marca" => parada(p::leer_marca(&c.a::<String>(0), c.a(1))),
        "tempos_de" => v(p::tempos_de(c.a(0), &c.o::<Option<Vec<Tempo>>>(1, "tempos").flatten().unwrap_or_default())),
        "negras_en" => v(p::negras_en(c.a(0), &c.a::<Vec<Tempo>>(1))),
        "a_compas" => v(p::a_compas(c.a(0), &c.a::<Vec<Tempo>>(1), c.o(2, "pulsos").unwrap_or(4.0))),
        "segundos_en" => v(p::segundos_en(c.a(0), &c.a::<Vec<Tempo>>(1))),
        "poner_tempo" => v(p::poner_tempo(&c.a::<Vec<Tempo>>(0), c.a(1), c.a(2), &c.o::<String>(3, "texto").unwrap_or_default())),
        "cambios_de_tempo" => v(p::cambios_de_tempo(&c.a::<Vec<f64>>(0), c.a(1), c.o(2, "seccion_s").unwrap_or(p::SECCION_TEMPO_S))),
        "compases_de_cambio" => v(p::compases_de_cambio(&c.a::<Vec<Tempo>>(0))),
        "columnas" => v(p::columnas(&notas())),
        "compas" => v(p::compas(c.a(0), c.a(1), c.o(2, "pulsos").unwrap_or(4.0))),
        "ritmo" => v(p::ritmo(&notas(), &c.a::<Vec<Tempo>>(1))),
        "descripcion" => v(p::descripcion(&c.a::<Nota>(0), c.a(1), &c.o::<String>(2, "letra").unwrap_or_default())),
        "rejilla" => v(p::rejilla(&c.a::<Vec<f64>>(0), &c.a::<Vec<f64>>(1))),
        "sin_dobles" => v(p::sin_dobles(&c.a::<Vec<f64>>(0), &c.a::<Vec<f64>>(1))),
        "_rejilla_fija" => v(p::rejilla_fija(&c.a::<Vec<f64>>(0), &c.a::<Vec<f64>>(1))),
        "_rejilla_variable" => v(p::rejilla_variable(&c.a::<Vec<f64>>(0), &c.a::<Vec<f64>>(1))),
        "en_su_sitio" => v(p::en_su_sitio(&c.a::<Vec<f64>>(0), &c.a::<Vec<Tempo>>(1))),
        "grupos" => v(p::grupos(&c.a::<Vec<i64>>(0))),
        "elegir_repeticiones" => {
            // casos_puros.py: `iguales` son los pares [i, j] (i < j) que `igual` da por iguales
            let pares: Vec<(usize, usize)> = c.a(1);
            let sin_unir: Vec<usize> = c.o(2, "sin_unir").unwrap_or_default();
            v(p::elegir_repeticiones(c.a(0), |i, j| pares.contains(&(i.min(j), i.max(j))), &sin_unir))
        }
        "repeticiones_escritas" => v(p::repeticiones_escritas(&notas(), &c.a::<Vec<Tempo>>(1))),
        "misma_letra" => v(p::misma_letra(&c.a::<Vec<String>>(0), &c.a::<Vec<String>>(1))),
        "acorde" => v(p::acorde(&c.a::<Vec<f64>>(0), c.o(1, "armadura").unwrap_or(0))),
        "nombre_acorde" => v(p::nombre_acorde(c.a(0), &c.a::<String>(1), c.o(2, "armadura").unwrap_or(0))),
        "acordes" => v(p::acordes(&c.a::<Vec<Vec<f64>>>(0), c.a(1), c.o(2, "armadura").unwrap_or(0))),
        "linea_aguda" => v(p::linea_aguda(&notas())),
        "sin_voz" => v(p::sin_voz(&notas(), c.a(1))),
        "es_instrumental" => v(p::es_instrumental(c.a(0), &c.a::<Vec<[f64; 2]>>(1))),
        "rotulos" => v(p::rotulos(&notas(), &c.a::<Vec<[f64; 2]>>(1))),
        "cantadas" => v(p::cantadas(&notas(), &c.a::<Vec<[f64; 2]>>(1))),
        "melodia" => v(p::melodia(&notas())),
        "legato" => v(p::legato(&notas())),
        "quitar_armonicos" => v(p::quitar_armonicos(&notas())),
        "integrar_aux" => {
            // `ultima` se da como {tono: índice en `hechas`}; c1 puede ser el infinito escrito como f64::MAX
            let mut hechas: Vec<Nota> = c.a(0);
            let ultima: HashMap<String, usize> = c.a(1);
            let mut ultima = ultima.into_iter().map(|(t, i)| (t.parse().unwrap(), i)).collect();
            let c1: f64 = c.a(5);
            p::integrar(&mut hechas, &mut ultima, &c.a::<Vec<Nota>>(2), c.a(3), c.a(4), if c1 >= f64::MAX { f64::INFINITY } else { c1 });
            v(hechas)
        }
        "unidades" => v(p::unidades(&c.a::<String>(0))),
        "juntar" => v(p::juntar(&c.a::<Vec<String>>(0))),
        "repartir_texto" => v(p::repartir_texto(&c.a::<String>(0), c.a(1), c.o(2, "desde").unwrap_or(0))),
        "letra_cantada" => v(p::letra_cantada(&notas(), &c.a::<Vec<Palabra>>(1))),
        "asignar_letra" => v(p::asignar_letra(&notas(), &c.a::<Vec<Palabra>>(1))),
        "guardar_notas" => {
            let ruta = tmp.join("g.json");
            let tempos: Vec<Tempo> = c.o(4, "tempos").unwrap_or_default();
            let repeticiones: Option<Vec<Repeticion>> = c.o::<Option<_>>(6, "repeticiones").flatten();
            p::guardar_notas(
                &ruta,
                c.a(0),
                &notas_en(c, 1),
                &c.o::<Vec<String>>(2, "letra").unwrap_or_default(),
                &c.o::<Vec<Acorde>>(3, "acordes").unwrap_or_default(),
                &tempos,
                c.o(5, "piano").unwrap_or(false),
                repeticiones.as_deref(),
                &c.o::<Vec<[f64; 2]>>(7, "instrumental").unwrap_or_default(),
                &[],
            )
            .unwrap();
            // El texto no puede ser idéntico al de Python (sin espacios tras «,» y «:», y bpm 100.0 en vez de 100): lo que
            // vale es que sea el mismo JSON, y `esperada` solo deja el JSON del caso (que Python también lee por el otro lado).
            let texto = std::fs::read_to_string(ruta).unwrap();
            v(json!({ "json": serde_json::from_str::<Value>(&texto).unwrap() }))
        }
        "leer_notas" | "leer_letra" | "leer_tempos" | "leer_acordes" | "leer_repeticiones" | "leer_instrumental" | "leer_piano" => {
            let ruta = pares_en(tmp, &c.a::<String>(0));
            match fn_ {
                "leer_notas" => v(p::leer_notas(&ruta).unwrap()),
                "leer_letra" => v(p::leer_letra(&ruta).unwrap()),
                "leer_tempos" => v(p::leer_tempos(&ruta).unwrap()),
                "leer_acordes" => v(p::leer_acordes(&ruta).unwrap()),
                "leer_repeticiones" => v(p::leer_repeticiones(&ruta).unwrap()),
                "leer_instrumental" => v(p::leer_instrumental(&ruta).unwrap()),
                _ => v(p::leer_piano(&ruta).unwrap()),
            }
        }
        "repeticiones_validas" => {
            let g: Option<Repeticiones> = c.a(0);
            v(p::repeticiones_validas(g.as_ref(), &c.a::<Vec<Tempo>>(1)))
        }
        _ => panic!("función sin despachar: {fn_}"),
    }
}

fn notas_en(c: &Llamada, i: usize) -> Vec<Nota> {
    c.a(i)
}

// ---- comparación ---------------------------------------------------------------------------------------------

/// Números iguales con tolerancia de 1e-9, relativa o absoluta; el resto, exacto.
fn iguales(a: &Value, b: &Value) -> bool {
    match (a, b) {
        (Value::Number(x), Value::Number(y)) => {
            let (x, y) = (x.as_f64().unwrap(), y.as_f64().unwrap());
            x == y || (x - y).abs() <= 1e-9 * x.abs().max(y.abs()).max(1.0)
        }
        (Value::Array(x), Value::Array(y)) => x.len() == y.len() && x.iter().zip(y).all(|(x, y)| iguales(x, y)),
        (Value::Object(x), Value::Object(y)) => x.len() == y.len() && x.iter().all(|(k, x)| y.get(k).is_some_and(|y| iguales(x, y))),
        _ => a == b,
    }
}

fn recorte(x: &Value) -> String {
    let s = x.to_string();
    if s.chars().count() > 300 { s.chars().take(300).collect::<String>() + "…" } else { s }
}

/// La salida esperada. De `guardar_notas` solo el JSON, y se comprueba que el texto de Python sea ese mismo JSON.
fn esperada(fn_: &str, caso: &Value) -> Value {
    let salida = &caso["salida"];
    if fn_ == "guardar_notas" {
        let texto: Value = serde_json::from_str(salida["texto"].as_str().unwrap()).unwrap();
        assert!(iguales(&texto, &salida["json"]), "el texto de Python no coincide con su propio JSON");
        return json!({ "json": salida["json"] });
    }
    salida.clone()
}

fn correr(modulo: &str) {
    // PUROS_DIR: otra carpeta con los mismos cuatro JSON (para barridos aleatorios hechos con el Python real)
    let carpeta = std::env::var_os("PUROS_DIR").map_or_else(|| PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("referencia/puros"), PathBuf::from);
    let ruta = carpeta.join(format!("{modulo}.json"));
    let casos: Vec<Value> = serde_json::from_str(&std::fs::read_to_string(&ruta).unwrap()).unwrap();
    let tmp = carpeta_temporal(modulo);
    let mut cuentas: BTreeMap<String, (usize, usize)> = BTreeMap::new();
    let mut fallos: Vec<String> = vec![];
    for caso in &casos {
        let fn_ = caso["fn"].as_str().unwrap();
        let args = caso["args"].as_array().unwrap();
        let kw = caso["kwargs"].as_object().unwrap();
        let llamada = Llamada { args, kw };
        let obtenido = catch_unwind(AssertUnwindSafe(|| ejecutar(modulo, fn_, &llamada, &tmp)));
        let mut error = None;
        let esperada = esperada(fn_, caso);
        match (&obtenido, caso.get("excepcion")) {
            (Ok((Ok(sal), despues)), None) => {
                if !iguales(sal, &esperada) {
                    error = Some(format!("salida {} distinta de la esperada {}", recorte(sal), recorte(&esperada)));
                } else if let Some(esperado) = caso.get("args_despues") {
                    let primero = &esperado[0];
                    if despues.as_ref().is_none_or(|d| !iguales(d, primero)) {
                        error = Some(format!("args_despues {:?} distinto de {}", despues.as_ref().map(recorte), recorte(primero)));
                    }
                }
            }
            (Ok((Err(tipo), _)), Some(e)) => {
                if !e.as_str().unwrap().starts_with(tipo) {
                    error = Some(format!("excepción {tipo} en vez de {e}"));
                }
            }
            (Ok((Ok(sal), _)), Some(e)) => error = Some(format!("debía lanzar {e} y dio {}", recorte(sal))),
            (Ok((Err(tipo), _)), None) => error = Some(format!("lanzó {tipo}; esperado {}", recorte(&esperada))),
            (Err(_), _) => error = Some("pánico".to_string()),
        }
        let e = cuentas.entry(fn_.to_string()).or_default();
        e.1 += 1;
        match error {
            None => e.0 += 1,
            Some(m) => fallos.push(format!("{fn_}({}): {m}", recorte(&Value::Array(args.clone())))),
        }
    }
    let _ = std::fs::remove_dir_all(&tmp);

    let mut err = std::io::stderr().lock();
    let (pasan, total) = cuentas.values().fold((0, 0), |(a, b), (x, y)| (a + x, b + y));
    writeln!(err, "\n== {modulo}.json: {pasan}/{total} casos ==").unwrap();
    for (f, (x, y)) in &cuentas {
        writeln!(err, "  {f:<22} {x:>5}/{y:<5}{}", if x == y { "" } else { "  <-- FALLAN" }).unwrap();
    }
    if let Some((_, n)) = cuentas.get("guardar_notas") {
        writeln!(err, "  NOTA guardar_notas: {n} casos comparados por JSON (valores), no por el texto: Rust no escribe los espacios de Python ni 100 como entero").unwrap();
    }
    for f in fallos.iter().take(15) {
        writeln!(err, "  FALLO {f}").unwrap();
    }
    // los documentados: se exige que fallen exactamente esos
    for (m, f, n, motivo) in DOCUMENTADOS.iter().filter(|d| d.0 == modulo) {
        writeln!(err, "  DOCUMENTADO {m}::{f}: {n} caso(s): {motivo}").unwrap();
    }
    for (f, (x, y)) in &cuentas {
        let esperados = DOCUMENTADOS.iter().find(|d| d.0 == modulo && d.1 == f).map_or(0, |d| d.2);
        assert_eq!(y - x, esperados, "{modulo}::{f}: fallan {} casos y están documentados {esperados}", y - x);
    }
}

#[test]
fn partituras() {
    correr("partituras");
}

#[test]
fn silabas() {
    correr("silabas");
}

#[test]
fn exportar() {
    correr("exportar");
}

#[test]
fn canto() {
    correr("canto");
}
