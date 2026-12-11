//! Panel de captura (captura.py): micrófono, nivel y controles de grabación, compartido por Partituras y Letras.
//! Sin Slint. La grabadora (cpal) y la lista de entradas se inyectan (`Entradas`) para probarlo sin tarjeta de sonido.
//! La grabadora solo se toca desde el hilo de la interfaz: `SoloUi` declara `Send`/`Sync` por eso (cpal::Stream no lo es).
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use super::modal::{Modal, Tipo};
use super::{Aviso, tomar};
use crate::audio::{self, ErrorAudio, Grabadora, Microfono};
use crate::{config, proyectos, rutas};

pub const ESPACIO_MINIMO_MB: u64 = 200;

type AlSegmento = Arc<dyn Fn(&Path, f64) + Send + Sync>;
type Arrancar = Arc<dyn Fn(&mut Grabadora) -> Result<(), ErrorAudio> + Send + Sync>;

/// Dónde se enteran los demás de lo que pasa en el panel.
#[derive(Clone, Default)]
pub struct Ganchos {
    /// Carpeta del proyecto con la toma guardada.
    pub terminada: Option<Arc<dyn Fn(PathBuf) + Send + Sync>>,
    /// (wav temporal, segundo de inicio) para el borrador en vivo.
    pub segmento: Option<AlSegmento>,
    /// Cambió grabando / parado.
    pub estado: Option<Arc<dyn Fn() + Send + Sync>>,
}

/// Lo que el panel necesita del sistema de audio (las pruebas ponen entradas falsas).
#[derive(Clone)]
pub struct Entradas {
    pub microfonos: Arc<dyn Fn() -> Result<Vec<Microfono>, ErrorAudio> + Send + Sync>,
    /// Arranca la grabadora ya creada (la real llama a `iniciar`).
    pub iniciar: Arrancar,
    /// ¿Suena algo en el equipo? (None: no se sabe)
    pub suena: Arc<dyn Fn() -> Option<bool> + Send + Sync>,
}

impl Entradas {
    pub fn reales() -> Self {
        Self {
            microfonos: Arc::new(audio::microfonos),
            iniciar: Arc::new(|g| g.iniciar()),
            suena: Arc::new(|| audio::suena_algo(std::time::Duration::from_millis(300))),
        }
    }
}

struct SoloUi<T>(T);
unsafe impl<T> Send for SoloUi<T> {}
unsafe impl<T> Sync for SoloUi<T> {}

/// Vista del panel para la interfaz.
#[derive(Clone, Default, Debug)]
pub struct Vista {
    pub micros: Vec<String>,
    pub micro: usize,
    pub micro_activo: bool,
    pub actualizar_activo: bool,
    pub probar_texto: String,
    pub probar_activo: bool,
    pub sistema_visible: bool,
    pub sistema_activo: bool,
    pub nivel: f32,
    /// 0 normal, 1 alto (rojo), 2 bajo (ámbar)
    pub nivel_clase: i32,
    pub reloj: String,
    pub texto: String,
    /// 0 tenue, 1 aviso, 2 error
    pub texto_clase: i32,
    pub grabar_activo: bool,
    pub pausa_texto: String,
    pub pausa_activo: bool,
    pub detener_activo: bool,
    pub descartar_activo: bool,
}

struct Estado {
    micros: Vec<Microfono>,
    micro: usize,
    cargados: bool,
    g: Option<SoloUi<Grabadora>>,
    proyecto: Option<PathBuf>,
    fin_prueba: i32,
    nivel: f32,
    nivel_clase: i32,
    reloj: String,
    texto: String,
    clase: i32,
    pausada: bool,
    avisado_flojo: bool,
    prefiere_micro: bool,
}

#[derive(Clone)]
pub struct ControlCaptura {
    e: Arc<Mutex<Estado>>,
    grabando: Arc<AtomicBool>,
    modal: Modal,
    aviso: Aviso,
    tipo: &'static str,
    entradas: Entradas,
    ganchos: Arc<Mutex<Ganchos>>,
    /// Nombre escrito, carpeta de destino y segundos del borrador en vivo (0 = sin borrador): se consultan al grabar.
    nombre: Arc<dyn Fn() -> String + Send + Sync>,
    carpeta: Arc<dyn Fn() -> Option<PathBuf> + Send + Sync>,
    segmento_s: Arc<dyn Fn() -> f64 + Send + Sync>,
}

