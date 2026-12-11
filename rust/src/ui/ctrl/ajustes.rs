//! Página «Ajustes» (ajustes.py): modelos de voz, MuseScore, Audiveris, diagnóstico, limpieza y «Acerca de».
//! Las descargas y la consulta de versiones entran por `Servicios` (inyectables: las pruebas nunca tocan la red).
use std::io;
use std::path::Path;
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex};

use serde_json::json;

use super::modal::{Funcion, Modal, Tipo};
use super::sistema::Sistema;
use super::{Aviso, en_hilo, tomar};
use crate::descargas::ErrorDescarga;
use crate::actualizar::{self, Info};
use crate::{canto, config, diagnostico, editor, lector, letras, limpieza, rutas, separacion, tareas};

pub const LICENCIAS: &str = "Partitura Libre usa software libre que se incluye o se descarga dentro de su carpeta: Slint (GPL v3 o licencia sin cuotas), \
whisper.cpp y los modelos Whisper de OpenAI (MIT), Basic Pitch de Spotify (Apache 2.0), ONNX Runtime (MIT), Beat This (MIT), \
Bravura (SIL OFL), Noto y DejaVu (SIL OFL y Bitstream Vera) y las bibliotecas de Rust (MIT/Apache 2.0). \
MuseScore Studio (GPL v3) y Audiveris (AGPL v3) son opcionales y se ejecutan como programas aparte. Detalle en docs/LICENCIAS.md.";

/// Qué se descarga. La función de descarga inyectada decide cómo.
#[derive(Clone, Debug)]
pub enum Que { Modelo(String), Separador, Canto, MuseScore, Audiveris, Actualizacion(Info) }

pub type Descarga = Arc<dyn Fn(&Que, &mut dyn FnMut(f64), &AtomicBool) -> Result<(), ErrorDescarga> + Send + Sync>;

/// Todo lo que sale de la máquina o la cambia sin remedio, inyectable.
#[derive(Clone)]
pub struct Servicios {
    pub descarga: Descarga,
    pub consulta: Arc<dyn Fn() -> Result<Info, ErrorDescarga> + Send + Sync>,
    pub reiniciar: Arc<dyn Fn() + Send + Sync>,
    pub desinstalar: Arc<dyn Fn() -> io::Result<()> + Send + Sync>,
}

fn fraccion(hecho: u64, total: u64) -> f64 { if total > 0 { hecho as f64 / total as f64 } else { 0.0 } }

impl Servicios {
    /// Los de verdad: descargan, consultan GitHub, reinician y borran la carpeta.
    pub fn reales() -> Self {
        Self {
            descarga: Arc::new(|que, progreso, cancelar| {
                if let Que::Modelo(n) = que {
                    return letras::descargar_modelo(n, Some(progreso), Some(cancelar)).map(|_| ());
                }
                let mut p = |h: u64, t: u64| progreso(fraccion(h, t));
                match que {
                    Que::Modelo(_) => unreachable!(),
                    Que::Separador => separacion::descargar(Some(&mut p), Some(cancelar)).map(|_| ()),
                    Que::Canto => canto::descargar(Some(&mut p), Some(cancelar)),
                    Que::MuseScore => editor::instalar_portable(Some(&mut p), Some(cancelar)),
                    Que::Audiveris => lector::instalar(Some(&mut p), Some(cancelar)),
                    Que::Actualizacion(info) => actualizar::preparar(info, Some(&mut p), Some(cancelar)),
                }
            }),
            consulta: Arc::new(actualizar::consultar),
            reiniciar: Arc::new(|| { let _ = actualizar::reiniciar(); }),
            desinstalar: Arc::new(limpieza::desinstalar),
        }
    }
}

