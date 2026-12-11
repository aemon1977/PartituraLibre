# Partitura Libre en Rust

Migración completa de Partitura Libre (Python/PySide6) a Rust con interfaz Slint, sin Python.
Estado, decisiones y diferencias con la versión Python: `PROGRESO.md`.

- Compilar y abrir: `cargo build --release && ./probar-rust.sh`
- Paquete portable de Linux: `./empaquetar.sh` → `dist/PartituraLibre-<versión>-linux-x64.tar.gz`
- Paquete de Windows: lo hace GitHub Actions (`.github/workflows/windows-rust.yml`) en cada push a esta rama.
- Las pruebas comparan con las salidas de la versión Python (`referencia/`), que no se suben al repositorio.