impl ControlCaptura {
    /// No toca el sistema de audio hasta `cargar_micros` (una máquina sin sonido no debe retrasar el arranque).
    pub fn nuevo(tipo: &'static str, modal: Modal, aviso: Aviso, entradas: Entradas, nombre: Arc<dyn Fn() -> String + Send + Sync>,
                 carpeta: Arc<dyn Fn() -> Option<PathBuf> + Send + Sync>, segmento_s: Arc<dyn Fn() -> f64 + Send + Sync>) -> Self {
        let e = Estado { micros: vec![], micro: 0, cargados: false, g: None, proyecto: None, fin_prueba: 0, nivel: 0.0, nivel_clase: 0,
                         reloj: "00:00:00".into(), texto: "Listo para grabar.".into(), clase: 0, pausada: false,
                         avisado_flojo: false, prefiere_micro: false };
        Self { e: Arc::new(Mutex::new(e)), grabando: Arc::new(AtomicBool::new(false)), modal, aviso, tipo, entradas,
               ganchos: Arc::default(), nombre, carpeta, segmento_s }
    }

    pub fn conectar(&self, g: Ganchos) {
        *tomar(&self.ganchos) = g;
    }

    /// ¿Hay una toma real en curso? (se puede consultar desde cualquier hilo)
    pub fn grabando(&self) -> bool {
        self.grabando.load(Ordering::SeqCst)
    }

    fn cambio(&self) {
        let f = tomar(&self.ganchos).estado.clone();
        if let Some(f) = f { f(); }
        self.aviso.avisar();
    }

    fn decir(e: &mut Estado, texto: &str, clase: i32) {
        e.texto = texto.into();
        e.clase = clase;
    }

    pub fn cargar_micros(&self) {
        {
            let mut e = tomar(&self.e);
            e.cargados = true;
            e.micros.clear();
            match (self.entradas.microfonos)() {
                Err(err) => Self::decir(&mut e, &err.0, 2),
                Ok(m) if m.is_empty() => Self::decir(&mut e, "Conecta un micrófono y pulsa «Actualizar». También puedes importar un archivo.", 1),
                Ok(m) => {
                    let guardado = config::cargar().get("microfono").and_then(|v| v.as_str()).unwrap_or("").to_string();
                    e.micro = if guardado.is_empty() { 0 } else { m.iter().position(|x| x.nombre.starts_with(&guardado)).unwrap_or(0) };
                    let n = m.iter().filter(|x| !x.sistema).count();
                    let t = if m.len() == 1 { "Listo para grabar.".to_string() } else {
                        format!("{n} micrófono(s){} disponibles: elige la entrada.", if n < m.len() { " y el sonido del equipo" } else { "" })
                    };
                    Self::decir(&mut e, &t, 0);
                    e.micros = m;
                }
            }
        }
        self.cambio();
    }

    pub fn elegir_micro(&self, i: usize) {
        {
            let mut e = tomar(&self.e);
            if e.g.is_none() && i < e.micros.len() { e.micro = i; }
        }
        self.cambio();
    }

    fn indice_sistema(e: &Estado) -> Option<usize> {
        e.micros.iter().position(|m| m.sistema)
    }

    pub fn usar_sonido_del_equipo(&self) {
        {
            let mut e = tomar(&self.e);
            if let Some(i) = Self::indice_sistema(&e) {
                e.micro = i;
                Self::decir(&mut e, "Se grabará lo que suene en este equipo, directamente y sin micrófono. Pon la música y pulsa «Grabar».", 0);
            }
        }
        self.cambio();
    }