/// `_mb` de ajustes.py: «1.530 MB» o «12 KB».
pub fn mb(b: u64) -> String {
    if b >= 1 << 20 {
        let n = format!("{:.0}", b as f64 / (1u64 << 20) as f64);
        let mut sal = String::new();
        for (i, c) in n.chars().enumerate() {
            if i > 0 && (n.len() - i) % 3 == 0 { sal.push('.'); }
            sal.push(c);
        }
        format!("{sal} MB")
    } else {
        format!("{:.0} KB", b as f64 / 1024.0)
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct FilaModelo { pub nombre: String, pub descripcion: String, pub tamano: String, pub puesto: bool }

#[derive(Clone, Debug, PartialEq)]
pub struct Vista {
    pub modelos: Vec<FilaModelo>,
    pub texto_editor: String,
    pub ms_bajar: String,
    pub ms_bajar_activo: bool,
    pub ms_quitar_activo: bool,
    pub ms_abrir_activo: bool,
    pub texto_audiveris: String,
    pub av_bajar: String,
    pub av_bajar_activo: bool,
    pub av_quitar_activo: bool,
    pub diag_texto: String,
    pub diag_activo: bool,
    pub contenido: String,
    pub raiz: String,
    pub version: &'static str,
    pub texto_actualizacion: String,
    pub act_activo: bool,
    pub auto: bool,
    pub solo: bool,
}

#[derive(Default)]
struct Estado {
    diag_texto: String,
    diag_ocupado: bool,
    contenido: String,
    act_texto: String,
    act_ocupado: bool,
}

#[derive(Clone)]
pub struct ControlAjustes {
    e: Arc<Mutex<Estado>>,
    modal: Modal,
    sistema: Arc<dyn Sistema>,
    servicios: Servicios,
    ocupada: Arc<dyn Fn() -> bool + Send + Sync>,
    cerrar_app: Arc<dyn Fn() + Send + Sync>,
    /// Cambió algo que afecta a otras páginas (modelos, editor).
    cambio: Arc<dyn Fn() + Send + Sync>,
    aviso: Aviso,
}

impl ControlAjustes {
    #[allow(clippy::too_many_arguments)]
    pub fn nuevo(modal: Modal, sistema: Arc<dyn Sistema>, servicios: Servicios, ocupada: Arc<dyn Fn() -> bool + Send + Sync>,
                 cerrar_app: Arc<dyn Fn() + Send + Sync>, cambio: Arc<dyn Fn() + Send + Sync>, aviso: Aviso) -> Self {
        let c = Self { e: Arc::new(Mutex::new(Estado::default())), modal, sistema, servicios, ocupada, cerrar_app, cambio, aviso };
        let pendiente = actualizar::pendiente();
        if !pendiente.is_empty() {
            tomar(&c.e).act_texto = format!("La versión {pendiente} ya está descargada: se instalará la próxima vez que abras el programa.");
        }
        c
    }

    pub fn vista(&self) -> Vista {
        let e = tomar(&self.e);
        let a = config::cargar();
        let flag = |k: &str| a.get(k).and_then(|v| v.as_bool()).unwrap_or(true);
        let mut modelos: Vec<FilaModelo> = letras::MODELOS.iter().map(|m| FilaModelo {
            nombre: m.nombre.into(), descripcion: m.descripcion.into(),
            tamano: format!("{} MB · ≈ {:.1} GB RAM", m.mb(), m.ram_mb as f64 / 1000.0), puesto: letras::instalado(m.nombre),
        }).collect();
        modelos.push(FilaModelo { nombre: "separador".into(), descripcion: "Aísla la voz de los instrumentos (modo voz cantada)".into(),
            tamano: format!("{} MB", separacion::MB), puesto: separacion::instalado() });
        modelos.push(FilaModelo { nombre: "GAME".into(), descripcion: "Notas de la voz cantada, más precisas (opcional). Solo para uso no comercial".into(),
            tamano: format!("{} MB", canto::MB), puesto: canto::instalado() });
        let editor_hallado = editor::buscar();
        let portable = editor_hallado.as_ref().is_some_and(|(_, o)| *o == editor::Origen::Portable);
        let audiveris = lector::audiveris().is_some();
        Vista {
            modelos,
            texto_editor: format!("{}\nLa copia portable se guarda en runtime/musescore y no se instala en el sistema. {}",
                match &editor_hallado {
                    Some((exe, origen)) => format!("Disponible ({}): {}", origen.como_str(), exe.display()),
                    None => "No instalado. No hace falta: Partitura Libre edita la partitura y exporta el PDF por sí sola. \
Descárgalo si quieres oír partituras en el Lector o abrir tus MusicXML en MuseScore.".into(),
                }, editor::LICENCIA),
            ms_bajar: format!("Descargar MuseScore portable ({} MB)", editor::PORTABLE.mb),
            ms_bajar_activo: !portable, ms_quitar_activo: portable, ms_abrir_activo: editor_hallado.is_some(),
            texto_audiveris: format!("{}\nSe guarda en runtime/audiveris y no se instala en el sistema. {}",
                if audiveris { "Descargado: el Lector abre partituras en PDF e imagen." }
                else { "No descargado. Solo hace falta para que el Lector abra partituras en PDF o en imagen." }, lector::LICENCIA),
            av_bajar: format!("Descargar Audiveris ({} MB)", lector::AUDIVERIS.mb),
            av_bajar_activo: !audiveris, av_quitar_activo: audiveris,
            diag_texto: e.diag_texto.clone(), diag_activo: !e.diag_ocupado, contenido: e.contenido.clone(),
            raiz: rutas::raiz().display().to_string(), version: actualizar::VERSION,
            texto_actualizacion: e.act_texto.clone(), act_activo: !e.act_ocupado,
            auto: flag("actualizaciones"), solo: flag("actualizar_solo"),
        }
    }

    fn poner(&self, f: impl FnOnce(&mut Estado)) {
        f(&mut tomar(&self.e));
        self.aviso.avisar();
    }

    fn ahora_no(&self, mensaje: &str) -> bool {
        let o = (self.ocupada)();
        if o { self.modal.avisar(Tipo::Aviso, "Ahora no", mensaje); }
        o
    }

    /// Cambió algo en disco: repinta esta página y avisa a las demás.
    fn cambiado(&self) {
        self.aviso.avisar();
        (self.cambio)();
    }

    // -- descargas ---------------------------------------------------------------------------------------------------
    fn bajar(&self, que: Que, titulo: &str, detalle: &str) {
        let d = self.servicios.descarga.clone();
        let funcion: Funcion = Arc::new(move |p, c| d(&que, p, c));
        let a = self.clone();
        self.modal.descargar(titulo, detalle, funcion, move |_| a.cambiado());
    }

    pub fn bajar_modelo(&self, n: &str) {
        let Some(m) = letras::modelo(n) else { return };
        self.bajar(Que::Modelo(n.into()), &format!("Descargar el modelo «{n}»"), &format!("{}.\n\n• Tamaño: {} MB\n• Memoria al transcribir: ≈ {:.1} GB\n• Se guarda en: {}",
            m.descripcion, m.mb(), m.ram_mb as f64 / 1000.0, letras::archivo_modelo(n).parent().unwrap_or(Path::new("")).display()));
    }

    pub fn bajar_separador(&self) {
        self.bajar(Que::Separador, "Descargar el separador de voz", &format!("Aísla la voz de los instrumentos antes de transcribir una canción.\n\n• Tamaño: {} MB\n• Se guarda en: {}\n\n{}",
            separacion::MB, separacion::carpeta().display(), separacion::CREDITO));
    }

    pub fn bajar_canto(&self) {
        self.bajar(Que::Canto, "Descargar GAME (notas de la voz)", &canto::detalle());
    }

    pub fn bajar_musescore(&self) {
        self.bajar(Que::MuseScore, "Descargar MuseScore portable", &format!("MuseScore Studio {} permite editar la partitura y exportar PDF.\n\n• Descarga: {} MB (≈ {} MB descomprimido)\n• Se guarda en: {}\n• No se instala en el sistema ni pide contraseña.\n\n{}",
            editor::VERSION, editor::PORTABLE.mb, editor::PORTABLE.mb * 3, editor::carpeta().display(), editor::LICENCIA));
    }

    pub fn bajar_audiveris(&self) {
        self.bajar(Que::Audiveris, "Descargar Audiveris", &format!("Audiveris {} reconoce partituras impresas en PDF o en imagen para el Lector.\n\n• Descarga: {} MB (≈ 190 MB descomprimido; trae su propio Java)\n• Se guarda en: {}\n• No se instala en el sistema ni pide contraseña.\n\n{}",
            lector::VERSION, lector::AUDIVERIS.mb, lector::carpeta().display(), lector::LICENCIA));
    }

    // -- borrados ----------------------------------------------------------------------------------------------------
    fn borrar(&self, titulo: &str, mensaje: &str, boton: &str, accion: impl FnOnce() + Send + 'static) {
        if self.ahora_no("Espera a que termine la grabación o el análisis en curso.") { return; }
        let a = self.clone();
        self.modal.confirmar(titulo, mensaje, boton, "Cancelar", move |si| {
            if si { accion(); a.cambiado(); }
        });
    }

    pub fn borrar_modelo(&self, n: &str) {
        let Some(m) = letras::modelo(n) else { return };
        let n2 = n.to_string();
        self.borrar("Borrar modelo", &format!("Se borrará el modelo «{n}» ({} MB). Podrás volver a descargarlo.", m.mb()), "Borrar modelo", move || letras::borrar_modelo(&n2));
    }

    pub fn borrar_separador(&self) {
        self.borrar("Borrar el separador de voz", &format!("Se borrará el separador ({} MB). Podrás volver a descargarlo.", separacion::MB), "Borrar separador", separacion::borrar);
    }

    pub fn borrar_canto(&self) {
        self.borrar("Borrar GAME", &format!("Se borrará GAME ({} MB) y las notas de la voz se detectarán con Basic Pitch. Podrás volver a descargarlo.", canto::MB), "Borrar GAME", canto::borrar);
    }

    pub fn quitar_audiveris(&self) {
        self.borrar("Quitar Audiveris", "Se borrará la copia de Audiveris de runtime/audiveris. Podrás volver a descargarla.", "Borrar Audiveris", lector::quitar);
    }

    /// Como Python, quitar MuseScore no espera a que acabe un análisis.
    pub fn quitar_musescore(&self) {
        let a = self.clone();
        self.modal.confirmar("Quitar MuseScore portable", "Se borrará la copia de MuseScore de runtime/musescore.", "Borrar MuseScore", "Cancelar", move |si| {
            if si { editor::quitar_portable(); a.cambiado(); }
        });
    }

    // -- MuseScore ya instalado --------------------------------------------------------------------------------------
    pub fn elegir_musescore(&self) {
        if let Some(ruta) = self.sistema.elegir_archivo("Elegir el ejecutable de MuseScore") {
            self.usar_musescore(&ruta);
        }
    }

    pub fn usar_musescore(&self, ruta: &Path) {
        let mut a = config::cargar();
        a.insert("musescore".into(), json!(ruta.to_string_lossy()));
        if let Err(e) = config::guardar(&a) {
            return self.modal.error("No se pudo guardar", &e.to_string());
        }
        self.cambiado();
    }

    pub fn abrir_musescore(&self) { self.sistema.abrir_editor(); }

    // -- diagnóstico -------------------------------------------------------------------------------------------------
    pub fn diagnosticar(&self) {
        self.poner(|e| { e.diag_ocupado = true; e.diag_texto = "Comprobando…".into(); });
        let micro = !(self.ocupada)();
        let a = self.clone();
        en_hilo(move || { let r = diagnostico::comprobar(micro); let informe = diagnostico::informe(&r); (informe, diagnostico::guardar(&r)) }, move |r| {
            a.poner(|e| {
                e.diag_ocupado = false;
                e.diag_texto = match r {
                    Err(m) => format!("El diagnóstico falló: {m}"),
                    Ok((informe, Ok(ruta))) => format!("{informe}\nInforme guardado en {}", ruta.display()),
                    Ok((informe, Err(m))) => format!("{informe}\nNo se pudo guardar el informe: {m}"),
                };
            });
        });
    }

    pub fn abrir_logs(&self) { self.sistema.abrir(&rutas::logs().to_string_lossy()); }

    // -- limpieza ----------------------------------------------------------------------------------------------------
    pub fn medir(&self) {
        self.poner(|e| e.contenido = "Calculando…".into());
        let a = self.clone();
        en_hilo(limpieza::contenido, move |r| a.poner(|e| e.contenido = match r {
            Err(m) => m,
            Ok(v) => {
                let mut t = v.iter().map(|(n, d, b)| format!("{:22} {:>10}   {d}\n", format!("{n}{}", if d.is_empty() { "" } else { "/" }), mb(*b))).collect::<String>();
                t.push_str(&format!("{:22} {:>10}", "TOTAL", mb(v.iter().map(|x| x.2).sum())));
                t
            }
        }));
    }

    pub fn vaciar(&self) {
        if self.ahora_no("Espera a que termine la grabación o el análisis en curso.") { return; }
        if let Err(e) = limpieza::vaciar_temporales() {
            return self.modal.error("No se pudo vaciar", &e.to_string());
        }
        self.medir();
    }

    pub fn abrir_raiz(&self) { self.sistema.abrir(&rutas::raiz().to_string_lossy()); }

    pub fn desinstalar(&self) {
        if self.ahora_no("Detén antes la grabación o el análisis en curso.") { return; }
        let resumen = limpieza::contenido().iter().map(|(n, d, b)| format!("• {n}: {}  {d}", mb(*b))).collect::<Vec<_>>().join("\n");
        let a = self.clone();
        self.modal.confirmar("Desinstalar Partitura Libre", &format!("Se borrará TODA esta carpeta, incluidas tus grabaciones, partituras y letras guardadas en ella:\n\n{}\n\n{resumen}\n\n\
No se toca nada fuera de la carpeta: las copias que hayas exportado a otros sitios seguirán donde estén. No se puede deshacer.", rutas::raiz().display()),
            "Eliminar todo…", "Cancelar", move |si| {
            if !si { return; }
            let b = a.clone();
            a.modal.pedir_texto("Confirmación final", "Escribe ELIMINAR para borrar la carpeta y cerrar el programa:", "", move |t| {
                if t.as_deref() != Some("ELIMINAR") { return; }
                tareas::cancelar_todas();
                match (b.servicios.desinstalar)() {
                    Ok(()) => (b.cerrar_app)(),
                    Err(e) => b.modal.error("No se pudo desinstalar", &format!("{e}\n\nPuedes cerrar el programa y borrar la carpeta a mano: el efecto es el mismo.")),
                }
            });
        });
    }

    // -- actualizaciones ---------------------------------------------------------------------------------------------
    pub fn guardar_opcion(&self, clave: &str, valor: bool) {
        let mut a = config::cargar();
        a.insert(clave.into(), json!(valor));
        let _ = config::guardar(&a);
        self.aviso.avisar();
    }

    /// Consulta la última versión. Al abrir el programa (`a_mano == false`) solo dice algo si hay una nueva.
    pub fn buscar_actualizacion(&self, a_mano: bool) {
        if !actualizar::pendiente().is_empty() { return; }
        self.poner(|e| { e.act_ocupado = true; if a_mano { e.act_texto = "Consultando en GitHub…".into(); } });
        let (a, consulta) = (self.clone(), self.servicios.consulta.clone());
        en_hilo(move || consulta(), move |r| {
            a.poner(|e| e.act_ocupado = false);
            let info = match r {
                Ok(Ok(info)) => info,
                Ok(Err(e)) => return if a_mano { a.poner(|s| s.act_texto = format!("No se pudo consultar ({e}). Comprueba la conexión a Internet; también puedes mirar en {}/releases", actualizar::WEB)); },
                Err(e) => return if a_mano { a.poner(|s| s.act_texto = format!("No se pudo consultar ({e}).")); },
            };
            if !info.nueva {
                return a.poner(|e| e.act_texto = if a_mano { format!("Tienes la última versión ({}).", actualizar::VERSION) } else { String::new() });
            }
            if !a_mano && a.vista().solo {
                a.poner(|e| e.act_texto = format!("Descargando la versión {} en segundo plano…", info.version));
                let (b, d, i2) = (a.clone(), a.servicios.descarga.clone(), info.clone());
                return en_hilo(move || d(&Que::Actualizacion(i2), &mut |_| {}, &AtomicBool::new(false)), move |r| match r {
                    Ok(Ok(())) => b.preparada(true, &info),
                    Ok(Err(e)) => b.poner(|s| s.act_texto = format!("No se pudo descargar la versión {}: {e}", info.version)),
                    Err(e) => b.poner(|s| s.act_texto = format!("No se pudo descargar la versión {}: {e}", info.version)),
                });
            }
            a.poner(|e| e.act_texto = format!("Hay una versión nueva: {}.", info.version));
            a.ofrecer(info);
        });
    }

    fn ofrecer(&self, info: Info) {
        let notas: String = info.notas.chars().take(900).collect::<String>() + if info.notas.chars().count() > 900 { "…" } else { "" };
        let detalle = format!("Tienes la {} y se ha publicado la {}.\n\n{}• Descarga: {} MB, desde {}\n\
• Se cambia solo el programa: tus grabaciones, partituras, modelos y ajustes no se tocan.\n• La versión actual se guarda por si quieres volver atrás.",
            actualizar::VERSION, info.version, if notas.is_empty() { String::new() } else { format!("Novedades:\n{notas}\n\n") }, info.mb, actualizar::WEB);
        let (d, i2, a) = (self.servicios.descarga.clone(), info.clone(), self.clone());
        let funcion: Funcion = Arc::new(move |p, c| d(&Que::Actualizacion(i2.clone()), p, c));
        self.modal.descargar(&format!("Actualizar a la versión {}", info.version), &detalle, funcion, move |ok| a.preparada(ok, &info));
    }

    fn preparada(&self, ok: bool, info: &Info) {
        if !ok { return; }
        self.poner(|e| e.act_texto = format!("La versión {} ya está descargada: se instalará la próxima vez que abras el programa.", info.version));
        if (self.ocupada)() {
            return self.modal.avisar(Tipo::Info, "Actualización preparada", &format!("Hay una grabación o un análisis en curso, así que no se reinicia ahora. \
La versión {} se instalará la próxima vez que abras el programa.", info.version));
        }
        let a = self.clone();
        self.modal.confirmar("Actualización preparada", &format!("La versión {} está lista. Para usarla hay que reiniciar el programa (tarda unos segundos).", info.version),
            "Reiniciar ahora", "Más tarde", move |si| if si { (a.cerrar_app)(); (a.servicios.reiniciar)(); });
    }

    /// Para el enlace de «Acerca de».
    pub fn abrir_enlace(&self, url: &str) { self.sistema.abrir(url); }
}

