#!/usr/bin/env bash
# Abre la versión 100 % Rust (sin Python). Datos de prueba en ./prueba/data (no toca tus proyectos).
# Modelos y MuseScore/Audiveris: enlaces a los que ya tienes descargados.
cd "$(dirname "$0")"
R="$PWD/prueba"; P=/media/aemon77/dockerjuegos/Partituras
mkdir -p "$R/models" "$R/data"
ln -sfn "$P/PartituraLibre-rust/models/whisper" "$R/models/whisper"
ln -sfn "$P/PartituraLibre/models/separacion" "$R/models/separacion"
ln -sfn "$P/PartituraLibre-mejoras/models/canto" "$R/models/canto"
ln -sfn "$P/PartituraLibre-mejoras/runtime" "$R/runtime"
# Icono en el dock: el escritorio lo toma de un .desktop con el mismo app_id.
mkdir -p ~/.local/share/applications
cat > ~/.local/share/applications/partituralibre.desktop <<EOF
[Desktop Entry]
Type=Application
Name=Partitura Libre (Rust)
Exec=$PWD/probar-rust.sh
Icon=$PWD/recursos/icono.svg
StartupWMClass=partituralibre
Categories=AudioVideo;Audio;
EOF
PARTITURA_LIBRE_RAIZ="$R" exec ./target/release/PartituraLibre "$@"
