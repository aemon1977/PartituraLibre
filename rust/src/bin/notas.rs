//! Worker de notas (workers/notas.py): ver `partitura_libre::worker_notas`.
fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    std::process::exit(partitura_libre::worker_notas::principal(&args));
}
