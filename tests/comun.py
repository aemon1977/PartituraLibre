"""Utilidades de las pruebas: carpeta de datos aislada y audio sintético de notas conocidas."""
import shutil
import tempfile
import unittest
from pathlib import Path

import numpy as np

from partitura_libre import config, rutas

ESCALA = [60, 62, 64, 65, 67, 69, 71, 72]  # Do mayor, Do4..Do5


def tono(midi, segundos, sr=44100):
    f = 440 * 2 ** ((midi - 69) / 12)
    t = np.arange(int(sr * segundos)) / sr
    env = np.minimum(1, t / 0.01) * np.minimum(1, (segundos - t) / 0.02)
    return 0.5 * env * (np.sin(2 * np.pi * f * t) + 0.4 * np.sin(4 * np.pi * f * t) + 0.2 * np.sin(6 * np.pi * f * t))


def escribir_wav(ruta, notas, sr=44100):
    """notas: [(midi, segundos)]. Devuelve la ruta."""
    import soundfile as sf
    sf.write(ruta, np.concatenate([tono(m, s, sr) for m, s in notas]).astype("float32"), sr, subtype="PCM_16")
    return ruta


def voz(midi, segundos, sr=44100):
    """Una «a» cantada: armónicos con las resonancias de la boca, vibrato y una consonante suave al empezar. GAME se
    entrenó solo con voces: con tonos puros a veces se deja alguna nota."""
    t = np.arange(int(sr * segundos)) / sr
    f = 440 * 2 ** ((midi - 69) / 12) * 2 ** (0.25 / 12 * np.sin(2 * np.pi * 5.5 * t) * np.minimum(1, t / 0.3))
    fase, media = 2 * np.pi * np.cumsum(f) / sr, f.mean()
    x = sum(np.sin(h * fase) * sum(g / (1 + ((h * media - c) / a) ** 2) for c, a, g in ((750, 90, 1), (1200, 110, 0.6), (2600, 160, 0.3)))
            / h ** 0.3 for h in range(1, int(5000 / media)))
    env = np.clip((t - 0.05) / 0.04, 0, 1) * np.clip((segundos - t) / 0.04, 0, 1)
    consonante = np.random.default_rng(midi).normal(size=len(t)) * np.exp(-((t - 0.03) / 0.015) ** 2) * 0.03
    return 0.4 * env * x / abs(x).max() + consonante


def escribir_voz(ruta, notas, sr=44100):
    """Como `escribir_wav`, pero cantado."""
    import soundfile as sf
    sf.write(ruta, np.concatenate([voz(m, s, sr) for m, s in notas]).astype("float32"), sr, subtype="PCM_16")
    return ruta


class Aislada(unittest.TestCase):
    """Cada prueba trabaja en una carpeta temporal con espacios y tildes, dentro de temp/ del programa."""

    def setUp(self):
        rutas.TEMP.mkdir(exist_ok=True)
        self.dir = Path(tempfile.mkdtemp(prefix="prueba ñandú ", dir=rutas.TEMP))
        self._orig = (rutas.PROYECTOS, config.ARCHIVO)
        rutas.PROYECTOS, config.ARCHIVO = self.dir / "proyectos", self.dir / "ajustes.json"
        rutas.PROYECTOS.mkdir()

    def tearDown(self):
        rutas.PROYECTOS, config.ARCHIVO = self._orig
        shutil.rmtree(self.dir, ignore_errors=True)
