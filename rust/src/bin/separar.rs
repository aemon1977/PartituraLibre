//! Aísla la voz de una canción en su propio proceso (workers/separar.py): ver `partitura_libre::separacion::proceso`.
fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    std::process::exit(partitura_libre::separacion::proceso(&args));
}
