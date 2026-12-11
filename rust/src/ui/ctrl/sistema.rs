//! Lo que toca el sistema operativo (selectores de archivos, abrir carpetas y programas). Es un trait para que las
//! pruebas no abran nada en la pantalla del usuario.
use std::path::{Path, PathBuf};

pub trait Sistema: Send + Sync {
    fn elegir_carpeta(&self, titulo: &str, inicio: Option<&Path>) -> Option<PathBuf>;
    fn elegir_archivo(&self, titulo: &str) -> Option<PathBuf>;
    /// Abre un archivo, una carpeta o una dirección web con el programa predeterminado del sistema.
    fn abrir(&self, ruta: &str);
    /// Abre MuseScore (sin partitura).
    fn abrir_editor(&self);
    /// «Guardar como…»: la ruta elegida (por defecto no se ofrece: las pruebas no abren nada).
    fn guardar_archivo(&self, _titulo: &str, _nombre: &str, _carpeta: Option<&Path>) -> Option<PathBuf> { None }
}

/// El de verdad: rfd y el abridor del sistema operativo.
pub struct SistemaReal;

impl Sistema for SistemaReal {
    fn elegir_carpeta(&self, titulo: &str, inicio: Option<&Path>) -> Option<PathBuf> {
        super::super::dialogos::elegir_carpeta(titulo, inicio)
    }
    fn elegir_archivo(&self, titulo: &str) -> Option<PathBuf> {
        super::super::dialogos::abrir_archivo(titulo, None, &[])
    }
    fn abrir(&self, ruta: &str) {
        super::super::dialogos::abrir_en_sistema(ruta);
    }
    fn abrir_editor(&self) {
        let _ = crate::editor::abrir(None);
    }
    fn guardar_archivo(&self, titulo: &str, nombre: &str, carpeta: Option<&Path>) -> Option<PathBuf> {
        super::super::dialogos::guardar_archivo(titulo, nombre, carpeta, &[])
    }
}
