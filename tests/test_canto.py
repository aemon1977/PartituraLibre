"""Notas de la voz con GAME (opcional): instalación, reparto del audio y vuelta a Basic Pitch. Las que usan el modelo
solo corren si está descargado (Ajustes → GAME)."""
import json
import subprocess
import sys
import unittest
import zipfile

from partitura_libre import canto, descargas, partituras, rutas
from tests.comun import Aislada, escribir_voz, escribir_wav
from tests.test_partitura_flujo import ejecutar

VOZ, NADA = 0.1, 0.0


class Instalacion(Aislada):
    def setUp(self):
        super().setUp()
        self.original = canto.CARPETA, canto.rutas.MODELOS, descargas.descargar
        canto.rutas.MODELOS = self.dir / "models"
        canto.CARPETA = canto.rutas.MODELOS / "canto"

    def tearDown(self):
        canto.CARPETA, canto.rutas.MODELOS, descargas.descargar = self.original
        super().tearDown()

    def paquete(self, piezas=canto.PIEZAS, prefijo="GAME/"):
        ruta = self.dir / "game.zip"
        with zipfile.ZipFile(ruta, "w") as z:
            for p in piezas:
                z.writestr(f"{prefijo}{p}.onnx", p)
            z.writestr("../../fuera.txt", "no")
            z.writestr("GAME/otro.py", "no")
        return ruta

    def test_solo_se_extrae_lo_necesario_y_dentro_de_su_carpeta(self):
        pedido = []

        def falsa(url, destino, progreso, cancelar, sha256):
            pedido.append((url, sha256))
            destino.parent.mkdir(parents=True, exist_ok=True)
            destino.write_bytes(self.paquete(prefijo="../../").read_bytes())
        descargas.descargar = falsa
        self.assertFalse(canto.instalado())
        canto.descargar()
        self.assertTrue(canto.instalado())
        self.assertEqual(pedido, [(canto.URL, canto.SHA256)])            # de la página oficial y con su suma comprobada
        self.assertEqual(sorted(f.name for f in canto.CARPETA.iterdir()), sorted([f"{p}.onnx" for p in canto.PIEZAS] + ["LICENCIA.txt"]))
        self.assertEqual([f.name for f in canto.rutas.MODELOS.iterdir()], ["canto"])   # sin restos
        self.assertFalse(list(self.dir.rglob("fuera.txt")) or list(self.dir.parent.glob("fuera.txt")))
        self.assertIn("BY-NC-SA", (canto.CARPETA / "LICENCIA.txt").read_text(encoding="utf-8"))
        canto.borrar()
        self.assertFalse(canto.instalado())

    def test_una_descarga_fallida_no_estropea_la_que_habia(self):
        canto.extraer(self.paquete(), canto.CARPETA)

        def incompleta(url, destino, *_):
            destino.write_bytes(self.paquete(canto.PIEZAS[:-1]).read_bytes())
        descargas.descargar = incompleta
        with self.assertRaises(OSError):
            canto.descargar()
        self.assertTrue(canto.instalado())
        self.assertEqual([f.name for f in canto.rutas.MODELOS.iterdir()], ["canto"])

    def test_antes_de_descargar_se_avisa_de_la_licencia(self):
        self.assertIn("NO COMERCIAL", canto.DETALLE)
        self.assertIn("BY-NC-SA 4.0", canto.DETALLE)
        self.assertTrue(canto.URL.startswith("https://github.com/openvpi/GAME/releases/"))


class Reparto(unittest.TestCase):
    def test_se_corta_en_los_silencios(self):
        segundos = lambda fuerza: [(round(a * canto.CUADRO_S, 2), round(b * canto.CUADRO_S, 2)) for a, b in canto.tramos(fuerza)]
        self.assertEqual(segundos([]), [])
        self.assertEqual(segundos([NADA] * 500), [])
        self.assertEqual(segundos([NADA] * 100 + [VOZ] * 100 + [NADA] * 200 + [VOZ] * 100 + [NADA] * 50), [(1.9, 4.1), (7.9, 10.1)])
        self.assertEqual(segundos([VOZ] * 100 + [NADA] * 5 + [VOZ] * 100), [(0.0, 4.1)])           # una consonante no corta
        self.assertEqual(segundos([VOZ] * 10 + [NADA] * 20 + [VOZ] * 100), [(0.0, 2.6)])           # una sílaba suelta, con lo que sigue

    def test_un_canto_seguido_se_parte_por_lo_mas_flojo_sin_perder_ni_repetir_nada(self):
        fuerza = [VOZ] * 5000
        for flojo in (1200, 2500, 3800):
            fuerza[flojo] = 0.02
        tramos = canto.tramos(fuerza)
        self.assertEqual((tramos[0][0], tramos[-1][1]), (0, 5000))
        self.assertTrue(all(b == c for (_, b), (c, _) in zip(tramos, tramos[1:])))
        self.assertTrue(all(0 < b - a <= canto.MAX_TRAMO_S / canto.CUADRO_S for a, b in tramos))
        self.assertEqual(tramos[0][1], 1200)

    def test_las_notas_repetidas_no_se_unen(self):
        """GAME separa dos notas del mismo tono donde cambia la sílaba: unirlas dejaría una sílaba sin nota."""
        notas = [[0.0, 0.5, 60, 0.7], [0.5, 1.0, 60, 0.7], [1.1, 1.5, 62, 0.7], [1.5, 1.55, 70, 0.7]]
        self.assertEqual(partituras.legato(notas), [[0.0, 0.5, 60, 0.7], [0.5, 1.1, 60, 0.7], [1.1, 1.5, 62, 0.7]])
        self.assertEqual(notas[1][1], 1.0)
        self.assertEqual(len(partituras.melodia(notas)), 2)


