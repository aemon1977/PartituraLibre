# Partitura Libre en Rust

Partitura Libre está hecho en Rust con interfaz Slint (desde la 2.0; las 1.x eran Python y su código queda en el historial de git, etiqueta `v1.10.1`).
Estado, decisiones y diferencias con la versión Python: `PROGRESO.md`.

- Compilar y abrir: `cargo build --release && ./probar-rust.sh`
- Paquete portable de Linux: `./empaquetar.sh` → `dist/PartituraLibre-<versión>-linux-x64.tar.gz`
- Paquetes de Windows y Linux: los hace GitHub Actions (`.github/workflows/paquetes-rust.yml`) y los sube al publicar una versión. Llevan el puente (`puente/`) para que las 1.x en Python se actualicen solas.
- Las pruebas comparan con las salidas de la versión Python (`referencia/`), que no se suben al repositorio.
