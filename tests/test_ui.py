"""La interfaz real, sin pantalla (QT_QPA_PLATFORM=offscreen): estados de los botones y flujo completo."""
import os
from pathlib import Path
import time
import unittest

os.environ.setdefault("QT_QPA_PLATFORM", "offscreen")

from PySide6.QtWidgets import QApplication

from partitura_libre import exportar, letras, partituras, proyectos, rutas
from partitura_libre.ui import tema, ventana
from tests.comun import ESCALA, Aislada, escribir_wav


def esperar(condicion, segundos=240):
    limite = time.monotonic() + segundos
    while not condicion() and time.monotonic() < limite:
        QApplication.processEvents()
        time.sleep(0.02)
    return condicion()


class Interfaz(Aislada):
    def setUp(self):
        super().setUp()
        self.app, self.v = ventana.crear()
        self.v.show()
        self.dialogos = []
        self._dialogo = tema.dialogo
        tema.dialogo = lambda padre, titulo, mensaje, botones=("Aceptar",), tipo="info": (self.dialogos.append((titulo, mensaje)), botones[-1])[1]
        self._pedir_texto, self.nombres_pedidos = tema.pedir_texto, []
        tema.pedir_texto = lambda padre, titulo, mensaje, inicial="": (self.nombres_pedidos.append(inicial), inicial)[1]

    def tearDown(self):
        tema.dialogo, tema.pedir_texto = self._dialogo, self._pedir_texto
        self.v._cerrar_motores()
        self.v.deleteLater()
        QApplication.processEvents()
        super().tearDown()

    def test_navegacion_y_botones_bloqueados_al_empezar(self):
        self.assertEqual([b.text() for b in self.v.grupo.buttons()], ["Partituras", "Letras", "Lector", "Grabaciones / Proyectos", "Ajustes"])
        p, l = self.v.partituras, self.v.letras
        for b in (p.b_transcribir, p.b_cancelar, p.b_regenerar, p.b_midi, p.b_xml, p.b_borrar, p.b_oir,
                  p.captura.b_pausa, p.captura.b_detener, p.captura.b_cancelar,
                  l.b_transcribir, l.b_cancelar, l.b_guardar, l.b_exportar, l.b_copiar):
            self.assertFalse(b.isEnabled(), b.text())
        self.assertTrue(p.b_importar.isEnabled() and l.b_importar.isEnabled())
        for i in range(5):
            self.v.ir(i)
            self.assertEqual(self.v.pila.currentIndex(), i)

    def test_partitura_de_principio_a_fin_con_correccion(self):
        p = self.v.partituras
        d = proyectos.crear("escala gráfica", "partitura")
        proyectos.importar_audio(d, escribir_wav(self.dir / "escala.wav", [(m, 0.5) for m in ESCALA]))
        p.abrir_proyecto(d)
        self.assertTrue(p.b_transcribir.isEnabled())
        self.assertFalse(p.b_regenerar.isEnabled())

        p.transcribir()
        self.assertTrue(p.b_cancelar.isEnabled())
        self.assertFalse(p.b_transcribir.isEnabled())   # no se puede lanzar dos veces
        self.assertFalse(p.b_importar.isEnabled())
        self.assertTrue(esperar(lambda: p.tarea is None), "el análisis no terminó")
        self.assertEqual(self.dialogos, [])
        self.assertEqual([n[2] for n in p.notas], ESCALA)
        self.assertEqual(p.tabla.rowCount(), 8)
        self.assertEqual(p.tabla.item(0, 3).text(), "Do4")
        self.assertFalse(p.b_sube.isEnabled())            # sin nota elegida no hay nada que mover
        from partitura_libre.ui import pentagrama                       # el pentagrama muestra esas mismas notas
        self.assertIsNotNone(pentagrama.fuente_musical(), "no se cargó la fuente de notación incluida")
        self.assertEqual((len(p.vista.notas), p.vista.clave, p.vista.nombres), (8, "sol", True))
        p.clave.setCurrentIndex(p.clave.findData("do3"))
        self.assertEqual(p.vista.clave, "do3")
        p.vista.grab()                                                  # se dibuja sin errores
        self.assertEqual(p.vista.tonalidad, "Do mayor")                 # la escala de Do: sin armadura
        p.tonalidad.setCurrentIndex(p.tonalidad.findData(-1))          # tonalidad elegida a mano: Fa mayor
        self.assertEqual((p.vista.armadura, p._notacion()["armadura"]), (-1, -1))
        p.tonalidad.setCurrentIndex(0)
        import time as _t                                               # marcar el pulso a mano: 4 toques cada 0,5 s = 120
        reloj = [100.0]
        original = _t.monotonic
        try:
            _t.monotonic = lambda: reloj[0]
            for _ in range(4):
                p._marcar_pulso()
                reloj[0] += 0.5
        finally:
            _t.monotonic = original
        self.assertEqual(p.tempo.value(), 120)
        p.tempo.setValue(0)
        from PySide6.QtCore import QPoint                               # al pasar el ratón por una nota se dice qué es
        from PySide6.QtTest import QTest
        from PySide6.QtWidgets import QToolTip
        caja = next(c for c, k in p.vista._cajas if k == 4)
        QTest.mouseMove(p.vista, QPoint(int(caja.center().x()), int(caja.center().y())))
        QApplication.processEvents()
        self.assertTrue(p.nombres.isChecked())                          # y los nombres bajo las notas vienen activados
        self.assertEqual(p.nombres.text(), "Nombre de cada nota")
        p.vista.elegida.emit(5)                                         # clic en una nota del pentagrama
        self.assertEqual(p.tabla.currentRow(), 5)
        self.assertTrue(p.b_regenerar.isEnabled() and p.b_midi.isEnabled() and p.b_xml.isEnabled())

        p.tabla.selectRow(2)
        self.assertTrue(p.b_sube.isEnabled() and p.b_baja.isEnabled() and p.b_borrar.isEnabled())

        # Edición al estilo de un editor de notación: hoja con sistemas y compases, teclado y barra de figuras
        notas_en = lambda: [c for s in p.vista.sistemas for c in s if c["col"]]
        self.assertEqual(len(notas_en()), 8)
        self.assertEqual([c["compas"] for c in notas_en()], [0, 0, 0, 0, 1, 1, 1, 1])             # dos compases de 4/4
        self.assertTrue(p.b_fig["negra"].isChecked() and not p.b_fig["blanca"].isChecked())
        p._atajo("siguiente")
        self.assertEqual(p.tabla.currentRow(), 3)
        p._atajo("arriba"); p._atajo("octava+"); p._atajo("octava-"); p._atajo("abajo")
        self.assertEqual(p.notas[3][2], ESCALA[3])
        p._figura("blanca")
        self.assertAlmostEqual(p.notas[3][1] - p.notas[3][0], 1.0, places=3)                      # una blanca a 120 dura 1 s
        self.assertTrue(p.b_fig["blanca"].isChecked())
        p._figura("negra")
        p.e_letra.setText("la"); p._letra_editada()
        self.assertEqual(p.letra[3], "la")
        p.e_letra.setText(""); p._letra_editada()
        p._atajo("anterior")
        self.assertEqual(p.tabla.currentRow(), 2)
        antes = p.vista._alto_sistema(p.vista._z)
        p._zoom(100); QApplication.processEvents()                                               # más grande en la hoja, sin salirse
        self.assertGreater(p.vista._alto_sistema(p.vista._z), antes * 1.5)
        self.assertLessEqual(max(s[-1]["x"] + s[-1]["ancho"] for s in p.vista.sistemas), p.vista._papel.right())
        self.assertEqual(sorted(i for c in notas_en() for i in c["col"]), list(range(8)))         # sin perder ni repetir notas
        p._zoom(-100); QApplication.processEvents()

        # Edición sin MuseScore: deshacer, arrastrar, mover en el tiempo, introducir con clic y PDF propio
        original = [list(n) for n in p.notas]
        p.tabla.selectRow(1)
        p._atajo("arriba"); p._atajo("despues")
        self.assertNotEqual(p.notas, original)
        p._atajo("deshacer"); p._atajo("deshacer")
        self.assertEqual(p.notas, original)
        p._atajo("rehacer")
        self.assertEqual(p.notas[1][2], original[1][2] + 1)
        p._atajo("deshacer")
        p.vista.arrastrada.emit(1, 72, True); p.vista.arrastrada.emit(1, 74, False)               # un arrastre = un solo paso que deshacer
        self.assertEqual(p.notas[1][2], 74)
        p._atajo("deshacer")
        self.assertEqual(p.notas, original)
        p.b_insertar.setChecked(True)
        self.assertTrue(p.vista.insertar)
        p.vista.insertada.emit(7, 76)                                                             # clic tras la última nota, a la altura de Mi5
        self.assertEqual((len(p.notas), p.notas[8][2]), (9, 76))
        self.assertAlmostEqual(p.notas[8][0], original[7][1], places=3)
        p._atajo("deshacer")
        p.b_insertar.setChecked(False)
        self.assertEqual(p.notas, original)
        pdf = self.dir / "partitura ñ.pdf"
        self.assertEqual(p.vista.exportar_pdf(pdf), 1)
        self.assertEqual(pdf.read_bytes()[:5], b"%PDF-")
        self.assertGreater(pdf.stat().st_size, 3000)
        self.assertTrue(p.b_pdf.isEnabled() and p.b_reproducir.isEnabled())
        p.tabla.selectRow(2)
        p._mover(-1)                                    # Mi -> Mi bemol
        p.tabla.item(0, 1).setText("0,25")              # la primera nota, más corta (coma decimal española)
        self.assertEqual(p.notas[2][2], 63)
        self.assertAlmostEqual(p.notas[0][1] - p.notas[0][0], 0.25, places=3)
        p.tabla.item(1, 2).setText("no es un número")   # entrada inválida: no rompe ni cambia la nota
        self.assertEqual(p.notas[1][2], 62)
        p.regenerar()
        self.assertTrue(esperar(lambda: p.tarea is None))
        ficha = proyectos.leer(d)
        self.assertEqual([r["midi"] for r in ficha["resultados"]], ["escala gráfica.mid"])   # guardar: sobre la misma, sin «-2»
        self.assertEqual(p.version["midi"], "escala gráfica.mid")
        self.assertEqual(sorted(f.name for f in d.glob("escala gráfica*.mid")), ["escala gráfica.mid"])
        self.assertEqual(p.notas[2][2], 63)
        self.assertTrue(all((d / r[k]).is_file() for r in ficha["resultados"] for k in ("midi", "musicxml", "notas")))
        self.assertEqual(len(self.v.proyectos.lista), 1)   # el historial se actualiza solo

    def test_partitura_en_vivo_mientras_se_graba_y_definitiva_al_detener(self):
        """Una grabación real salvo por el micrófono: los bloques de una melodía conocida entran por el
        mismo callback que usa PortAudio, y las notas deben ir apareciendo antes de detener."""
        import numpy as np
        from partitura_libre import audio, rutas
        from tests.comun import tono
        p, panel = self.v.partituras, self.v.partituras.captura
        self.assertTrue(p.en_vivo.isChecked())
        melodia = ESCALA * 2
        pcm = (np.concatenate([tono(m, 0.5) for m in melodia]) * 32767).astype(np.int16).reshape(-1, 1)

        panel.proyecto = proyectos.crear("en vivo", "partitura")
        wav = panel.proyecto / "en vivo.wav"
        carpeta_seg = rutas.TEMP / "vivo-prueba"
        carpeta_seg.mkdir(parents=True, exist_ok=True)
        panel.g = audio.Grabadora(wav, None, panel._segmento_s(), carpeta_seg, lambda r, t0: panel.segmento.emit(r, t0))
        self.assertEqual(panel.g.segmento_s, 3)
        panel.g._preparar()
        proyectos.actualizar(panel.proyecto, audio=wav.name, origen="grabación", estado="grabando")
        panel._tic.start()
        panel._botones()                                   # la página ve que empieza una grabación
        self.assertIsNotNone(p.vivo)
        self.assertFalse(p.b_transcribir.isEnabled() or p.b_importar.isEnabled())

        class Estado:
            input_overflow = False
        for i in range(0, len(pcm), 1024):
            panel.g._bloque(pcm[i:i + 1024], len(pcm[i:i + 1024]), None, Estado)
        self.assertTrue(esperar(lambda: len(p.notas) >= 12, 180), f"no aparecieron notas en vivo: {p.notas}")
        self.assertTrue(panel.grabando)                    # las notas llegaron ANTES de detener
        self.assertEqual([n[2] for n in p.notas], melodia[:12])   # dos segmentos de 3 s = 12 notas
        self.assertIn("Borrador en vivo", p.e_estado.text())
        self.assertFalse(p.b_regenerar.isEnabled())        # un borrador no se puede exportar ni editar
        self.assertEqual(list(carpeta_seg.glob("*.wav")), [])     # los segmentos temporales se borran

        panel.detener()                                    # al detener: partitura definitiva de la toma entera
        self.assertIsNone(p.vivo)
        self.assertIsNotNone(p.tarea)
        self.assertTrue(esperar(lambda: p.tarea is None))
        self.assertEqual([n[2] for n in p.notas], melodia)
        self.assertEqual(len(proyectos.leer(p.proyecto)["resultados"]), 1)
        self.assertTrue(p.b_regenerar.isEnabled())

    def test_escribir_una_partitura_a_mano_guardarla_y_reabrirla_sin_musescore(self):
        import xml.etree.ElementTree as ET
        p = self.v.partituras
        p.nombre.setText("escrita a mano")
        p.nueva()
        self.assertTrue(p.b_insertar.isChecked() and p.vista.insertar)
        self.assertFalse(p.b_transcribir.isEnabled() or p.b_regenerar.isEnabled() or p.b_pdf.isEnabled())
        p._figura("blanca")                                   # sin nota elegida: figura de las próximas notas
        tras = -1
        for tono in (60, 64, 67):
            p.vista.insertada.emit(tras, tono)
            tras += 1
        p._atajo("escape")                                     # fuera del modo introducir, la figura cambia la nota elegida
        p.tabla.selectRow(2)
        p._figura("negra")
        p.e_letra.setText("sol"); p._letra_editada()
        self.assertEqual([n[2] for n in p.notas], [60, 64, 67])
        self.assertEqual([round(n[1] - n[0], 2) for n in p.notas], [1.0, 1.0, 0.5])
        self.assertEqual([round(n[0], 2) for n in p.notas], [0.0, 1.0, 2.0])          # cada una empieza donde acaba la anterior
        self.assertEqual(p.vista.exportar_pdf(self.dir / "mano.pdf"), 1)

        p.regenerar()
        self.assertTrue(esperar(lambda: p.tarea is None))
        self.assertEqual(self.dialogos, [])
        xml = ET.parse(p.proyecto / p.version["musicxml"]).getroot()
        self.assertEqual([n.findtext("pitch/step") for n in xml.iter("note") if n.find("pitch") is not None], ["C", "E", "G"])
        self.assertEqual([l.findtext("text") for l in xml.iter("lyric") if l.get("number") == "1"], ["sol"])

        # ese MusicXML se vuelve a abrir como partitura editable (lo que antes exigía MuseScore)
        from partitura_libre import proyectos as pr
        guardado = p.proyecto / p.version["musicxml"]
        d2 = pr.crear("reabierta", "partitura")
        p.abrir_proyecto(d2)
        p._lanzar({"cmd": "importar", "partitura": str(guardado), "carpeta": str(d2), "nombre": d2.name, **p._notacion()}, "…")
        self.assertTrue(esperar(lambda: p.tarea is None))
        self.assertEqual(self.dialogos, [])
        self.assertEqual([n[2] for n in p.notas], [60, 64, 67])
        self.assertEqual([round(n[1] - n[0], 2) for n in p.notas], [1.0, 1.0, 0.5])
        self.assertEqual(p.letra, ["", "", "sol"])

    def test_arrastrar_con_el_raton_es_inmediato_aunque_la_partitura_sea_larga(self):
        """Ratón simulado sobre una partitura de 1200 notas: el arrastre cambia la nota correcta, la tabla
        y la hoja quedan al día, y cada paso cuesta lo mismo que en una partitura corta."""
        from PySide6.QtCore import QPoint, Qt
        from PySide6.QtTest import QTest
        p = self.v.partituras
        p.nueva()
        p.b_insertar.setChecked(False)
        p.clave.setCurrentIndex(p.clave.findData("sol"))
        p._poner_notas([[i * 0.5, i * 0.5 + 0.5, 60, 0.7] for i in range(1200)], 120)   # todo Do4
        QApplication.processEvents()
        i = 5
        caja = next(c for c, k in p.vista._cajas if k == i)
        origen = QPoint(int(caja.center().x()), int(caja.center().y()))
        QTest.mousePress(p.vista, Qt.LeftButton, Qt.NoModifier, origen)
        self.assertEqual(p.tabla.currentRow(), i)
        tiempos, medio = [], 5 * p.vista._z            # medio espacio del pentagrama, en píxeles de pantalla
        for paso in range(1, 9):                       # ocho pasos hacia arriba: medio espacio cada uno
            t = time.perf_counter()
            QTest.mouseMove(p.vista, origen - QPoint(0, round(paso * medio)))
            QApplication.processEvents()               # incluye el repintado
            tiempos.append(time.perf_counter() - t)
        self.assertEqual(p.notas[i][2], 74)            # Do4 + 8 posiciones = Re5
        self.assertEqual(p.tabla.item(i, 2).text(), "74")
        self.assertEqual(p.tabla.item(i, 3).text(), "Re5")
        self.assertEqual([n[2] for k, n in enumerate(p.notas) if k != i], [60] * 1199)   # las demás, intactas
        QTest.mouseRelease(p.vista, Qt.LeftButton, Qt.NoModifier, origen - QPoint(0, round(8 * medio)))
        nueva_caja = next(c for c, k in p.vista._cajas if k == i)
        self.assertLess(nueva_caja.center().y(), caja.center().y() - 6 * medio)                  # la zona sensible sigue a la nota
        self.assertLess(sorted(tiempos)[len(tiempos) // 2], 0.02, f"arrastre lento: {tiempos}")
        p._atajo("deshacer")                            # todo el arrastre es un solo paso
        self.assertEqual(p.notas[i][2], 60)

        t = time.perf_counter()                         # añadir y borrar tampoco rehacen toda la tabla
        p.tabla.selectRow(600); p._anadir(); p._borrar()
        self.assertEqual(len(p.notas), 1200)
        self.assertEqual(p.tabla.rowCount(), 1200)
        self.assertLess(time.perf_counter() - t, 1.0)        # en el equipo de desarrollo, ~0,2 s; en máquinas lentas, más

    def test_nivel_bajo_se_avisa_en_directo_y_el_dialogo_solo_una_vez(self):
        import numpy as np
        from partitura_libre import audio
        from partitura_libre.ui.captura import PanelCaptura
        panel = self.v.partituras.captura
        PanelCaptura._avisado_flojo = False
        panel._es_sistema = lambda: False                    # una toma de micrófono, haya o no micrófonos en el equipo
        original = audio.suena_algo                           # que no dependa de si en el equipo suena algo
        audio.suena_algo = lambda: False
        self.addCleanup(setattr, audio, "suena_algo", original)

        class Estado:
            input_overflow = False

        def toma(amplitud, nombre):
            panel.proyecto = proyectos.crear(nombre, "partitura")
            panel.g = audio.Grabadora(panel.proyecto / f"{nombre}.wav")
            panel.g._preparar()
            panel._decir("Grabando…", "aviso")                # lo que pone «Grabar» al empezar
            bloque = (np.sin(np.arange(4410) / 10) * amplitud * 32767).astype(np.int16).reshape(-1, 1)
            for _ in range(30):                               # 3 s de señal
                panel.g._bloque(bloque, len(bloque), None, Estado)
            esperar(lambda: panel.g.frames >= 30 * 4410, 5)
            panel._refrescar()
            en_directo = (panel.texto.text(), panel.nivel.property("clase"))
            panel.detener()
            return en_directo

        texto, barra = toma(0.04, "floja")                    # como un micrófono que llega al 4 %
        self.assertIn("Nivel muy bajo (pico del 4 %)", texto)
        self.assertEqual(barra, "bajo")
        self.assertEqual([t for t, _ in self.dialogos], ["Nivel de grabación muy bajo"])
        self.assertIn("nivel muy bajo", panel.texto.text())
        toma(0.04, "floja otra vez")
        self.assertEqual(len(self.dialogos), 1)               # la segunda vez no interrumpe
        self.assertIn("nivel muy bajo", panel.texto.text())   # pero lo sigue diciendo
        texto, barra = toma(0.5, "normal")
        self.assertNotIn("bajo", texto)
        self.assertEqual(barra, "")
        self.assertEqual(len(self.dialogos), 1)
        self.v.partituras._auto = False

    def test_escribir_con_el_teclado_como_en_musescore(self):
        """N, cifras de figura, letras de nota, silencio, puntillo, acorde, letra con Ctrl+L y Esc, tecleados sobre la hoja."""
        from PySide6.QtCore import Qt
        from PySide6.QtTest import QTest
        p = self.v.partituras
        p.nueva()
        p.b_insertar.setChecked(False)
        p.clave.setCurrentIndex(p.clave.findData("sol"))
        p.vista.setFocus()
        teclear = lambda tecla, mod=Qt.NoModifier: (QTest.keyClick(p.vista, tecla, mod), QApplication.processEvents())

        teclear(Qt.Key_N)                                   # entrar en el modo de introducción
        self.assertTrue(p.b_insertar.isChecked() and p.vista.insertar)
        teclear(Qt.Key_5)                                   # negra
        for t in (Qt.Key_C, Qt.Key_D, Qt.Key_E):            # Do Re Mi
            teclear(t)
        self.assertEqual([n[2] % 12 for n in p.notas], [0, 2, 4])
        self.assertEqual([round(n[0], 2) for n in p.notas], [0.0, 0.5, 1.0])          # una tras otra, sin huecos
        teclear(Qt.Key_0)                                   # silencio de negra
        teclear(Qt.Key_6)                                   # blanca
        teclear(Qt.Key_G)
        self.assertEqual((round(p.notas[3][0], 2), round(p.notas[3][1] - p.notas[3][0], 2)), (2.0, 1.0))   # tras el silencio, blanca
        teclear(Qt.Key_B, Qt.ShiftModifier)                 # Mayús+letra: nota añadida al acorde
        self.assertEqual(len(p.notas), 5)
        self.assertEqual((p.notas[4][0], p.notas[4][1]), (p.notas[3][0], p.notas[3][1]))
        self.assertEqual(p.notas[4][2] % 12, 11)
        self.assertEqual([(c["q"], c["silencio"]) for s in p.vista.sistemas for c in s if c["silencio"]],
                         [(3.0, "negra"), (6.0, "blanca")])   # el silencio se ve en la hoja y el último compás se completa
        self.assertEqual(len([c for s in p.vista.sistemas for c in s if len(c["col"]) == 2]), 1)   # y el acorde

        teclear(Qt.Key_Escape)                              # salir del modo
        self.assertFalse(p.b_insertar.isChecked())
        p.tabla.selectRow(0)
        teclear(Qt.Key_Period)                              # puntillo a la primera negra
        self.assertAlmostEqual(p.notas[0][1] - p.notas[0][0], 0.75, places=3)
        self.assertTrue(p.b_puntillo.isChecked())
        teclear(Qt.Key_Period)
        self.assertAlmostEqual(p.notas[0][1] - p.notas[0][0], 0.5, places=3)
        teclear(Qt.Key_A)                                   # fuera del modo, la letra cambia la nota elegida
        self.assertEqual((len(p.notas), p.notas[0][2] % 12), (5, 9))
        teclear(Qt.Key_Z, Qt.ControlModifier)
        self.assertEqual(p.notas[0][2] % 12, 0)
        teclear(Qt.Key_C, Qt.ControlModifier)               # Ctrl+C no escribe un Do
        self.assertEqual(len(p.notas), 5)

        teclear(Qt.Key_L, Qt.ControlModifier)               # letra: espacio pasa a la nota siguiente
        self.assertTrue(p.e_letra.hasFocus())
        QTest.keyClicks(p.e_letra, "can"); QTest.keyClick(p.e_letra, Qt.Key_Minus)
        QTest.keyClicks(p.e_letra, "ta"); QTest.keyClick(p.e_letra, Qt.Key_Space)
        QTest.keyClicks(p.e_letra, "re"); QTest.keyClick(p.e_letra, Qt.Key_Escape)
        self.assertEqual(p.letra[:3], ["can-", "ta", "re"])      # el guion marca que la palabra sigue en la nota siguiente
        self.assertTrue(p.vista.hasFocus())

        p.tabla.selectRow(0)                                # introducir en medio desplaza lo que sigue, no lo pisa
        teclear(Qt.Key_N); teclear(Qt.Key_5); teclear(Qt.Key_F)
        self.assertEqual(len(p.notas), 6)
        inicios = sorted(round(n[0], 2) for n in p.notas)
        self.assertEqual(inicios, [0.0, 0.5, 1.0, 1.5, 2.5, 2.5])
        self.assertEqual(p.letra[2:4], ["ta", "re"])        # cada palabra sigue con su nota

    def test_con_audio_sonando_se_ofrece_grabar_el_sonido_del_equipo_en_vez_del_microfono(self):
        from partitura_libre import audio
        from partitura_libre.ui.captura import PanelCaptura
        panel = self.v.letras.captura
        if panel._indice_sistema() < 0 or panel.micro.count() < 2:
            self.skipTest("este equipo no ofrece la entrada «Sonido del equipo» junto a un micrófono")
        original = audio.suena_algo
        self.addCleanup(setattr, audio, "suena_algo", original)
        PanelCaptura._prefiere_micro = False
        respuesta = [""]
        tema.dialogo = lambda padre, titulo, mensaje, botones=("Aceptar",), tipo="info": (self.dialogos.append((titulo, botones)), respuesta[0])[1]

        panel.micro.setCurrentIndex(0)                  # un micrófono
        audio.suena_algo = lambda: False
        self.assertTrue(panel._ofrecer_sistema())       # no suena nada: no se pregunta
        self.assertEqual(self.dialogos, [])

        audio.suena_algo = lambda: True                 # suena un vídeo y se va a grabar con el micrófono
        respuesta[0] = "Grabar el sonido del equipo"
        self.assertTrue(panel._ofrecer_sistema())
        self.assertEqual(self.dialogos[-1][0], "Está sonando audio en este equipo")
        self.assertTrue(panel._es_sistema())            # la entrada cambia sola
        self.assertTrue(panel._ofrecer_sistema())       # ya es la correcta: no vuelve a preguntar
        self.assertEqual(len(self.dialogos), 1)

        panel.micro.setCurrentIndex(0)
        respuesta[0] = ""                               # cerrar el diálogo cancela la grabación
        self.assertFalse(panel._ofrecer_sistema())
        respuesta[0] = "Seguir con el micrófono"        # decisión respetada y recordada en la sesión
        self.assertTrue(panel._ofrecer_sistema())
        self.assertFalse(panel._es_sistema())
        self.assertTrue(panel._ofrecer_sistema())
        self.assertEqual(len(self.dialogos), 3)
        PanelCaptura._prefiere_micro = False

    def test_el_nombre_de_la_partitura_lo_pone_quien_la_crea_y_se_cambia_pulsando_el_titulo(self):
        from PySide6.QtCore import QPointF, Qt
        from PySide6.QtGui import QMouseEvent
        from PySide6.QtWidgets import QFileDialog
        p = self.v.partituras
        wav = escribir_wav(self.dir / "grabacion 0012.wav", [(60, 0.5)])
        original = QFileDialog.getOpenFileName
        QFileDialog.getOpenFileName = staticmethod(lambda *a, **k: (str(wav), ""))
        creadas = []
        p.transcribir = lambda: creadas.append((p.proyecto.name, p.tempo.value()))   # aquí solo importa el nombre
        p.tempo.setValue(103)                                                  # de otra canción
        try:
            tema.pedir_texto = lambda padre, titulo, mensaje, inicial="": (self.nombres_pedidos.append(inicial), None)[1]
            antes = len(proyectos.listar())
            p.importar()                                                   # cancelar el nombre: no se crea nada
            self.assertEqual((self.nombres_pedidos, len(proyectos.listar())), (["grabacion 0012"], antes))
            tema.pedir_texto = lambda padre, titulo, mensaje, inicial="": "Mi canción"
            p.importar()
            self.assertEqual(p.proyecto.name, "Mi canción")
            self.assertEqual(proyectos.leer(p.proyecto)["nombre"], "Mi canción")
            primera = p.proyecto
            respuesta = ["Abrir la que existe"]                       # mismo nombre otra vez: se ofrece abrir la que hay
            tema.dialogo = lambda padre, titulo, mensaje, botones=("Aceptar",), tipo="info": (self.dialogos.append(titulo), respuesta[0])[1]
            p.importar()
            self.assertEqual((p.proyecto, self.dialogos[-1]), (primera, "Ya existe"))
            self.assertFalse((primera.parent / "Mi canción-2").exists())   # sin copias numeradas
            # importar la crea sola, una vez y con el tempo en «Automático»; ni cancelar ni abrir la que ya existe lo hacen
            self.assertEqual(creadas, [("Mi canción", 0)])
        finally:
            QFileDialog.getOpenFileName = original
        p.version = {}
        p._poner_notas([[0, 0.5, 60, .7]], 120)
        p.vista.grab()
        p.vista.mousePressEvent(QMouseEvent(QMouseEvent.MouseButtonPress, QPointF(p.vista._caja_titulo.center()), Qt.LeftButton,
                                            Qt.LeftButton, Qt.NoModifier))
        p._editor_titulo.setText("Mi canción (versión lenta)")            # pulsar el título lo vuelve editable
        p._editor_titulo.editingFinished.emit()
        self.assertEqual(p.proyecto.name, "Mi canción (versión lenta)")
        self.assertTrue((p.proyecto / "proyecto.json").is_file() and (p.proyecto / "grabacion 0012.wav").is_file())
        self.assertEqual(proyectos.leer(p.proyecto)["nombre"], "Mi canción (versión lenta)")
        self.assertIn(p.proyecto, [c for c, _ in proyectos.listar()])   # sigue en la biblioteca con su nombre nuevo

    def test_guardar_conserva_el_piano(self):
        """Regresión: al guardar, la partitura de piano (dos pentagramas) pasaba a uno solo."""
        p = self.v.partituras
        d = proyectos.crear("piano", "partitura")
        partituras_ = __import__("partitura_libre.partituras", fromlist=["x"])
        partituras_.guardar_notas(d / "piano.notas.json", 120, [[0, 0.5, 72, .7], [0, 0.5, 48, .7]], piano=True)
        proyectos.anotar_resultado(d, "partitura", notas="piano.notas.json", midi="", musicxml="", bpm=120)
        p.abrir_proyecto(d)
        self.assertTrue(p.vista.piano)
        p.regenerar()
        self.assertTrue(esperar(lambda: p.tarea is None, 120))
        self.assertTrue(partituras_.leer_piano(d / "piano.notas.json"))
        self.assertTrue(p.vista.piano)

    def test_cerrar_con_cambios_sin_guardar_pregunta_y_guarda(self):
        p = self.v.partituras
        d = proyectos.crear("con cambios", "partitura")
        partituras_ = __import__("partitura_libre.partituras", fromlist=["x"])
        partituras_.guardar_notas(d / "con cambios.notas.json", 120, [[0, 0.5, 60, .7], [0.5, 1.0, 62, .7]])
        proyectos.anotar_resultado(d, "partitura", notas="con cambios.notas.json", midi="", musicxml="", bpm=120)
        p.abrir_proyecto(d)
        self.assertEqual(p.b_regenerar.text(), "Guardar")
        p.tabla.selectRow(0)
        p._atajo("arriba")                                                # una edición
        self.assertEqual(p.b_regenerar.text(), "● Guardar")
        respuesta = ["No guardar"]
        tema.dialogo = lambda padre, titulo, mensaje, botones=("Aceptar",), tipo="info": (self.dialogos.append(titulo), respuesta[0])[1]
        self.assertTrue(p.descartar_o_guardar())                          # «No guardar»: se sigue y se olvida
        self.assertEqual(p.b_regenerar.text(), "Guardar")
        p._atajo("arriba")
        respuesta[0] = "Cancelar"
        self.v.close()
        self.assertTrue(self.v.isVisible())                               # «Cancelar»: no se cierra
        respuesta[0] = "Guardar"
        self.v.close()
        self.assertTrue(self.v.isVisible())                               # primero guarda…
        self.assertTrue(esperar(lambda: not self.v.isVisible(), 120))     # …y al terminar se cierra sola
        versiones = [r for r in proyectos.leer(d)["resultados"] if r["tipo"] == "partitura"]
        self.assertEqual(len(versiones), 1)                               # guardar es sobre la misma partitura, sin copias numeradas
        _bpm, guardadas = partituras_.leer_notas(d / "con cambios.notas.json")
        self.assertEqual(guardadas[0][2], 62)                             # con las dos subidas de semitono
        self.assertEqual(self.dialogos, ["Cambios sin guardar"] * 3)

    def test_ir_atras_y_adelante_y_pulsar_la_marca_de_tempo(self):
        from PySide6.QtCore import QPointF, Qt
        from PySide6.QtGui import QMouseEvent
        p = self.v.partituras
        d = proyectos.crear("atrás", "partitura")
        proyectos.importar_audio(d, escribir_wav(self.dir / "a.wav", [(60, 0.5)]))
        p.abrir_proyecto(d)
        p.version = {}
        p._poner_notas([[i * 0.5, i * 0.5 + 0.5, 60 + i % 5, .7] for i in range(40)], 120)   # 20 s
        p._duracion = 20.0
        p._pos = 12.0
        p._saltar_segundos(-5)
        self.assertEqual(p._pos, 7.0)                                     # ⏪ en pausa: 5 s atrás
        p._saltar_segundos(-10)
        self.assertEqual(p._pos, 0.0)                                     # no antes del principio
        p._saltar_segundos(5)
        self.assertEqual(p._pos, 5.0)
        p.posicion.setValue(30)                                           # clic en la barra: va a 3,0 s
        self.assertEqual(p._pos, 3.0)
        p.tempos = [[0.0, 120, ""], [8.0, 90, "Andante"]]
        p._dibujar()
        p.vista.grab()                                                    # se dibujan las marcas de tempo
        self.assertEqual(sorted(p.vista._marcas), [0.0, 8.0])
        centro = p.vista._marcas[8.0].center()
        p.vista.mousePressEvent(QMouseEvent(QMouseEvent.MouseButtonPress, QPointF(centro), Qt.LeftButton, Qt.LeftButton, Qt.NoModifier))
        editor_ = p._editor_tempo                                         # pulsar la marca la vuelve editable ahí mismo
        self.assertEqual(editor_.text(), "Andante ♩ = 90")
        editor_.setText("Con brío 100")
        editor_.editingFinished.emit()
        self.assertEqual(p.tempos[-1], [8.0, 100, "Con brío"])
        p.vista.grab()
        p.vista.mousePressEvent(QMouseEvent(QMouseEvent.MouseButtonPress, QPointF(p.vista._marcas[0.0].center()), Qt.LeftButton,
                                            Qt.LeftButton, Qt.NoModifier))
        p._editor_tempo.setText("Allegretto")                             # el del principio: también el selector de tempo
        p._editor_tempo.editingFinished.emit()
        self.assertEqual((p._tempos()[0], p.tempo.value()), ([0.0, 120, "Allegretto"], 120))

    def test_reproductor_la_partitura_y_la_letra_siguen_a_la_cancion(self):
        import time as _t
        from partitura_libre import audio
        p = self.v.partituras
        d = proyectos.crear("para oír", "partitura")
        proyectos.importar_audio(d, escribir_wav(self.dir / "o.wav", [(60, 0.5)]))
        p.abrir_proyecto(d)
        p.version = {}
        p.letra = ["can-", "ta", "re"]
        p._poner_notas([[0, 0.5, 60, .7], [0.5, 1.0, 62, .7], [1.0, 1.5, 64, .7]], 120)
        (d / "voz aislada.wav").write_bytes((d / "o.wav").read_bytes())
        p._actualizar_fuentes()
        self.assertEqual([p.oir_que.itemText(i) for i in range(p.oir_que.count())], ["Partitura", "Audio original", "Voz aislada"])
        self.assertEqual(p.oir_que.currentText(), "Audio original")       # por defecto se oye la canción
        sonado, reloj = [], [50.0]
        originales = (audio.reproducir_archivo, audio.parar_reproduccion, _t.monotonic)
        audio.reproducir_archivo = lambda ruta, desde: (sonado.append((Path(ruta).name, desde)), 1.5 - desde)[1]
        audio.parar_reproduccion = lambda: sonado.append("parar")
        _t.monotonic = lambda: reloj[0]
        try:
            p.reproducir()
            self.assertEqual((sonado, p.b_reproducir.text()), ([("o.wav", 0.0)], "⏸"))
            for t, esperada in ((0.1, 0), (0.7, 1), (1.2, 2)):              # nota, sílaba y cursor siguen a la música
                reloj[0] = 50.0 + t
                p._seguir_reproduccion()
                self.assertEqual(p.vista.sonando, esperada)
                self.assertAlmostEqual(p.vista.cursor, t)
                self.assertEqual(p.e_tiempo.text(), f"0:{int(t):02d} / 0:01")
            x1 = p.vista.lugar_de(0.1)[1]
            self.assertLess(x1, p.vista.lugar_de(0.7)[1])                    # la línea avanza hacia la derecha
            p.vista.grab()                                                   # se dibuja con cursor y sílaba resaltada
            p.reproducir()                                                   # ⏸: pausa donde iba
            self.assertEqual((p.b_reproducir.text(), sonado[-1], round(p._pos, 2)), ("▶", "parar", 1.2))
            reloj[0] = 60.0
            p.reproducir()                                                   # ▶: sigue desde ahí
            self.assertEqual((sonado[-1][0], round(sonado[-1][1], 2)), ("o.wav", 1.2))
            reloj[0] = 60.5                                                  # se acaba: vuelve al principio
            p._seguir_reproduccion()
            self.assertEqual((p.vista.sonando, p.vista.cursor, p.b_reproducir.text(), p._pos), (-1, None, "▶", 0.0))
            p.oir_que.setCurrentIndex(2)                                     # la voz aislada, desde la nota elegida
            p.tabla.selectRow(1)
            p.reproducir()
            self.assertEqual(sonado[-1], ("voz aislada.wav", 0.5))
            p.posicion.setValue(10)                                          # saltar con la barra a 1,0 s
            p._saltar()
            self.assertEqual(sonado[-1], ("voz aislada.wav", 1.0))
            p.detener()                                                      # ⏹
            self.assertEqual((p._sonando, p._pos, p.vista.cursor), (False, 0.0, None))
        finally:
            audio.reproducir_archivo, audio.parar_reproduccion, _t.monotonic = originales

    def test_escribir_la_letra_a_mano_de_una_vez(self):
        from PySide6.QtWidgets import QDialog, QPlainTextEdit, QRadioButton
        p = self.v.partituras
        p.nueva()
        p._poner_notas([[i * 0.5, i * 0.5 + 0.5, 60 + i, .7] for i in range(6)], 120)
        notas = [list(n) for n in p.notas]
        original = QDialog.exec

        def responder(texto, desde_elegida=False):
            def exec_(dialogo):
                dialogo.findChild(QPlainTextEdit).setPlainText(texto)
                dialogo.findChildren(QRadioButton)[1 if desde_elegida else 0].setChecked(True)
                return QDialog.Accepted
            return exec_
        try:
            QDialog.exec = responder("Can-ta-re so-la-men-te")             # 7 sílabas para 6 notas
            p.escribir_letra()
            self.assertEqual(p.letra, ["Can-", "ta-", "re", "so-", "la-", "mente"])   # la que sobra, junto a la última
            self.assertEqual(p.notas, notas)                              # las notas no cambian
            self.assertIn("sobraban 1", p.e_estado.text())
            p.tabla.selectRow(3)
            QDialog.exec = responder("mar", desde_elegida=True)
            p.escribir_letra()
            self.assertEqual(p.letra, ["Can-", "ta-", "re", "mar", "", ""])
            p._atajo("deshacer")
            self.assertEqual(p.letra, ["Can-", "ta-", "re", "so-", "la-", "mente"])
        finally:
            QDialog.exec = original

    def test_fallo_del_analisis_se_explica_y_conserva_el_audio(self):
        p = self.v.partituras
        d = proyectos.crear("rota", "partitura")
        falso = self.dir / "rota.wav"
        falso.write_text("no es audio")
        copia = proyectos.importar_audio(d, falso)
        p.abrir_proyecto(d)
        p.transcribir()
        self.assertTrue(esperar(lambda: p.tarea is None))
        self.assertEqual(len(self.dialogos), 1)
        self.assertIn("audio original se conserva", self.dialogos[0][1])
        self.assertTrue(copia.exists())
        self.assertEqual(proyectos.leer(d)["resultados"], [])
        self.assertTrue(p.b_transcribir.isEnabled())       # se puede reintentar

    def test_cancelar_analisis_deja_la_interfaz_lista(self):
        p = self.v.partituras
        d = proyectos.crear("cancelable", "partitura")
        proyectos.importar_audio(d, escribir_wav(self.dir / "c.wav", [(m, 0.5) for m in ESCALA] * 3))
        p.abrir_proyecto(d)
        p.transcribir()
        esperar(lambda: False, 1.0)
        p.cancelar()
        p.cancelar()                                   # la segunda pulsación cancela del todo, sin conservar nada
        self.assertTrue(esperar(lambda: p.tarea is None, 15))
        self.assertIn("cancelado", p.e_estado.text())
        self.assertEqual(proyectos.leer(d)["resultados"], [])
        self.assertEqual(list(d.glob("*.parcial")), [])
        self.assertTrue(p.b_transcribir.isEnabled())

    def test_parar_el_analisis_conserva_lo_hecho(self):
        p = self.v.partituras
        p.con_letra.setChecked(False)
        d = proyectos.crear("parable", "partitura")
        proyectos.importar_audio(d, escribir_wav(self.dir / "p.wav", [(m, 0.5) for m in ESCALA] * 80))   # 320 s: tres trozos
        p.abrir_proyecto(d)
        p.transcribir()
        self.assertTrue(esperar(lambda: "Analizado" in p.e_estado.text(), 60))
        p.cancelar()                                   # una vez: parar y conservar
        self.assertIn("conserva", p.e_estado.text())
        self.assertTrue(esperar(lambda: p.tarea is None, 120))
        self.assertIn("Parado", p.e_estado.text())
        self.assertEqual(len(proyectos.leer(d)["resultados"]), 1)   # la partitura con lo analizado
        self.assertTrue(p.notas)
        self.assertLess(max(n[0] for n in p.notas), 245)            # acaba el trozo en curso, no llega al final

    @unittest.skipUnless(any(letras.instalado(m) for m in letras.MODELOS), "sin modelo de voz descargado")
    def test_letra_de_principio_a_fin(self):
        from tests.test_letras_flujo import DATOS
        l = self.v.letras
        l.modelo.setCurrentIndex(l.modelo.findData(next(m for m in ("tiny", "base", "small") if letras.instalado(m))))
        l.idioma.setCurrentIndex(l.idioma.findData(""))
        d = proyectos.crear("lectura", "letra")
        proyectos.importar_audio(d, DATOS / "voz-es.flac")
        l.abrir_proyecto(d)
        self.assertTrue(l.b_transcribir.isEnabled())
        l.transcribir()
        self.assertTrue(l.texto.isReadOnly() and l.b_cancelar.isEnabled())
        self.assertTrue(esperar(lambda: l._final is None), "la transcripción no terminó")
        self.assertEqual(self.dialogos, [])
        self.assertIn("wikipedia", l.texto.toPlainText().lower())
        self.assertRegex(l.texto.toPlainText(), r"^\[00:00\.\d\d\] ")       # marcas de tiempo visibles
        ficha = proyectos.leer(d)
        self.assertEqual(ficha["resultados"][0]["tipo"], "letra")           # guardada y asociada al audio
        self.assertTrue((d / ficha["resultados"][0]["texto"]).read_text(encoding="utf-8").strip())

        l.marcas.setChecked(False)                                          # sin marcas: mismo texto, tiempos intactos
        self.assertNotIn("[00:", l.texto.toPlainText())
        l.texto.setPlainText(l.texto.toPlainText().replace("\n", " ✎\n", 1))  # corrección manual
        l.guardar()
        guardado = (d / ficha["resultados"][0]["texto"]).read_text(encoding="utf-8")
        self.assertIn("✎", guardado)
        self.assertEqual(len(proyectos.leer(d)["resultados"]), 1)           # guardar actualiza, no duplica
        self.assertTrue(all(s["inicio"] is not None for s in l.segs))
        self.assertEqual(len(exportar.leer(exportar.vtt(l.segs))), len(l.segs))

        self.v.letras.proyecto = None                                        # reabrir desde el historial
        self.v._abrir_proyecto(d, "letra")
        self.assertEqual(self.v.pila.currentIndex(), 1)
        self.assertIn("✎", l.texto.toPlainText())

    @unittest.skipUnless(any(letras.instalado(m) for m in letras.MODELOS), "sin modelo de voz descargado")
    def test_partitura_con_letra_de_una_sola_toma(self):
        """Una voz real (lectura libre en español) mezclada con una melodía: de un único audio deben salir
        las notas y, bajo ellas, las palabras; y la letra se puede corregir y vuelve a escribirse."""
        import xml.etree.ElementTree as ET
        import numpy as np
        import soundfile as sf
        from partitura_libre import config
        from tests.comun import tono
        from tests.test_letras_flujo import DATOS
        voz, sr = sf.read(DATOS / "voz-es.flac", dtype="float32")
        melodia = np.concatenate([tono(m, 0.5, sr) for m in (ESCALA * 7)])[:len(voz)] * 0.12
        mezcla = self.dir / "canción.wav"
        sf.write(mezcla, voz[:len(melodia)] + melodia.astype("float32"), sr, subtype="PCM_16")
        a = config.cargar()
        a["modelo"], a["idioma"] = next(m for m in ("small", "base", "tiny") if letras.instalado(m)), "es"
        config.guardar(a)

        p = self.v.partituras
        d = proyectos.crear("canción con letra", "partitura")
        proyectos.importar_audio(d, mezcla)
        p.abrir_proyecto(d)
        self.assertTrue(p.con_letra.isEnabled())
        p.con_letra.setChecked(True)
        self.assertTrue(p.modelo_letra.isVisible() or not p.isVisible())
        modelos = [p.modelo_letra.itemData(i) for i in range(p.modelo_letra.count())]
        self.assertEqual(modelos, [m for m in letras.MODELOS if letras.instalado(m)])   # solo los descargados
        p.modelo_letra.setCurrentIndex(p.modelo_letra.findData(a["modelo"]))           # se usa el elegido aquí
        self.assertEqual(p.modelo_letra.currentData(), a["modelo"])
        p.transcribir()
        self.assertIn("Paso 1 de 2", p.e_estado.text())
        self.assertTrue(p.b_cancelar.isEnabled() and not p.b_transcribir.isEnabled())
        self.assertTrue(esperar(lambda: p.tarea is None and p.version is not None, 300), p.e_estado.text())
        self.assertEqual(self.dialogos, [])

        cantado = " ".join(t for t in p.letra if t).lower().replace("- ", "")   # sílabas («wi- kipedia») unidas
        self.assertGreater(len(p.notas), 10)
        self.assertEqual(len(p.letra), len(p.notas))
        self.assertIn("wikipedia", cantado)                                   # las palabras están bajo las notas
        self.assertIn("con letra", p.e_estado.text())
        con_texto = [i for i, t in enumerate(p.letra) if t]
        self.assertEqual(p.tabla.item(con_texto[0], 4).text(), p.letra[con_texto[0]])
        tipos = [r["tipo"] for r in proyectos.leer(d)["resultados"]]
        self.assertEqual(sorted(tipos), ["letra", "partitura"])               # un proyecto, los dos resultados
        letra_xml = lambda v: "".join((l.findtext("text") or "") + ("" if l.findtext("syllabic") in ("begin", "middle") else " ")
                                      for l in ET.parse(d / v["musicxml"]).getroot().iter("lyric") if l.get("number") == "1").lower()
        self.assertIn("wikipedia", letra_xml(p.version))                      # y llegan al MusicXML
        p.vista.grab()

        # El botón «Letra» la pone en una partitura que ya existe, sin volver a detectar las notas
        notas_antes, versiones = [list(n) for n in p.notas], len(proyectos.leer(d)["resultados"])
        p.letra = [""] * len(p.notas)
        p._poner_notas(p.notas, p.bpm)
        self.assertTrue(p.b_letra.isEnabled())
        p.poner_letra()
        self.assertTrue(p.b_cancelar.isEnabled())
        self.assertTrue(esperar(lambda: p.tarea is None, 300))
        self.assertIn("wikipedia", " ".join(p.letra).lower().replace("- ", ""))
        self.assertEqual(p.notas, notas_antes)                                # las notas no se tocan
        self.assertIn("Letra colocada", p.e_estado.text())
        self.assertEqual(len([r for r in proyectos.leer(d)["resultados"] if r["tipo"] == "partitura"]), 1)   # ni se crea otra versión sola
        p._atajo("deshacer")                                                  # y se puede deshacer
        self.assertEqual(p.letra, [""] * len(p.notas))
        p._atajo("rehacer")
        con_texto = [i for i, t in enumerate(p.letra) if t]

        i = con_texto[0]
        p.tabla.item(i, 4).setText("corregida")                               # corrección manual de una palabra
        self.assertEqual(p.letra[i], "corregida")
        p.regenerar()
        self.assertTrue(esperar(lambda: p.tarea is None))
        self.assertEqual(p.letra[i], "corregida")
        self.assertIn("corregida", letra_xml(p.version))
        self.v._abrir_proyecto(d, "letra")                                    # el texto completo se abre en Letras
        self.assertIn("wikipedia", self.v.letras.texto.toPlainText().lower())

    def test_el_zoom_es_el_tamano_en_la_hoja_impresa(self):
        """Lo que se ve es lo que se imprime: mismas hojas y mismos sistemas por hoja que el PDF; reducir ahorra papel."""
        p = self.v.partituras
        escala = [60, 62, 64, 65, 67, 69, 71, 72, 71, 69, 67, 65, 64, 62]
        p.vista.poner([[i * 0.5, i * 0.5 + 0.45, escala[i % 14], 0.8] for i in range(240)], bpm=120,
                      letra=["la" if i % 3 else "can-" for i in range(240)], titulo="Hojas")
        hojas = {}
        for zoom in (60, 100, 150):
            p._zoom(zoom - round(p.vista.zoom * 100))
            QApplication.processEvents()
            en_pantalla = [sum(1 for y in p.vista._sis_y if h.top() <= y <= h.bottom()) for h in p.vista._hojas]
            self.assertEqual(en_pantalla, [len(s) for s in p.vista.paginas()], zoom)
            self.assertEqual(p.vista.exportar_pdf(self.dir / f"{zoom}.pdf"), len(en_pantalla))
            self.assertIn(f"{zoom} % · {len(en_pantalla)} hoja", p.e_zoom.text())
            hojas[zoom] = len(en_pantalla)
        self.assertLess(hojas[60], hojas[100])
        self.assertLess(hojas[100], hojas[150])
        p.vista.resize(700, p.vista.height())                   # el ancho de la ventana no cambia el reparto
        QApplication.processEvents()
        self.assertEqual(len(p.vista._hojas), hojas[150])
        p._zoom(100 - round(p.vista.zoom * 100))

    def test_los_compases_seguidos_en_silencio_se_escriben_como_uno(self):
        from partitura_libre.ui.pentagrama import Pentagrama
        vista = Pentagrama()
        vista.resize(1052, 800)
        # compás 1, notas; 2-5, silencio; 6, notas; 7, silencio suelto; 8, notas; 9-20, silencio (con un cambio de tempo en el 15); 21, notas
        notas = [[2.0 * c + k * 0.5, 2.0 * c + k * 0.5 + 0.5, 60 + k, 0.7] for c in (0, 5, 7, 20) for k in range(4)]
        acordes = [[2.0, 0, ""], [4.0, 9, "m"], [5.0, 5, ""]]
        for piano in (False, True):
            for zoom in (0.5, 1.0, 2.0):
                vista.cambiar_zoom(zoom)
                vista.poner(notas, bpm=120, acordes=acordes, tempos=[[0.0, 120, ""], [28.0, 120, "Con brío"]], piano=piano)
                piezas = [p for s in vista.sistemas for p in s]
                self.assertEqual([(p["compas"] + 1, p["multi"]) for p in piezas if p.get("multi")], [(2, 4), (9, 6), (15, 6)])
                primero = next(p for p in piezas if p.get("multi"))
                self.assertEqual(primero["acorde"], "Do | Lam  Fa | – | –")        # los acordes de cada compás, en su sitio
                self.assertEqual([p["compas"] + 1 for p in piezas if p.get("tempo")], [1, 15])
                self.assertEqual({i for p in piezas for i in p["col"]}, set(range(len(notas))))
                self.assertEqual(vista.exportar_pdf(self.dir / "s.pdf"), len(vista._hojas))
                vista.grab()
        x = [vista.lugar_de(t)[1] for t in (2.5, 5.0, 9.5)]                       # el cursor lo recorre entero
        self.assertEqual(x, sorted(x))
        self.assertLess(x[0], x[-1])
        vista.plegar_repeticiones(False)                                         # desmarcado, se ve todo
        self.assertFalse([p for s in vista.sistemas for p in s if p.get("multi")])

    def test_con_importar_el_audio_basta(self):
        """Sin pulsar nada más: voz con su letra, introducción de los instrumentos, compases, repeticiones y guardado."""
        import numpy as np
        import soundfile as sf
        from PySide6.QtWidgets import QFileDialog
        from partitura_libre import separacion
        from tests.comun import tono, voz
        p = self.v.partituras
        intro, canto_ = [(76, 1.0), (79, 1.0), (77, 1.0), (74, 1.0), (76, 1.0), (72, 1.0)], [(60, 0.8), (64, 0.8), (67, 0.8), (64, 0.8)]
        cantada = np.concatenate([voz(*n) for n in canto_])
        mezcla = np.concatenate([np.concatenate([tono(*n) for n in intro]), cantada])
        sf.write(self.dir / "cancion.wav", (mezcla / abs(mezcla).max() * 0.9).astype("float32"), 44100)

        def reconocer(seguir, paso, guardar_voz=None):   # separar la voz y reconocer la letra (tienen sus propias pruebas)
            sf.write(guardar_voz, np.concatenate([np.zeros(6 * 44100), cantada]).astype("float32"), 44100)
            seguir([[6.1 + 0.8 * k, 6.6 + 0.8 * k, t] for k, t in enumerate(["sol", "mar", "luz", "voz"])], "")
        originales = QFileDialog.getOpenFileName, letras.instalado, separacion.instalado
        QFileDialog.getOpenFileName = staticmethod(lambda *a, **k: (str(self.dir / "cancion.wav"), ""))
        letras.instalado = separacion.instalado = lambda *_: True
        p._reconocer_letra = reconocer
        p.con_letra.setChecked(True)
        p.con_instrumental.setChecked(True)
        p._botones()
        try:
            p.importar()
            self.assertIsNotNone(p.tarea)                                        # ha empezado sola
            self.assertTrue(esperar(lambda: p.tarea is None, 240))
        finally:
            QFileDialog.getOpenFileName, letras.instalado, separacion.instalado = originales
        self.assertEqual(self.dialogos, [])
        guardada = [r for r in proyectos.leer(p.proyecto)["resultados"] if r["tipo"] == "partitura"]
        self.assertEqual(len(guardada), 1)
        self.assertIn(guardada[0]["ia"], ("GAME", "Basic Pitch"))
        for archivo in ("midi", "musicxml", "notas"):
            self.assertTrue((p.proyecto / guardada[0][archivo]).is_file())
        self.assertEqual([p.letra[i] for i in p._cantadas() if p.letra[i]], ["sol", "mar", "luz", "voz"])
        self.assertEqual([n[2] for i, n in enumerate(p.notas) if i not in p._cantadas()], [t for t, _ in intro])
        self.assertIsNotNone(p.repeticiones)                                     # también se han buscado
        self.assertFalse(p.b_instrumental.isEnabled())                           # no queda nada por añadir
        self.assertNotIn("●", p.b_regenerar.text())                              # ni por guardar

    def test_sin_modelo_de_voz_se_explica_por_que_no_hay_letra(self):
        p = self.v.partituras
        d = proyectos.crear("Sin modelo", "partitura")
        escribir_wav(d / "a.wav", [(60, 0.5)])
        proyectos.guardar(d, {**proyectos.leer(d), "audio": "a.wav"})
        p.abrir_proyecto(d)
        pedidas, original = [], letras.instalado
        letras.instalado = lambda *_: False
        p._lanzar = lambda orden, mensaje, seguir=False: pedidas.append(orden)
        try:
            p.con_letra.setChecked(True)
            p._botones()
            p.transcribir()
        finally:
            letras.instalado = original
        self.assertNotIn("melodia", pedidas[0])
        self.assertIn("descarga uno en la sección Letras", p._sin_letra)

    def test_las_partes_instrumentales_llevan_rotulo_y_no_letra(self):
        p = self.v.partituras
        d = proyectos.crear("Con introducción", "partitura")
        escribir_wav(d / "a.wav", [(60, 0.5)])
        voz = [[10.0 + k * 0.5, 10.5 + k * 0.5, 60 + k, 0.7] for k in range(4)]
        partituras.guardar_notas(d / "n.notas.json", 120, voz, ["la"] * 4, repeticiones=[])
        proyectos.guardar(d, {**proyectos.leer(d), "audio": "a.wav"})
        proyectos.anotar_resultado(d, "partitura", midi="n.mid", musicxml="n.musicxml", notas="n.notas.json", bpm=120)
        p.abrir_proyecto(d)
        self.assertTrue(p.b_instrumental.isEnabled())
        antes, intro = (d / "n.notas.json").read_bytes(), [[k * 1.0, k + 0.9, 73, 0.5] for k in range(8)]   # insiste en el Do♯
        tonalidad = p.vista.tonalidad
        p._resultado = {"t": "fin", "nuevas": intro, "instrumental": [[0.0, 7.9]]}
        p._fin(0, False, d)
        self.assertEqual((p.notas, p.letra), (intro + voz, [""] * 8 + ["la"] * 4))
        self.assertEqual((d / "n.notas.json").read_bytes(), antes)               # solo se guarda al pulsar «Guardar»
        self.assertFalse(p.b_instrumental.isEnabled())
        self.assertEqual(p.vista.tonalidad, tonalidad)                           # la tonalidad, la de la voz
        self.assertEqual([x["rotulo"] for s in p.vista.sistemas for x in s if x.get("rotulo")], ["Instrumental", "Voz"])
        p.vista.grab()
        self.assertEqual(p._cantadas(), [8, 9, 10, 11])
        p._insertar(0, 75)                                                       # insertar en la introducción la alarga
        self.assertEqual(p._cantadas(), [9, 10, 11, 12])
        p._deshacer()
        p._deshacer()
        self.assertEqual((p.notas, p.letra, p.instrumental), (voz, ["la"] * 4, []))
        p._marcar_cambios(False)

    def test_compases_de_4_tiempos_y_barras_alineadas(self):
        """Todos los compases dibujados suman 4 tiempos y las barras caen en el mismo sitio en todas las líneas."""
        vista = self.v.partituras.vista
        vista.plegar = False                                  # sin juntar los silencios: se cuentan todos los compases
        self.addCleanup(setattr, vista, "plegar", True)
        notas, t = [[0.80, 0.89, 60, 0.8], [0.894, 1.15, 62, 0.8], [1.0, 2.6, 64, 0.8], [2.6, 3.6, 55, 0.8]], 10.0   # misma semicorchea, solape, hueco
        for k in range(160):
            dura = (0.09, 0.2, 0.31, 0.62, 1.3)[k * 7 % 5]
            notas.append([t, t + dura, 48 + k * 5 % 24, 0.8])
            t += dura + (2.5 if k % 13 == 0 else 0)
        for piano in (False, True):
            for zoom in (0.5, 1.0, 1.5, 2.0):
                vista.cambiar_zoom(zoom)
                vista.poner(notas, bpm=103, letra=[] if piano else ["sílaba" if k % 3 else "la" for k in range(len(notas))],
                            acordes=[[k * 2.0, k % 12, "m"] for k in range(20)], piano=piano)
                tiempos, piezas = {}, [p for s in vista.sistemas for p in s]
                for p in piezas:
                    clave = p["compas"], p["abajo"]
                    tiempos[clave] = tiempos.get(clave, 0) + partituras.NEGRAS[p["fig"]] * (1.5 if p["puntillo"] else 1)
                self.assertEqual(set(tiempos.values()), {4.0})
                self.assertEqual(len(tiempos), (piezas[-1]["compas"] + 1) * (2 if piano else 1))   # sin saltarse ninguno
                self.assertEqual({i for p in piezas for i in p["col"]}, set(range(len(notas))))     # ni perder notas
                barras = [[p["x0"] for p in s if p["barra"]] for s in vista.sistemas]
                ancho = max(s[-1]["x"] + s[-1]["ancho"] for s in vista.sistemas)
                inicio = vista._papel.left() + (34 + 44 + abs(vista.armadura) * 9) * vista._z
                for n in range(2, 9):      # todas las barras, en las divisiones de una misma cuadrícula
                    casilla = (ancho - inicio) / n
                    if all(abs((x - inicio) / casilla - round((x - inicio) / casilla)) < 1e-3 for b in barras for x in b):
                        break
                else:
                    self.fail(f"barras desalineadas: {barras}")
                for s in vista.sistemas[:-1]:
                    self.assertAlmostEqual(s[-1]["x"] + s[-1]["ancho"], ancho, places=3)   # las líneas llegan al margen
                for s in vista.sistemas:                                  # dentro de la línea, en orden y sin encimarse
                    for a, b in zip(s, s[1:]):
                        self.assertTrue(b["x"] > a["x"] or a["q"] == b["q"])
        vista.cambiar_zoom(1.0)

    def test_las_repeticiones_se_escriben_una_vez_sin_perder_nada(self):
        from partitura_libre.ui.pentagrama import Pentagrama
        vista = Pentagrama()
        vista.resize(1052, 800)
        notas = [[k * 0.5, k * 0.5 + 0.5, 60 + k * 5 % 13, 0.7] for k in range(4 * 37)]
        notas[4 * 18 - 1][1] += 1.0                                              # una ligada que sale de lo que no se escribe
        letra = [f"a{k}" for k in range(len(notas))]
        # desde 0: los compases 10–17 repiten los 2–9 (cambian el 5 y el 6) y, más adelante, los 28–35 llaman a los 18–25
        seguida, llamada = [2, 10, 8, [3, 4]], [18, 28, 8, []]
        for repeticiones in ([seguida], [llamada], [seguida, llamada]):
            vista.poner(notas, bpm=120, letra=letra, repeticiones=repeticiones)
            piezas = [p for s in vista.sistemas for p in s]
            escritas = {i for p in piezas for i in p["col"]}
            textos = " ".join([vista._cantado(p["col"]) for p in piezas if p["col"] and not p["ligada"]]
                              + [t for p in piezas for t in p["versos"].values()]).split()
            self.assertEqual(sorted(t for t in textos if t[0] == "a"), sorted(letra))            # todas las sílabas, una vez
            self.assertEqual(len([p for p in piezas if p.get("llamada")]), llamada in repeticiones)
            for a, b, n, distintos in repeticiones:
                for k in range(n):
                    suyas = range(4 * (b + k), 4 * (b + k) + 4)
                    self.assertEqual(set(suyas) <= escritas, k in distintos)
                    for i in suyas if k not in distintos else ():               # cada una, en su sitio de la primera vez
                        self.assertEqual(vista._escrita(i), i - 4 * (b - a))
                        self.assertEqual(vista.rect_de(i), vista.rect_de(i - 4 * (b - a)))
                        aqui, alli = vista.lugar_de(notas[i][0] + 0.1), vista.lugar_de(notas[i][0] + 0.1 - 2 * (b - a))
                        self.assertEqual(aqui[0], alli[0])
                        self.assertAlmostEqual(aqui[1], alli[1], places=3)
            tiempos = {}
            for p in piezas:
                if not p.get("llamada"):
                    tiempos[p["compas"]] = tiempos.get(p["compas"], 0) + partituras.NEGRAS[p["fig"]] * (1.5 if p["puntillo"] else 1)
            self.assertEqual(set(tiempos.values()), {4.0})
            self.assertEqual(vista.exportar_pdf(self.dir / "r.pdf"), len(vista._hojas))
            vista.grab()
        orden = list(dict.fromkeys(p["compas"] for p in piezas))
        self.assertEqual(orden, [0, 1, 2, 3, 4, 5, 6, 13, 14, 7, 8, 9] + list(range(18, 29)) + [36])
        signos = {p["compas"]: p["signo"] for p in piezas if p.get("signo")}
        self.assertTrue(signos[2]["abre"] and signos[9]["cierra"])
        self.assertEqual([signos[k]["vez"] for k in (5, 6, 13, 14)], [1, 1, 2, 2])
        vista.marcar_sonando(4 * 10)
        self.assertEqual(vista.sonando, 4 * 2)
        for plegar, insertar in ((False, False), (True, True)):                  # desmarcada o al introducir notas, se ve todo
            vista.plegar_repeticiones(plegar)
            vista.modo_insertar(insertar)
            self.assertEqual({i for s in vista.sistemas for p in s for i in p["col"]}, set(range(len(notas))))
        vista.modo_insertar(False)
        vista.poner(notas[:40], bpm=120, repeticiones=[seguida])                 # ya no son los compases que se analizaron
        self.assertEqual({i for s in vista.sistemas for p in s for i in p["col"]}, set(range(40)))

    def test_se_dice_que_ia_se_uso_y_game_se_ofrece_sin_descargar_solo(self):
        from partitura_libre import canto
        p = self.v.partituras
        d = proyectos.crear("Con qué se hizo", "partitura")
        escribir_wav(d / "a.wav", [(60, 0.5)])
        proyectos.guardar(d, {**proyectos.leer(d), "audio": "a.wav"})
        for k, (tempos, ia, esperado) in enumerate(((None, None, "Compases: sin Beat This!"),
                                                    ([[-0.5, 96.2, ""]], "GAME", "Notas: GAME  ·  Compases: Beat This!"))):
            partituras.guardar_notas(d / f"{k}.notas.json", 96.2, [[1.0, 1.5, 60, 0.7]], ["la"], tempos=tempos or ())
            proyectos.anotar_resultado(d, "partitura", midi="n.mid", musicxml="n.musicxml", notas=f"{k}.notas.json", bpm=96.2,
                                       **({"ia": ia} if ia else {}))
            p.abrir_proyecto(d)
            self.assertEqual(p.e_ias.text(), esperado)
        pedidas, original = [], (tema.descarga_con_dialogo, canto.instalado)
        tema.descarga_con_dialogo = lambda padre, titulo, detalle, *a: pedidas.append(detalle)
        try:
            p.con_letra.setChecked(True)
            for puesto in (True, False):
                canto.instalado = lambda puesto=puesto: puesto
                p._botones()
                self.assertEqual(p.b_canto.isVisibleTo(p), not puesto)
                self.assertIn("GAME" if puesto else "Basic Pitch", p.e_canto.text())
            self.assertEqual(pedidas, [])
            p.b_canto.click()
        finally:
            tema.descarga_con_dialogo, canto.instalado = original
        self.assertEqual(len(pedidas), 1)
        self.assertIn("SOLO PARA USO NO COMERCIAL", pedidas[0])           # las condiciones, antes de descargar nada

    def test_ajustar_compases_no_toca_las_notas_ni_guarda_solo(self):
        p = self.v.partituras
        d = proyectos.crear("Compases", "partitura")
        escribir_wav(d / "a.wav", [(60, 0.5)])
        partituras.guardar_notas(d / "n.notas.json", 103, [[1.0 + k, 1.4 + k, 60 + k, 0.7] for k in range(8)], ["la"] * 8)
        proyectos.guardar(d, {**proyectos.leer(d), "audio": "a.wav"})
        proyectos.anotar_resultado(d, "partitura", midi="n.mid", musicxml="n.musicxml", notas="n.notas.json", bpm=103)
        p.abrir_proyecto(d)
        self.assertTrue(p.b_compases.isEnabled())
        notas, letra, antes = [list(n) for n in p.notas], list(p.letra), (d / "n.notas.json").read_bytes()
        tempos = [[-0.5979, 155.746393, ""], [4.0252, 156.1, None]]
        p._resultado = {"t": "fin", "tempos": tempos, "acordes": [[0.0, 0, ""]]}
        p._fin(0, False, d)
        self.assertEqual((p.notas, p.letra, p._tempos(), p.acordes), (notas, letra, tempos, [[0.0, 0, ""]]))
        self.assertEqual((d / "n.notas.json").read_bytes(), antes)                # solo se guarda al pulsar «Guardar»
        self.assertEqual(list(p.vista._marcas) or [-0.5979], [-0.5979])
        marcas = [x["tempo"] for s in p.vista.sistemas for x in s if x.get("tempo")]
        self.assertEqual(marcas, ["Allegro ♩ = 156"])                            # el ajuste fino no se escribe
        p.vista.grab()
        p.renombrar_tempo(-0.5979)                                               # cambiar solo el nombre no mueve los compases
        p._editor_tempo.setText("Con brío ♩ = 156")
        p._editor_tempo.editingFinished.emit()
        self.assertEqual((p._tempos(), p.tempo.value()), ([[-0.5979, 155.746393, "Con brío"], tempos[1]], 0))
        p._marcar_cambios(False)

    def test_lector_pide_lo_que_falta_sin_descargar_solo(self):
        from partitura_libre import editor, lector
        from tests.test_lector import DATOS
        lec, pedidas = self.v.lector, []
        self.assertFalse(lec.b_tocar.isEnabled() or lec.b_parar.isEnabled() or lec.b_guardar.isEnabled())
        buscar, descarga = editor.buscar, tema.descarga_con_dialogo
        editor.buscar, tema.descarga_con_dialogo = (lambda: (None, "")), (lambda padre, titulo, *a: pedidas.append(titulo))
        try:
            lec.recargar()
            self.assertTrue(lec.b_ms.isVisibleTo(lec))
            lec.abrir(str(DATOS / "minueto-bach.pdf"))
            self.assertTrue(lec.b_tocar.isEnabled())
            lec.tocar()
        finally:
            editor.buscar, tema.descarga_con_dialogo = buscar, descarga
        self.assertEqual(pedidas, ["Descargar MuseScore portable"])   # se ofrece (con su tamaño); nada se baja sin aceptar
        self.assertFalse(lec.ocupada)
        if editor.buscar()[0] and not lector.audiveris():
            tema.descarga_con_dialogo = lambda padre, titulo, *a: pedidas.append(titulo)
            try:
                lec.tocar()
            finally:
                tema.descarga_con_dialogo = descarga
            self.assertEqual(pedidas[-1], "Descargar Audiveris")

    def test_lector_toca_con_el_instrumento_elegido(self):
        from partitura_libre import audio, editor
        from tests.test_lector import DOS_PARTES
        if not editor.buscar()[0]:
            self.skipTest("MuseScore no está descargado")
        lec, sonado = self.v.lector, []
        partitura = self.dir / "dos partes.musicxml"
        partitura.write_text(DOS_PARTES, encoding="utf-8")
        reproducir, parar = audio.reproducir_archivo, audio.parar_reproduccion
        audio.reproducir_archivo = lambda ruta, desde=0.0: (sonado.append(Path(ruta)), 2.0)[1]   # sin depender de altavoces
        try:
            self.v.ir(2)
            lec.abrir(str(partitura))
            lec.instrumento.setCurrentText("Violín")
            lec.tocar()
            self.assertTrue(lec.ocupada and lec.b_cancelar.isVisibleTo(lec) and not lec.b_abrir.isEnabled())
            self.assertTrue(esperar(lambda: not lec.ocupada, 120), lec.e_estado.text())
            self.assertEqual(self.dialogos, [])
            self.assertTrue(sonado[-1].is_file())
            self.assertIn("violín", lec.e_estado.text())
            self.assertTrue(lec.b_guardar.isEnabled() and lec.b_parar.isEnabled())
            leida = lec.leida

            lec.tocar()                                    # el mismo instrumento otra vez: suena al momento
            self.assertFalse(lec.ocupada)
            self.assertEqual(len(sonado), 2)
            lec.instrumento.setCurrentText("Flauta")       # otro: se reutiliza la partitura ya leída
            lec.tocar()
            self.assertTrue(esperar(lambda: not lec.ocupada, 120), lec.e_estado.text())
            self.assertEqual(lec.leida, leida)
            self.assertNotEqual(sonado[-1], sonado[0])

            lec.instrumento.setCurrentText("Trompeta")     # cancelar a medias deja la página lista
            lec.tocar()
            lec.cancelar()
            self.assertTrue(esperar(lambda: not lec.ocupada, 30))
            self.assertEqual(lec.e_estado.text(), "Cancelado.")
            self.assertTrue(lec.b_tocar.isEnabled())

            import shutil                                  # «Vaciar temporales» no la deja rota
            shutil.rmtree(lec.carpeta)
            lec.instrumento.setCurrentText("Violín")
            lec.tocar()
            self.assertTrue(esperar(lambda: not lec.ocupada, 120), lec.e_estado.text())
            self.assertTrue(sonado[-1].is_file())
        finally:
            audio.reproducir_archivo, audio.parar_reproduccion = reproducir, parar

    def test_ajustes_diagnostico_y_contenido(self):
        a = self.v.ajustes
        a._diagnosticar()
        self.assertTrue(esperar(lambda: a.b_diag.isEnabled(), 60))
        self.assertIn("Runtime portable", a.t_diag.toPlainText())
        a._medir()
        self.assertTrue(esperar(lambda: "TOTAL" in a.e_contenido.text(), 60))
        self.assertIn("runtime/", a.e_contenido.text())


if __name__ == "__main__":
    unittest.main()