class EnLaPartitura(Aislada):
    def crear(self, nombre):
        voz = escribir_voz(self.dir / f"{nombre}.wav", [(60, 0.8), (64, 0.8), (67, 0.8), (72, 0.8)])
        eventos, codigo = ejecutar({"cmd": "transcribir", "audio": str(voz), "carpeta": str(self.dir), "nombre": nombre, "bpm": 75,
                                    "melodia": True, "palabras": [[k * 0.8 + 0.05, k * 0.8 + 0.6, t] for k, t in enumerate(["sol", "mar", "luz", "voz"])]})
        self.assertEqual(codigo, 0, eventos)
        return eventos[-1], json.loads((self.dir / eventos[-1]["notas"]).read_text(encoding="utf-8"))

    @unittest.skipIf(canto.instalado(), "GAME está descargado")
    def test_sin_game_se_usa_basic_pitch_y_se_dice(self):
        self.assertEqual(self.crear("sin")[0]["ia"], "Basic Pitch")

    @unittest.skipUnless(canto.instalado(), "GAME no está descargado (Ajustes)")
    def test_con_game_salen_las_notas_y_la_letra(self):
        fin, d = self.crear("con")
        self.assertEqual(fin["ia"], "GAME")
        self.assertEqual([n[2] % 12 for n in d["notas"]], [0, 4, 7, 0])
        for k, n in enumerate(d["notas"]):
            self.assertAlmostEqual(n[0], k * 0.8, delta=0.1)
        self.assertEqual(d["letra"], ["sol", "mar", "luz", "voz"])

    @unittest.skipUnless(canto.instalado(), "GAME no está descargado (Ajustes)")
    def test_el_mismo_audio_da_siempre_las_mismas_notas(self):
        """GAME parte de ruido al azar: sin fijar la semilla, cada vez que se abría salían otras notas (o ninguna).
        Se nota con tonos puros, que no son una voz; con una voz, aun sin semilla, suele salir lo mismo."""
        voz = escribir_wav(self.dir / "tonos.wav", [(67, 1.5), (69, 0.5), (71, 0.5)])
        codigo = ("import sys, json; from partitura_libre import canto\n"
                  "print('NOTAS', json.dumps(canto.detectar(sys.argv[1])[0]), file=sys.stderr)")
        salidas = []
        for _ in range(5):   # en procesos distintos, como en el programa
            r = subprocess.run([sys.executable, "-s", "-c", codigo, str(voz)], env=rutas.entorno("partituras"), cwd=rutas.RAIZ,
                               capture_output=True, text=True, encoding="utf-8", timeout=200)
            salidas.append(next((l for l in r.stderr.splitlines() if l.startswith("NOTAS")), r.stderr[-1500:]))
        self.assertTrue(salidas[0].startswith("NOTAS [["), salidas[0])
        self.assertEqual(len(set(salidas)), 1, salidas)

    def test_si_game_falla_se_sigue_con_basic_pitch(self):
        """Modelos dañados: la partitura sale igual, y se dice con qué se hizo."""
        voz = escribir_voz(self.dir / "voz.wav", [(60, 0.8), (64, 0.8)])
        (self.dir / "canto").mkdir()
        for p in canto.PIEZAS:
            (self.dir / "canto" / f"{p}.onnx").write_bytes(b"roto")
        codigo = ("import sys; from pathlib import Path; from partitura_libre import canto; canto.CARPETA = Path(sys.argv[2])\n"
                  "from partitura_libre.workers import notas\n"
                  "n, bpm, fin, ia = notas.detectar_canto(sys.argv[1]); print('RESULTADO', ia, len(n), file=sys.stderr)")
        r = subprocess.run([sys.executable, "-s", "-c", codigo, str(voz), str(self.dir / "canto")], env=rutas.entorno("partituras"),
                           cwd=rutas.RAIZ, capture_output=True, text=True, encoding="utf-8", timeout=200)
        self.assertIn("RESULTADO Basic Pitch 2", r.stderr, r.stderr[-1500:])


if __name__ == "__main__":
    unittest.main()
