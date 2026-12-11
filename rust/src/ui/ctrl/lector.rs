//! Página Lector (lector.py): abre una partitura (PDF, imagen, MusicXML, MXL, MIDI, MuseScore) y la toca con el
//! instrumento elegido para comprobar de oído que se lee bien. Sin Slint. La lectura (Audiveris y MuseScore) y el
//! sonido se inyectan (`Lectura`, `Salida`): las pruebas ponen una lectura falsa que se puede retener.
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use super::modal::Modal;
use super::partituras::Salida;
use super::sistema::Sistema;
use super::{Aviso, en_hilo, si_externo, tomar};
use crate::lector::{self, Error};
use crate::{editor, rutas};

/// Lo que el Lector necesita de Audiveris y MuseScore.
pub trait Lectura: Send + Sync {
    /// Origen del MuseScore disponible («portable», «elegido», «sistema»), o None.
    fn musescore(&self) -> Option<String>;
    fn audiveris(&self) -> bool;
    fn a_musicxml(&self, archivo: &Path, carpeta: &Path, cancelar: &AtomicBool, progreso: &mut dyn FnMut(&str)) -> Result<PathBuf, Error>;
    fn sonar(&self, xml: &Path, instrumento: &str, carpeta: &Path, cancelar: &AtomicBool) -> Result<PathBuf, Error>;
}

pub struct LecturaReal;
impl Lectura for LecturaReal {
    fn musescore(&self) -> Option<String> { editor::buscar().map(|(_, o)| o.como_str().to_string()) }
    fn audiveris(&self) -> bool { lector::audiveris().is_some() }
    fn a_musicxml(&self, archivo: &Path, carpeta: &Path, cancelar: &AtomicBool, progreso: &mut dyn FnMut(&str)) -> Result<PathBuf, Error> {
        lector::a_musicxml(archivo, carpeta, Some(cancelar), Some(progreso))
    }
    fn sonar(&self, xml: &Path, instrumento: &str, carpeta: &Path, cancelar: &AtomicBool) -> Result<PathBuf, Error> {
        lector::sonar(xml, instrumento, carpeta, Some(cancelar))
    }
}

#[derive(Clone, Default, Debug)]
pub struct Vista {
    pub abrir_activo: bool,
    pub archivo: String,
    /// El nombre del archivo se pinta normal; «Ninguna partitura abierta.» en tenue.
    pub archivo_abierto: bool,
    pub instrumentos: Vec<String>,
    pub instrumento_actual: usize,
    pub instrumento_activo: bool,
    pub tocar_activo: bool,
    pub parar_activo: bool,
    pub guardar_activo: bool,
    pub ocupada: bool,
    pub estado: String,
    /// 0 tenue, 2 error
    pub clase_estado: i32,
    pub ms_negrita: String,
    pub ms_texto: String,
    pub ms_bajar_visible: bool,
    pub ms_bajar: String,
    pub av_negrita: String,
    pub av_texto: String,
    pub av_bajar_visible: bool,
    pub av_bajar: String,
    pub licencias: String,
}

struct Estado {
    archivo: Option<PathBuf>,
    /// MusicXML ya leído (un PDF se lee una sola vez).
    leida: Option<PathBuf>,
    wavs: HashMap<String, PathBuf>,
    wav: Option<PathBuf>,
    cancelar: Option<Arc<AtomicBool>>,
    instrumento: usize,
    estado: String,
    clase: i32,
}

#[derive(Clone)]
pub struct ControlLector {
    e: Arc<Mutex<Estado>>,
    modal: Modal,
    sistema: Arc<dyn Sistema>,
    salida: Arc<dyn Salida>,
    lectura: Arc<dyn Lectura>,
    aviso: Aviso,
}

fn carpeta() -> PathBuf { rutas::temp().join("lector") }

impl ControlLector {
    pub fn nuevo(modal: Modal, sistema: Arc<dyn Sistema>, salida: Arc<dyn Salida>, lectura: Arc<dyn Lectura>, aviso: Aviso) -> Self {
        let e = Estado { archivo: None, leida: None, wavs: HashMap::new(), wav: None, cancelar: None, instrumento: 0, estado: String::new(), clase: 0 };
        Self { e: Arc::new(Mutex::new(e)), modal, sistema, salida, lectura, aviso }
    }

    fn avisar(&self) { self.aviso.avisar(); }

    /// Hay una conversión en marcha.
    pub fn ocupada(&self) -> bool { tomar(&self.e).cancelar.is_some() }

