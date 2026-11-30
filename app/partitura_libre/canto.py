"""Notas de una voz aislada con GAME (Generative Adaptive MIDI Extractor, de OpenVPI), hecho para voz cantada. Es
opcional: se descarga de su página oficial al pedirlo, porque la licencia de sus modelos (CC BY-NC-SA 4.0) no permite
el uso comercial y el programa no los lleva dentro. Sin él se usa Basic Pitch. El código de aquí es propio y sigue la
descripción de sus modelos ONNX (ONNX.md); corre con el ONNX Runtime del conjunto «partituras»."""
import os
import shutil
import zipfile

from . import descargas, rutas

CARPETA = rutas.MODELOS / "canto"
URL = "https://github.com/openvpi/GAME/releases/download/v1.0.3/GAME-1.0.3-small-onnx.zip"
SHA256 = "00ba0c64115b6b874d9ea4afd3e6cf822abda2a04e52569233b0a044fd40e4e8"
MB = 44
PIEZAS = ("encoder", "segmenter", "estimator", "dur2bd", "bd2dur")
LICENCIA = ("GAME 1.0 (modelo «small»), de OpenVPI, github.com/openvpi/GAME. El código es MIT, pero el modelo tiene licencia "
            "Creative Commons BY-NC-SA 4.0 (creativecommons.org/licenses/by-nc-sa/4.0): hay que citar a sus autores, NO se "
            "permite el uso comercial y las versiones modificadas del modelo deben compartirse con esa misma licencia.")
DETALLE = (f"Detecta las notas de una voz cantada con más precisión que Basic Pitch. Funciona en tu equipo, sin internet.\n\n"
           f"• Descarga: {MB} MB, de la página oficial de sus autores\n• Se guarda en: {CARPETA}\n\n"
           f"SOLO PARA USO NO COMERCIAL. {LICENCIA}\n\nSi lo descargas, aceptas esas condiciones. "
           "Si no, el programa sigue usando Basic Pitch.")

SR = 44100
CUADRO_S, SILENCIO, MIN_SILENCIO_S, ALREDEDOR_S = 0.02, 0.01, 0.2, 0.1   # silencio: −40 dB durante 0,2 s o más
MIN_TRAMO_S, MAX_TRAMO_S, JUNTAR_S = 1.0, 30.0, 2.0
PASOS, UMBRAL, RADIO = 8, 0.2, 2   # los que recomiendan sus autores
SEMILLA = 0   # el modelo que separa las notas parte de ruido al azar: sin fijarla, cada vez saldrían otras
HILOS = 4   # medido en un equipo de 24 núcleos ocupado: con 23 tardaba casi el triple


def instalado():
    return all((CARPETA / f"{p}.onnx").is_file() for p in PIEZAS)


def descargar(progreso=None, cancelar=None):
    paquete, nueva = rutas.MODELOS / "canto.zip", rutas.MODELOS / "canto.nueva"
    try:
        descargas.descargar(URL, paquete, progreso, cancelar, SHA256)
        extraer(paquete, nueva)
        borrar()
        os.replace(nueva, CARPETA)
    finally:
        paquete.unlink(missing_ok=True)
        shutil.rmtree(nueva, ignore_errors=True)


def extraer(paquete, carpeta):
    """Solo los archivos que hacen falta, por su nombre (nunca por la ruta que traiga el .zip), y la licencia."""
    shutil.rmtree(carpeta, ignore_errors=True)
    carpeta.mkdir(parents=True)
    with zipfile.ZipFile(paquete) as z:
        dentro = {n.rsplit("/", 1)[-1]: n for n in z.namelist()}
        for pieza in PIEZAS:
            if f"{pieza}.onnx" not in dentro:
                raise OSError(f"Al paquete de GAME le falta {pieza}.onnx.")
            with z.open(dentro[f"{pieza}.onnx"]) as origen, open(carpeta / f"{pieza}.onnx", "wb") as destino:
                shutil.copyfileobj(origen, destino)
    (carpeta / "LICENCIA.txt").write_text(LICENCIA + "\n", encoding="utf-8")


def borrar():
    shutil.rmtree(CARPETA, ignore_errors=True)


