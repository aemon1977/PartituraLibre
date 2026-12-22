"""Puente de la versión Python (1.x) a la versión Rust (2.x), en Windows y en Linux. Solo stdlib.

Va en los paquetes como app/partitura_libre/lanzar.py, junto a un __init__.py con la versión. El
actualizador de la 1.x acepta ese app/, lo pone en lugar del suyo, renueva su lanzador (PartituraLibre.exe
o iniciar-linux.sh, que ya son los de Rust) y después ejecuta `python -m partitura_libre.lanzar`: es decir,
esto. Aquí se colocan en la carpeta del programa los archivos de la versión Rust que vienen en app/rust/ y
se abre la versión Rust.

Importarlo no hace nada (el lanzador viejo lo importa para comprobar que la versión nueva arranca), y se
puede ejecutar todas las veces que haga falta: iniciar-windows.bat pasa por aquí cada vez (y solo abre Rust).
"""
import os
import shutil
import subprocess
import sys
from pathlib import Path

RAIZ = Path(__file__).resolve().parents[2]
RUST = RAIZ / "app" / "rust"
WINDOWS = sys.platform == "win32"
PROGRAMA = RAIZ / ("PartituraLibre.exe" if WINDOWS else "PartituraLibre")
SOLO_PYTHON = ("--reparar", "--si")   # opciones del lanzador viejo que la versión Rust no tiene
# glibc de Ubuntu 24.04, donde se compila (ONNX Runtime precompilado no enlaza con menos; la prueba de GitHub lo vigila)
GLIBC_MINIMA = (2, 39)


def glibc_suficiente():
    if WINDOWS:
        return True
    try:
        v = os.confstr("CS_GNU_LIBC_VERSION").split()[1]
        return tuple(int(x) for x in v.split(".")[:2]) >= GLIBC_MINIMA
    except (ValueError, OSError, IndexError, AttributeError):
        return False


# Linux demasiado antiguo: se falla al importar. El lanzador viejo lo importa como prueba y, si falla, restaura
# su app/ y sigue en Python. En Linux iniciar-linux.sh no viene fuera de app/rust: el suyo no se ha tocado.
if RUST.is_dir() and not glibc_suficiente():
    raise ImportError(f"La versión 2 necesita glibc {GLIBC_MINIMA[0]}.{GLIBC_MINIMA[1]} o posterior "
                      "(Debian 13, Ubuntu 24.04 o más nuevo). Se sigue con la versión anterior.")


def colocar(rust=RUST, raiz=RAIZ):
    """Copia app/rust/* en la carpeta del programa. No toca runtime/, models/, data/, config/ ni logs/."""
    for origen in rust.iterdir():
        destino = raiz / origen.name
        if origen.is_dir():
            shutil.copytree(origen, destino, dirs_exist_ok=True)
        elif not destino.is_file() or destino.read_bytes() != origen.read_bytes():
            if destino.exists():   # un .exe abierto (el lanzador viejo) no se puede sobrescribir, pero sí apartar
                apartado = destino.with_name(destino.name + ".viejo")
                try:
                    apartado.unlink(missing_ok=True)
                except PermissionError:
                    pass
                os.replace(destino, apartado)
            shutil.copy2(origen, destino)
            if not WINDOWS:
                destino.chmod(0o755)


def main(args):
    if RUST.is_dir():   # solo la primera vez: después, el actualizador de Rust renueva PartituraLibre.exe y no hay que pisarlo
        colocar()
        shutil.rmtree(RUST, ignore_errors=True)
    orden = [str(PROGRAMA), *(a for a in args if a not in SOLO_PYTHON)]
    if "--diagnostico" in args:
        # explícitos: un programa de ventana (el .exe de Rust) no hereda la salida si no se le pasa
        return subprocess.call(orden, cwd=RAIZ, stdout=sys.stdout, stderr=sys.stderr)
    if WINDOWS:   # DETACHED_PROCESS: sigue abierto al cerrarse Python
        subprocess.Popen(orden, cwd=RAIZ, creationflags=0x00000008)
    else:
        subprocess.Popen(orden, cwd=RAIZ, start_new_session=True)
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