    pub fn vista(&self) -> Vista {
        let e = tomar(&self.e);
        let grab = self.grabando();
        let prueba = e.g.is_some() && !grab;
        let hay = e.micros.get(e.micro).is_some();
        let sis = Self::indice_sistema(&e);
        Vista {
            micros: if e.micros.is_empty() && e.cargados {
                vec!["No se ha encontrado ningún micrófono".into()]
            } else {
                e.micros.iter().map(|m| format!("{}{}", m.nombre, if m.predeterminado { "  (predeterminado)" } else { "" })).collect()
            },
            micro: e.micro,
            micro_activo: e.g.is_none() && hay,
            actualizar_activo: e.g.is_none(),
            probar_texto: if prueba { "Parar prueba" } else { "Probar nivel" }.into(),
            probar_activo: hay && !grab,
            sistema_visible: sis.is_some(),
            sistema_activo: e.g.is_none() && sis.is_some_and(|s| s != e.micro),
            nivel: e.nivel,
            nivel_clase: e.nivel_clase,
            reloj: e.reloj.clone(),
            texto: e.texto.clone(),
            texto_clase: e.clase,
            grabar_activo: hay && !grab,
            pausa_texto: if e.pausada { "Reanudar" } else { "Pausar" }.into(),
            pausa_activo: grab,
            detener_activo: grab,
            descartar_activo: grab,
        }
    }

    fn es_sistema(e: &Estado) -> bool {
        e.micros.get(e.micro).is_some_and(|m| m.sistema)
    }

    // -- prueba de nivel ---------------------------------------------------------------------------------------------
    pub fn probar(&self) {
        if tomar(&self.e).g.is_some() {
            return self.parar_prueba();
        }
        let r = {
            let mut e = tomar(&self.e);
            let Some(m) = e.micros.get(e.micro).cloned() else { return };
            let mut g = Grabadora::new(None, m.id.clone(), m.fuente.clone());
            match (self.entradas.iniciar)(&mut g) {
                Ok(()) => {
                    e.g = Some(SoloUi(g));
                    e.fin_prueba = 10_000 / 60;
                    let t = if m.sistema { "Probando el sonido del equipo: pon la música en marcha y observa el nivel. No se guarda nada." }
                            else { "Probando: habla o toca y observa el nivel. No se guarda nada." };
                    Self::decir(&mut e, t, 0);
                    Ok(())
                }
                Err(err) => Err(err),
            }
        };
        if let Err(err) = r {
            self.modal.error("Micrófono no disponible", &err.0);
        }
        self.cambio();
    }

    fn parar_prueba(&self) {
        {
            let mut e = tomar(&self.e);
            if self.grabando() || e.g.is_none() { return; }
            if let Some(mut g) = e.g.take() { g.0.detener(); }
            e.nivel = 0.0;
            Self::decir(&mut e, "Listo para grabar.", 0);
        }
        self.cambio();
    }

    // -- grabación ---------------------------------------------------------------------------------------------------
    /// Pulsar «Grabar»: comprobaciones (audio sonando en el equipo, espacio libre) y arranque.
    pub fn grabar(&self) {
        self.parar_prueba();
        let (sistema, hay_sistema, prefiere) = { let e = tomar(&self.e); (Self::es_sistema(&e), Self::indice_sistema(&e).is_some(), e.prefiere_micro) };
        if !sistema && hay_sistema && !prefiere && (self.entradas.suena)() == Some(true) {
            let c = self.clone();
            self.modal.preguntar("Está sonando audio en este equipo", "Ahora mismo hay una aplicación reproduciendo sonido y tienes elegido un micrófono.\n\n\
Si lo que quieres transcribir es eso que suena (un vídeo, una canción…), grábalo directamente: a través de los altavoces y el micrófono llega muy flojo y \
con el eco de la habitación, y las voces no se entienden aunque tú lo oigas bien.\n\nSi vas a hablar, cantar o tocar tú, sigue con el micrófono.",
                &["Cancelar", "Seguir con el micrófono", "Grabar el sonido del equipo"], move |r| match r {
                    "Grabar el sonido del equipo" => { c.usar_sonido_del_equipo(); c.empezar(); }
                    "Seguir con el micrófono" => { tomar(&c.e).prefiere_micro = true; c.empezar(); }
                    _ => {}
                });
            return;
        }
        if sistema && (self.entradas.suena)() == Some(false) {
            let c = self.clone();
            self.modal.confirmar("Ahora mismo no suena nada", "Has elegido grabar el sonido del equipo, pero ninguna aplicación está reproduciendo audio en este momento.\n\n\
Pon en marcha la música o el vídeo y vuelve a pulsar «Grabar». También puedes empezar ya y darle a reproducir enseguida.", "Grabar igualmente", "Cancelar",
                move |si| if si { c.empezar(); });
            return;
        }
        self.empezar();
    }

