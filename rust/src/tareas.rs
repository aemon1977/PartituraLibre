//! Procesos hijo de análisis (tareas.py + workers/__init__.py). Protocolo con la interfaz Python, sin cambios:
//! un objeto JSON por línea en la salida estándar del hijo (`{"t": "progreso", ...}`); órdenes del padre al hijo,
//! una por línea JSON en su entrada; el aviso de parada es el archivo `temp/parar-<pid>`.
use std::collections::HashMap;
use std::io::{self, BufRead, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde_json::{Map, Value};

use crate::rutas;

// ---- lado del proceso hijo (workers/__init__.py) -----------------------------------------------------------------

/// Escribe `{"t": t, ...datos}` y una línea nueva. Lo que no sea protocolo debe ir a stderr (`eprintln!`), nunca a stdout.
pub fn emitir_en(w: &mut impl Write, t: &str, datos: Map<String, Value>) -> io::Result<()> {
    let mut m = Map::new();
    m.insert("t".into(), Value::String(t.into()));
    m.extend(datos);
    writeln!(w, "{}", Value::Object(m))?;
    w.flush()
}

pub fn emitir(t: &str, datos: Map<String, Value>) -> io::Result<()> {
    emitir_en(&mut io::stdout().lock(), t, datos)
}

/// Archivo con el que la interfaz pide a un motor que pare (lo crea `Tarea::parar`).
pub fn aviso_de_parar(pid: Option<u32>) -> PathBuf {
    rutas::temp().join(format!("parar-{}", pid.unwrap_or_else(std::process::id)))
}

pub fn parada_pedida(pid: Option<u32>) -> bool {
    aviso_de_parar(pid).exists()
}

/// ¿Sigue en marcha ese proceso? Para que un hijo no siga trabajando si su padre ya no está: en Linux compara
/// con el padre actual (si el padre muere, el hijo pasa a otro y deja de coincidir), igual que `os.getppid() == pid`.
pub fn vivo(pid: u32) -> bool {
    #[cfg(windows)]
    {
        use windows_sys::Win32::Foundation::{CloseHandle, WAIT_TIMEOUT};
        use windows_sys::Win32::System::Threading::{OpenProcess, WaitForSingleObject};
        // Windows: no se puede probar en este entorno (solo Linux). SYNCHRONIZE = 0x00100000.
        unsafe {
            let h = OpenProcess(0x0010_0000, 0, pid);
            if h.is_null() {
                return false;
            }
            let r = WaitForSingleObject(h, 0) == WAIT_TIMEOUT;
            CloseHandle(h);
            r
        }
    }
    #[cfg(not(windows))]
    {
        std::os::unix::process::parent_id() == pid
    }
}

/// Publica un resultado terminado; hasta entonces solo existe el .parcial.
pub fn reemplazar(parcial: &Path, final_: &Path) -> io::Result<()> {
    std::fs::rename(parcial, final_)
}

/// Borra resultados a medio escribir para que nunca parezcan terminados.
pub fn limpiar_parciales(carpeta: &Path) {
    for e in std::fs::read_dir(carpeta).into_iter().flatten().flatten() {
        if e.path().extension().is_some_and(|x| x == "parcial") {
            let _ = std::fs::remove_file(e.path());
        }
    }
}

// ---- lado de la interfaz (tareas.Tarea) ----------------------------------------------------------------------------

static VIVAS: Mutex<Vec<Tarea>> = Mutex::new(Vec::new());

type AlEvento = Box<dyn Fn(Value) + Send + Sync>;
type AlTerminar = Box<dyn FnOnce(i32, bool) + Send>;

/// Proceso hijo. `al_evento(json)` y `al_terminar(codigo, cancelada)` se llaman desde un hilo auxiliar.
#[derive(Clone)]
pub struct Tarea {
    hijo: Arc<Mutex<Child>>,
    stdin: Arc<Mutex<Option<ChildStdin>>>,
    cancelada: Arc<AtomicBool>,
    pub pid: u32,
}

fn codigo_de(s: std::process::ExitStatus) -> i32 {
    #[cfg(unix)]
    {
        use std::os::unix::process::ExitStatusExt;
        if let Some(sig) = s.signal() {
            return -sig; // como Popen.returncode en Python
        }
    }
    s.code().unwrap_or(-1)
}

impl Tarea {
    /// Lanza `programa args…` con `env` (si es None, el del proceso actual) y la carpeta del programa como cwd.
    pub fn lanzar(programa: &Path, args: &[String], env: Option<&HashMap<String, String>>, al_evento: Option<AlEvento>,
                  al_terminar: Option<AlTerminar>) -> io::Result<Tarea> {
        std::fs::create_dir_all(rutas::logs())?;
        let log = rutas::logs().join("motores.log");
        if std::fs::metadata(&log).is_ok_and(|m| m.len() > 2_000_000) {
            let _ = std::fs::remove_file(&log);
        }
        let log = std::fs::OpenOptions::new().create(true).append(true).open(log)?;
        let mut c = Command::new(programa);
        c.args(args).current_dir(rutas::raiz()).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(log);
        if let Some(e) = env {
            c.env_clear().envs(e);
        }
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            c.creation_flags(0x0800_0000 | 0x0000_4000); // CREATE_NO_WINDOW | BELOW_NORMAL_PRIORITY_CLASS (sin probar: solo Linux aquí)
        }
        let mut hijo = c.spawn()?;
        let pid = hijo.id();
        #[cfg(unix)]
        unsafe {
            libc::setpriority(libc::PRIO_PROCESS, pid as _, 10); // los análisis ceden el procesador a la ventana
        }
        let salida = hijo.stdout.take().expect("stdout con tubería");
        let t = Tarea { stdin: Arc::new(Mutex::new(hijo.stdin.take())), hijo: Arc::new(Mutex::new(hijo)),
                        cancelada: Arc::new(AtomicBool::new(false)), pid };
        VIVAS.lock().unwrap().push(t.clone());
        let t2 = t.clone();
        std::thread::spawn(move || t2.leer(salida, al_evento, al_terminar));
        Ok(t)
    }

    /// Lanza `python -s -m modulo args…` con el Python portable y el entorno de `rutas::entorno(conjunto)`.
    pub fn python(modulo: &str, args: &[String], conjunto: &str, al_evento: Option<AlEvento>, al_terminar: Option<AlTerminar>)
        -> io::Result<Tarea> {
        let py = rutas::python_portable().ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "no hay Python portable en runtime/python"))?;
        let mut a: Vec<String> = ["-s", "-m", modulo].map(String::from).to_vec();
        a.extend_from_slice(args);
        Self::lanzar(&py, &a, Some(&rutas::entorno(conjunto, true)), al_evento, al_terminar)
    }

    fn leer(&self, salida: std::process::ChildStdout, al_evento: Option<AlEvento>, al_terminar: Option<AlTerminar>) {
        let mut lector = io::BufReader::new(salida);
        let mut linea = Vec::new();
        while lector.read_until(b'\n', &mut linea).unwrap_or(0) > 0 {
            if let (Ok(ev), Some(f), false) = (serde_json::from_str::<Value>(&String::from_utf8_lossy(&linea)), &al_evento,
                                               self.cancelada.load(Ordering::SeqCst)) {
                f(ev);
            }
            linea.clear();
        }
        let codigo = loop {
            if let Ok(Some(s)) = self.hijo.lock().unwrap().try_wait() {
                break codigo_de(s);
            }
            std::thread::sleep(Duration::from_millis(10));
        };
        *self.stdin.lock().unwrap() = None;
        VIVAS.lock().unwrap().retain(|t| t.pid != self.pid);
        let _ = std::fs::remove_file(aviso_de_parar(Some(self.pid)));
        if let Some(f) = al_terminar {
            f(codigo, self.cancelada.load(Ordering::SeqCst));
        }
    }

    /// Orden al hijo: una línea JSON por su entrada. False si ya no hay a quién enviarla.
    pub fn enviar(&self, orden: &Value) -> bool {
        match self.stdin.lock().unwrap().as_mut() {
            Some(w) => writeln!(w, "{orden}").and_then(|()| w.flush()).is_ok(),
            None => false,
        }
    }

    fn avisar_parada(&self) {
        let _ = std::fs::create_dir_all(rutas::temp());
        let _ = std::fs::File::create(aviso_de_parar(Some(self.pid)));
    }

    /// Pide al motor que termine ya con lo que lleve hecho. False si ya no está.
    pub fn parar(&self) -> bool {
        if !self.viva() {
            return false;
        }
        self.avisar_parada();
        true
    }

    pub fn viva(&self) -> bool {
        matches!(self.hijo.lock().unwrap().try_wait(), Ok(None))
    }

    pub fn cancelada(&self) -> bool {
        self.cancelada.load(Ordering::SeqCst)
    }

    /// Cancela: avisa por archivo (también a los procesos que haya lanzado el hijo), termina el proceso y, si
    /// a los 3 s no ha salido, lo mata.
    pub fn cancelar(&self) {
        self.cancelada.store(true, Ordering::SeqCst);
        if !self.viva() {
            return;
        }
        self.avisar_parada();
        #[cfg(unix)]
        unsafe {
            libc::kill(self.pid as _, libc::SIGTERM);
        }
        #[cfg(not(unix))]
        let _ = self.hijo.lock().unwrap().kill();
        let limite = Instant::now() + Duration::from_secs(3);
        while self.viva() && Instant::now() < limite {
            std::thread::sleep(Duration::from_millis(10));
        }
        if self.viva() {
            let _ = self.hijo.lock().unwrap().kill();
        }
    }
}

pub fn cancelar_todas() {
    let todas: Vec<Tarea> = VIVAS.lock().unwrap().clone();
    for t in todas {
        t.cancelar();
    }
}
