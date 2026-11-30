"""Pulsos y primeros tiempos de compás de una canción con Beat This! (Foscarin, Schlüter y Widmer, ISMIR 2024; código
y modelo con licencia MIT). Es el modelo pequeño, «small0», convertido a ONNX e incluido en recursos/: funciona sin
conexión, en CPU y sin PyTorch. La preparación del audio reproduce la suya (torchaudio) con librosa."""
from pathlib import Path

MODELO = Path(__file__).parent / "recursos" / "beat-this-small0.onnx"
SR, SALTO, POR_S = 22050, 441, 50     # 50 cuadros por segundo
TROZO, BORDE = 1500, 6                # cuadros que ve el modelo de una vez y los que se descartan en cada extremo


def espectro(y):
    """Espectrograma mel logarítmico (cuadros × 128) como el que se usó para entrenar el modelo."""
    import librosa
    import numpy as np
    s = np.abs(librosa.stft(y, n_fft=1024, hop_length=SALTO, window="hann", center=True, pad_mode="reflect")) / 1024 ** 0.5
    mel = librosa.filters.mel(sr=SR, n_fft=1024, n_mels=128, fmin=30, fmax=11000, htk=False, norm=None)
    return np.log1p(1000 * (mel @ s)).T.astype("float32")


def detectar(audio):
    """(segundos de cada pulso, segundos de cada primer tiempo de compás)"""
    import librosa
    import numpy as np
    import onnxruntime
    y, _ = librosa.load(audio, sr=SR, mono=True, res_type="soxr_hq")
    if len(y) < SR:
        return [], []
    x = espectro(y)
    sesion = onnxruntime.InferenceSession(str(MODELO), providers=["CPUExecutionProvider"])
    inicios = list(range(-BORDE, len(x) - BORDE, TROZO - 2 * BORDE))
    if len(x) > TROZO - 2 * BORDE:
        inicios[-1] = len(x) - (TROZO - BORDE)        # el último acaba con la canción: nunca es demasiado corto
    salida = np.full((2, len(x)), -1000.0)
    for a in reversed(inicios):                       # del último al primero: donde se solapan vale el anterior
        trozo = x[max(a, 0):a + TROZO]
        trozo = np.pad(trozo, ((max(0, -a), max(0, min(BORDE, a + TROZO - len(x)))), (0, 0)))
        previsto = np.concatenate(sesion.run(None, {"espectro": trozo[None]}))[:, BORDE:-BORDE]
        salida[:, a + BORDE:a + BORDE + previsto.shape[1]] = previsto
    pulsos, primeros = (_picos(s) for s in salida)
    if len(pulsos):   # cada primer tiempo es también un pulso
        primeros = np.unique([pulsos[np.argmin(np.abs(pulsos - t))] for t in primeros])
    return [float(t) for t in pulsos], [float(t) for t in primeros]


def _picos(s):
    """Segundos de los máximos (en ±70 ms) con más de un 50 % de probabilidad; los contiguos cuentan como uno."""
    import numpy as np
    alrededor = np.lib.stride_tricks.sliding_window_view(np.pad(s, 3, constant_values=-np.inf), 7).max(axis=1)
    grupos = []
    for k in np.nonzero((s == alrededor) & (s > 0))[0]:
        if grupos and k - grupos[-1][-1] <= 1:
            grupos[-1].append(k)
        else:
            grupos.append([k])
    return np.array([sum(g) / len(g) / POR_S for g in grupos])