    fn empezar(&self) {
        let carpeta = (self.carpeta)();
        if let Some(libre) = libre_mb(carpeta.as_deref().filter(|c| c.is_dir()).unwrap_or(&rutas::raiz())).filter(|l| *l < ESPACIO_MINIMO_MB) {
            return self.modal.error("Poco espacio en disco", &format!("Solo quedan {libre} MB libres. Libera espacio (o elige otra carpeta) antes de grabar para no perder la toma."));
        }
        let nombre = (self.nombre)();
        let nombre = if nombre.is_empty() { format!("{} {}", self.tipo, chrono::Local::now().format("%Y-%m-%d %H.%M.%S")) } else { nombre };
        let proyecto = match proyectos::crear(&nombre, self.tipo, carpeta.as_deref()) {
            Ok(p) => p,
            Err(err) => return self.modal.error("No se pudo crear el proyecto", &format!("{err}\n\nElige otra carpeta de destino.")),
        };
        let wav = rutas::ruta_unica(&proyecto, &proyecto.file_name().unwrap_or_default().to_string_lossy(), ".wav", &[]);
        let seg = (self.segmento_s)();
        let carpeta_seg = rutas::temp().join(format!("vivo-{}", self.tipo));
        if seg > 0.0 {
            let _ = std::fs::remove_dir_all(&carpeta_seg);
            let _ = std::fs::create_dir_all(&carpeta_seg);
        }
        let r = {
            let mut e = tomar(&self.e);
            let Some(m) = e.micros.get(e.micro).cloned() else { return };
            let mut g = Grabadora::new(Some(wav.clone()), m.id.clone(), m.fuente.clone());
            g.segmento_s = seg;
            g.carpeta_segmentos = (seg > 0.0).then(|| carpeta_seg.clone());
            let gancho = tomar(&self.ganchos).segmento.clone();
            g.al_segmento = gancho.map(|f| -> audio::AlSegmento { Box::new(move |ruta, t0| f(ruta, t0)) });
            match (self.entradas.iniciar)(&mut g) {
                Ok(()) => {
                    e.g = Some(SoloUi(g));
                    e.proyecto = Some(proyecto.clone());
                    e.pausada = false;
                    e.reloj = "00:00:00".into();
                    let nombre_micro = m.nombre.clone();
                    let mut a = config::cargar();
                    a.insert("microfono".into(), nombre_micro.clone().into());
                    let _ = config::guardar(&a);
                    Self::decir(&mut e, &format!("Grabando con «{nombre_micro}»…"), 1);
                    Ok(())
                }
                Err(err) => Err(err),
            }
        };
        match r {
            Ok(()) => {
                let _ = proyectos::actualizar(&proyecto, [("audio".into(), wav.file_name().unwrap().to_string_lossy().to_string().into()),
                    ("origen".into(), "grabación".into()), ("estado".into(), "grabando".into())]);
                self.grabando.store(true, Ordering::SeqCst);
                self.cambio();
            }
            Err(err) => {
                let _ = proyectos::eliminar(&proyecto); // no llegó a grabarse nada
                self.cambio();
                self.modal.error("No se pudo grabar", &err.0);
            }
        }
    }

    pub fn pausar(&self) {
        {
            let mut e = tomar(&self.e);
            let pausada = !e.pausada;
            let Some(g) = e.g.as_ref() else { return };
            g.0.pausar(pausada);
            e.pausada = pausada;
            Self::decir(&mut e, if pausada { "En pausa: no se está grabando." } else { "Grabando…" }, 1);
        }
        self.cambio();
    }

