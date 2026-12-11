//! Proceso de voz a texto (workers/voz.py): ver `partitura_libre::voz`.
fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    std::process::exit(partitura_libre::voz::principal(&args));
}
