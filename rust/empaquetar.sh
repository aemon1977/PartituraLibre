#!/usr/bin/env bash
# Crea dist/PartituraLibre-<versión>-linux-x64.tar.gz: carpeta portable como la de Python
# (se descomprime y se abre con ./iniciar-linux.sh). Sin modelos: se descargan desde Ajustes.
# Antes de comprimir, prueba el paquete descomprimido en una carpeta nueva con «ñ» y espacio.
set -euo pipefail
cd "$(dirname "$0")"
V=$(grep -m1 '^version' Cargo.toml | cut -d'"' -f2)
cargo build --release --bins
rm -rf dist; D="dist/prueba ñ/PartituraLibre"; mkdir -p "$D"
cp target/release/{PartituraLibre,notas,voz,separar} "$D/"
cp -r recursos "$D/"
cp "$(ls ../LICENSE ../PartituraLibre-mejoras/LICENSE 2>/dev/null | head -1)" "$D/"
cat > "$D/iniciar-linux.sh" <<'EOF'
#!/bin/sh
# Partitura Libre (Rust) — lanzador portable para Linux x86_64. Sin instalar nada.
#   ./iniciar-linux.sh                abre la aplicación
#   ./iniciar-linux.sh --diagnostico  imprime el diagnóstico sin abrir la ventana
DIR=$(CDPATH='' cd -- "$(dirname -- "$0")" && pwd -P)
exec "$DIR/PartituraLibre" "$@"
EOF
chmod +x "$D/iniciar-linux.sh"
for c in models data config logs temp; do mkdir -p "$D/$c"; echo "Partitura Libre guarda aquí sus archivos. Se puede borrar junto con toda la carpeta." > "$D/$c/LEEME.txt"; done
# Prueba: arranca desde la carpeta nueva y da diagnóstico.
"$D/iniciar-linux.sh" --diagnostico | tee dist/diagnostico.txt
grep -q . dist/diagnostico.txt
rm -rf "$D"/logs/* "$D"/temp/* "$D"/config/*; for c in logs temp config; do echo "Partitura Libre guarda aquí sus archivos. Se puede borrar junto con toda la carpeta." > "$D/$c/LEEME.txt"; done
tar -czf "dist/PartituraLibre-$V-linux-x64.tar.gz" -C "dist/prueba ñ" PartituraLibre
rm -rf "dist/prueba ñ"
ls -la dist