def tramos(fuerza):
    """Trozos con voz, [(desde, hasta), …] en cuadros de CUADRO_S, a partir de la fuerza (RMS) de cada cuadro: se
    corta en los silencios y, si alguien canta más de MAX_TRAMO_S seguidos, por donde suena menos."""
    en = lambda s: int(round(s / CUADRO_S))
    salida, desde, ultimo = [], None, None
    for k, f in enumerate([*fuerza, *[0.0] * en(MIN_SILENCIO_S)]):
        if f >= SILENCIO:
            desde, ultimo = k if desde is None else desde, k
        elif desde is not None and k - ultimo >= en(MIN_SILENCIO_S):
            salida.append([desde, ultimo + 1])
            desde = None
    juntos = []
    for a, b in salida:   # una sílaba suelta necesita contexto: va con lo de al lado
        previo = juntos[-1] if juntos else None
        if previo and a - previo[1] <= en(JUNTAR_S) and min(previo[1] - previo[0], b - a) < en(MIN_TRAMO_S) \
                and b - previo[0] <= en(MAX_TRAMO_S):
            previo[1] = b
        else:
            juntos.append([a, b])
    partidos = []
    for a, b in juntos:
        while b - a > en(MAX_TRAMO_S):
            zona = range(a + en(MAX_TRAMO_S) * 2 // 3, a + en(MAX_TRAMO_S))
            corte = min(zona, key=lambda k: fuerza[k])
            partidos.append((a, corte))
            a = corte
        partidos.append((a, b))
    final, margen = [], en(ALREDEDOR_S)   # un poco de silencio alrededor, sin pisar el tramo de al lado
    for k, (a, b) in enumerate(partidos):
        antes = partidos[k - 1][1] if k else 0
        despues = partidos[k + 1][0] if k + 1 < len(partidos) else len(fuerza)
        final.append((max(a - margen, min(a, (antes + a + 1) // 2)), min(b + margen, max(b, (b + despues) // 2))))
    return final


def detectar(audio, progreso=None, parar=lambda: False, limite=None):
    """(notas [[inicio, fin, tono, intensidad], …], segundo hasta el que se analizó). Lee el audio por trozos."""
    import librosa
    import numpy as np
    import soundfile as sf
    from . import equipo
    with sf.SoundFile(audio) as f:
        sr, total = f.samplerate, f.frames
        cuadro = int(round(sr * CUADRO_S))
        fuerza = [float(np.sqrt(np.mean(b.mean(axis=1) ** 2))) for b in f.blocks(blocksize=cuadro, dtype="float32", always_2d=True)]
        equipo.onnxruntime().set_seed(SEMILLA)   # antes de abrir los modelos
        sesion = {p: equipo.sesion_onnx(CARPETA / f"{p}.onnx", HILOS) for p in PIEZAS}
        usar = lambda p, **e: sesion[p].run(None, e)
        umbral, notas = np.array(UMBRAL, np.float32), []
        final = total / sr if limite is None else min(limite, total / sr)
        for a, b in tramos(fuerza):
            inicio = a * cuadro / sr
            if parar() or inicio >= final:
                final = min(final, inicio)
                break
            f.seek(a * cuadro)
            x = f.read((b - a) * cuadro, dtype="float32", always_2d=True).mean(axis=1)
            y = x if sr == SR else librosa.resample(x, orig_sr=sr, target_sr=SR, res_type="soxr_hq").astype("float32")
            dura = np.array([len(y) / SR], np.float32)
            x_seg, x_est, mascara = usar("encoder", waveform=y[None], duration=dura)
            fijas, = usar("dur2bd", durations=dura[:, None], maskT=mascara)
            cortes = fijas
            for k in range(PASOS):
                cortes, = usar("segmenter", x_seg=x_seg, language=np.array([0], np.int64), known_boundaries=fijas,
                               prev_boundaries=cortes, t=np.array([k / PASOS], np.float32), maskT=mascara, threshold=umbral,
                               radius=np.array(RADIO, np.int64))
            duraciones, validas = usar("bd2dur", boundaries=cortes, maskT=mascara)
            suena, tonos = usar("estimator", x_est=x_est, boundaries=cortes, maskT=mascara, maskN=validas, threshold=umbral)
            t = inicio
            for d, hay, tono, valida in zip(duraciones[0], suena[0], tonos[0], validas[0]):
                if valida and hay:
                    trozo = x[int((t - inicio) * sr):int((t - inicio + d) * sr)]
                    intensidad = float(np.sqrt(np.mean(trozo ** 2))) if len(trozo) else 0.0
                    notas.append([round(t, 4), round(t + float(d), 4), max(0, min(127, int(round(float(tono))))), intensidad])
                t += float(d) if valida else 0.0
            if progreso:
                progreso(min(1.0, b * cuadro / max(total, 1)), b * cuadro / sr)
    fuerte = max((n[3] for n in notas), default=0.0) or 1.0
    return [[a, b, tono, round(0.3 + 0.6 * v / fuerte, 3)] for a, b, tono, v in notas if a < final], final