    /// Cierra la toma y la conserva siempre, aunque esté incompleta.
    pub fn detener(&self) {
        if !self.grabando() { return; }
        let (mut g, carpeta, sistema) = {
            let mut e = tomar(&self.e);
            let sistema = Self::es_sistema(&e);
            (e.g.take().expect("toma").0, e.proyecto.take().expect("proyecto"), sistema)
        };
        g.detener();
        self.grabando.store(false, Ordering::SeqCst);
        {
            let mut e = tomar(&self.e);
            e.nivel = 0.0;
            e.pausada = false;
        }
        let _ = proyectos::actualizar(&carpeta, [("estado".into(), "grabado".into()), ("incompleta".into(), g.incompleta().into()),
            ("avisos".into(), g.avisos().into()), ("duracion".into(), ((g.segundos() * 100.0).round() / 100.0).into())]);
        let pico = g.pico();
        let (texto, clase, dialogo): (String, i32, Option<(String, String)>) = if g.incompleta() {
            (format!("Toma guardada, pero INCOMPLETA. {}", g.avisos().join(" ")), 2,
             Some(("Grabación incompleta".into(), format!("La toma se ha guardado, pero no está completa:\n\n• {}", g.avisos().join("\n• ")))))
        } else if sistema && (g.muda() || pico < audio::UMBRAL_SISTEMA) {
            (format!("Toma guardada, pero {}", if g.muda() { "sin sonido.".to_string() } else { format!("con el equipo sonando muy bajo (pico del {:.0} %).", pico * 100.0) }), 1,
             Some((if g.muda() { "No se grabó sonido del equipo" } else { "El equipo sonaba muy bajo" }.into(),
                   format!("{}• Comprueba que la música o el vídeo estaban reproduciéndose (no en pausa) y sin silenciar.\n• Sube el volumen dentro de la aplicación que reproduce (Spotify, el navegador…).\n\
• Si escuchas por unos auriculares y cambiaste de salida a mitad, vuelve a grabar: la salida se elige al empezar.",
                       if g.muda() { "Durante la toma no sonó nada por la salida de audio.\n\n" } else { "El sonido llegó muy flojo.\n\n" }))))
        } else if g.muda() {
            ("Toma guardada, pero no contiene sonido.".into(), 1, Some(("La toma está en silencio".into(),
                "Se ha grabado, pero el micrófono no envió ninguna señal.\n\nComprueba que no esté silenciado o apagado y que has elegido la entrada correcta; usa «Probar nivel» \
y mira si la barra se mueve al hablar. En el control de sonido del sistema, sube el volumen de entrada.".into())))
        } else if g.floja() {
            let primera = !std::mem::replace(&mut tomar(&self.e).avisado_flojo, true); // el diálogo, solo la primera vez
            (format!("Toma guardada, pero con un nivel muy bajo (pico del {:.0} %): el reconocimiento puede fallar.", pico * 100.0), 1,
             primera.then(|| ("Nivel de grabación muy bajo".to_string(), format!("La toma se ha guardado, pero el sonido llegó muy flojo (pico del {:.0} %) y el reconocimiento puede fallar o salir vacío, \
aunque tú lo oyeras bien.\n\n• Si lo que quieres transcribir suena en este equipo (un vídeo, Spotify…), no lo grabes con el micrófono: pulsa «Sonido del equipo» y se capturará \
directamente, sin altavoces, eco ni ruido ambiente.\n• Si eres tú quien habla, canta o toca, acerca el micrófono o sube su ganancia.\n\nA partir de ahora lo verás mientras grabas: \
la barra de nivel se pone ámbar y aparece un aviso bajo el reloj. Este mensaje no volverá a interrumpirte en esta sesión.", pico * 100.0))))
        } else {
            (format!("Toma guardada ({:.1} s) en {}.", g.segundos(), carpeta.file_name().unwrap_or_default().to_string_lossy()), 0, None)
        };
        { let mut e = tomar(&self.e); Self::decir(&mut e, &texto, clase); }
        if let Some((t, m)) = dialogo { self.modal.avisar(Tipo::Aviso, &t, &m); }
        self.cambio();
        let f = tomar(&self.ganchos).terminada.clone();
        if let Some(f) = f { f(carpeta); }
    }

    /// «Descartar»: pide confirmación y borra la toma.
    pub fn cancelar(&self) {
        if !self.grabando() { return; }
        let c = self.clone();
        self.modal.confirmar("Descartar la toma", "Se detendrá la grabación y se BORRARÁ el audio de esta toma. No se puede deshacer.", "Descartar toma", "Cancelar", move |si| {
            if si { c.descartar(); }
        });
    }