    pub fn vista(&self) -> Vista {
        let e = tomar(&self.e);
        let ocupada = e.cancelar.is_some();
        let ms = self.lectura.musescore();
        let av = self.lectura.audiveris();
        Vista {
            abrir_activo: !ocupada,
            archivo: e.archivo.as_ref().map_or("Ninguna partitura abierta.".into(), |a| a.file_name().unwrap_or_default().to_string_lossy().to_string()),
            archivo_abierto: e.archivo.is_some(),
            instrumentos: lector::INSTRUMENTOS.iter().map(|i| i.0.to_string()).collect(),
            instrumento_actual: e.instrumento,
            instrumento_activo: !ocupada,
            tocar_activo: e.archivo.is_some() && !ocupada,
            parar_activo: e.wav.is_some() && !ocupada,
            guardar_activo: e.wav.is_some() && !ocupada,
            ocupada,
            estado: e.estado.clone(),
            clase_estado: e.clase,
            ms_negrita: "MuseScore".into(),
            ms_texto: format!(" (necesario: convierte la partitura y le da sonido): {}",
                match &ms { Some(o) => format!("disponible ({o})."), None => "no está. Descárgalo para poder interpretar.".into() }),
            ms_bajar_visible: ms.is_none(),
            ms_bajar: format!("Descargar MuseScore portable ({} MB)", editor::PORTABLE.mb),
            av_negrita: "Audiveris".into(),
            av_texto: format!(" (solo para PDF e imágenes: reconoce la partitura impresa): {}",
                if av { "disponible." } else { "no está. Descárgalo para leer PDF o imágenes." }),
            av_bajar_visible: !av,
            av_bajar: format!("Descargar Audiveris ({} MB)", lector::AUDIVERIS.mb),
            licencias: format!("Se guardan dentro de la carpeta del programa (runtime/) y no se instalan en el sistema. {} {}", editor::LICENCIA, lector::LICENCIA),
        }
    }

    fn decir(&self, texto: &str, clase: i32) {
        { let mut e = tomar(&self.e); e.estado = texto.into(); e.clase = clase; }
        self.avisar();
    }

    pub fn elegir_instrumento(&self, i: usize) {
        if i < lector::INSTRUMENTOS.len() { tomar(&self.e).instrumento = i; }
        self.avisar();
    }

    // -- acciones -------------------------------------------------------------------------------------------------------------
    pub fn abrir(&self) {
        let Some(ruta) = self.sistema.elegir_archivo("Abrir partitura") else { return };
        self.abrir_de(&ruta);
    }

    pub fn abrir_de(&self, ruta: &Path) {
        self.salida.parar();
        {
            let mut e = tomar(&self.e);
            e.archivo = Some(ruta.to_path_buf());
            e.leida = None;
            e.wavs.clear();
            e.wav = None;
        }
        let _ = std::fs::remove_dir_all(carpeta());
        self.decir("Elige el instrumento y pulsa «Interpretar».", 0);
    }

    pub fn tocar(&self) {
        if self.ocupada() || !self.componentes() { return; }
        self.salida.parar();
        let (archivo, instrumento, ya, leida) = {
            let mut e = tomar(&self.e);
            let Some(archivo) = e.archivo.clone() else { return };
            let nombre = lector::INSTRUMENTOS[e.instrumento].0.to_string();
            if e.leida.as_ref().is_some_and(|l| !l.is_file()) { e.leida = None; e.wavs.clear(); } // se vaciaron los temporales: se vuelve a leer
            let ya = e.wavs.get(&nombre).filter(|w| w.is_file()).cloned();
            (archivo, nombre, ya, e.leida.clone())
        };
        if let Some(wav) = ya { return self.sonar(&wav, &instrumento); } // ya preparado: suena al momento
        let cancelar = Arc::new(AtomicBool::new(false));
        tomar(&self.e).cancelar = Some(cancelar.clone());
        self.decir("Preparando el sonido…", 0);
        let (c1, c2, k1, k2, a2, i2) = (self.clone(), self.clone(), cancelar.clone(), cancelar.clone(), archivo.clone(), instrumento.clone());
        let lectura = self.lectura.clone();
        let vigente = move |c: &ControlLector, k: &Arc<AtomicBool>| tomar(&c.e).cancelar.as_ref().is_some_and(|x| Arc::ptr_eq(x, k));
        en_hilo(move || {
            let xml = match leida {
                Some(x) => x,
                None => lectura.a_musicxml(&archivo, &carpeta().join("leida"), &k1, &mut |t| if vigente(&c1, &k1) { c1.decir(t, 0) })?,
            };
            if vigente(&c1, &k1) { c1.decir("Dando sonido a la partitura…", 0); }
            let destino = carpeta().join(lector::INSTRUMENTOS.iter().find(|i| i.0 == instrumento).map_or("", |i| i.1));
            std::fs::create_dir_all(&destino)?;
            let wav = lectura.sonar(&xml, &instrumento, &destino, &k1)?;
            Ok::<_, Error>((xml, wav))
        }, move |r| {
            if !vigente(&c2, &k2) { return; } // se abrió otra partitura o se canceló: el resultado ya no vale
            tomar(&c2.e).cancelar = None;
            match r {
                Ok(Ok((xml, wav))) => {
                    if tomar(&c2.e).archivo.as_ref() == Some(&a2) {
                        { let mut e = tomar(&c2.e); e.leida = Some(xml); e.wavs.insert(i2.clone(), wav.clone()); }
                        c2.sonar(&wav, &i2);
                    } else { c2.avisar(); }
                }
                Ok(Err(Error::Cancelado)) => c2.decir("Cancelado.", 0),
                Ok(Err(e)) => { c2.decir("No se pudo interpretar la partitura.", 2); c2.modal.error("No se pudo interpretar", &e.to_string()); }
                Err(e) => { c2.decir("No se pudo interpretar la partitura.", 2); c2.modal.error("No se pudo interpretar", &e); }
            }
        });
    }

