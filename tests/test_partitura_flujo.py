"""WAV sintético de notas conocidas -> MIDI -> MusicXML, con el motor real en su proceso aparte."""
import json
import tempfile
import threading
import time
import unittest
import xml.etree.ElementTree as ET
from pathlib import Path

from partitura_libre import partituras, rutas, tareas
from tests.comun import ESCALA, Aislada, escribir_voz, escribir_wav, tono, voz

PASO = {"C": 0, "D": 2, "E": 4, "F": 5, "G": 7, "A": 9, "B": 11}


def ejecutar(orden, espera=300):
    """Lanza el motor de partituras y devuelve (eventos, código de salida)."""
    eventos, fin = [], threading.Event()
    codigo = []
    motor = tareas.Tarea("partitura_libre.workers.notas", [json.dumps(orden)], "partituras", eventos.append,
                         lambda c, cancelada: (codigo.append(c), fin.set()))
    if not fin.wait(espera):
        motor.cancelar()
        raise AssertionError("el motor no terminó a tiempo")
    return eventos, codigo[0]


def tonos_musicxml(ruta):
    raiz = ET.parse(ruta).getroot()
    tonos = []
    for nota in raiz.iter("note"):
        p = nota.find("pitch")
        if p is not None and nota.find("tie[@type='stop']") is None:
            tonos.append(PASO[p.findtext("step")] + int(float(p.findtext("alter") or 0)) + 12 * (int(p.findtext("octave")) + 1))
    return tonos