    fn descartar(&self) {
        if !self.grabando() { return; }
        {
            let mut e = tomar(&self.e);
            if let Some(mut g) = e.g.take() { g.0.cancelar(); }
            if let Some(p) = e.proyecto.take() { let _ = proyectos::eliminar(&p); }
            e.nivel = 0.0;
            e.reloj = "00:00:00".into();
            Self::decir(&mut e, "Toma descartada.", 0);
        }
        self.grabando.store(false, Ordering::SeqCst);
        self.cambio();
    }

    /// Al cerrar la ventana: lo grabado se guarda, nunca se descarta.
    pub fn cerrar(&self) {
        self.parar_prueba();
        self.detener();
    }

    /// Cada 60 ms mientras haya prueba o toma: nivel, reloj y avisos.
    pub fn tic(&self) {
        let (fin_prueba, error) = {
            let mut e = tomar(&self.e);
            let sistema = Self::es_sistema(&e);
            let grab = self.grabando();
            let Some(g) = e.g.as_ref().map(|g| &g.0) else { return };
            let db = 20.0 * (g.nivel().max(1e-4) as f64).log10();
            let nivel = ((db + 60.0) / 60.0 * 100.0).clamp(0.0, 100.0) as f32 / 100.0;
            let flojo = g.frames() > 2 * g.sr as u64 || (!grab && e.fin_prueba < 8_000 / 60);
            let umbral = if sistema { audio::UMBRAL_SISTEMA } else { audio::UMBRAL_MICRO };
            let (pico, pausada, nivel_g, seg, error, perdidos) = (g.pico(), e.pausada, g.nivel(), g.segundos(), g.error(), g.desbordes() > 0 || g.perdidos() > 0);
            if flojo && pico < umbral && !pausada && e.clase != 2 {
                let t = if sistema {
                    if pico < 0.001 { "No llega sonido del equipo: pon en marcha la música o el vídeo (y que no esté silenciado).".to_string() }
                    else { format!("El equipo suena muy bajo (pico del {:.0} %): sube el volumen de la aplicación que reproduce.", pico * 100.0) }
                } else {
                    format!("Nivel muy bajo (pico del {:.0} %): acerca el micrófono o sube su ganancia{}", pico * 100.0,
                            if grab { "; así el reconocimiento puede fallar." } else { ". No se guarda nada." })
                };
                Self::decir(&mut e, &t, 1);
            } else if pico >= umbral && (e.texto.starts_with("Nivel muy bajo") || e.texto.starts_with("El equipo suena muy bajo")) {
                let t = if grab { "Grabando…" } else { "Probando: el nivel es correcto. No se guarda nada." };
                Self::decir(&mut e, t, if grab { 1 } else { 0 });
            }
            e.nivel = nivel;
            e.nivel_clase = if nivel_g > 0.97 { 1 } else if flojo && pico < umbral { 2 } else { 0 };
            if !grab {
                e.fin_prueba -= 1;
            } else {
                let s = seg as u64;
                e.reloj = format!("{:02}:{:02}:{:02}", s / 3600, s / 60 % 60, s % 60);
                if error.is_empty() && perdidos && e.clase != 2 {
                    Self::decir(&mut e, "Atención: se ha perdido algo de audio (equipo muy cargado). La toma quedará marcada como incompleta.", 2);
                }
            }
            (e.fin_prueba, !error.is_empty())
        };
        if self.grabando() {
            if error { self.detener(); }
        } else if fin_prueba <= 0 {
            self.parar_prueba();
        }
        self.aviso.avisar();
    }
}

/// Megabytes libres en el disco de `ruta` (None si no se puede saber).
#[cfg(unix)]
fn libre_mb(ruta: &Path) -> Option<u64> {
    use std::os::unix::ffi::OsStrExt;
    let c = std::ffi::CString::new(ruta.as_os_str().as_bytes()).ok()?;
    let mut s: libc::statvfs = unsafe { std::mem::zeroed() };
    (unsafe { libc::statvfs(c.as_ptr(), &mut s) } == 0).then(|| (s.f_bavail as u64 * s.f_frsize as u64) >> 20)
}
#[cfg(not(unix))]
fn libre_mb(_: &Path) -> Option<u64> { None } // ponytail: sin comprobación en Windows (sin probar); GetDiskFreeSpaceEx cuando se pruebe allí

