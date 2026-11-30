"""Audio -> notas (Basic Pitch, modelo ONNX) -> MIDI -> MusicXML.

Se ejecuta con el conjunto «partituras». Uso:
    python -m partitura_libre.workers.notas '{"cmd": "transcribir", "audio": ..., "carpeta": ..., "nombre": ...}'
    python -m partitura_libre.workers.notas '{"cmd": "regenerar", "notas": ..., "carpeta": ..., "nombre": ...}'
    python -m partitura_libre.workers.notas '{"cmd": "importar", "partitura": ..., "carpeta": ..., "nombre": ...}'
        convierte un MusicXML/MXL/MIDI existente en una partitura editable del proyecto
    python -m partitura_libre.workers.notas '{"cmd": "vivo"}'    borrador mientras se graba: recibe por la
        entrada estándar una línea JSON por segmento, {"audio": ..., "desfase": s}, y emite sus notas

Método para audios largos: el archivo se lee en trozos de TROZO_S segundos (nunca
entero en memoria). Cada trozo se analiza con MARGEN_S segundos de contexto por
delante y por detrás; solo cuentan las notas que empiezan dentro del trozo, con su
instante real, y una nota que sigue sonando en el trozo siguiente se alarga en vez
de partirse (ver partituras.integrar).
"""
import json
import os
import sys
from pathlib import Path

from .. import partituras, rutas
from . import emitir, parada_pedida, reemplazar

# En Windows, una inferencia de dos minutos puede tardar mucho y dejar la barra
# quieta demasiado tiempo. Los bloques cortos permiten informar del avance con
# más frecuencia; en Linux se mantiene el tamaño pensado para audio largo.
TROZO_S = 15 if rutas.WINDOWS else 120
# Detección afinada para una voz aislada: su registro (Do2–Do6, sin los armónicos de encima), notas
# más cortas (sílabas rápidas) y umbrales algo más bajos, porque una voz sola es más débil que una mezcla.
VOZ = {"minimum_frequency": 65, "maximum_frequency": 1050, "minimum_note_length": 70, "onset_threshold": 0.4, "frame_threshold": 0.25}
COLOR_NOMBRES = "#1D5FA8"
NOMBRES_ID = "nombres"   # marca en el MusicXML la línea de nombres de nota, para no confundirla con la letra
MARGEN_S = 2   # contexto que se analiza de más a cada lado de un trozo


