//! Cómo es el equipo: núcleos y memoria (equipo.py), para repartir el procesador sin trabar la ventana en
//! ordenadores modestos, y la configuración común de las sesiones de ONNX Runtime.
use ort::environment::Environment;
use ort::session::Session;
use ort::session::builder::GraphOptimizationLevel;

/// Hilos de procesador que puede usar el programa (los que el sistema le deja, no los del equipo entero).
pub fn nucleos() -> usize {
    std::thread::available_parallelism().map(|n| n.get()).unwrap_or(2)
}

/// Memoria total en GB (0 si no se puede saber).
pub fn memoria_gb() -> f64 {
    #[cfg(windows)]
    {
        use windows_sys::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};
        // Windows: no se puede probar en este entorno (solo Linux).
        let mut e: MEMORYSTATUSEX = unsafe { std::mem::zeroed() };
        e.dwLength = std::mem::size_of::<MEMORYSTATUSEX>() as u32;
        return if unsafe { GlobalMemoryStatusEx(&mut e) } != 0 { e.ullTotalPhys as f64 / (1u64 << 30) as f64 } else { 0.0 };
    }
    #[cfg(not(windows))]
    {
        std::fs::read_to_string("/proc/meminfo").ok()
            .and_then(|t| t.lines().find(|l| l.starts_with("MemTotal")).and_then(|l| l.split_whitespace().nth(1)?.parse::<f64>().ok()))
            .map_or(0.0, |kb| kb / (1u64 << 20) as f64)
    }
}

/// Equipo de pocos recursos: 4 hilos o menos, o menos de 12 GB de memoria.
pub fn modesto(n: Option<usize>, gb: Option<f64>) -> bool {
    let n = n.unwrap_or_else(nucleos);
    let gb = gb.unwrap_or_else(memoria_gb);
    n <= 4 || (0.0 < gb && gb < 12.0)
}

/// Hilos para los análisis: todos menos uno, que queda para la ventana, el sonido y el sistema. En un equipo de
/// 4 hilos son 3 (con la mitad, 2, el Blackview tardaba unos 25 minutos por canción).
pub fn hilos_de_calculo() -> usize { nucleos().saturating_sub(1).max(1) }

/// Entorno de ONNX Runtime compartido por todas las sesiones.
pub fn entorno_ort() -> ort::Result<&'static Environment> {
    static E: std::sync::OnceLock<Environment> = std::sync::OnceLock::new();
    if let Some(e) = E.get() {
        return Ok(e);
    }
    Ok(E.get_or_init(|| ort::init().build().expect("no se pudo iniciar ONNX Runtime")))
}

/// Sesión de ONNX Runtime con la misma configuración que `equipo.sesion_onnx`: hilos de `hilos_de_calculo` (como
/// mucho `hilos`), un hilo entre operadores, sin arena de memoria ni patrón de memoria (1,4 GB en vez de 2,9 GB para
/// el separador) y optimización básica (nivel 1), solo CPU.
pub fn sesion_onnx(ruta: &std::path::Path, hilos: Option<usize>) -> Result<Session, Box<dyn std::error::Error + Send + Sync>> {
    use ort::ep;
    let intra = hilos.unwrap_or_else(hilos_de_calculo).min(hilos_de_calculo());
    let mut b = Session::builder(entorno_ort()?)?;
    b = b.with_intra_threads(intra).map_err(|e| e.to_string())?;
    b = b.with_inter_threads(1).map_err(|e| e.to_string())?;
    b = b.with_memory_pattern(false).map_err(|e| e.to_string())?;
    b = b.with_optimization_level(GraphOptimizationLevel::Level1).map_err(|e| e.to_string())?;
    b = b.with_execution_providers([ep::CPU::default().with_arena_allocator(false).build()]).map_err(|e| e.to_string())?;
    Ok(b.commit_from_file(ruta)?)
}

/// Ruta de un archivo de la carpeta `recursos/`: junto al ejecutable si está allí; si no, la del código fuente.
pub fn recurso(nombre: &str) -> std::path::PathBuf {
    let junto = std::env::current_exe().ok().and_then(|e| Some(e.parent()?.join("recursos").join(nombre)));
    junto.filter(|r| r.exists()).unwrap_or_else(|| std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("recursos").join(nombre))
}