class Flujo(Aislada):
    def test_escala_conocida_llega_a_midi_y_musicxml_y_se_puede_corregir(self):
        wav = escribir_wav(self.dir / "escala de prueba.wav", [(m, 0.5) for m in ESCALA])
        eventos, codigo = ejecutar({"cmd": "transcribir", "audio": str(wav), "carpeta": str(self.dir), "nombre": "escala ñ"})
        self.assertEqual(codigo, 0, eventos)
        fin = eventos[-1]
        self.assertEqual(fin["t"], "fin")
        self.assertTrue(any(e["t"] == "progreso" for e in eventos))

        bpm, notas = partituras.leer_notas(self.dir / fin["notas"])
        self.assertEqual([n[2] for n in notas], ESCALA)
        for i, (inicio, final, _, _) in enumerate(notas):  # cada nota donde se tocó (±60 ms)
            self.assertAlmostEqual(inicio, i * 0.5, delta=0.06)
            self.assertAlmostEqual(final, i * 0.5 + 0.5, delta=0.08)
        self.assertEqual((self.dir / fin["midi"]).read_bytes()[:4], b"MThd")
        self.assertEqual(tonos_musicxml(self.dir / fin["musicxml"]), ESCALA)
        self.assertEqual(list(self.dir.glob("*.parcial")), [])
        self.assertTrue(wav.exists())

        # Corrección manual: el Mi pasa a Mi bemol y se crea una versión nueva sin pisar la primera.
        antes = {f: (self.dir / fin[f]).read_bytes() for f in ("midi", "musicxml", "notas")}
        notas[2][2] = 63
        edicion = self.dir / "edición.json"
        partituras.guardar_notas(edicion, bpm, notas)
        eventos2, codigo2 = ejecutar({"cmd": "regenerar", "notas": str(edicion), "carpeta": str(self.dir), "nombre": "escala ñ"})
        self.assertEqual(codigo2, 0, eventos2)
        fin2 = eventos2[-1]
        self.assertEqual(fin2["midi"], "escala ñ-2.mid")
        self.assertEqual(tonos_musicxml(self.dir / fin2["musicxml"]), ESCALA[:2] + [63] + ESCALA[3:])
        for f, contenido in antes.items():
            self.assertEqual((self.dir / fin[f]).read_bytes(), contenido, f"se modificó la primera versión de {f}")

    def test_modo_cancion_el_motor_da_una_linea_con_una_palabra_por_nota(self):
        """Por el motor real: con «melodia» la letra sale una palabra por nota y sin notas simultáneas."""
        wav = escribir_voz(self.dir / "voz.wav", [(67, 1.5), (69, 0.5), (71, 0.5)])
        palabras = [[0.0, 0.3, "no"], [0.5, 0.8, "be"], [1.0, 1.3, "re"], [1.55, 1.8, "sí"], [2.05, 2.3, "ya"]]
        eventos, codigo = ejecutar({"cmd": "transcribir", "audio": str(wav), "carpeta": str(self.dir), "nombre": "canción",
                                    "palabras": palabras, "melodia": True})
        self.assertEqual(codigo, 0, eventos)
        _, notas = partituras.leer_notas(self.dir / eventos[-1]["notas"])
        letra = partituras.leer_letra(self.dir / eventos[-1]["notas"])
        self.assertEqual([t for t in letra if t], ["no be re", "sí", "ya"])   # la partitura manda: el Sol largo no se divide
        self.assertEqual(sum(1 for a, b in zip(notas, notas[1:]) if b[0] < a[1] - 1e-3), 0)   # una sola línea
        self.assertEqual([n[2] for n, t in zip(notas, letra) if t], [67, 69, 71])

    def test_la_clave_elegida_y_los_nombres_de_nota_llegan_al_musicxml(self):
        wav = escribir_wav(self.dir / "escala.wav", [(m, 0.5) for m in ESCALA])
        eventos, codigo = ejecutar({"cmd": "transcribir", "audio": str(wav), "carpeta": str(self.dir), "nombre": "en fa",
                                    "clave": "fa", "nombres": True})
        self.assertEqual(codigo, 0, eventos)
        raiz = ET.parse(self.dir / eventos[-1]["musicxml"]).getroot()
        self.assertEqual([(c.findtext("sign"), c.findtext("line")) for c in raiz.iter("clef")], [("F", "4")])
        self.assertEqual([l.findtext("text") for l in raiz.iter("lyric")], ["Do", "Re", "Mi", "Fa", "Sol", "La", "Si", "Do"])
        self.assertEqual({l.get("color") for l in raiz.iter("lyric")}, {"#1D5FA8"})     # nombres en azul, distinto de la letra
        self.assertEqual(tonos_musicxml(self.dir / eventos[-1]["musicxml"]), ESCALA)   # la clave no cambia las notas
        sin, _ = ejecutar({"cmd": "regenerar", "notas": str(self.dir / eventos[-1]["notas"]), "carpeta": str(self.dir), "nombre": "sin nombres"})
        self.assertEqual(list(ET.parse(self.dir / sin[-1]["musicxml"]).getroot().iter("lyric")), [])

    def test_los_acordes_de_la_cancion_se_reconocen_y_llegan_al_musicxml(self):
        import numpy as np
        import soundfile as sf
        sr, progresion = 22050, [(48, 52, 55), (45, 48, 52), (41, 45, 48), (43, 47, 50)]   # Do, Lam, Fa, Sol
        t = np.arange(2 * sr) / sr
        sonar = lambda tonos: sum(np.sin(2 * np.pi * 440 * 2 ** ((m + o - 69) / 12) * t) for m in tonos for o in (0, 12)) * 0.08
        wav = self.dir / "acordes.wav"
        sf.write(wav, np.concatenate([sonar(a) for a in progresion]).astype("float32"), sr)
        eventos, codigo = ejecutar({"cmd": "transcribir", "audio": str(wav), "acordes_de": str(wav), "carpeta": str(self.dir),
                                    "nombre": "acordes", "bpm": 120, "armadura": 0})
        self.assertEqual(codigo, 0, eventos)
        acordes = partituras.leer_acordes(self.dir / eventos[-1]["notas"])
        self.assertEqual([partituras.nombre_acorde(r, tipo) for _t, r, tipo in acordes], ["Do", "Lam", "Fa", "Sol"])
        self.assertEqual([round(a[0]) for a in acordes], [0, 2, 4, 6])
        raiz = ET.parse(self.dir / eventos[-1]["musicxml"]).getroot()
        self.assertEqual([(h.findtext("root/root-step"), h.findtext("kind")) for h in raiz.iter("harmony")],
                         [("C", "major"), ("A", "minor"), ("F", "major"), ("G", "major")])
        otra, _ = ejecutar({"cmd": "regenerar", "notas": str(self.dir / eventos[-1]["notas"]), "carpeta": str(self.dir), "nombre": "editada"})
        self.assertEqual(partituras.leer_acordes(self.dir / otra[-1]["notas"]), acordes)   # editar no los pierde

    def test_al_parar_se_conserva_lo_analizado(self):
        """«Parar» a mitad: se termina el trozo en curso y se escribe la partitura con lo hecho hasta ahí."""
        wav = escribir_wav(self.dir / "larga.wav", [(m, 0.5) for m in ESCALA] * 20)   # 80 s
        eventos, fin = [], threading.Event()
        t = tareas.Tarea("partitura_libre.workers.notas", [json.dumps({"cmd": "transcribir", "audio": str(wav), "carpeta": str(self.dir),
                                                                      "nombre": "parada", "trozo_s": 10, "acordes_de": str(wav)})],
                         "partituras", lambda ev: (eventos.append(ev), t.parar() if ev["t"] == "progreso" and ev["v"] > 0 else None),
                         lambda c, cancelada: fin.set())
        if not fin.wait(300):
            t.cancelar()
            self.fail("el motor no terminó a tiempo")
        r = eventos[-1]
        self.assertEqual(r["t"], "fin", r)
        self.assertTrue(r["parada"])
        self.assertLess(r["hasta"], 40)                               # no siguió hasta el final
        bpm, notas = partituras.leer_notas(self.dir / r["notas"])
        self.assertTrue(notas)                                        # lo analizado se conserva
        self.assertLess(max(n[0] for n in notas), r["hasta"])
        self.assertTrue(all(a[0] < r["hasta"] for a in partituras.leer_acordes(self.dir / r["notas"])))

    def test_con_hasta_la_partitura_acaba_donde_se_paro_la_letra(self):
        wav = escribir_wav(self.dir / "escala.wav", [(m, 0.5) for m in ESCALA] * 3)   # 12 s
        eventos, codigo = ejecutar({"cmd": "transcribir", "audio": str(wav), "carpeta": str(self.dir), "nombre": "hasta",
                                    "trozo_s": 4, "hasta": 5.0})
        self.assertEqual(codigo, 0, eventos)
        self.assertEqual((eventos[-1]["parada"], eventos[-1]["hasta"]), (True, 5.0))
        _bpm, notas = partituras.leer_notas(self.dir / eventos[-1]["notas"])
        self.assertTrue(notas and max(n[0] for n in notas) < 5.0)

    def test_los_cambios_de_tempo_llegan_al_musicxml_en_su_compas(self):
        # 8 negras a 120 (4 s) y después 8 negras a 60 (8 s): en la partitura, dos compases de negras cada uno
        notas = [[i * 0.5, i * 0.5 + 0.45, 60 + i, 0.7] for i in range(8)] + [[4 + i, 4 + i + 0.9, 70 + i, 0.7] for i in range(8)]
        partituras.guardar_notas(self.dir / "tempos.json", 120, notas, tempos=[[0.0, 120, ""], [4.0, 60, "Adagio"]])
        eventos, codigo = ejecutar({"cmd": "regenerar", "notas": str(self.dir / "tempos.json"), "carpeta": str(self.dir), "nombre": "tempos"})
        self.assertEqual(codigo, 0, eventos)
        raiz = ET.parse(self.dir / eventos[-1]["musicxml"]).getroot()
        marcas = [(m.get("number"), " ".join(w.text for w in m.iter("words")), m.findtext(".//metronome/per-minute"))
                  for m in raiz.iter("measure") if m.find(".//metronome") is not None]
        self.assertEqual(marcas, [("1", "Allegro", "120"), ("3", "Adagio", "60")])
        duraciones = [n.findtext("type") for n in raiz.iter("note") if n.find("rest") is None]
        self.assertEqual(duraciones, ["quarter"] * 16)                        # las lentas siguen siendo negras, no blancas
        self.assertEqual(partituras.leer_tempos(self.dir / eventos[-1]["notas"]), [[0.0, 120, ""], [4.0, 60, "Adagio"]])

    def test_el_musicxml_tiene_compases_de_4_tiempos_y_toda_la_letra(self):
        def compases(raiz):   # tiempos de cada compás de cada pentagrama
            for parte in raiz.iter("part"):
                division = int(parte.findtext(".//divisions"))
                yield [sum(int(n.findtext("duration")) for n in m.iter("note") if n.find("chord") is None) / division
                       for m in parte.iter("measure")]
        for piano in (False, True):
            notas, letra, t = [], [], 0.3
            for k in range(90):                                       # duraciones irregulares, solapes y un tono repetido
                dura = (0.09, 0.13, 0.31, 0.62, 1.3)[k * 7 % 5]
                notas.append([t, t + dura * (1.6 if k % 4 == 0 else 1), 60 + k * 5 % 12 // 2, 0.7])
                letra.append(f"t{k}")
                t += dura + (0.9 if k % 11 == 0 else 0)
            if piano:
                notas, letra = notas + [[i * 1.7, i * 1.7 + 2, 45 + i, 0.7] for i in range(5)], []   # la izquierda acaba mucho antes
            origen, nombre = self.dir / f"c{piano}.json", f"cuatro{piano}"
            partituras.guardar_notas(origen, 103, notas, letra, [[i * 1.165, i % 12, ""] for i in range(20)],
                                     [[0.0, 103, ""], [18.641, 78, ""]], piano)
            eventos, codigo = ejecutar({"cmd": "regenerar", "notas": str(origen), "carpeta": str(self.dir), "nombre": nombre})
            self.assertEqual(codigo, 0, eventos)
            raiz = ET.parse(self.dir / eventos[-1]["musicxml"]).getroot()
            partes = list(compases(raiz))
            self.assertEqual(len(partes), 2 if piano else 1)
            self.assertEqual(len({len(p) for p in partes}), 1)        # las dos manos, con los mismos compases
            self.assertEqual({q for p in partes for q in p}, {4.0})
            cantado = " ".join(x.text for x in raiz.iter("text")).split()
            self.assertEqual(cantado, letra)                          # ni una sílaba perdida, y en su orden
            self.assertFalse(list(self.dir.glob("*.parcial")))

    def test_repeticiones_por_el_sonido_solo_si_tambien_se_repite_la_melodia(self):
        """Con los mismos acordes, solo se une lo que se canta igual; y sin la voz aislada de una canción, nada."""
        import numpy as np
        import soundfile as sf
        sr, acordes = 22050, [(48, 52, 55), (45, 48, 52), (41, 45, 48), (43, 47, 50), (50, 53, 57), (52, 55, 59), (45, 48, 52), (43, 47, 50)]

        def tocar(tonos, dura, fuerza):
            t = np.arange(int(sr * dura)) / sr
            return sum(np.sin(2 * np.pi * 440 * 2 ** ((m + 12 * h - 69) / 12) * t) / (h + 1) for m in tonos for h in (0, 1)) * fuerza * np.minimum(1, (dura - t) * 20)
        estrofa = [72, 74, 76, 79, 77, 76, 74, 71] * 2 + [69, 72, 76, 74, 72, 71, 69, 67] * 2
        distinta = [67, 69, 69, 65, 64, 62, 60, 64] * 2 + [65, 67, 60, 59, 65, 64, 62, 60] * 2
        for otra, esperada in ((estrofa, [[0, 8, 8, []]]), (distinta, [])):
            tonos = estrofa + otra
            base = np.concatenate([tocar(a, 2, 0.05) for a in acordes] * 2)                     # 16 compases a 120
            voz = np.concatenate([tocar([m], 0.5, 0.2) for m in tonos])
            sf.write(self.dir / "voz.wav", voz, sr)
            sf.write(self.dir / "mezcla.wav", base + voz, sr)
            # las notas detectadas de la segunda vez no salen iguales: no es lo que se compara
            notas = [[k * 0.5 + (0.12 if k >= 32 and k % 3 == 0 else 0), k * 0.5 + 0.45, m + (k >= 32 and k % 4 == 1), 0.7] for k, m in enumerate(tonos)]
            partituras.guardar_notas(self.dir / "r.json", 120, notas, ["la"] * len(notas))
            orden = {"cmd": "regenerar", "notas": str(self.dir / "r.json"), "carpeta": str(self.dir), "cancion": str(self.dir / "mezcla.wav")}
            eventos, codigo = ejecutar({**orden, "nombre": "r", "voz": str(self.dir / "voz.wav")})
            self.assertEqual(codigo, 0, eventos)
            guardadas = partituras.leer_repeticiones(self.dir / eventos[-1]["notas"])
            self.assertEqual(partituras.repeticiones_validas(guardadas, [[0.0, 120, ""]]), esperada)
            self.assertIsNone(partituras.repeticiones_validas(guardadas, [[0.0, 100, ""]]))      # a otro tempo, otros compases
        eventos, _ = ejecutar({**orden, "nombre": "sin"})
        self.assertIsNone(partituras.leer_repeticiones(self.dir / eventos[-1]["notas"]))         # sin buscar: se hará cuando se pueda

    def test_la_ia_encuentra_el_pulso_y_los_compases_de_un_audio(self):
        """Batería a 132, con el bombo en el primer tiempo y empezando a los 0,8 s: los compases caen en el bombo."""
        import numpy as np
        import soundfile as sf
        sr, paso, azar = 44100, 60 / 132, np.random.default_rng(1)
        x = np.zeros(int(sr * 45))
        t = np.arange(int(sr * 0.25)) / sr
        bombo = np.sin(2 * np.pi * (45 * t + 2.5 * (1 - np.exp(-t * 30)))) * np.exp(-t * 14)
        caja = azar.normal(size=len(t)) * np.exp(-t * 22) * 0.5
        plato = azar.normal(size=len(t)) * np.exp(-t * 70) * 0.15
        bajos = [55, 55, 41.2, 49]
        for k in range(92):
            a = int(sr * (0.8 + k * paso))
            for golpe, donde in ((bombo if k % 4 == 0 else bombo * 0.6, k % 2 == 0), (caja, k % 2 == 1), (plato, True)):
                if donde:
                    x[a:a + len(t)] += golpe
            largo = np.arange(int(sr * paso * 0.9)) / sr
            f = bajos[k // 4 % 4]
            x[a:a + len(largo)] += 0.25 * (np.sin(2 * np.pi * 2 * f * largo) + (np.sin(2 * np.pi * 5 * f * largo) if k % 4 == 0 else 0)) * np.exp(-largo * 3)
            b = a + int(sr * paso / 2)
            x[b:b + len(t)] += plato * 0.7
        sf.write(self.dir / "bateria.wav", (x / abs(x).max() * 0.8).astype("float32"), sr)
        eventos, codigo = ejecutar({"cmd": "compases", "cancion": str(self.dir / "bateria.wav"), "acordes": True, "armadura": 0})
        self.assertEqual(codigo, 0, eventos)
        tempos = eventos[-1]["tempos"]
        self.assertAlmostEqual(tempos[0][1], 132, delta=0.7)
        for compas in range(2, 20):
            q = partituras.negras_en(0.8 + 4 * compas * paso, tempos)
            self.assertLess(abs(q - 4 * round(q / 4)), 0.15)
        eventos, codigo = ejecutar({"cmd": "compases", "cancion": str(escribir_wav(self.dir / "corto.wav", [(60, 0.5)] * 4)), "acordes": False, "armadura": 0})
        self.assertEqual((codigo, eventos[-1]["t"]), (1, "error"))                # sin pulso claro no cambia nada

    def test_donde_nadie_canta_se_escriben_los_instrumentos(self):
        """Una introducción de 6 s y la voz después: salen las dos, la letra solo en la voz, y nada se escribe dos veces."""
        import numpy as np
        import soundfile as sf
        intro, canto_ = [(76, 1.0), (79, 1.0), (77, 1.0), (74, 1.0), (76, 1.0), (72, 1.0)], [(60, 0.8), (64, 0.8), (67, 0.8), (64, 0.8)]
        acompana = lambda dura: sum(tono(t, dura) for t in (48, 55)) * 0.3
        voz_ = np.concatenate([voz(*n) for n in canto_])
        sf.write(self.dir / "voz.wav", np.concatenate([np.zeros(6 * 44100), voz_]).astype("float32"), 44100)
        mezcla = np.concatenate([np.concatenate([tono(*n) for n in intro]) * 0.8 + acompana(6.0), voz_ + acompana(len(voz_) / 44100)])
        sf.write(self.dir / "cancion.wav", (mezcla / abs(mezcla).max() * 0.9).astype("float32"), 44100)
        orden = {"cmd": "transcribir", "audio": str(self.dir / "voz.wav"), "acordes_de": str(self.dir / "cancion.wav"), "carpeta": str(self.dir),
                 "bpm": 60, "melodia": True, "palabras": [[6.1 + 0.8 * k, 6.6 + 0.8 * k, t] for k, t in enumerate(["sol", "mar", "luz", "voz"])]}
        sin, codigo = ejecutar({**orden, "nombre": "sin"})
        self.assertEqual(codigo, 0, sin)
        _, solo_voz = partituras.leer_notas(self.dir / sin[-1]["notas"])
        self.assertTrue(all(n[0] > 5.5 for n in solo_voz))
        self.assertEqual(partituras.leer_instrumental(self.dir / sin[-1]["notas"]), [])
        con, codigo = ejecutar({**orden, "nombre": "con", "instrumental": True})
        self.assertEqual(codigo, 0, con)
        archivo = self.dir / con[-1]["notas"]
        (_, notas), letra, tramos = partituras.leer_notas(archivo), partituras.leer_letra(archivo), partituras.leer_instrumental(archivo)
        self.assertEqual([n[2] for n in notas if partituras.es_instrumental(n[0], tramos)], [t for t, _ in intro])
        self.assertEqual(partituras.cantadas(notas, tramos), solo_voz)                       # la voz sale igual
        self.assertEqual([t for n, t in zip(notas, letra) if partituras.es_instrumental(n[0], tramos) and t], [])
        self.assertEqual([t for t in letra if t], ["sol", "mar", "luz", "voz"])
        xml = (self.dir / con[-1]["musicxml"]).read_text(encoding="utf-8")
        self.assertEqual((xml.count(">Instrumental<"), xml.count(">Voz<")), (1, 1))
        otra, codigo = ejecutar({"cmd": "regenerar", "notas": str(archivo), "carpeta": str(self.dir), "nombre": "otra"})
        self.assertEqual(partituras.leer_instrumental(self.dir / otra[-1]["notas"]), tramos)  # guardar no lo pierde
        # y para una partitura que ya existía, con el mismo resultado
        nuevas, codigo = ejecutar({"cmd": "instrumental", "cancion": str(self.dir / "cancion.wav"), "notas": str(self.dir / sin[-1]["notas"])})
        self.assertEqual((codigo, [n[2] for n in nuevas[-1]["nuevas"]]), (0, [t for t, _ in intro]))
        self.assertFalse(list(rutas.TEMP.glob("sin-voz-*")))

    def test_ritmos_irregulares_no_generan_tresillos(self):
        """Regresión: los tresillos que deducía la conversión hacían que MuseScore se cerrase al abrir el archivo."""
        notas = [[i / 3 * 0.5, (i + 1) / 3 * 0.5, 60 + i % 5, 0.7] for i in range(24)] + [[4.1, 4.37, 72, 0.7], [4.43, 5.0, 74, 0.7]]
        partituras.guardar_notas(self.dir / "irregular.json", 120, notas)
        eventos, codigo = ejecutar({"cmd": "regenerar", "notas": str(self.dir / "irregular.json"), "carpeta": str(self.dir), "nombre": "irregular"})
        self.assertEqual(codigo, 0, eventos)
        xml = (self.dir / eventos[-1]["musicxml"]).read_text(encoding="utf-8")
        self.assertNotIn("<tuplet", xml)
        self.assertNotIn("<time-modification", xml)
        self.assertGreater(xml.count("<note"), 10)

    def test_audio_troceado_conserva_la_continuidad_temporal(self):
        """Con trozos de 2 s, una nota de 3 s cruza un corte: debe salir una sola nota y los tiempos reales."""
        wav = escribir_wav(self.dir / "larga.wav", [(60, 1.0), (67, 3.0), (72, 1.5)])
        eventos, codigo = ejecutar({"cmd": "transcribir", "audio": str(wav), "carpeta": str(self.dir), "nombre": "larga", "trozo_s": 2})
        self.assertEqual(codigo, 0, eventos)
        _, notas = partituras.leer_notas(self.dir / eventos[-1]["notas"])
        self.assertEqual([n[2] for n in notas], [60, 67, 72])
        for (inicio, final, _, _), (ei, ef) in zip(notas, [(0, 1), (1, 4), (4, 5.5)]):
            self.assertAlmostEqual(inicio, ei, delta=0.08)
            self.assertAlmostEqual(final, ef, delta=0.12)

    def test_silencio_no_inventa_notas_y_conserva_el_audio(self):
        import numpy as np
        import soundfile as sf
        wav = self.dir / "silencio.wav"
        sf.write(wav, np.zeros(44100 * 2, dtype="float32"), 44100, subtype="PCM_16")
        eventos, codigo = ejecutar({"cmd": "transcribir", "audio": str(wav), "carpeta": str(self.dir), "nombre": "silencio"})
        self.assertEqual(codigo, 1)
        self.assertEqual(eventos[-1]["t"], "error")
        self.assertIn("ninguna nota", eventos[-1]["msg"])
        self.assertEqual(sorted(p.name for p in self.dir.iterdir()), ["proyectos", "silencio.wav"])

    def test_archivo_ilegible_da_error_explicado_y_ningun_resultado(self):
        falso = self.dir / "no es audio.wav"
        falso.write_text("esto no es un WAV")
        eventos, codigo = ejecutar({"cmd": "transcribir", "audio": str(falso), "carpeta": str(self.dir), "nombre": "x"})
        self.assertEqual(codigo, 1)
        self.assertEqual(eventos[-1]["t"], "error")
        self.assertEqual(list(self.dir.glob("x*")), [])

    def test_cancelar_detiene_el_motor_y_no_deja_resultados_a_medias(self):
        wav = escribir_wav(self.dir / "larga.wav", [(m, 0.5) for m in ESCALA] * 4)
        fin, datos = threading.Event(), {}
        t = tareas.Tarea("partitura_libre.workers.notas",
                         [json.dumps({"cmd": "transcribir", "audio": str(wav), "carpeta": str(self.dir), "nombre": "cancelada"})],
                         "partituras", None, lambda c, cancelada: (datos.update(c=c, cancelada=cancelada), fin.set()))
        time.sleep(1.0)
        inicio = time.monotonic()
        t.cancelar()
        self.assertTrue(fin.wait(10))
        self.assertLess(time.monotonic() - inicio, 5)
        self.assertTrue(datos["cancelada"])
        self.assertFalse(t.viva())
        tareas.limpiar_parciales(self.dir)
        self.assertEqual(list(self.dir.glob("cancelada*")), [])
        self.assertTrue(wav.exists())


class Silabas(unittest.TestCase):
    def test_silabas_del_espanol(self):
        from partitura_libre.silabas import silabas
        casos = {"beberé": "be-be-ré", "¿Cuántas": "¿Cuán-tas", "todavía": "to-da-ví-a", "agua": "a-gua", "construir": "cons-truir",
                 "perro": "pe-rro", "calle": "ca-lle", "noche": "no-che", "caer": "ca-er", "país": "pa-ís", "hoy": "hoy", "y": "y",
                 "querer?": "que-rer?", "Miguel": "Mi-guel", "pingüino": "pin-güi-no", "instrumento": "ins-tru-men-to",
                 "aeropuerto": "a-e-ro-puer-to", "ahora": "a-ho-ra", "transporte": "trans-por-te", "izquierda": "iz-quier-da"}
        for palabra, esperado in casos.items():
            self.assertEqual("-".join(silabas(palabra)), esperado, palabra)

    def test_la_letra_silabeada_va_al_musicxml_enlazada_y_vuelve_igual(self):
        import tempfile
        from pathlib import Path
        from partitura_libre import rutas
        rutas.TEMP.mkdir(exist_ok=True)
        with tempfile.TemporaryDirectory(dir=rutas.TEMP) as d:
            notas = [[i * 0.5, i * 0.5 + 0.5, 60 + 2 * i, 0.7] for i in range(4)]
            partituras.guardar_notas(Path(d) / "n.json", 120, notas, ["be-", "be-", "ré", "sí"])
            ev, codigo = ejecutar({"cmd": "regenerar", "notas": str(Path(d) / "n.json"), "carpeta": d, "nombre": "s"})
            self.assertEqual(codigo, 0, ev)
            raiz = ET.parse(Path(d) / ev[-1]["musicxml"]).getroot()
            self.assertEqual([(l.findtext("syllabic"), l.findtext("text")) for l in raiz.iter("lyric")],
                             [("begin", "be"), ("middle", "be"), ("end", "ré"), ("single", "sí")])
            ev2, _ = ejecutar({"cmd": "importar", "partitura": str(Path(d) / ev[-1]["musicxml"]), "carpeta": d, "nombre": "r"})
            self.assertEqual(partituras.leer_letra(Path(d) / ev2[-1]["notas"]), ["be-", "be-", "ré", "sí"])


class Tonalidad(unittest.TestCase):
    def test_detecta_la_tonalidad_de_escalas_conocidas(self):
        escala = lambda tonica, pasos: [[i * 0.5, i * 0.5 + 0.5, tonica + p, .7] for i, p in enumerate(pasos)] + [[4.0, 6.0, tonica, .7]]
        mayor, menor = [0, 2, 4, 5, 7, 9, 11, 12], [0, 2, 3, 5, 7, 8, 10, 12]
        self.assertEqual(partituras.tonalidad(escala(60, mayor)), (0, "Do mayor"))
        self.assertEqual(partituras.tonalidad(escala(62, mayor)), (2, "Re mayor"))
        self.assertEqual(partituras.tonalidad(escala(65, mayor)), (-1, "Fa mayor"))
        self.assertEqual(partituras.tonalidad(escala(70, mayor)), (-2, "Si♭ mayor"))
        self.assertEqual(partituras.tonalidad(escala(57, menor)), (0, "La menor"))
        self.assertEqual(partituras.tonalidad(escala(62, menor)), (-1, "Re menor"))
        self.assertEqual(partituras.tonalidad([]), (0, "Do mayor"))

    def test_deletreo_segun_la_armadura(self):
        self.assertEqual(partituras.solfeo(70, 0), "La♯")        # sin armadura, sostenidos (como hasta ahora)
        self.assertEqual(partituras.solfeo(70, -1), "Si♭")       # en Fa mayor, Si bemol
        self.assertEqual(partituras.solfeo(66, 2), "Fa♯")
        self.assertEqual(partituras.solfeo(68, -3), "La♭")       # en Mi♭ mayor
        self.assertEqual(partituras.solfeo(61, -2), "Re♭")       # nota ajena en tonalidad de bemoles: bemol
        self.assertEqual(partituras.nombre_nota(71, -6), "Do♭5")  # Do bemol: la octava es la de Do
        self.assertEqual(partituras.alteraciones(3), {3: 1, 0: 1, 4: 1})
        self.assertEqual(partituras.alteraciones(-2), {6: -1, 2: -1})
        self.assertEqual(partituras.posicion(70, "sol", -1), (4, False))   # Si♭4 en la línea central, sin sostenido
        self.assertEqual(partituras.posicion(70, "sol", 0), (3, True))     # La♯4 en el segundo espacio


class ArmaduraEnLaHoja(unittest.TestCase):
    def test_posiciones_estandar_de_la_armadura_en_cada_clave(self):
        from partitura_libre.ui.pentagrama import ARMADURA_SOL, DESPLAZA_CLAVE

        def posiciones(clave, signo):
            desplaza, maximo = DESPLAZA_CLAVE[clave]
            salida = []
            for letra, octava in ARMADURA_SOL[signo]:
                pos = octava * 7 + letra - 30 + desplaza
                salida.append(pos - 7 if pos > maximo else pos + 7 if pos < -1 else pos)
            return salida
        # 0 = línea inferior, 8 = superior. Posiciones de los manuales de solfeo:
        self.assertEqual(posiciones("sol", 1), [8, 5, 9, 6, 3, 7, 4])
        self.assertEqual(posiciones("sol", -1), [4, 7, 3, 6, 2, 5, 1])
        self.assertEqual(posiciones("fa", 1), [6, 3, 7, 4, 1, 5, 2])
        self.assertEqual(posiciones("fa", -1), [2, 5, 1, 4, 0, 3, -1])
        self.assertEqual(posiciones("do3", 1), [7, 4, 8, 5, 2, 6, 3])
        self.assertEqual(posiciones("do4", 1), [2, 6, 3, 7, 4, 8, 5])


class Notacion(unittest.TestCase):
    def test_posicion_de_las_notas_en_cada_clave(self):
        # Hechos de solfeo: la clave da nombre a su línea (0 = línea inferior, 2 = segunda, 8 = superior).
        self.assertEqual(partituras.posicion(67, "sol"), (2, False))    # Sol4 en la 2.ª línea
        self.assertEqual(partituras.posicion(60, "sol"), (-2, False))   # Do4 en la primera línea adicional inferior
        self.assertEqual(partituras.posicion(77, "sol"), (8, False))    # Fa5 en la 5.ª línea
        self.assertEqual(partituras.posicion(53, "fa"), (6, False))     # Fa3 en la 4.ª línea
        self.assertEqual(partituras.posicion(60, "fa"), (10, False))    # Do4 en la primera adicional superior
        self.assertEqual(partituras.posicion(60, "do3"), (4, False))    # Do4 en la 3.ª línea
        self.assertEqual(partituras.posicion(60, "do4"), (6, False))    # Do4 en la 4.ª línea
        self.assertEqual(partituras.posicion(66, "sol"), (1, True))     # Fa♯4: primer espacio, con sostenido
        self.assertEqual(partituras.posicion(59, "sol")[0], partituras.posicion(60, "sol")[0] - 1)  # Si-Do: un solo paso

    def test_compases_y_duracion_de_las_figuras(self):
        self.assertEqual([partituras.compas(t, 120) for t in (0.0, 1.8, 2.0, 3.8, 4.0)], [0, 0, 1, 1, 2])   # 4/4 a 120: un compás = 2 s
        self.assertEqual(partituras.compas(1.99, 120), 1)        # un inicio casi en la barra pertenece al compás siguiente
        self.assertEqual(partituras.compas(4.0, 60), 1)
        for fig in partituras.NEGRAS:                            # ida y vuelta figura <-> segundos
            self.assertEqual(partituras.figura(partituras.segundos_de(fig, 96), 96), fig)

    def test_los_compases_se_ajustan_a_los_pulsos_de_la_musica(self):
        def musica(paso, n=300, por_compas=4, primero=1):
            t, pulsos = 0.7, []
            for k in range(n):
                pulsos.append(round(t + (k * 7 % 3 - 1) * 0.01, 2))             # el detector tiembla ±10 ms
                t += paso(k)
            return pulsos, pulsos[primero::por_compas]
        for nombre, paso, visibles in (("fijo", lambda k: 0.5, 1), ("otro", lambda k: 60 / 155.6, 1), ("cambia", lambda k: 0.5 if k < 153 else 0.6, 2)):
            pulsos, primeros = musica(paso)
            for quita, pon in (((), ()), ((40, 43, 90, 200), (60, 220))):          # y a veces se salta un pulso o inventa otro
                oidos = sorted([t for k, t in enumerate(pulsos) if k not in quita] + [pulsos[k] + 0.2 for k in pon])
                tempos = partituras.rejilla(oidos, [t for t in primeros if t in oidos])
                self.assertEqual(sum(t[2] is not None for t in tempos), visibles, nombre)
                self.assertLessEqual(tempos[0][0], 0)
                for k, t in enumerate(pulsos):
                    q = partituras.negras_en(t, tempos)
                    self.assertLess(abs(q - round(q)), 0.2, (nombre, k))
                    self.assertEqual(round(q) % 4 == 0, k % 4 == 1, (nombre, k))
                for t in tempos:                                                # los cambios, siempre en una barra de compás
                    self.assertAlmostEqual(partituras.negras_en(t[0], tempos) % 4, 0, places=2) if t is tempos[0] else \
                        self.assertLess(min(partituras.negras_en(t[0], tempos) % 4, 4 - partituras.negras_en(t[0], tempos) % 4), 0.01)
        pulsos, primeros = musica(lambda k: 0.625)                                # partes contadas al doble, y perdido al cambiar
        oidos = sorted(pulsos + [(a + b) / 2 for k, (a, b) in enumerate(zip(pulsos, pulsos[1:])) if 40 <= k < 90 or 160 <= k < 220])
        oidos = [t for k, t in enumerate(oidos) if k not in (38, 41, 141, 142, 215, 217, 336)]
        tempos = partituras.rejilla(oidos, [t for t in primeros if t in oidos])
        self.assertTrue(all(abs(t[1] - 96) < 0.5 for t in tempos), tempos)        # 96 toda la canción, sin saltos falsos
        self.assertGreater(partituras.en_su_sitio(primeros, tempos), 0.95)
        self.assertLessEqual(tempos[0][0], 0)
        fija = partituras._rejilla_fija(oidos, primeros)
        self.assertEqual(len(fija), 1)
        self.assertAlmostEqual(fija[0][1], 96, delta=0.1)
        self.assertGreater(partituras.en_su_sitio(primeros, fija), 0.95)
        self.assertTrue(-4 * 0.625 < fija[0][0] <= 0)                             # empieza en el compás en que empieza el audio
        self.assertEqual(partituras.sin_dobles(pulsos, primeros), pulsos)
        self.assertIsNone(partituras.rejilla(*musica(lambda k: 0.5, por_compas=3)))   # un vals no se fuerza a 4
        self.assertIsNone(partituras.rejilla(*musica(lambda k: 0.5, n=20)))
        self.assertIsNone(partituras.rejilla(*musica(lambda k: (0.3, 0.5, 0.9)[k * k % 7 % 3])))
        self.assertIsNone(partituras.rejilla([], []))

    def test_el_comienzo_de_los_compases_no_se_pierde_al_guardar_ni_al_cambiar_el_tempo(self):
        T = [[-0.5551, 155.746393, ""], [30.2646, 156.2, None]]
        T[1][0] = round(partituras.segundos_en(80, T[:1]), 4)
        notas = [[1.0, 1.3, 60, 0.7], [40.0, 40.3, 62, 0.7]]
        with tempfile.TemporaryDirectory() as d:
            for tempos in (T[:1], T):
                partituras.guardar_notas(Path(d) / "n.json", tempos[0][1], notas, tempos=tempos, repeticiones=[])
                self.assertEqual(partituras.leer_tempos(Path(d) / "n.json"), tempos)
                self.assertEqual(partituras.repeticiones_validas(partituras.leer_repeticiones(Path(d) / "n.json"), tempos), [])
        self.assertEqual(partituras.leer_marca("Con brío 156", 155.746393), ("Con brío", 155.746393))   # se ve 156: no se ha tocado
        self.assertEqual(partituras.poner_tempo(T, -0.5, 155.746393, "Con brío"), [[-0.5551, 155.746393, "Con brío"], T[1]])
        self.assertEqual(partituras.poner_tempo(T, 0.2, 120), [[-0.5551, 120, ""]])          # otra velocidad: sin el ajuste fino
        self.assertAlmostEqual(partituras.a_compas(T[1][0] + 0.001, T), T[1][0], places=3)
        self.assertEqual(partituras.compases_de_cambio(T), set())

    def test_no_se_pone_delante_un_compas_casi_vacio(self):
        """Si el primer tiempo suena justo al empezar el audio, el primer compás empieza ahí."""
        for inicio, esperado in ((0.06, 0.06), (0.25, 0.25), (0.8, 0.8 - 2.5)):
            pulsos = [round(inicio + k * 0.625, 4) for k in range(120)]
            for tempos in (partituras.rejilla(pulsos, pulsos[::4]), partituras._rejilla_fija(pulsos, pulsos[::4])):
                self.assertAlmostEqual(tempos[0][0], esperado, delta=0.02)
                self.assertEqual(partituras.tempos_de(tempos[0][1], tempos), tempos)
                self.assertEqual(partituras.negras_en(0.0, [[0.2, 96, ""]]), 0.0)          # lo anterior va al principio del primero
                self.assertEqual(round(partituras.negras_en(inicio + 2.5, tempos)) % 4, 0)
        self.assertEqual(partituras.ritmo([[0.0, 0.5, 60, 0.7]], [[0.2, 120, ""]])[0][0], 0.0)
        self.assertEqual(partituras.tempos_de(120, [[4.0, 90, ""]])[0], [0.0, 120, ""])     # un cambio posterior no es el principio

    def test_linea_aguda_de_los_instrumentos(self):
        linea = [[k * 0.5, k * 0.5 + 0.45, t, 0.5] for k, t in enumerate([76, 74, 72, 74, 76, 76, 77, 76])]
        acordes = [[k * 1.0, k * 1.0 + 0.9, t, 0.6] for k in range(4) for t in (48, 60, 64)]
        sueltas = [[4.1, 4.5, 50, 0.6]]                                           # el bajo solo, cuando la línea calla
        self.assertEqual([n[2] for n in partituras.linea_aguda(linea + acordes + sueltas)], [n[2] for n in linea])
        armonicos = [[k * 0.5, k * 0.5 + 0.45, linea[k][2] + 19, 0.3] for k in (1, 2, 5, 6)]   # parecen más agudos que la melodía
        self.assertEqual([n[2] for n in partituras.linea_aguda(linea + acordes + armonicos)], [n[2] for n in linea])
        self.assertEqual(partituras.linea_aguda([]), [])
        notas = [[10.0, 10.5, 60, 0.7], [11.0, 12.0, 62, 0.7], [17.0, 18.0, 64, 0.7]]
        self.assertEqual(partituras.sin_voz(notas, 30.0), [(0.0, 10.0), (12.0, 17.0), (18.0, 30.0)])
        self.assertEqual(partituras.sin_voz(notas, 20.0), [(0.0, 10.0), (12.0, 17.0)])       # menos de 4 s es un respiro
        self.assertEqual(partituras.sin_voz([], 3.0), [])
        tramos = [[0.5, 9.0], [12.5, 16.0]]
        self.assertEqual(partituras.rotulos([[0.5, 1, 70, 0.5], *notas, [12.5, 13, 70, 0.5]], tramos),
                         [(0.5, "Instrumental"), (10.0, "Voz"), (12.5, "Instrumental"), (17.0, "Voz")])
        self.assertEqual(partituras.cantadas([[0.5, 1, 70, 0.5], *notas], tramos), notas)
        self.assertEqual(partituras.cantadas([[0.5, 1, 70, 0.5]], tramos), [[0.5, 1, 70, 0.5]])

    def test_elegir_repeticiones(self):
        def elegir(musica, **k):   # una letra por compás; «.» no es igual a nada
            return partituras.elegir_repeticiones(len(musica), lambda i, j: musica[i] == musica[j] != ".", **k)
        self.assertEqual(elegir("xABCDABCDy"), [[1, 5, 4, []]])
        self.assertEqual(elegir("ABCABC"), [])                                  # ahorra poco
        self.assertEqual(elegir("ABCDEFGHABxDEFGH"), [[0, 8, 8, [2]]])           # un compás distinto: 1.ª y 2.ª vez
        self.assertEqual(elegir("ABCDEFGHAxyzEFGH"), [])                        # demasiados distintos
        self.assertEqual(elegir("ABCDxBCD"), [])                                # tiene que empezar igual
        self.assertEqual(elegir("ABCDEFGH12ABCDEFGH34ABCDEFGH"), [[0, 10, 10, [8, 9]], [0, 20, 8, []]])   # dos finales, y vuelve
        self.assertEqual(elegir("ABCDEFGH1234567ABCDEFGH89.....ABCDEFGH"), [[0, 15, 8, []], [0, 30, 8, []]])   # estribillo suelto
        # Dos llamadas largas ahorran más que la 𝄆 𝄇 que las impediría (pasó en una canción real: 19 compases frente a 7)
        self.assertEqual(elegir("..ABCDEFGHIJKL....." + "ABCDEFGHIJKL" + "EFGHIJKL"), [[2, 19, 12, []], [6, 31, 8, []]])
        self.assertEqual(elegir("ABCDEFGH" * 4), [[0, 16, 16, []]])
        self.assertEqual(elegir("ABCDEFG1ABCDEFG2"), [[0, 8, 8, [7]]])           # la clásica 1.ª y 2.ª casilla
        self.assertEqual(elegir("ABCDABCD", sin_unir={5}), [])                  # no se esconde un cambio de tempo
        T = [[0.0, 120, ""]]
        frase = lambda t0, tono=60: [[t0 + k * 0.5, t0 + k * 0.5 + 0.5, 60 + k % 7, 0.7] for k in range(15)] + [[t0 + 7.5, t0 + 8, tono, 0.7]]
        self.assertEqual(partituras.repeticiones_escritas(frase(0) + frase(8), T), [[0, 4, 4, []]])
        self.assertEqual(partituras.repeticiones_escritas(frase(0) + frase(8, 61), T), [])         # a mano, ni una nota distinta
        self.assertEqual(partituras.repeticiones_escritas([], T), [])
        self.assertTrue(partituras.misma_letra(["me ", "o-", "freces ", "dinero"], ["no ", "o", "freces ", "dinero"]))
        self.assertFalse(partituras.misma_letra(["1 ", "2 ", "3"], ["4 ", "5 ", "6"]))
        self.assertFalse(partituras.misma_letra(["Quién se puede reír"], ["sé que tú me quieres"]))
        self.assertTrue(partituras.misma_letra(["algo"], []))                   # sin letra que escribir

    def test_posicion_y_nota_son_inversas_y_los_silencios_llenan_el_hueco(self):
        for clave in partituras.CLAVES:
            for midi in (36, 48, 60, 62, 64, 65, 67, 69, 71, 72, 84):      # notas naturales
                self.assertEqual(partituras.midi_de(partituras.posicion(midi, clave)[0], clave), midi)
        self.assertEqual(partituras.midi_de(2, "sol"), 67)                 # clic en la 2.ª línea en clave de Sol = Sol4
        self.assertEqual(partituras.figuras(0, 1.5, True), [(0, "negra", False), (1, "corchea", False)])
        self.assertEqual(partituras.figuras(0.5, 2, True), [(0.5, "corchea", False), (1.0, "negra", False)])   # cada uno en su pulso
        self.assertEqual(partituras.figuras(4, 8, True), [(4, "redonda", False)])
        self.assertEqual(partituras.figuras(1, 1, True), [])
        self.assertEqual(partituras.figuras(3, 5.25), [(3, "negra", False), (4, "negra", False), (5, "semicorchea", False)])   # sin cruzar la barra
        for n in range(1, 60):                                             # cualquier hueco o nota se llena exactamente
            for desde in range(16):
                for silencio in (False, True):
                    figs = partituras.figuras(desde / 4, (desde + n) / 4, silencio)
                    self.assertEqual(sum(partituras.NEGRAS[f] * (1.5 if pt else 1) for _q, f, pt in figs), n / 4)

    def test_descripcion_de_una_nota(self):
        self.assertEqual(partituras.descripcion([1.2, 1.7, 67, 0.7], 120), "Sol4 · negra · empieza en 1,20 s · dura 0,50 s")
        self.assertEqual(partituras.descripcion([0.0, 0.75, 66, 0.7], 120, "sol"), "Fa♯4 · negra con puntillo · empieza en 0,00 s · dura 0,75 s · «sol»")

    def test_puntillo_y_teclas_de_nota(self):
        self.assertEqual(partituras.figura_y_puntillo(0.75, 120), ("negra", True))      # negra con puntillo a 120 = 0,75 s
        self.assertEqual(partituras.figura_y_puntillo(0.5, 120), ("negra", False))
        self.assertEqual(partituras.figura_y_puntillo(0.37, 120), ("negra", False))     # imprecisión de un audio: sin puntillo
        for fig in ("blanca", "negra", "corchea", "semicorchea"):
            self.assertEqual(partituras.figura_y_puntillo(partituras.segundos_de(fig, 90, True), 90), (fig, True))
        # escribir «Do Re Mi Fa Sol La Si Do» con el teclado sube por grados: cada nota, la más cercana a la anterior
        tono, escala = 60, []
        for letra in "DEFGABC":
            tono = partituras.tono_cercano(letra, tono)
            escala.append(tono)
        self.assertEqual(escala, [62, 64, 65, 67, 69, 71, 72])
        self.assertEqual(partituras.tono_cercano("G", 60), 55)     # Sol más cercano al Do4: el de abajo (una cuarta), no el de arriba (una quinta)
        self.assertEqual(partituras.tono_cercano("c", 61), 60)

    def test_clave_automatica_entre_sol_fa_y_do(self):
        clave = lambda tonos: partituras.clave_adecuada([[i, i + 0.5, t, .7] for i, t in enumerate(tonos)])
        self.assertEqual(clave([67, 72, 76, 79, 84]), "sol")             # violín, flauta, voz de soprano
        self.assertEqual(clave([40, 43, 45, 48, 50]), "fa")              # contrabajo, voz de bajo
        self.assertEqual(clave([50, 52, 55, 57, 60, 62]), "fa")         # Re3–Re4: Fa, con solo una línea adicional
        self.assertEqual(clave([52, 55, 57, 60, 64, 67, 69]), "do3")    # Mi3–La4 (viola): ni Sol ni Fa caben; Do en 3.ª
        self.assertEqual(clave([]), "sol")

    def test_cambios_de_tempo(self):
        T = partituras.tempos_de(120, [[8.0, 60, ""]])                       # 120 los primeros 8 s (16 negras), luego 60
        self.assertEqual(partituras.negras_en(10, T), 18.0)
        self.assertEqual(partituras.segundos_en(18, T), 10.0)
        self.assertEqual(partituras.a_compas(13, T), 12.0)                   # el compás 6 empieza en el segundo 12
        self.assertEqual(partituras.poner_tempo(T, 13, 90, "Andante")[-1], [12.0, 90, "Andante"])
        self.assertEqual(partituras.poner_tempo(T, 9, 0), [[0.0, 120, ""]])   # quitar el cambio de ese compás
        self.assertEqual(partituras.poner_tempo(T, 1, 100), [[0.0, 100, ""], [8.0, 60, ""]])
        # detección: un cambio claro que se mantiene; las oscilaciones y un doble suelto no cuentan
        self.assertEqual(partituras.cambios_de_tempo([100, 101, 99, 100, 130, 131, 129, 130], 100), [[0.0, 100, ""], [60.0, 130, ""]])
        self.assertEqual(partituras.cambios_de_tempo([100, 102, 98, 200, 101, 99], 100), [[0.0, 100, ""]])
        self.assertEqual([partituras.indicacion(b) for b in (50, 70, 99, 110, 130, 190)],
                         ["Largo", "Adagio", "Andante", "Moderato", "Allegro", "Presto"])
        self.assertEqual(partituras.marca_tempo(130, "Con brío"), "Con brío ♩ = 130")
        # lo que se escribe sobre la marca: texto, velocidad o las dos cosas
        self.assertEqual(partituras.leer_marca("Con brío", 99), ("Con brío", 99))
        self.assertEqual(partituras.leer_marca("Allegro 130", 99), ("", 130))          # «Allegro» es el de 130: automático
        self.assertEqual(partituras.leer_marca("Lento ♩ = 60", 99), ("Lento", 60))
        self.assertEqual(partituras.leer_marca("♩ = 120", 99), ("", 120))
        self.assertEqual(partituras.leer_marca("Andante ♩ = 99", 99), ("", 99))

    def test_acorde_de_un_cromagrama(self):
        croma = lambda *pcs: [1.0 if i in pcs else 0.05 for i in range(12)]
        self.assertEqual(partituras.acorde(croma(0, 4, 7)), (0, ""))                # Do mayor
        self.assertEqual(partituras.acorde(croma(9, 0, 4)), (9, "m"))               # La menor
        self.assertIsNone(partituras.acorde([1.0] * 12))                            # ruido: ningún acorde
        self.assertEqual(partituras.nombre_acorde(10, "", -2), "Si♭")
        self.assertEqual(partituras.nombre_acorde(6, "m", 2), "Fa♯m")
        # un trozo suelto distinto entre dos iguales es ruido; el silencio no lleva acorde
        trozos = [croma(0, 4, 7), croma(0, 4, 7), croma(2, 5, 9), croma(0, 4, 7), [0.0] * 12, croma(7, 11, 2)]
        self.assertEqual(partituras.acordes(trozos, 1.0), [[0.0, 0, ""], [5.0, 7, ""]])
        voz = lambda tonos: partituras.clave_adecuada([[i, i + 0.5, t, .7] for i, t in enumerate(tonos)], voz=True)
        self.assertEqual(voz([45, 48, 50, 51, 53, 55]), "sol8")           # voz grave cantando: Sol 8ª baja, nunca Fa
        self.assertEqual(voz([62, 64, 67, 69, 72]), "sol")                # voz aguda: Sol

    def test_nombres_figuras_acordes_y_clave_automatica(self):
        self.assertEqual([partituras.solfeo(m) for m in (60, 62, 64, 65, 67, 69, 71, 73)], ["Do", "Re", "Mi", "Fa", "Sol", "La", "Si", "Do♯"])
        self.assertEqual([partituras.figura(s, 120) for s in (2.0, 1.0, 0.5, 0.25, 0.12)], ["redonda", "blanca", "negra", "corchea", "semicorchea"])
        self.assertEqual(partituras.figura(1.0, 60), "negra")           # a 60 pulsos/min un segundo es una negra
        self.assertEqual(partituras.figura(0.37, 120), "negra")         # una negra detectada algo corta sigue siendo negra
        notas = [[0.5, 1.0, 64, .7], [0.0, 0.5, 60, .7], [0.52, 1.0, 67, .7], [0.5, 1.0, 60, .7]]
        self.assertEqual(partituras.columnas(notas), [[1], [3, 0, 2]])  # un acorde Do-Mi-Sol tras un Do suelto
        self.assertEqual(partituras.clave_adecuada([[0, 1, m, .7] for m in (60, 64, 67)]), "sol")
        self.assertEqual(partituras.clave_adecuada([[0, 1, m, .7] for m in (40, 43, 48)]), "fa")


class MelodiaCantada(unittest.TestCase):
    def test_una_sola_linea_gana_la_nota_mas_fuerte_y_se_quitan_los_restos(self):
        notas = [[0.0, 1.0, 60, 0.8], [0.0, 1.0, 72, 0.3],      # octava fantasma, más débil: fuera
                 [0.95, 1.5, 62, 0.9],                          # pisa el final del Do: el Do se acorta hasta 0,95
                 [1.5, 1.53, 64, 0.9],                          # resto de 30 ms: fuera
                 [1.6, 2.0, 65, 0.7], [2.03, 2.5, 65, 0.7]]     # misma nota partida por un respiro: se une
        self.assertEqual(partituras.melodia(notas), [[0.0, 0.95, 60, 0.8], [0.95, 1.6, 62, 0.9], [1.6, 2.5, 65, 0.7]])
        self.assertEqual(partituras.melodia([[0.0, 0.5, 60, 0.7], [1.0, 1.5, 62, 0.7]]),          # un silencio de verdad se respeta
                         [[0.0, 0.5, 60, 0.7], [1.0, 1.5, 62, 0.7]])

    def test_la_partitura_manda_las_notas_no_cambian(self):
        notas = [[0.0, 1.5, 67, 0.7], [1.5, 2.0, 69, 0.7], [2.0, 2.4, 71, 0.7], [5.0, 5.5, 72, 0.7]]
        # «beré» se canta mientras sigue el Sol de «no»: lo comparten. Igual «la» y «to» en el La.
        # «hola» no suena con ninguna nota: se añade a la sílaba anterior para no perderla.
        palabras = [[0.0, 0.3, "no"], [1.0, 1.3, "beré"], [1.55, 1.7, "la"], [1.7, 1.9, "to"], [2.05, 2.3, "mas"], [8.0, 8.3, "hola"]]
        notas2, letra = partituras.letra_cantada(notas, palabras)
        self.assertEqual(notas2, notas)                                  # ni divididas, ni creadas, ni quitadas
        self.assertEqual(letra, ["no beré", "la to", "mas hola", ""])
        self.assertEqual(partituras.letra_cantada(notas, []), (notas, ["", "", "", ""]))
        self.assertEqual(partituras.letra_cantada([], palabras), ([], []))

    def test_las_silabas_ocupan_las_notas_que_suenan_y_las_libres_que_siguen(self):
        notas = [[0, 0.4, 60, .7], [0.4, 0.6, 62, .7], [0.6, 0.8, 64, .7], [0.8, 1.0, 65, .7], [3, 3.2, 67, .7]]
        self.assertEqual(partituras.letra_cantada(notas, [[0, 0.3, "todavía"], [3, 3.1, "me"]])[1], ["to-", "da-", "ví-", "a", "me"])
        corta = [[0, 0.3, 60, .7], [0.3, 0.5, 62, .7]]           # sin sitio para todas las sílabas: van juntas
        self.assertEqual(partituras.letra_cantada(corta, [[0, 0.2, "tomaste"], [0.3, 0.4, "sin"]])[1], ["tomaste", "sin"])

    def test_notas_de_sobra_en_una_palabra_quedan_sin_texto_melisma(self):
        notas = [[0.0, 0.3, 60, .7], [0.3, 0.6, 62, .7], [0.6, 0.9, 64, .7]]
        self.assertEqual(partituras.letra_cantada(notas, [[0.0, 0.9, "sol"]])[1], ["sol", "", ""])

    def test_la_letra_nunca_retrocede_ni_se_pierde(self):
        notas = [[0.0, 0.4, 60, .7], [0.5, 0.9, 62, .7], [1.0, 1.4, 64, .7], [1.5, 1.9, 65, .7]]
        _, letra = partituras.letra_cantada(notas, [[0.0, 0.4, "se"], [0.5, 0.9, "perdió"], [0.6, 0.8, "juventud"]])
        self.assertEqual(letra, ["se", "perdió juventud", "", ""])

    def test_caso_real_no_bebere(self):
        notas = [[3.86, 4.22, 54, 0.6], [4.23, 4.45, 55, 0.4], [4.59, 5.0, 54, 0.6]]
        notas2, letra = partituras.letra_cantada(notas, [[3.86, 4.0, "no"], [4.0, 4.3, "beberé"], [4.6, 4.8, "y"]])
        self.assertEqual((notas2, letra), (notas, ["no", "beberé", "y"]))


class LetraEscritaAMano(unittest.TestCase):
    def test_se_reparte_en_silabas_una_por_nota(self):
        self.assertEqual(partituras.unidades("¿Cuántas veces dijiste?"), ["¿Cuán-", "tas", "ve-", "ces", "di-", "jis-", "te?"])
        self.assertEqual(partituras.unidades("no be-be-ré"), ["no", "be-", "be-", "ré"])      # la división escrita manda
        self.assertEqual(partituras.repartir_texto("can-ta-re sol", 6), (["can-", "ta-", "re", "sol"], 0))
        self.assertEqual(partituras.repartir_texto("a la mar", 5, desde=3), (["a", "la mar"], 1))   # sobran: juntas en la última
        self.assertEqual(partituras.repartir_texto("hola", 3, desde=3), ([], 2))
        self.assertEqual(partituras.juntar(["be-", "be-", "ré", "sí"]), "beberé sí")


class LetraBajoLasNotas(unittest.TestCase):
    NOTAS = [[0.0, 0.5, 60, .7], [0.5, 1.0, 62, .7], [1.0, 2.0, 64, .7], [1.0, 2.0, 52, .7], [3.0, 3.5, 65, .7]]

    def test_cada_palabra_va_a_la_nota_que_suena(self):
        palabras = [[0.05, 0.4, "Ho"], [0.55, 0.9, "la"], [1.1, 1.4, "mun"], [1.6, 1.9, "do"], [2.9, 3.3, "sí"]]
        self.assertEqual(partituras.asignar_letra(self.NOTAS, palabras), ["Ho", "la", "mun do", "", "sí"])
        # con dos notas a la vez la palabra va a la aguda (melodía), no al bajo; dos palabras en una nota larga se juntan

    def test_palabra_lejos_de_toda_nota_no_se_fuerza(self):
        self.assertEqual(partituras.asignar_letra(self.NOTAS, [[2.4, 2.6, "cerca"], [8.0, 8.5, "hablado"]]), ["", "", "cerca", "", ""])
        self.assertEqual(partituras.asignar_letra([], [[0, 1, "nada"]]), [])

    def test_guardar_y_leer_conserva_la_letra_junto_a_su_nota_aunque_se_reordene(self):
        import tempfile
        from pathlib import Path
        from partitura_libre import rutas
        rutas.TEMP.mkdir(exist_ok=True)
        with tempfile.TemporaryDirectory(dir=rutas.TEMP) as d:
            ruta = Path(d) / "n.json"
            partituras.guardar_notas(ruta, 100, [[2.0, 2.5, 64, .7], [0.0, 0.5, 60, .7], [1.0, 1.5, 62, .7]], ["tres", "uno"])
            self.assertEqual([n[2] for n in partituras.leer_notas(ruta)[1]], [60, 62, 64])
            self.assertEqual(partituras.leer_letra(ruta), ["uno", "", "tres"])
            partituras.guardar_notas(ruta, 100, [[0.0, 0.5, 60, .7]])
            self.assertEqual(partituras.leer_letra(ruta), [])


class Integracion(unittest.TestCase):
    def test_nota_que_cruza_trozos_se_alarga_y_no_se_duplica(self):
        hechas, ultima = [], {}
        # trozo 1: núcleo [0, 2), audio [0, 3)
        partituras.integrar(hechas, ultima, [[0.0, 1.0, 60, 0.7], [1.0, 2.6, 67, 0.8], [2.65, 3.0, 67, 0.5]], 0, 0, 2)
        self.assertEqual(hechas, [[0.0, 1.0, 60, 0.7], [1.0, 2.6, 67, 0.8]])   # el reataque del margen no cuenta
        # trozo 2: núcleo [2, 4), audio [1, 5): el Sol ya sonaba; un Do empieza en 3.99
        partituras.integrar(hechas, ultima, [[1.02, 4.0, 67, 0.8], [3.99, 5.0, 72, 0.6]], 1, 2, 4)
        # trozo 3: núcleo [4, fin), audio [3, 5.5): el mismo Do, visto ahora desde 4.01
        partituras.integrar(hechas, ultima, [[3.0, 4.0, 67, 0.8], [4.01, 5.5, 72, 0.9]], 3, 4, float("inf"))
        self.assertEqual(hechas, [[0.0, 1.0, 60, 0.7], [1.0, 4.0, 67, 0.8], [3.99, 5.5, 72, 0.9]])

    def test_en_vivo_sin_contexto_no_pierde_la_nota_que_empieza_en_el_corte(self):
        hechas, ultima = [], {}
        partituras.integrar(hechas, ultima, [[2.5, 2.98, 69, 0.7], [1.0, 3.0, 55, 0.7]], 0, 0, float("inf"))
        # segmento siguiente (empieza en 3.02): un Si nuevo y el Sol grave que seguía sonando
        partituras.integrar(hechas, ultima, [[3.03, 3.5, 71, 0.7], [3.03, 4.0, 55, 0.7]], 3.02, 3.02, float("inf"))
        self.assertEqual(sorted(hechas), [[1.0, 4.0, 55, 0.7], [2.5, 2.98, 69, 0.7], [3.03, 3.5, 71, 0.7]])

    def test_notas_repetidas_del_mismo_tono_siguen_separadas(self):
        hechas, ultima = [], {}
        partituras.integrar(hechas, ultima, [[0.0, 0.5, 60, 0.7], [0.5, 1.0, 60, 0.7], [1.0, 1.5, 60, 0.7]], 0, 0, 10)
        self.assertEqual(len(hechas), 3)

    def test_solo_se_quita_el_armonico_debil_y_simultaneo(self):
        fundamental, fantasma = [2.5, 3.0, 69, 0.76], [2.5, 2.7, 88, 0.30]   # 88 = tercer armónico de La4
        fuerte, despues, otra = [2.5, 3.0, 81, 0.70], [3.2, 3.4, 88, 0.30], [2.5, 2.7, 70, 0.30]
        notas = [fundamental, fantasma, fuerte, despues, otra]
        self.assertEqual(partituras.quitar_armonicos(notas), [fundamental, fuerte, despues, otra])


if __name__ == "__main__":
    unittest.main()