def detectar(audio, trozo_s=TROZO_S, ajustes=None, limite=None, avance=(0.0, 0.9), que="Analizado"):
    """(notas, bpm, segundo analizado). Con `limite` o si llega «parar», se detiene ahí."""
    import numpy as np
    import soundfile as sf
    from .. import equipo
    equipo.onnxruntime()   # antes que Basic Pitch: el nuestro y no el de Windows; y si falla, el error real
    from basic_pitch import FilenameSuffix, build_icassp_2022_model_path
    from basic_pitch.inference import Model, predict

    modelo = Model(build_icassp_2022_model_path(FilenameSuffix.onnx))
    if modelo.model_type == Model.MODEL_TYPES.ONNX:   # sin todos los núcleos ni reserva de memoria (equipos modestos)
        from .. import equipo
        modelo.model = equipo.sesion_onnx(build_icassp_2022_model_path(FilenameSuffix.onnx))
    trozo = rutas.TEMP / f"trozo-{os.getpid()}.wav"
    notas, ultima, bpm = [], {}, None
    try:
        with sf.SoundFile(audio) as f:
            sr, total = f.samplerate, max(f.frames, 1)
            margen = int(min(MARGEN_S, trozo_s / 2) * sr)
            leer = lambda n: f.read(n, dtype="float32", always_2d=True).mean(axis=1)
            antes, nucleo, c0 = np.zeros(0, "float32"), leer(int(trozo_s * sr)), 0.0
            while len(nucleo) and not parada_pedida() and (limite is None or c0 < limite):
                despues = leer(margen)  # contexto posterior; es el principio del núcleo siguiente
                if bpm is None:
                    bpm = estimar_bpm(nucleo, sr)
                x = np.concatenate([antes, nucleo, despues])
                if len(x) < sr // 2:  # Basic Pitch necesita un mínimo de audio
                    x = np.concatenate([x, np.zeros(sr // 2 - len(x), dtype="float32")])
                sf.write(trozo, x, sr, subtype="PCM_16")
                a0 = c0 - len(antes) / sr
                c1 = c0 + len(nucleo) / sr if len(despues) else float("inf")
                partituras.integrar(notas, ultima, [[round(a0 + float(i), 4), round(a0 + float(e), 4), int(t), round(float(v), 3)]
                                                    for i, e, t, v, _ in predict(str(trozo), modelo, **(ajustes or {}))[2]], a0, c0, c1)
                hasta = c0 + len(nucleo) / sr
                emitir("progreso", v=round(avance[0] + (avance[1] - avance[0]) * min(1.0, hasta * sr / total), 3), msg=f"{que} hasta {int(hasta // 60)}:{int(hasta % 60):02d}")
                antes, c0 = nucleo[-margen:], c0 + len(nucleo) / sr
                resto = leer(int(trozo_s * sr) - len(despues)) if len(despues) == margen else np.zeros(0, "float32")
                nucleo = np.concatenate([despues, resto])
    finally:
        trozo.unlink(missing_ok=True)
    final = min(c0, limite) if limite is not None else c0
    return sorted(n for n in partituras.quitar_armonicos(notas) if n[0] < final), bpm or 120, final


def detectar_canto(audio, trozo_s=TROZO_S, limite=None):
    """(notas, bpm, segundo analizado, IA usada) de una voz aislada: con GAME si está descargado y, si no o si falla,
    con Basic Pitch."""
    from .. import canto
    if canto.instalado():
        try:
            emitir("progreso", v=0.0, msg="Detectando las notas cantadas con GAME")
            import soundfile as sf
            avance = lambda v, s: emitir("progreso", v=0.85 * v, msg=f"Notas cantadas (GAME) hasta {int(s // 60)}:{int(s % 60):02d}")
            notas, final = canto.detectar(audio, avance, parada_pedida, limite)
            with sf.SoundFile(audio) as f:
                x, sr = f.read(TROZO_S * f.samplerate, dtype="float32", always_2d=True).mean(axis=1), f.samplerate
            return partituras.legato(notas), estimar_bpm(x, sr), final, "GAME"
        except Exception as e:
            import traceback
            traceback.print_exc()
            print("GAME falló; se usa Basic Pitch:", e)
    notas, bpm, final = detectar(audio, trozo_s, VOZ, limite)
    return partituras.melodia(notas), bpm, final, "Basic Pitch"


def detectar_instrumental(cancion, cantadas, hasta=None, avance=(0.0, 0.9)):
    """(notas, trozos) de la línea más aguda de los instrumentos donde nadie canta (ver partituras.linea_aguda). Lo
    demás se silencia antes de analizar la canción, para no escribir la voz dos veces."""
    import soundfile as sf
    silenciada = rutas.TEMP / f"sin-voz-{os.getpid()}.wav"
    rutas.TEMP.mkdir(parents=True, exist_ok=True)
    try:
        with sf.SoundFile(cancion) as f:
            sr = f.samplerate
            huecos = partituras.sin_voz(cantadas, min(hasta or float("inf"), f.frames / sr))
            if not huecos:
                return [], []
            with sf.SoundFile(silenciada, "w", sr, 1, subtype="PCM_16") as g:
                hechos = 0
                for bloque in f.blocks(blocksize=sr, dtype="float32", always_2d=True):
                    x, abierto = bloque.mean(axis=1), [(int(a * sr) - hechos, int(b * sr) - hechos) for a, b in huecos]
                    y = x * 0
                    for a, b in abierto:
                        y[max(a, 0):max(b, 0)] = x[max(a, 0):max(b, 0)]
                    g.write(y)
                    hechos += len(x)
        notas = detectar(silenciada, avance=avance, que="Instrumentos")[0]
    finally:
        silenciada.unlink(missing_ok=True)
    salida, tramos = [], []
    for a, b in huecos:
        linea = partituras.linea_aguda([n for n in notas if a - 0.02 <= n[0] < b - partituras.CORTE_S])
        linea = [[max(n[0], a), min(n[1], b), *n[2:]] for n in linea if min(n[1], b) - max(n[0], a) >= partituras.CORTE_S]
        if len(linea) >= 3:   # una o dos notas sueltas son ruido, no una melodía
            salida += linea
            tramos.append([linea[0][0], linea[-1][1]])
    return salida, tramos


def con_instrumental(notas, letra, nuevas):
    """Las notas cantadas (con su letra) y las de los instrumentos (sin ella), en orden."""
    filas = sorted([(list(n), t) for n, t in zip(notas, [*letra, *[""] * (len(notas) - len(letra))])] + [(list(n), "") for n in nuevas],
                   key=lambda f: f[0][0])
    return [n for n, _ in filas], [t for _, t in filas]


def en_vivo():
    """Borrador durante la grabación: el modelo se carga una vez y cada segmento se analiza al llegar."""
    from .. import equipo
    equipo.onnxruntime()   # antes que Basic Pitch: el nuestro y no el de Windows; y si falla, el error real
    from basic_pitch import FilenameSuffix, build_icassp_2022_model_path
    from basic_pitch.inference import Model, predict

    modelo = Model(build_icassp_2022_model_path(FilenameSuffix.onnx))
    emitir("listo")
    for linea in sys.stdin:
        o = json.loads(linea)
        try:
            notas = [[round(o["desfase"] + float(i), 3), round(o["desfase"] + float(e), 3), int(t), round(float(v), 3)]
                     for i, e, t, v, _ in predict(o["audio"], modelo)[2]]
            emitir("notas", desfase=o["desfase"], notas=partituras.quitar_armonicos(notas))
        except Exception as e:
            print("Segmento en vivo no analizado:", e)
        finally:
            Path(o["audio"]).unlink(missing_ok=True)  # los segmentos son temporales
    return 0


def importar(ruta):
    """Lee una partitura existente (MusicXML, MXL o MIDI) y la convierte en notas editables:
    (notas, bpm, letra, piano). Las notas ligadas se unen en una sola."""
    from music21 import converter, tempo
    s = converter.parse(str(ruta))
    marca = s.recurse().getElementsByClass(tempo.MetronomeMark).first()
    bpm = int(round(marca.getQuarterBPM())) if marca is not None and marca.getQuarterBPM() else 120
    filas, abiertas = [], {}
    for n in s.flatten().notes:
        ini = float(n.offset) * 60 / bpm
        fin = ini + float(n.quarterLength) * 60 / bpm
        for k, p in enumerate(n.pitches):
            if n.tie is not None and n.tie.type != "start" and p.midi in abiertas:
                abiertas[p.midi][0][1] = round(fin, 4)       # continuación de una nota ligada
                continue
            cantado = next(((l.text or "") + ("-" if l.syllabic in ("begin", "middle") else "")
                            for l in n.lyrics if l.identifier != NOMBRES_ID), "")   # no la línea Do-Re-Mi; «be-» si la palabra sigue
            fila = [[round(ini, 4), round(fin, 4), p.midi, 0.7], cantado if k == 0 else ""]
            filas.append(fila)
            abiertas[p.midi] = fila
    filas.sort(key=lambda f: f[0])
    instrumentos = [getattr(i, "instrumentName", "") or "" for i in s.recurse().getElementsByClass("Instrument")]
    piano = any("piano" in nombre.lower() for nombre in instrumentos)
    return [f[0] for f in filas], bpm, [f[1] for f in filas], piano


def detectar_acordes(audio, tempos, armadura=0):
    """Acordes de la canción (con todos sus instrumentos), uno cada dos pulsos como mucho.
    ponytail: la voz también cuenta en el cromagrama; restar la voz aislada si confunde acordes."""
    import librosa
    import numpy as np
    sr, salto = 22050, 2048
    y, _ = librosa.load(audio, sr=sr, mono=True)
    croma = librosa.feature.chroma_cqt(y=y, sr=sr, hop_length=salto, norm=None)   # 12 × tramos de ~0,09 s
    final = partituras.negras_en(croma.shape[1] * salto / sr, tempos)
    tiempos = [max(0.0, partituras.segundos_en(2 * k, tempos)) for k in range(int(final / 2) + 2)]   # cada dos pulsos, sin deriva
    bordes = [int(round(t * sr / salto)) for t in tiempos]
    cromas = [croma[:, a:max(b, a + 1)].mean(axis=1).tolist() for a, b in zip(bordes, bordes[1:]) if a < croma.shape[1]]
    return [[round(tiempos[int(k)], 3), *a] for k, *a in partituras.acordes(cromas, 1, armadura)]


def ajustar_compases(audio):
    """Tempos con los compases donde suenan en la música (Beat This!), o None si no son fiables o falla."""
    from partitura_libre import pulso
    try:
        return partituras.rejilla(*pulso.detectar(audio))
    except Exception as e:   # queda el método anterior
        print("No se pudieron detectar los pulsos con Beat This!:", e)
        return None


def detectar_tempos(audio, bpm):
    """Cambios de tempo de la canción: el pulso se mide por tramos y solo cuentan los cambios claros que se
    mantienen (ver partituras.cambios_de_tempo). Una canción a tempo fijo devuelve un solo tempo."""
    import librosa
    import numpy as np
    sr, salto = 22050, 512
    y, _ = librosa.load(audio, sr=sr, mono=True)
    envolvente = librosa.onset.onset_strength(y=y, sr=sr, hop_length=salto)
    local = librosa.feature.tempo(onset_envelope=envolvente, sr=sr, hop_length=salto, start_bpm=bpm, aggregate=None)
    tramo = int(partituras.SECCION_TEMPO_S * sr / salto)
    valores = [float(np.median(local[k:k + tramo])) for k in range(0, len(local), tramo) if len(local[k:k + tramo]) > tramo // 2]
    return partituras.cambios_de_tempo(valores, bpm)


def detectar_repeticiones(audio, notas, tempos, voz=None):
    """Partes de la canción que se repiten (ver partituras.elegir_repeticiones). Dos compases son iguales si lo son
    los acordes Y el detalle de la mezcla Y la melodía: la de la voz aislada `voz`, o la de las notas si no hay
    canto. Los acordes solos no bastan (dos estrofas pueden compartirlos y cantar otra cosa), y las notas
    detectadas en una voz varían de una vez a otra. Se admite hasta una semicorchea de deriva."""
    import librosa
    import numpy as np
    sr, salto = 22050, 1024
    y, _ = librosa.load(audio, sr=sr, mono=True)
    total = int(-(-partituras.negras_en(max(n[1] for n in notas), tempos) // 4))

    def comparar(croma, partes, activo=None):
        """Parecido (−1 a 1) entre cada par de compases; con `activo`, solo donde suenan los dos (y cuánto es)."""
        pulsos = [[4 * k + 4 * (e + 0.5) / partes for e in range(partes)] for k in range(total)]

        def trozos(deriva):
            t = np.array([[partituras.segundos_en(q + deriva, tempos) for q in fila] for fila in pulsos])
            i = (t * sr / salto).astype(int)
            x = np.mean([croma[:, np.clip(i + o, 0, croma.shape[1] - 1)] for o in (-1, 0, 1)], axis=0)
            x = x - x.mean(axis=0)
            return x / (np.linalg.norm(x, axis=0) + 1e-9), None if activo is None else activo[np.clip(i, 0, len(activo) - 1)]
        base, a0 = trozos(0)
        mejor, juntos = np.full((total, total), -1.0), np.zeros((total, total))
        for deriva in (-0.25, -0.125, 0, 0.125, 0.25):
            otro, a1 = trozos(deriva)
            s = np.einsum("cne,cme->nme", base, otro)
            m = np.ones_like(s, bool) if activo is None else a0[:, None, :] & a1[None, :, :]
            cuantos = m.sum(axis=2)
            media = (s * m).sum(axis=2) / np.maximum(cuantos, 1)
            gana = media > mejor
            mejor, juntos = np.where(gana, media, mejor), np.where(gana, cuantos, juntos)
        return mejor, juntos, None if activo is None else a0.sum(axis=1)

    acordes = comparar(librosa.feature.chroma_cens(y=librosa.effects.harmonic(y), sr=sr, hop_length=salto, win_len_smooth=21), 8)[0]
    detalle = comparar(np.sqrt(librosa.feature.chroma_cqt(y=y, sr=sr, hop_length=salto, norm=None)), 16)[0]
    base = (acordes >= 0.65) & (detalle >= 0.6)   # dos compases cualesquiera de una canción rondan 0,28
    if voz:
        v, _ = librosa.load(voz, sr=sr, mono=True)
        fuerza = librosa.feature.rms(y=v, hop_length=salto)[0]
        melodia, juntos, canta = comparar(np.sqrt(librosa.feature.chroma_cqt(y=v, sr=sr, hop_length=salto, norm=None)), 16,
                                          fuerza > 0.12 * np.percentile(fuerza, 95))

        def misma_melodia(i, j):
            mas = max(canta[i], canta[j])
            return mas <= 4 or (juntos[i, j] >= max(3, 0.4 * mas) and melodia[i, j] >= 0.5)   # si solo canta en uno, no
    else:
        suena = [set() for _ in range(total)]            # (tono, semicorchea) que suenan en cada compás
        for a, b, tono, _v in notas:
            for s in range(round(partituras.negras_en(a, tempos) * 4), max(round(partituras.negras_en(b, tempos) * 4), 0)):
                if s // 16 < total:
                    suena[s // 16].add((tono, s % 16))

        def misma_melodia(i, j):
            cerca = lambda x, y: sum(any((t, s + d) in y for d in (-1, 0, 1)) for t, s in x)
            return bool(suena[i] or suena[j]) and (cerca(suena[i], suena[j]) + cerca(suena[j], suena[i])) / (len(suena[i]) + len(suena[j])) >= 0.75
    return partituras.elegir_repeticiones(total, lambda i, j: bool(base[i, j]) and bool(misma_melodia(i, j)),
                                          partituras.compases_de_cambio(tempos))


def estimar_bpm(x, sr):
    try:
        import librosa
        import numpy as np
        bpm = float(np.atleast_1d(librosa.beat.beat_track(y=x, sr=sr)[0])[0])
        if not 30 <= bpm <= 300:
            return 120
        while bpm > 160:          # el detector suele dar el doble (o la mitad) del pulso que se escribe
            bpm /= 2
        while bpm < 60:
            bpm *= 2
        return int(round(bpm))
    except Exception as e:  # sin pulso claro: 120 es el valor neutro de MIDI
        print("No se pudo estimar el tempo:", e)
        return 120


def escribir(notas, bpm, carpeta, nombre, titulo, clave="", nombres=False, letra=(), armadura=None, acordes=(), tempos=None, piano=False,
             sobre=None, repeticiones=None, instrumental=()):
    """Escribe nombre.notas.json, nombre.mid y nombre.musicxml sin pisar nada; con `sobre` (nombre base de una versión
    que ya existe), la reemplaza: así «Guardar» guarda sobre la misma partitura en vez de crear otra numerada.
    El MIDI suena como se tocó (segundos reales); el MusicXML lleva el mismo ritmo que se ve en la hoja (compases
    de 4 tiempos exactos) y cada cambio de tempo se escribe en su compás (♩ = …)."""
    import pretty_midi
    from music21 import clef, converter, expressions, harmony, key, metadata, note, pitch, stream, tempo
    tempos = partituras.tempos_de(bpm, tempos)
    pulsos = lambda t: partituras.negras_en(t, tempos)
    escritas = [list(n) for n in notas]   # paralela a `notas`, con el ritmo escrito y a tempo fijo
    # como en la hoja: el piano, en dos pentagramas y cada uno con su ritmo; si se eligió una clave, en uno con esa clave
    dos_manos = piano and not clave and not any(letra)
    pentagramas = [[i for i, n in enumerate(notas) if not dos_manos or (n[2] < 60) == abajo]
                   for abajo in ((False, True) if dos_manos else (False,))]
    for indices in pentagramas:
        for q0, q1, col in partituras.ritmo([notas[i] for i in indices], tempos):
            for k in col:
                escritas[indices[k]][:2] = q0 * 60 / bpm, q1 * 60 / bpm

    carpeta = Path(carpeta)
    base = carpeta / sobre if sobre else rutas.ruta_unica(carpeta, nombre, ".mid", (".musicxml", ".notas.json")).with_suffix("")
    f_notas, f_mid, f_xml = (Path(f"{base}{e}") for e in (".notas.json", ".mid", ".musicxml"))
    p_mid, p_xml, p_notas = (Path(f"{f}.parcial") for f in (f_mid, f_xml, f_notas))

    pm = pretty_midi.PrettyMIDI(initial_tempo=bpm)
    inst = pretty_midi.Instrument(program=0)
    for ini, fin, tono, amp in notas:
        inst.notes.append(pretty_midi.Note(velocity=max(1, min(127, int(amp * 127))), pitch=int(tono), start=ini, end=max(fin, ini + 0.03)))
    pm.instruments.append(inst)
    pm.write(str(p_mid))
    p_vista = Path(f"{base}.pulsos.mid.parcial")   # solo para escribir la partitura
    pv = pretty_midi.PrettyMIDI(initial_tempo=bpm)
    for indices in filter(None, pentagramas):
        iv = pretty_midi.Instrument(program=0)
        for i in {(escritas[i][0], escritas[i][2]): i for i in indices}.values():   # sin repetir un tono a la vez
            ini, fin, tono, amp = escritas[i]
            iv.notes.append(pretty_midi.Note(velocity=max(1, min(127, int(amp * 127))), pitch=int(tono), start=ini, end=fin))
        pv.instruments.append(iv)
    pv.write(str(p_vista))
    emitir("progreso", v=0.93, msg="Creando MusicXML")

    # Se cuantiza a semicorcheas, sin tresillos: los grupos irregulares que deduce music21 de una
    # interpretación real son casi siempre ruido y además hacen que MuseScore 4.7 se cierre al abrirlos.
    partitura = converter.parse(str(p_vista), format="midi", quarterLengthDivisors=(4,))
    p_vista.unlink(missing_ok=True)
    partitura.metadata = metadata.Metadata(title=titulo, composer="Transcripción automática · Partitura Libre")
    clave = clave or partituras.clave_adecuada(partituras.cantadas(notas, instrumental), voz=any(letra))   # automática: la misma que elige el editor
    elegida = {"sol": clef.TrebleClef, "sol8": clef.Treble8vbClef, "fa": clef.BassClef, "do3": clef.AltoClef, "do4": clef.TenorClef}.get(clave)
    claves = [c for c, indices in zip((clef.TrebleClef, clef.BassClef), pentagramas) if indices] if dos_manos else [elegida]
    largo = max((len(p.getElementsByClass("Measure")) for p in partitura.parts), default=0)
    for parte, elegida in zip(partitura.parts, claves):
        for n in range(len(parte.getElementsByClass("Measure")) + 1, largo + 1):   # la mano que acaba antes, en silencio
            parte.getElementsByClass("Measure").last().rightBarline = None
            parte.append(stream.Measure([note.Rest(quarterLength=4)], number=n))
            parte.getElementsByClass("Measure").last().rightBarline = "final" if n == largo else None
        if elegida:
            for c in list(parte.recurse().getElementsByClass(clef.Clef)):
                c.activeSite.remove(c)
            (parte.getElementsByClass("Measure").first() or parte).insert(0, elegida())
        arm = partituras.tonalidad(partituras.cantadas(notas, instrumental))[0] if armadura is None else armadura
        (parte.getElementsByClass("Measure").first() or parte).insert(0, key.KeySignature(arm))
        en_armadura = partituras.alteraciones(arm)
        for n in parte.recurse().notes:      # cada nota, deletreada según la tonalidad (Si♭ y no La♯ en Fa mayor)
            for p in n.pitches:
                letra_n, alt, octava = partituras.deletrear(p.midi, arm)
                p.step, p.octave = "CDEFGAB"[letra_n], octava
                p.accidental = (pitch.Accidental({1: "sharp", -1: "flat", 0: "natural"}[alt])
                                if alt or en_armadura.get(letra_n) else None)
        parte.makeAccidentals(inPlace=True, overrideStatus=True)   # alteraciones visibles según armadura y compás
        compases = {m.number: m for m in parte.getElementsByClass("Measure")}
        for marca in list(parte.recurse().getElementsByClass(tempo.MetronomeMark)):
            marca.activeSite.remove(marca)
        for k, (t, b, texto) in enumerate(tempos if parte is partitura.parts[0] else []):   # «Andante ♩ = 99» en su compás
            if texto is None:   # ajuste fino de los compases
                continue
            q = 0.0 if k == 0 else round(pulsos(t) * 4) / 4
            m = compases.get(int(q // 4) + 1)
            if m is not None:
                m.insert(q % 4, tempo.MetronomeMark(text=texto or partituras.indicacion(b), number=int(round(b))))
        for t, rotulo in partituras.rotulos(notas, instrumental) if parte is partitura.parts[0] else []:
            q = round(pulsos(t) * 4) / 4
            m = compases.get(int(q // 4) + 1)
            if m is not None:
                m.insert(q % 4, expressions.TextExpression(rotulo))
        for t, raiz, tipo in acordes if parte is partitura.parts[0] else []:   # cifrado americano encima del pentagrama (MuseScore puede mostrarlo en Do-Re-Mi)
            q = round(pulsos(t) * 4) / 4
            m = compases.get(int(q // 4) + 1)   # por número de compás (4/4): con voces, el offset de music21 se desplaza
            if m is not None:
                letra_r, alt_r, _ = partituras.deletrear(60 + raiz, arm)
                m.insert(q % 4, harmony.ChordSymbol(root="CDEFGAB"[letra_r] + {1: "#", -1: "-", 0: ""}[alt_r],
                                                           kind="minor" if tipo == "m" else "major"))
        libres = {i for i, texto in enumerate(letra) if texto}
        sigue = False   # la sílaba anterior continúa en esta nota (acababa en guion)
        for n in parte.recurse().notes:
            if isinstance(n, harmony.ChordSymbol) or n.tie is not None and n.tie.type != "start":
                continue   # para music21 el cifrado también es una nota: se quedaría con la sílaba y no se vería
            if libres:  # la letra de las notas escritas en esta figura: mismo tono y misma semicorchea
                tonos = {p.midi for p in n.pitches}
                t = float(n.getOffsetInHierarchy(partitura)) * 60 / bpm
                suyas = sorted(i for i in libres if escritas[i][2] in tonos and abs(escritas[i][0] - t) < 7 / bpm)
                libres.difference_update(suyas)
                versos = [letra[i] for i in suyas]
                if versos:
                    texto = " ".join(versos)
                    continua = texto.endswith("-")
                    n.addLyric(texto.removesuffix("-"))   # el guion entre sílabas lo dibuja el editor de partituras
                    n.lyrics[-1].syllabic = ("middle" if continua else "end") if sigue else ("begin" if continua else "single")
                    sigue = continua
            if nombres:  # Do, Re, Mi… bajo cada nota (segunda línea si hay letra)
                n.addLyric(" ".join(partituras.solfeo(p.midi, arm) for p in n.pitches), lyricNumber=2 if any(letra) else 1,
                           lyricIdentifier=NOMBRES_ID)
                n.lyrics[-1].style.color = COLOR_NOMBRES   # en azul, para distinguirlos de la letra
    partitura.write("musicxml", fp=str(p_xml))
    partituras.guardar_notas(p_notas, bpm, notas, letra, acordes, tempos, piano, repeticiones, instrumental)
    for p, f in ((p_notas, f_notas), (p_mid, f_mid), (p_xml, f_xml)):
        reemplazar(p, f)
    return {"midi": f_mid.name, "musicxml": f_xml.name, "notas": f_notas.name, "bpm": bpm, "n": len(notas), "sobre": bool(sobre),
            "con_letra": sum(bool(t) for t in letra), "acordes": len(acordes), "cambios_de_tempo": sum(t[2] is not None for t in tempos[1:]),
            "repeticiones": len(repeticiones or ())}


def buscar_repeticiones(notas, tempos, cantada, cancion=None, voz=None):
    """Las repeticiones de la partitura. Con audio (`cancion`) se comparan los sonidos; una canción cantada necesita
    además su voz aislada: sin ella no se puede saber si se canta la misma melodía (None: sin buscar)."""
    if not cancion:
        return partituras.repeticiones_escritas(notas, tempos)
    if cantada and not voz:
        return None
    emitir("progreso", v=0.91, msg="Buscando las partes que se repiten")
    try:
        return detectar_repeticiones(cancion, notas, tempos, voz if cantada else None)
    except Exception as e:   # sin repeticiones la partitura sigue siendo válida: solo ocupa más
        print("No se pudieron buscar las repeticiones:", e)
        return None


def main():
    o = json.loads(sys.argv[1])
    rutas.TEMP.mkdir(parents=True, exist_ok=True)
    try:
        if o["cmd"] == "vivo":
            return en_vivo()
        if o["cmd"] == "compases":   # solo los compases y los acordes de una partitura que ya existe
            emitir("progreso", v=0.1, msg="Buscando el pulso y los compases")
            tempos = ajustar_compases(o["cancion"])
            if tempos is None:
                emitir("error", msg="No se encontró un pulso claro de 4 tiempos por compás. La partitura no ha cambiado.")
                return 1
            emitir("progreso", v=0.5, msg="Buscando los acordes")
            emitir("fin", tempos=tempos, acordes=detectar_acordes(o["cancion"], tempos, o["armadura"]) if o["acordes"] else [])
            return 0
        if o["cmd"] == "instrumental":   # solo las notas de los instrumentos donde nadie canta, para una partitura que ya existe
            emitir("progreso", v=0.0, msg="Buscando los instrumentos donde nadie canta")
            nuevas, instrumental = detectar_instrumental(o["cancion"], json.loads(Path(o["notas"]).read_text(encoding="utf-8"))["notas"])
            if not nuevas:
                emitir("error", msg="No se encontró una melodía de los instrumentos en los huecos sin voz. La partitura no ha cambiado.")
                return 1
            emitir("fin", nuevas=nuevas, instrumental=instrumental)
            return 0
        instrumental = []
        if o["cmd"] == "transcribir":
            emitir("progreso", v=0.0, msg="Cargando el motor Basic Pitch")
            if o.get("melodia"):
                notas, bpm, final, ia = detectar_canto(o["audio"], o.get("trozo_s", TROZO_S), o.get("hasta"))
            else:
                (notas, bpm, final), ia = detectar(o["audio"], o.get("trozo_s", TROZO_S), None, o.get("hasta")), "Basic Pitch"
            parada = parada_pedida() or o.get("hasta") is not None
            bpm = o.get("bpm") or bpm
            if o.get("melodia"):   # voz aislada: una sola línea, como se canta, y una sílaba por nota
                notas, letra = partituras.letra_cantada(notas, o.get("palabras") or [])
                if notas and o.get("instrumental") and o.get("acordes_de"):
                    try:
                        nuevas, instrumental = detectar_instrumental(o["acordes_de"], notas, final if parada else None, (0.85, 0.87))
                        notas, letra = con_instrumental(notas, letra, nuevas)
                    except Exception as e:   # sin ellas la partitura sigue siendo válida
                        print("No se pudieron escribir los instrumentos:", e)
            else:
                letra = partituras.asignar_letra(notas, o.get("palabras") or [])
            piano = not o.get("melodia")
            tempos = partituras.tempos_de(bpm)
            if notas and not o.get("bpm"):   # tempo automático: también sus cambios a lo largo de la canción
                emitir("progreso", v=0.88, msg="Midiendo el tempo")
                musica = o.get("acordes_de") or o["audio"]
                tempos = [t for t in ajustar_compases(musica) or detectar_tempos(musica, bpm) if t[0] < final]
                bpm = tempos[0][1]
            acordes = []
            if notas and o.get("acordes_de"):
                emitir("progreso", v=0.9, msg="Buscando los acordes")
                acordes = detectar_acordes(o["acordes_de"], tempos, partituras.tonalidad(partituras.cantadas(notas, instrumental))[0] if o.get("armadura") is None else o["armadura"])
                acordes = [a for a in acordes if a[0] < final]
            if not notas and parada:
                emitir("error", msg="Parado antes de analizar nada: no había nada que conservar. El audio original se conserva.")
                return 1
            if not notas:
                emitir("error", msg="No se detectó ninguna nota. Comprueba que el audio tiene una melodía audible; "
                                    "la grabación original se conserva.")
                return 1
        elif o["cmd"] == "importar":
            emitir("progreso", v=0.2, msg="Leyendo la partitura")
            notas, bpm, letra, piano = importar(o["partitura"])
            acordes, parada, final, tempos = [], False, 0, None
            if not notas:
                emitir("error", msg="Ese archivo no contiene notas que se puedan editar.")
                return 1
        else:
            d = json.loads(Path(o["notas"]).read_text(encoding="utf-8"))
            notas, bpm, letra = d["notas"], o.get("bpm") or d.get("bpm", 120), d.get("letra") or []
            piano = bool(d.get("piano", False))
            acordes, parada, final, instrumental = d.get("acordes") or [], False, 0, d.get("instrumental") or []
            tempos = partituras.tempos_de(bpm, d.get("tempos"))
        repeticiones = partituras.repeticiones_validas(d.get("repeticiones"), tempos) if o["cmd"] == "regenerar" else None
        if repeticiones is None:
            transcribe = o["cmd"] == "transcribir"
            repeticiones = buscar_repeticiones(notas, partituras.tempos_de(bpm, tempos), o.get("melodia") if transcribe else any(letra),
                                               (o.get("acordes_de") or o["audio"]) if transcribe else o.get("cancion"),
                                               o["audio"] if transcribe and o.get("melodia") else o.get("voz"))
        emitir("fin", **escribir(notas, bpm, o["carpeta"], o["nombre"], o.get("titulo", o["nombre"]),
                                 o.get("clave", ""), o.get("nombres", False), letra, o.get("armadura"), acordes, tempos, piano,
                                 o.get("sobre") if o["cmd"] == "regenerar" else None, repeticiones, instrumental),
               **({"parada": True, "hasta": round(final, 1)} if parada else {}),
               **({"ia": ia} if o["cmd"] == "transcribir" else {}))
        return 0
    except Exception as e:
        import traceback
        traceback.print_exc()
        emitir("error", msg=f"Falló la conversión: {type(e).__name__}: {e}")
        return 1


if __name__ == "__main__":
    sys.exit(main())