    fn sonar(&self, wav: &Path, instrumento: &str) {
        tomar(&self.e).wav = Some(wav.to_path_buf());
        self.avisar();
        match self.salida.archivo(wav, 0.0) {
            Ok(s) => {
                let nombre = tomar(&self.e).archivo.as_ref().and_then(|a| a.file_name()).unwrap_or_default().to_string_lossy().to_string();
                self.decir(&format!("Sonando «{nombre}» con {} ({}:{:02}).", instrumento.to_lowercase(), (s / 60.0) as i64, (s % 60.0) as i64), 0);
            }
            Err(e) => {
                self.decir("Preparado, pero no se puede reproducir.", 2);
                self.modal.error("No se puede reproducir", &format!("{e}\n\nPuedes guardar el audio y escucharlo con otro programa."));
            }
        }
    }

    pub fn parar(&self) {
        self.salida.parar();
        self.decir("Parado.", 0);
    }

    pub fn guardar(&self) {
        let (wav, archivo, i) = { let e = tomar(&self.e); (e.wav.clone(), e.archivo.clone(), e.instrumento) };
        let (Some(wav), Some(archivo)) = (wav, archivo) else { return };
        let sugerido = format!("{} ({}).wav", archivo.file_stem().unwrap_or_default().to_string_lossy(), lector::INSTRUMENTOS[i].0.to_lowercase());
        let Some(ruta) = self.sistema.guardar_archivo("Guardar audio", &sugerido, std::env::var_os("HOME").map(PathBuf::from).as_deref()) else { return };
        let destino = ruta.with_extension("wav");
        let c = self.clone();
        si_externo(&self.modal, &destino.clone(), move || match std::fs::copy(&wav, &destino) {
            Ok(_) => c.decir(&format!("Audio guardado en {}", destino.display()), 0),
            Err(e) => c.modal.error("No se pudo guardar", &format!("{e}\n\nElige otra carpeta o libera espacio.")),
        });
    }

    pub fn cancelar(&self) {
        let k = tomar(&self.e).cancelar.clone();
        if let Some(k) = k {
            k.store(true, Ordering::SeqCst);
            self.decir("Cancelando…", 0);
        }
    }

    /// Al cerrar el programa: corta la conversión en curso (su resultado ya no se usa) y el sonido.
    pub fn cerrar(&self) {
        if let Some(k) = tomar(&self.e).cancelar.take() { k.store(true, Ordering::SeqCst); }
        self.salida.parar();
    }

    // -- componentes ----------------------------------------------------------------------------------------------------------
    /// True si está lo necesario para este archivo; si no, ofrece descargarlo.
    fn componentes(&self) -> bool {
        if self.lectura.musescore().is_none() {
            self.bajar_musescore();
            return false;
        }
        let imagen = tomar(&self.e).archivo.as_ref().is_some_and(|a| lector::es_imagen(a));
        if imagen && !self.lectura.audiveris() {
            self.bajar_audiveris();
            return false;
        }
        true
    }

    pub fn bajar_musescore(&self) {
        let c = self.clone();
        self.modal.descargar("Descargar MuseScore portable",
            &format!("El lector usa MuseScore Studio {} para convertir la partitura y darle sonido con instrumentos reales.\n\n• Descarga: {} MB (≈ {} MB descomprimido)\n• Se guarda en: {}\n\
• No se instala en el sistema ni pide contraseña.\n\n{}", editor::VERSION, editor::PORTABLE.mb, editor::PORTABLE.mb * 3, editor::carpeta().display(), editor::LICENCIA),
            Arc::new(|p, c| editor::instalar_portable(Some(&mut |h, t| p(if t > 0 { h as f64 / t as f64 } else { 0.0 })), Some(c))),
            move |_| c.avisar());
    }

    pub fn bajar_audiveris(&self) {
        let c = self.clone();
        self.modal.descargar("Descargar Audiveris",
            &format!("Audiveris {} reconoce las partituras impresas en PDF o en imagen y las convierte en notas.\n\n• Descarga: {} MB (≈ 190 MB descomprimido; trae su propio Java)\n• Se guarda en: {}\n\
• No se instala en el sistema ni pide contraseña.\n\n{}", lector::VERSION, lector::AUDIVERIS.mb, lector::carpeta().display(), lector::LICENCIA),
            Arc::new(|p, c| lector::instalar(Some(&mut |h, t| p(if t > 0 { h as f64 / t as f64 } else { 0.0 })), Some(c))),
            move |_| c.avisar());
    }
}
