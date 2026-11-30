"""La partitura en papel, al estilo de un editor de notación: página con título, sistemas que
se reparten a lo ancho, clave, compás, barras de compás, figuras, silencios, nombres de nota y
letra. Se edita con el ratón y el teclado y se exporta a PDF. Dibujada con la fuente Bravura (SMuFL)."""
import math
from pathlib import Path

from PySide6.QtCore import QMarginsF, QPointF, QRect, QRectF, Qt, Signal
from PySide6.QtGui import QColor, QFont, QFontDatabase, QFontMetrics, QPageLayout, QPageSize, QPainter, QPainterPath, QPdfWriter, QPen
from PySide6.QtWidgets import QToolTip, QWidget

from .. import partituras

ESP = 10            # píxeles entre dos líneas del pentagrama con el zoom al 100 %
NOMBRE = "#1d5fa8"   # color de los nombres de nota (la letra va en negro)
SONANDO = "#d9822b"  # nota que está sonando al reproducir
MESA, PAPEL, TINTA, ELEGIDA, TENUE = "#2f3948", "#fdfcf7", "#1b2433", "#0f9d8f", "#7a8494"
A4_ANCHO, A4_ALTO = 1000, 1414   # hoja A4 en unidades de dibujo (en pantalla se escala al ancho de la ventana)
MARGEN, CABECERA = 60, 96         # margen de la hoja y alto del título, en esas unidades (este, por la escala)
MAX_SILENCIOS = 8                 # compases en silencio que se juntan en uno: sobre él tienen que caber sus acordes
REGULARES = (0.9, 0.75)           # parte de los compases que debe caber en una casilla: de las dos, la que ocupe menos líneas
# Símbolos SMuFL de Bravura
G_CLAVE = {"sol8": "\ue052", "sol": "", "fa": "", "do3": "", "do4": ""}
G_CABEZA = {"redonda": "", "blanca": ""}
G_SEGNO = "\ue047"   # llamada a otro trozo
G_BEMOL, G_BECUADRO = "\ue260", "\ue261"
# Armadura: (letra, octava) de cada alteración en clave de Sol, en el orden en que se escriben
ARMADURA_SOL = {1: [(3, 5), (0, 5), (4, 5), (1, 5), (5, 4), (2, 5), (6, 4)], -1: [(6, 4), (2, 5), (5, 4), (1, 5), (4, 4), (0, 5), (3, 4)]}
# Posición de la armadura en cada clave respecto a la de Sol (en pasos de pentagrama) y altura máxima permitida
DESPLAZA_CLAVE = {"sol": (0, 9), "sol8": (0, 9), "fa": (-2, 9), "do3": (-1, 9), "do4": (1, 8)}
ANCHO_ALTERACION = 9
G_NEGRA, G_SOSTENIDO, G_CUATRO, G_PUNTILLO = "", "", "", ""
G_CORCHETE = {("corchea", True): "", ("corchea", False): "",
              ("semicorchea", True): "", ("semicorchea", False): ""}
G_SILENCIO = {"redonda": ("", 6), "blanca": ("", 4), "negra": ("", 4),
              "corchea": ("", 4), "semicorchea": ("", 4)}   # (símbolo, posición en el pentagrama)

_familia = None


def fuente_musical():
    """Familia de la fuente de notación incluida en el programa (None si no se pudo cargar)."""
    global _familia
    if _familia is None:
        i = QFontDatabase.addApplicationFont(str(Path(__file__).resolve().parents[1] / "recursos" / "Bravura.otf"))
        _familia = (QFontDatabase.applicationFontFamilies(i) or [""])[0] if i >= 0 else ""
    return _familia or None


class Pentagrama(QWidget):
    elegida = Signal(int)                 # clic en una nota
    arrastrada = Signal(int, int, bool)   # (nota, nuevo tono, es el primer paso del arrastre)
    insertada = Signal(int, int)          # modo introducir: (nota tras la que va, o -1 al principio; tono)
    tecla = Signal(str)                   # atajos de edición
    tempo_pedido = Signal(float)          # clic en una marca de tempo: (segundo en que empieza)
    titulo_pedido = Signal()              # clic en el título: cambiar el nombre de la partitura
    hojas = Signal(int)                   # cambió el n.º de páginas A4 que ocupa (por el zoom o las notas)

    # Mismas teclas que MuseScore: N introducir, 3-7 figura, A-G nota, 0 silencio, . puntillo, Ctrl+L letra
    TECLAS = {Qt.Key_Up: "arriba", Qt.Key_Down: "abajo", Qt.Key_Left: "anterior", Qt.Key_Right: "siguiente",
              Qt.Key_Delete: "borrar", Qt.Key_Backspace: "borrar", Qt.Key_N: "modo", Qt.Key_Space: "reproducir",
              Qt.Key_0: "silencio", Qt.Key_Period: "puntillo", Qt.Key_Escape: "escape"}

    def __init__(self):
        super().__init__()
        self.notas, self.sel, self.bpm, self.clave, self.nombres, self.letra = [], -1, 120, "sol", True, []
        self.acordes = []   # [[segundo, raíz, tipo], …] encima del pentagrama
        self.tempos = [[0.0, 120, ""]]   # [[segundo, bpm, indicación], …]: el primero es el tempo inicial
        self.instrumental = []   # trozos en que las notas son de los instrumentos: llevan su rótulo
        self.repeticiones, self.plegar = [], True   # ver partituras.elegir_repeticiones; plegar: escribirlas una sola vez
        self._doble = {}     # nota que no se escribe por estar en una repetición -> la escrita que suena igual (o -1)
        self._signos = {}    # compás -> {"abre", "cierra", "vez", "vez_ini", "vez_fin"}
        self._marcas = {}
        self._caja_titulo = None   # zona del título dibujado: pulsarla cambia el nombre
        self.armadura, self.tonalidad = 0, "Do mayor"
        self.sonando = -1    # índice de la nota que suena al reproducir (-1: ninguna)
        self.cursor = None   # segundo por el que va la reproducción: se dibuja una línea que avanza
        self.titulo, self.zoom, self.insertar, self.piano = "", 1.0, False, False   # zoom: tamaño en la hoja impresa
        self._z = 1.0        # escala en pantalla: el zoom por el tamaño al que se ve la hoja
        self._hojas = []     # rectángulo de cada página A4 en pantalla
        self.sistemas = []   # cada sistema: lista de piezas {'col': índices de notas (vacío = silencio), 'q', 'fig', 'x', 'barra', 'ancho', 'compas', …}
        self._sis_y = []     # y de la línea inferior de cada sistema
        self._cajas = []     # (rectángulo, índice de nota) para elegir con el ratón
        self._papel = QRectF()
        self._arrastre = None
        self.setFocusPolicy(Qt.StrongFocus)
        self.setMouseTracking(True)   # para decir qué es cada nota al pasar el ratón por encima
        self.setMinimumWidth(560)

    # -- contenido ----------------------------------------------------------
    def poner(self, notas, sel=-1, bpm=120, clave="", nombres=True, letra=(), titulo="", armadura=None, acordes=(), tempos=None, piano=False,
             repeticiones=(), instrumental=()):
        """`letra` es el texto bajo cada nota (paralela a `notas`). `armadura` en quintas (+ sostenidos,
        − bemoles); None la detecta de las notas."""
        self.notas, self.sel, self.bpm, self.nombres, self.letra = notas, sel, bpm or 120, nombres, list(letra)
        self.acordes, self.repeticiones, self.instrumental = list(acordes), list(repeticiones or ()), list(instrumental)
        self.tempos = partituras.tempos_de(self.bpm, tempos)
        self.clave, self.titulo = clave or partituras.clave_adecuada(partituras.cantadas(notas, self.instrumental), voz=any(self.letra)), titulo
        self.piano = bool(piano and notas and not any(self.letra))
        detectada = partituras.tonalidad(partituras.cantadas(notas, self.instrumental))
        self.armadura = detectada[0] if armadura is None else armadura
        self.tonalidad = detectada[1] if armadura is None else partituras.nombre_armadura(armadura)
        self._componer()
        self.update()

    def cambiar_zoom(self, zoom):
        """Tamaño de la música en la hoja: el PDF sale igual que se ve, con las mismas páginas."""
        self.zoom = max(0.5, min(2.0, zoom))
        self._componer()
        self.update()

    def modo_insertar(self, si):
        self.insertar = si
        self.setCursor(Qt.CrossCursor if si else Qt.ArrowCursor)
        if self.repeticiones:   # al introducir notas se ve todo escrito, sin repeticiones
            self._componer()
        self.update()

    def plegar_repeticiones(self, si):
        self.plegar = si
        self._componer()
        self.update()

    def resizeEvent(self, _):
        self._componer()

    def _cantado(self, col):
        return " ".join(self.letra[i] for i in col if i < len(self.letra) and self.letra[i])

    def _fuente(self, px, z, cursiva=False, serif=False):
        f = QFont("serif" if serif else self.font().family())
        f.setPixelSize(max(8, round(px * z)))
        f.setItalic(cursiva)
        return f

    @staticmethod
    def _de_mas(piezas):
        """(1 si el sistema lleva corchetes de 1.ª o 2.ª vez, líneas de letra de más): lo que necesita más alto."""
        return any(p.get("signo", {}).get("vez") for p in piezas), max((n for p in piezas for n in p["versos"]), default=0)

    def _alto_sistema(self, z, piezas=()):
        corchete, letras = self._de_mas(piezas)
        return (28 * ESP * z if self.piano else 15 * ESP * z) + (19 * z if any(self.letra) else 0) + (30 * z if self.nombres else 0) + (22 * z if self.acordes else 0) \
            + (20 * z if self.notas else 0) + 19 * z * letras + (20 * z if corchete else 0)

    def _sobre(self, z, piezas=()):
        """Espacio de un sistema por encima de su línea inferior (notas agudas y, si hay, acordes)."""
        return 8.5 * ESP * z + (22 * z if self.acordes else 0) + (20 * z if self.notas else 0) \
            + (20 * z if self._de_mas(piezas)[0] else 0)

    def _piezas(self):
        """Figuras y silencios de toda la partitura, en orden: en cada pentagrama, todos los compases suman 4 tiempos."""
        pentagramas = [[i for i in range(len(self.notas)) if not self.piano or (self._clave_nota(i) == "fa") == abajo]
                       for abajo in ((False, True) if self.piano else (False,))]
        ritmos = [[(a, b, [indices[i] for i in col]) for a, b, col in partituras.ritmo([self.notas[i] for i in indices], self.tempos)]
                  for indices in pentagramas]
        total = max([-(-r[-1][1] // 4) * 4 for r in ritmos if r], default=0)   # hasta el final del último compás
        piezas = []

        def anadir(abajo, inicio, final, col):
            for k, (q, fig, puntillo) in enumerate(partituras.figuras(inicio, final, silencio=not col)):
                piezas.append({"col": col, "q": q, "versos": {}, "compas": int(q // 4), "fig": fig, "puntillo": puntillo, "abajo": abajo,
                               "silencio": None if col else fig, "ligada": bool(col) and k > 0, "barra": False,
                               "t": self.notas[col[0]][0] if col and k == 0 else partituras.segundos_en(q, self.tempos)})   # segundo en que suena
        for abajo, r in enumerate(ritmos):
            fin_previo = 0.0
            for inicio, final, col in r:
                anadir(bool(abajo), fin_previo, inicio, [])
                anadir(bool(abajo), inicio, final, col)
                fin_previo = final
            anadir(bool(abajo), fin_previo, total, [])
        piezas.sort(key=lambda p: (p["q"], p["abajo"]))
        arm, compas, estado = partituras.alteraciones(self.armadura), None, {}
        for p in piezas:                     # ¿lleva alguna alteración escrita? (las alteraciones valen hasta el final del compás)
            if p["compas"] != compas:
                compas, estado = p["compas"], {}
            for i in p["col"]:
                letra, alt, octava = partituras.deletrear(self.notas[i][2], self.armadura)
                p["alterada"] = p.get("alterada") or (not p["ligada"] and alt != estado.get((letra, octava), arm.get(letra, 0)))
                estado[(letra, octava)] = alt
        for t, raiz, tipo in self.acordes:   # cada acorde, sobre lo que suena cuando empieza
            q = partituras.negras_en(t, self.tempos) + 0.1
            p = next((p for p in reversed(piezas) if p["q"] <= q), piezas[0] if piezas else None)
            if p is not None:
                nombre = partituras.nombre_acorde(raiz, tipo, self.armadura)
                p["acorde"] = f'{p["acorde"]}  {nombre}' if p.get("acorde") else nombre
        for k, (t, bpm, texto) in enumerate(self.tempos):   # el tempo inicial y cada cambio, sobre su compás
            if texto is None:                # ajuste fino de los compases: no se escribe
                continue
            q = partituras.negras_en(t, self.tempos) - 0.1
            p = piezas[0] if k == 0 and piezas else next((p for p in piezas if p["q"] >= q), None)
            if p is not None:
                p["tempo"], p["tempo_t"] = partituras.marca_tempo(bpm, texto), t
        for t, rotulo in partituras.rotulos(self.notas, self.instrumental):
            q = round(partituras.negras_en(t, self.tempos) * 4) / 4
            p = next((p for p in piezas if p["col"] and not p["ligada"] and p["q"] >= q), None)
            if p is not None:
                p["rotulo"] = rotulo
        return self._juntar_silencios(self._plegar(piezas))

    def _plegar(self, piezas):
        """Escribe una sola vez lo que se repite: entre 𝄆 y 𝄇 si va seguido (con los compases distintos en 1.ª y 2.ª
        vez) y, si no, con una llamada. La letra de la otra vez, si es distinta, va debajo de la primera."""
        self._doble, self._signos = {}, {}
        if not self.plegar or self.insertar or not self.repeticiones:
            return piezas
        compases = {}
        for p in piezas:
            compases.setdefault(p["compas"], []).append(p)
        if any(b + n > len(compases) for _a, b, n, _d in self.repeticiones):   # la partitura ya no es la que se analizó
            return piezas
        detras, fuera, llamadas, usadas = {}, set(), {}, {}   # usadas: líneas de letra que ya tiene cada compás
        for a, b, n, distintos in self.repeticiones:
            comunes = [k for k in range(n) if k not in distintos]
            if b == a + n:
                self._signos.setdefault(a, {})["abre"] = True
                self._signos.setdefault(b - 1, {})["cierra"] = True
                for g in partituras.grupos(distintos):
                    detras[a + g[-1]] = [b + k for k in g]   # lo de la 2.ª vez, justo detrás de lo de la 1.ª
                    for vez, desde in ((1, a), (2, b)):
                        for k in g:
                            self._signos.setdefault(desde + k, {}).update(vez=vez, vez_ini=k == g[0], vez_fin=k == g[-1])
            fuera |= {b + k for k in range(n)}
            origen = [p for k in comunes for p in compases[a + k]]
            notas = [p for p in origen if p["col"] and not p["ligada"]]
            otras = [p for k in comunes for p in compases[b + k] if p["col"] and not p["ligada"]]
            for p in otras:
                q = p["q"] - 4 * (b - a)
                for i in p["col"]:
                    cerca = min(((abs(o["q"] - q), abs(self.notas[j][2] - self.notas[i][2]), j) for o in notas for j in o["col"]), default=(9,))
                    self._doble[i] = cerca[2] if cerca[0] <= 2 else -1
            silabas = lambda ps: [t for p in ps for t in [self._cantado(p["col"])] if t]
            linea = 0
            if not partituras.misma_letra(silabas(notas), silabas(otras)):
                linea = 1 + max(usadas.get(a + k, 0) for k in comunes)
                usadas.update({a + k: linea for k in comunes})
                primera = next((p for p in notas if self._cantado(p["col"])), None)
                if primera:
                    primera.setdefault("numero", "1. ")
                for tramo in partituras.grupos(comunes):     # una sílaba no salta por encima de un compás distinto
                    sitios = [p for k in tramo for p in compases[a + k] if not p["ligada"]]
                    for p in otras:
                        texto, q = self._cantado(p["col"]), p["q"] - 4 * (b - a)
                        if texto and p["compas"] - b in tramo:
                            sitio = min(sitios, key=lambda o: (abs(o["q"] - q) + (0 if o["col"] else 1), o["q"]))
                            previo = sitio["versos"].get(linea, "")
                            sitio["versos"][linea] = previo[:-1] + texto if previo.endswith("-") else f"{previo} {texto}".strip()
                inicio = next((p for p in origen if linea in p["versos"]), None)
                inicio["versos"][linea] = f"{linea + 1}. " + inicio["versos"][linea]
            if b != a + n:
                llamadas[b] = f"Como c. {a + 1}–{a + n}" + (f" (letra {linea + 1})" if linea else "")
        for despues in detras.values():
            fuera -= set(despues)
        movidos = {k for despues in detras.values() for k in despues}
        salida, previo = [], -1
        for k in range(len(compases)):
            if k in llamadas:
                primera = compases[k][0]
                salida.append({"col": [], "versos": {}, "q": primera["q"], "compas": k, "fig": "", "puntillo": False, "abajo": False,
                               "silencio": None, "ligada": False, "barra": False, "t": primera["t"], "llamada": llamadas[k]})
            for c in ([] if k in fuera or k in movidos else [k] + detras.get(k, [])):
                if c != previo + 1:
                    for p in compases[c]:
                        if p["q"] == 4 * c and p["ligada"]:
                            p["suelta"] = True               # su comienzo no está justo antes: sin ligadura
                salida += compases[c]
                previo = c
        self._doble = {i: j for i, j in self._doble.items() if not any(i in p["col"] for p in salida)} if self._doble else {}
        return salida

    def _juntar_silencios(self, piezas):
        """Varios compases seguidos en silencio se escriben como uno con su número encima, y sobre él, los acordes de
        cada uno separados por |. En piano tienen que callar las dos manos."""
        if not self.plegar or self.insertar:
            return piezas
        compases = []
        for p in piezas:
            if compases and compases[-1][0]["compas"] == p["compas"]:
                compases[-1].append(p)
            else:
                compases.append([p])
        salida, grupo = [], []

        def cerrar():
            if len(grupo) < 2:
                salida.extend(p for c in grupo for p in c)
            else:
                acordes = [c[0].get("acorde") or next((p["acorde"] for p in c if p.get("acorde")), "–") for c in grupo]
                primera = {**grupo[0][0], "multi": len(grupo), "fig": "", "silencio": None, "abajo": False}
                primera.pop("acorde", None)
                if any(a != "–" for a in acordes):
                    primera["acorde"] = " | ".join(acordes)
                salida.append(primera)
            grupo.clear()
        for c in compases:
            calla = all(p["silencio"] == "redonda" and not p["versos"] for p in c) and c[0]["compas"] not in self._signos
            sigue = grupo and c[0]["compas"] == grupo[-1][0]["compas"] + 1 and len(grupo) < MAX_SILENCIOS \
                and not any(p.get("tempo") for p in c)   # un cambio de tempo se tiene que ver en su compás
            if not (calla and sigue):
                cerrar()
            if calla:
                grupo.append(c)
            else:
                salida.extend(c)
        cerrar()
        return salida

    def _pulso_escrito(self, t):
        """Pulso en que está escrito lo que suena en el segundo t (en una repetición, el de la primera vez)."""
        q = partituras.negras_en(t, self.tempos)
        if self._doble or self._signos:
            for _ in self.repeticiones:                      # una llamada puede llevar a la segunda vez de otra
                for a, b, n, distintos in self.repeticiones:
                    k = int(q // 4) - b
                    if 0 <= k < n and k not in distintos:
                        q -= 4 * (b - a)
        return q

    def _escrita(self, i):
        """La nota de la hoja que representa a la nota i."""
        for _ in self.repeticiones:
            i = self._doble.get(i, i)
        return i

    def _medir(self, grupos, z, sangria):
        """Coloca lo más junto posible los grupos de piezas simultáneas de un compás, sin que se toquen las figuras ni
        sus textos (una sílaba larga solo tiene que dejar sitio a la siguiente). Devuelve ([x, …], ancho total)."""
        m_letra, m_nombre, m_acorde = self._metricas
        xs, x, libre = [], sangria, {}                    # libre: hasta dónde está ocupada cada fila
        for g in grupos:
            filas = []                                    # (fila, lo que ocupa a la izquierda de x, y a la derecha)
            for p in g:
                for n, texto in p["versos"].items():
                    filas.append((f"letra{n}", 2, m_letra.horizontalAdvance(texto) + 5 * z))
                if p.get("llamada"):
                    filas.append(("acorde", 2, m_acorde.horizontalAdvance(p["llamada"]) + 8 * z))
                filas.append(("figura", 12 * z if p.get("alterada") else 0, (24 if p["col"] else 20) * z + (5 * z if p["puntillo"] else 0)))
                if p.get("multi"):
                    filas.append(("figura", 0, 90 * z))
                if p.get("acorde"):   # los de un silencio largo se encogen si no caben
                    ancho = m_acorde.horizontalAdvance(p["acorde"]) + 8 * z
                    filas.append(("acorde", 2, min(ancho, 340 * z) if p.get("multi") else ancho))
                if p["col"] and not p["ligada"]:
                    if self._cantado(p["col"]):
                        filas.append(("letra", 2, m_letra.horizontalAdvance(p.get("numero", "") + self._cantado(p["col"])) + 5 * z))
                    if self.nombres:
                        medio = max(m_nombre.horizontalAdvance(partituras.solfeo(self.notas[i][2], self.armadura)) for i in p["col"][:2]) / 2
                        filas.append(("nombre", medio - 6 * z, medio + 9 * z))
            x = max([x] + [libre[f] + izquierda for f, izquierda, _ in filas if f in libre])
            xs.append(x)
            for f in {f for f, _, _ in filas}:
                libre[f] = x + max(derecha for g_, _, derecha in filas if g_ == f)
        return xs, max(libre.values())

    def _repartir(self, izq, der, z):
        """Reparte los compases en sistemas entre `izq` y `der` sobre una cuadrícula igual en todos: las barras de
        compás quedan unas debajo de otras. Caben tantos por línea como permita la mayoría (ver REGULARES); uno con
        demasiadas notas ocupa varias casillas, y así no obliga a gastar papel en toda la partitura."""
        f_acorde = self._fuente(15, z)
        f_acorde.setBold(True)
        self._metricas = [QFontMetrics(f) for f in (self._fuente(14, z, cursiva=True), self._fuente(12, z), f_acorde)]
        izq += (44 + abs(self.armadura) * ANCHO_ALTERACION) * z   # clave y armadura
        util, margen = der - izq, 14 * z                  # margen: de la barra a la primera figura
        compases = []
        for p in self._piezas():
            if not compases or compases[-1][0][0]["compas"] != p["compas"]:
                compases.append([])
            if compases[-1] and compases[-1][-1][0]["q"] == p["q"]:
                arriba = compases[-1][-1][0]              # suenan a la vez en los dos pentagramas del piano
                arriba["fila"] = 0 if p["ligada"] else len(p["col"])   # los nombres, del grave al agudo
                compases[-1][-1].append(p)
            else:
                compases[-1].append([p])
        bloques = []                                      # (grupos, posiciones, ancho, sangría, sitio para 𝄇); un compás que no cabe en una línea, en varios
        for grupos in compases:
            signo, primero = self._signos.get(grupos[0][0]["compas"], {}), True
            while grupos:
                sangria = margen + (34 * z if not bloques else 0)   # el 4/4, solo al principio
                abre = primero and signo.get("abre", False)
                sangria += 12 * z if abre else 0
                cuantos = len(grupos)
                xs, ancho = self._medir(grupos, z, sangria)
                while ancho > util and cuantos > 1:
                    cuantos -= 1
                    xs, ancho = self._medir(grupos[:cuantos], z, sangria)
                cierra = signo.get("cierra", False) and cuantos == len(grupos)
                cola = 12 * z if cierra else 0
                grupos[0][0]["signo"] = {**signo, "abre": abre, "cierra": cierra, "vez_ini": primero and signo.get("vez_ini"),
                                         "vez_fin": cuantos == len(grupos) and signo.get("vez_fin")}
                bloques.append((grupos[:cuantos], xs, ancho + cola, sangria, cola))
                grupos, primero = grupos[cuantos:], False
                if grupos:
                    bloques[-1][0][-1][-1]["abierto"] = True   # el compás sigue en la línea siguiente: sin barra
        anchos = sorted(b[2] for b in bloques)

        def lineas_de(por_linea):
            """[[[bloque, n.º de casillas], …], …]: cada línea, con sus compases en `por_linea` casillas."""
            lineas, usadas = [], por_linea
            for k, b in enumerate(bloques):
                casillas = min(por_linea, max(1, math.ceil(b[2] * por_linea / util - 1e-6)))
                if b[0][-1][-1].get("abierto") or (k and bloques[k - 1][0][-1][-1].get("abierto")):   # compás partido
                    casillas = por_linea
                if usadas + casillas > por_linea:
                    if lineas:
                        lineas[-1][-1][1] += por_linea - usadas   # el último llega hasta el margen
                    lineas.append([])
                    usadas = 0
                lineas[-1].append([b, casillas])
                usadas += casillas
            return lineas
        # con dos casillas la barra va en el centro o no hay: nunca gasta más que con una
        opciones = {max(2, min(8, int(util // anchos[min(len(anchos) - 1, int(len(anchos) * r))]))) if anchos else 2 for r in REGULARES}
        por_linea = min(sorted(opciones), key=lambda n: len(lineas_de(n)))
        lineas, casilla = lineas_de(por_linea), util / por_linea
        sistemas = []
        for linea in lineas:
            sistemas.append([])
            x0 = izq
            for n, ((grupos, xs, ancho, sangria, cola), casillas) in enumerate(linea):
                fin, escala = x0 + casillas * casilla, (casillas * casilla - sangria - cola) / (ancho - sangria - cola)
                xs = [x0 + sangria + (x - sangria) * escala for x in xs]
                for g, x, siguiente in zip(grupos, xs, xs[1:] + [fin]):
                    for p in g:
                        p["x"], p["ancho"] = x, siguiente - x
                grupos[0][0].update(barra=n > 0, x0=x0, x1=fin)
                sistemas[-1] += [p for g in grupos for p in g]
                x0 = fin
        return sistemas or [[]]

    def _por_pagina(self, sistemas, z):
        """Sistemas de cada página A4 con el tamaño `z` (la primera lleva el título): [[y de la línea inferior, …], …]"""
        paginas, y = [[]], MARGEN + CABECERA * z
        for piezas in sistemas:
            alto = self._alto_sistema(z, piezas)
            if paginas[-1] and y + alto > A4_ALTO - MARGEN:
                paginas.append([])
                y = MARGEN
            paginas[-1].append(y + self._sobre(z, piezas))
            y += alto
        return paginas

    def _componer(self):
        # Se reparte como en el PDF, en unidades de la hoja, y se escala al ancho de la ventana: lo que se ve es lo
        # que se imprime, con los mismos compases en cada sistema y los mismos sistemas en cada página.
        z = self.zoom
        f = max(self.width() - 52, 500) / A4_ANCHO   # píxeles de pantalla por unidad de la hoja
        self._z = zs = z * f
        e = ESP * zs
        self.sistemas = self._repartir(MARGEN + 34 * z, A4_ANCHO - MARGEN - 30 * z, z)
        for piezas in self.sistemas:
            for p in piezas:
                p["x"], p["ancho"] = 26 + p["x"] * f, p["ancho"] * f
                if "x0" in p:
                    p["x0"], p["x1"] = 26 + p["x0"] * f, 26 + p["x1"] * f
        self._hojas, self._sis_y, arriba = [], [], 22
        for bases in self._por_pagina(self.sistemas, z):
            hoja = QRectF(26, arriba, A4_ANCHO * f, A4_ALTO * f)
            self._hojas.append(hoja)
            self._sis_y += [hoja.top() + y * f for y in bases]
            arriba = hoja.bottom() + 24
        self._papel = self._hojas[0].adjusted(MARGEN * f, MARGEN * f, -MARGEN * f, -MARGEN * f)   # zona escrita
        self.setMinimumHeight(int(arriba + 2))
        self.hojas.emit(len(self._hojas))
        z = zs
        self._marcas = {}  # zona de cada marca de tempo dibujada (segundo -> rectángulo): pulsarla la edita
        self._cajas = []   # zona sensible de cada nota; se calcula aquí y no al pintar, porque solo se pinta lo visible
        for piezas, base in zip(self.sistemas, self._sis_y):
            for p in piezas:
                for i in p["col"]:
                    clave = self._clave_nota(i)
                    pos = max(-10, min(17, partituras.posicion(self.notas[i][2], clave, self.armadura)[0]))
                    base_nota = base + (13 * e if clave == "fa" and self.piano else 0)
                    self._cajas.append((QRectF(p["x"] - 6 * z, base_nota - pos * e / 2 - e, 1.18 * e + 12 * z, 2 * e), i))

    def _clave_nota(self, i):
        """En piano, las notas bajo Do central se escriben en el pentagrama de la mano izquierda."""
        return "fa" if self.piano and self.notas[i][2] < 60 else ("sol" if self.piano else self.clave)

    def _banda(self, s):
        """Franja de la hoja que ocupa un sistema, con sus notas más agudas y graves y su texto."""
        e = ESP * self._z
        return QRectF(0, self._sis_y[s] - self._sobre(self._z, self.sistemas[s]) - e, self.width(),
                      self._alto_sistema(self._z, self.sistemas[s]) + 2 * e)

    def marcar_sonando(self, indice):
        """Resalta la nota que suena (y repinta solo lo que cambia)."""
        indice = self._escrita(indice)
        if indice != self.sonando:
            previa, self.sonando = self.sonando, indice
            for i in (previa, indice):
                if i >= 0:
                    self.repintar_nota(i)

    def lugar_de(self, t):
        """(n.º de sistema, x) del instante t en la hoja, interpolando hasta la figura o el compás siguientes."""
        q, anterior = self._pulso_escrito(t), None
        for s, piezas in enumerate(self.sistemas):   # con repeticiones, los compases no van en orden
            for p in piezas:
                if p.get("llamada"):
                    continue
                if p["q"] <= q + 1e-6 and (anterior is None or p["q"] >= anterior[1]["q"]):
                    anterior = (s, p)
        if anterior is None:
            return None
        s, p = anterior
        fin = min((o["q"] for piezas in self.sistemas[s:s + 2] for o in piezas if o["compas"] == p["compas"] and o["q"] > p["q"]),
                  default=4 * (p["compas"] + p.get("multi", 1)))
        return s, p["x"] + p["ancho"] * min(1.0, (q - p["q"]) / (fin - p["q"]))

    def poner_cursor(self, t):
        """Lleva la línea de reproducción al segundo t (None la quita). Solo se repinta lo que cambia."""
        for lugar in (self.lugar_de(self.cursor) if self.cursor is not None else None, None):
            if lugar:
                self.update(self._banda(lugar[0]).toAlignedRect())
        self.cursor = t
        lugar = self.lugar_de(t) if t is not None else None
        if lugar:
            self.update(self._banda(lugar[0]).toAlignedRect())
        return lugar

    def repintar_nota(self, indice):
        """Redibuja solo el sistema de esa nota: lo único que cambia al arrastrarla."""
        indice = self._escrita(indice)
        for s, piezas in enumerate(self.sistemas):
            if any(indice in p["col"] for p in piezas):
                return self.update(self._banda(s).toAlignedRect())
        self.update()

    def rect_de(self, indice):
        """Zona de una nota (para llevar la vista hasta ella)."""
        indice = self._escrita(indice)
        for s, piezas in enumerate(self.sistemas):
            for p in piezas:
                if indice in p["col"]:
                    return QRect(int(p["x"]) - 40, int(self._sis_y[s] - 9 * ESP * self._z), 120, int(16 * ESP * self._z))
        return QRect(0, 0, 1, 1)

    # -- dibujo ---------------------------------------------------------------
    def paintEvent(self, ev):
        g = QPainter(self)
        g.setRenderHint(QPainter.Antialiasing)
        g.fillRect(ev.rect(), QColor(MESA))
        g.setFont(self._fuente(10, self._z))
        for n, hoja in enumerate(self._hojas):   # cada página A4, con su número como en el PDF
            g.fillRect(hoja.translated(3, 4), QColor(0, 0, 0, 70))      # sombra de la hoja
            g.fillRect(hoja, QColor(PAPEL))
            g.setPen(QColor(TENUE))
            g.drawText(QRectF(hoja.left(), hoja.bottom() - 46 * hoja.width() / A4_ANCHO, hoja.width(), 16 * hoja.width() / A4_ANCHO),
                       Qt.AlignCenter, f"{n + 1} / {len(self._hojas)}")
        visibles = [s for s in range(len(self.sistemas)) if self._banda(s).intersects(QRectF(ev.rect()))]   # solo lo que se ve
        self._pintar(g, self._papel, [self.sistemas[s] for s in visibles], [self._sis_y[s] for s in visibles], self._z,
                     True, visibles, len(self.sistemas), True, self._escrita(self.sel))
        lugar = self.lugar_de(self.cursor) if self.cursor is not None and self.sistemas else None
        if lugar:   # la línea de reproducción, de arriba abajo del pentagrama
            e, base = ESP * self._z, self._sis_y[lugar[0]]
            g.setPen(QPen(QColor(SONANDO), max(2.0, 2.4 * self._z)))
            g.drawLine(QPointF(lugar[1], base - 11 * e / 2 - 8 * e / 2), QPointF(lugar[1], base + (16 if self.piano else 3) * e))

    def _pintar(self, g, papel, sistemas, bases, z, cabecera, numeros, total, pantalla, sel):
        """Dibuja en `papel` los `sistemas` dados; `numeros` es el n.º de orden de cada uno dentro de un total de `total`."""
        familia = fuente_musical()
        g.setPen(QColor(TINTA))
        if not familia:
            return g.drawText(papel, Qt.AlignCenter, "No se pudo cargar la fuente de notación (recursos/Bravura.otf).")
        e = ESP * z
        musica = QFont(familia)
        musica.setPixelSize(round(4 * e))                 # en SMuFL, 1 em = 4 espacios
        f_nombre, f_letra, f_peque = self._fuente(12, z), self._fuente(14, z, cursiva=True), self._fuente(10, z)
        f_acorde = self._fuente(15, z)
        f_tempo = self._fuente(13, z, serif=True)
        f_tempo.setBold(True)
        f_acorde.setBold(True)
        linea = QPen(QColor(TINTA), max(1.0, 1.1 * z))
        izq, der = papel.left() + 34 * z, papel.right() - 30 * z
        hay_letra = any(self.letra)

        if cabecera:
            g.setFont(self._fuente(24, z, serif=True))
            titulo = self.titulo or "Partitura sin título"
            g.drawText(QRectF(papel.left(), papel.top() + 22 * z, papel.width(), 34 * z), Qt.AlignCenter, titulo)
            if pantalla:
                ancho_t = QFontMetrics(g.font()).horizontalAdvance(titulo) + 16
                self._caja_titulo = QRectF(papel.center().x() - ancho_t / 2, papel.top() + 22 * z, ancho_t, 34 * z)
            g.setFont(self._fuente(11, z, serif=True))
            g.drawText(QRectF(izq, papel.top() + 60 * z, der - izq, 18 * z), Qt.AlignRight, "Partitura Libre")
            g.drawText(QRectF(izq, papel.top() + 60 * z, der - izq, 18 * z), Qt.AlignLeft,
                       (f"Piano · clave de Sol y Fa  ·  {self.tonalidad}" if self.piano else
                        f"{partituras.CLAVES[self.clave][0]}  ·  {self.tonalidad}" if self.notas else partituras.CLAVES[self.clave][0]))
        arm = partituras.alteraciones(self.armadura)
        ancho_arm = abs(self.armadura) * ANCHO_ALTERACION * z
        ligaduras = {}                                    # id de la columna -> (x, sistema) de su tramo anterior

        ancho = 1.18 * e                                  # ancho de una cabeza de nota
        for s, piezas, base in zip(numeros, sistemas, bases):
            y = lambda pos: base - pos * e / 2
            ultimo = s == total - 1
            fin = der if not ultimo or not piezas else min(der, piezas[-1]["x"] + piezas[-1]["ancho"])
            g.setPen(linea)
            claves = (("sol", base), ("fa", base + 13 * e)) if self.piano else ((self.clave, base),)
            if self.piano:
                g.setPen(linea)
                g.drawLine(QPointF(izq - 8 * z, base - 8 * e), QPointF(izq - 8 * z, base + 13 * e))
                g.drawLine(QPointF(izq - 8 * z, base - 8 * e), QPointF(izq, base - 8 * e))
                g.drawLine(QPointF(izq - 8 * z, base + 13 * e), QPointF(izq, base + 13 * e))
            for clave_staff, base_staff in claves:
                ys = lambda pos, b=base_staff: b - pos * e / 2
                for l in range(5):
                    g.drawLine(QPointF(izq, ys(2 * l)), QPointF(fin, ys(2 * l)))
                g.drawLine(QPointF(izq, ys(0)), QPointF(izq, ys(8)))
                if ultimo:
                    g.drawLine(QPointF(fin - 5 * z, ys(0)), QPointF(fin - 5 * z, ys(8)))
                    g.fillRect(QRectF(fin - 2.5 * z, ys(8), 2.5 * z, 4 * e), QColor(TINTA))
                elif not piezas[-1].get("abierto"):
                    g.drawLine(QPointF(fin, ys(0)), QPointF(fin, ys(8)))
                g.setFont(musica)
                g.drawText(QPointF(izq + 8 * z, ys(partituras.CLAVES[clave_staff][2])), G_CLAVE[clave_staff])
                if self.armadura:
                    signo = 1 if self.armadura > 0 else -1
                    for k, (letra, octava) in enumerate(ARMADURA_SOL[signo][:abs(self.armadura)]):
                        desplaza, maximo = DESPLAZA_CLAVE[clave_staff]
                        pos = octava * 7 + letra - 30 + desplaza
                        pos = pos - 7 if pos > maximo else pos + 7 if pos < -1 else pos
                        g.drawText(QPointF(izq + 40 * z + k * ANCHO_ALTERACION * z, ys(pos)), G_SOSTENIDO if signo > 0 else G_BEMOL)
            if s == 0:                                     # compás de 4/4
                g.drawText(QPointF(izq + 46 * z + ancho_arm, y(6)), G_CUATRO)
                g.drawText(QPointF(izq + 46 * z + ancho_arm, y(2)), G_CUATRO)
            elif piezas:
                g.setFont(f_peque)
                g.setPen(QColor(TENUE))
                g.drawText(QPointF(izq + 2, y(8) - 6 * z), str(piezas[0]["compas"] + 1))   # n.º de compás

            # la letra va justo bajo lo más bajo del sistema (cabezas o plicas hacia abajo), como en MuseScore,
            # y no a una distancia fija: si no, parece la letra del sistema siguiente
            graves = [partituras.posicion(self.notas[i][2], self._clave_nota(i), self.armadura)[0]
                      for p in piezas if not p["silencio"] for i in p["col"]]
            texto_y = 14.5 * e if self.piano else (max([1.4] + [0.5 - max(-10, q) / 2 for q in graves]) + 1.0) * e
            acorde_y = min(10.5, max([6.2] + [min(17, q) / 2 + 1.7 for q in graves])) * e   # sobre la nota más aguda
            compas_actual, estado, letras = None, {}, self._de_mas(piezas)[1]
            for p in piezas:
                x, col = p["x"], p["col"]
                if p.get("tempo"):
                    g.setFont(f_tempo)
                    g.setPen(QColor(TINTA))
                    y_tempo = base - acorde_y - (22 * z if self.acordes else 0)
                    x_tempo = x - 2
                    g.drawText(QPointF(x_tempo, y_tempo), p["tempo"])
                    if pantalla:   # se puede pulsar para cambiarlo
                        self._marcas[p["tempo_t"]] = QRectF(x_tempo - 4, y_tempo - 16 * z, QFontMetrics(f_tempo).horizontalAdvance(p["tempo"]) + 8, 22 * z)
                if p.get("rotulo"):                        # «Instrumental» o «Voz», en la línea del tempo y detrás de él
                    g.setFont(f_letra)
                    g.setPen(QColor(TINTA))
                    x_rotulo = x - 2 + (QFontMetrics(f_tempo).horizontalAdvance(p["tempo"]) + 14 * z if p.get("tempo") else 0)
                    g.drawText(QPointF(x_rotulo, base - acorde_y - (22 * z if self.acordes else 0)), p["rotulo"])
                if p.get("acorde"):
                    g.setFont(f_acorde)
                    g.setPen(QColor(TINTA))
                    cabe = p["ancho"] / max(1.0, QFontMetrics(f_acorde).horizontalAdvance(p["acorde"]) + 4 * z)
                    if p.get("multi") and cabe < 1:
                        menor = QFont(f_acorde)
                        menor.setPixelSize(max(6, int(f_acorde.pixelSize() * cabe)))
                        g.setFont(menor)
                    g.drawText(QPointF(x - 2, base - acorde_y), p["acorde"])
                if p["compas"] != compas_actual:           # las alteraciones valen hasta el final del compás
                    compas_actual, estado = p["compas"], {}
                if p["barra"]:
                    g.setPen(linea)
                    for _, base_staff in claves:
                        ys = lambda pos, b=base_staff: b - pos * e / 2
                        g.drawLine(QPointF(p["x0"], ys(0)), QPointF(p["x0"], ys(8)))
                if p.get("signo"):
                    self._pintar_signo(g, p, claves, base - acorde_y - ((22 if self.acordes else 0) + 20) * z, e, z, linea)
                for n, texto in p["versos"].items():           # la letra de las otras veces
                    g.setFont(f_letra)
                    g.setPen(QColor(TINTA))
                    g.drawText(QPointF(x - 2, base + texto_y + 13 * z + 19 * z * n), texto)
                if p.get("llamada"):
                    g.setFont(f_acorde)
                    g.setPen(QColor(TINTA))
                    g.drawText(QPointF(x - 2, base - acorde_y), p["llamada"])
                    g.setFont(musica)
                    for _, base_staff in claves:
                        g.drawText(QPointF((x + p["x1"]) / 2 - e, base_staff - 0.5 * e), G_SEGNO)
                    continue
                if p.get("multi"):                         # varios compases en silencio: barra gruesa con su número
                    for _, base_staff in claves:
                        medio, fin_x = base_staff - 2 * e, p["x1"] - 14 * z
                        g.fillRect(QRectF(x, medio - 0.3 * e, fin_x - x, 0.6 * e), QColor(TINTA))
                        g.setPen(QPen(QColor(TINTA), max(1.0, 1.6 * z)))
                        for xb in (x, fin_x):
                            g.drawLine(QPointF(xb, medio - e), QPointF(xb, medio + e))
                        g.setFont(f_acorde)
                        g.drawText(QRectF(x, base_staff - 6 * e, fin_x - x, 1.8 * e), Qt.AlignCenter, str(p["multi"]))
                    continue
                if p["silencio"]:
                    simbolo, pos = G_SILENCIO[p["silencio"]]
                    g.setFont(musica)
                    g.setPen(QColor(TINTA))
                    g.drawText(QPointF(x, y(pos) + (13 * e if p["abajo"] else 0)), simbolo)
                    continue
                cantado = "" if p.get("ligada") or not self._cantado(col) else p.get("numero", "") + self._cantado(col)   # el tramo ligado no repite la sílaba
                if cantado:   # la letra, bajo el pentagrama y empezando en su nota; los nombres bajan una línea
                    canta_ya = pantalla and self.sonando in col          # la sílaba que se está cantando, resaltada
                    f_letra.setBold(canta_ya)
                    g.setFont(f_letra)
                    g.setPen(QColor(SONANDO if canta_ya else TINTA))
                    g.drawText(QPointF(x - 2, base + texto_y + 13 * z), cantado)
                    f_letra.setBold(False)
                for k, i in enumerate(col):
                    tono = self.notas[i][2]
                    clave_nota = self._clave_nota(i)
                    base_nota = base + (13 * e if clave_nota == "fa" and self.piano else 0)
                    y_nota = lambda pos, b=base_nota: b - pos * e / 2
                    pos, _ = partituras.posicion(tono, clave_nota, self.armadura)
                    pos = max(-10, min(17, pos))           # fuera de ese margen no cabría en el sistema
                    fig, puntillo = p["fig"], p["puntillo"]   # las de la duración escrita: el compás suma 4 tiempos
                    letra_n, alt, octava = partituras.deletrear(tono, self.armadura)
                    vigente = estado.get((letra_n, octava), arm.get(letra_n, 0))
                    estado[(letra_n, octava)] = alt
                    color = QColor(ELEGIDA if i == sel else SONANDO if i == self.sonando and pantalla else TINTA)
                    g.setPen(QPen(color, max(1.0, 1.1 * z)))
                    for extra in [q for q in range(-2, pos - 1, -2)] + [q for q in range(10, pos + 1, 2)]:
                        g.drawLine(QPointF(x - 5 * z, y_nota(extra)), QPointF(x + ancho + 5 * z, y_nota(extra)))   # líneas adicionales
                    g.setFont(musica)
                    g.drawText(QPointF(x, y_nota(pos)), G_CABEZA.get(fig, G_NEGRA))
                    if alt != vigente and not p.get("ligada"):   # alteración solo si cambia lo que rige en el compás
                        g.drawText(QPointF(x - 1.15 * e, y_nota(pos)), {1: G_SOSTENIDO, -1: G_BEMOL, 0: G_BECUADRO}[alt])
                    arriba = pos < 4
                    if p.get("ligada") and not p.get("suelta"):   # ligadura desde el tramo anterior de la misma nota
                        x0, s0 = ligaduras.get((id(col), i), (izq + 60 * z + ancho_arm, s))
                        x0 = x0 if s0 == s else izq + 60 * z + ancho_arm
                        yl = y_nota(pos) + (0.9 if arriba else -0.9) * e
                        curva = QPainterPath(QPointF(x0 + ancho + 2 * z, yl))
                        curva.cubicTo(QPointF(x0 + ancho + 8 * z, yl + (0.9 if arriba else -0.9) * e),
                                      QPointF(x - 6 * z, yl + (0.9 if arriba else -0.9) * e), QPointF(x - 1 * z, yl))
                        g.setBrush(Qt.NoBrush)
                        g.drawPath(curva)
                    ligaduras[(id(col), i)] = (x, s)
                    if puntillo:   # a la derecha de la cabeza, siempre en un espacio
                        g.drawText(QPointF(x + ancho + 3 * z, y_nota(pos if pos % 2 else pos + 1)), G_PUNTILLO)
                    if fig != "redonda":
                        xp = x + ancho - 0.6 if arriba else x + 0.6
                        punta = y_nota(pos) + (-3.4 if arriba else 3.4) * e
                        g.drawLine(QPointF(xp, y_nota(pos)), QPointF(xp, punta))
                        if (fig, arriba) in G_CORCHETE:
                            g.drawText(QPointF(xp - 0.5, punta), G_CORCHETE[(fig, arriba)])
                    if i == sel:                            # marco de selección, como en un editor
                        g.setPen(QPen(QColor(ELEGIDA), 1, Qt.DashLine))
                        g.drawRoundedRect(QRectF(x - 6 * z, y_nota(pos) - 1.1 * e, ancho + 12 * z, 2.2 * e), 3, 3)
                        if pantalla and self.insertar:      # cursor de introducción: ahí irá la próxima nota
                            g.fillRect(QRectF(x + p["ancho"] - 6 * z, y(9), 5 * z, 5 * e), QColor(15, 157, 143, 90))
                    k += p.get("fila", 0)
                    if self.nombres and k < 2 and not p.get("ligada"):              # nombres bajo el pentagrama; en acordes, del grave al agudo
                        g.setFont(f_nombre)
                        g.setPen(color if i == sel else QColor(NOMBRE))   # azul: nunca se confunde con la letra
                        g.drawText(QRectF(x - 20 * z, base + texto_y + (19 * z if hay_letra else 0) + 19 * z * letras + 14 * z * k, ancho + 40 * z, 16 * z),
                                   Qt.AlignCenter, partituras.solfeo(tono, self.armadura))
        if not self.notas and cabecera and pantalla and bases:
            g.setFont(self._fuente(13, z))
            g.setPen(QColor(TENUE))
            g.drawText(QRectF(izq, bases[0] + 5 * e, der - izq, 40 * z), Qt.AlignCenter,
                       "Graba o importa un audio, o pulsa «Introducir» y haz clic en el pentagrama para escribir notas.")

    def _pintar_signo(self, g, p, claves, y_vez, e, z, linea):
        """Las barras de repetición de un compás (p es su primera pieza) y el corchete de 1.ª o 2.ª vez."""
        signo, x0, x1 = p["signo"], p["x0"], p["x1"]
        g.setPen(linea)
        for hay, x, hacia in ((signo["abre"], x0, 1), (signo["cierra"], x1, -1)):
            for _, base in claves if hay else ():
                g.fillRect(QRectF(min(x, x + hacia * 4 * z), base - 4 * e, 4 * z, 4 * e), QColor(TINTA))
                g.drawLine(QPointF(x + hacia * 7 * z, base), QPointF(x + hacia * 7 * z, base - 4 * e))
                g.setBrush(QColor(TINTA))
                for alto in (1.5, 2.5):
                    g.drawEllipse(QPointF(x + hacia * 11 * z, base - alto * e), 0.18 * e, 0.18 * e)
                g.setBrush(Qt.NoBrush)
        if signo.get("vez"):
            g.drawLine(QPointF(x0 + (2 * z if signo["vez_ini"] else 0), y_vez), QPointF(x1 - (2 * z if signo["vez_fin"] else 0), y_vez))
            if signo["vez_ini"]:
                g.drawLine(QPointF(x0 + 2 * z, y_vez), QPointF(x0 + 2 * z, y_vez + 14 * z))
                g.setFont(self._fuente(12, z))
                g.drawText(QPointF(x0 + 7 * z, y_vez + 13 * z), f"{signo['vez']}.ª vez")
            if signo["vez_fin"]:
                g.drawLine(QPointF(x1 - 2 * z, y_vez), QPointF(x1 - 2 * z, y_vez + 14 * z))

    # -- PDF ------------------------------------------------------------------
    def paginas(self):
        """Reparto para imprimir en A4 con el tamaño elegido (el zoom): lista de páginas, cada una con sus sistemas."""
        z = self.zoom
        sistemas, paginas = self._repartir(MARGEN + 34 * z, A4_ANCHO - MARGEN - 30 * z, z), []
        for bases in self._por_pagina(sistemas, z):
            paginas.append(sistemas[:len(bases)])
            sistemas = sistemas[len(bases):]
        return paginas

    def exportar_pdf(self, ruta):
        """Escribe la partitura en un PDF A4 (vectorial, con la fuente incrustada). Devuelve el n.º de páginas."""
        pdf = QPdfWriter(str(ruta))
        pdf.setPageLayout(QPageLayout(QPageSize(QPageSize.A4), QPageLayout.Portrait, QMarginsF(0, 0, 0, 0)))
        pdf.setTitle(self.titulo or "Partitura")
        pdf.setCreator("Partitura Libre")
        g = QPainter(pdf)
        try:
            g.setRenderHint(QPainter.Antialiasing)
            g.setWindow(0, 0, A4_ANCHO, A4_ALTO)
            z = self.zoom
            papel = QRectF(MARGEN, MARGEN, A4_ANCHO - 2 * MARGEN, A4_ALTO - 2 * MARGEN)
            paginas, hechos = self.paginas(), 0
            total = sum(len(p) for p in paginas)
            lugares = self._por_pagina([s for p in paginas for s in p], z)
            for n, pagina in enumerate(paginas):
                if n:
                    pdf.newPage()
                self._pintar(g, papel, pagina, lugares[n], z, n == 0, range(hechos, hechos + len(pagina)), total, False, -1)
                hechos += len(pagina)
                g.setFont(self._fuente(10, 1.0))
                g.setPen(QColor(TENUE))
                g.drawText(QRectF(papel.left(), A4_ALTO - 46, papel.width(), 16), Qt.AlignCenter, f"{n + 1} / {len(paginas)}")
        finally:
            g.end()
        return len(paginas)

    # -- interacción ----------------------------------------------------------
    def _sistema_en(self, y):
        """(n.º de sistema, posición en el pentagrama) más cercanos a esa altura."""
        if not self._sis_y:
            return 0, 0, self.clave
        e = ESP * self._z
        s = min(range(len(self._sis_y)), key=lambda k: abs(self._sis_y[k] - 2 * e - y))
        base = self._sis_y[s]
        if self.piano and y > base + 2.5 * e:
            base += 13 * e
            return s, round((base - y) / (e / 2)), "fa"
        return s, round((base - y) / (e / 2)), "sol" if self.piano else self.clave

    def mousePressEvent(self, ev):
        self.setFocus()
        for t, caja in self._marcas.items():
            if caja.contains(ev.position()):
                return self.tempo_pedido.emit(t)
        if self._caja_titulo is not None and self._caja_titulo.contains(ev.position()):
            return self.titulo_pedido.emit()
        for caja, i in self._cajas:
            if caja.contains(ev.position()):
                clave = self._clave_nota(i)
                self._arrastre = [i, ev.position().y(), partituras.posicion(self.notas[i][2], clave)[0], 0, True, clave]
                return self.elegida.emit(i)
        if self.insertar:   # clic en el pentagrama: nota nueva a esa altura, tras la nota que queda a su izquierda
            s, pos, clave = self._sistema_en(ev.position().y())
            if -10 <= pos <= 17:
                antes = [p for k in range(s + 1) for p in self.sistemas[k] if p["col"] and (k < s or p["x"] <= ev.position().x())]
                self.insertada.emit(antes[-1]["col"][-1] if antes else -1, partituras.midi_de(pos, clave))

    def mouseMoveEvent(self, ev):
        if not self._arrastre:   # ficha de la nota bajo el cursor
            i = next((i for caja, i in self._cajas if caja.contains(ev.position())), -1)
            texto = partituras.descripcion(self.notas[i], self.bpm, self.letra[i] if i < len(self.letra) else "") if i >= 0 else ""
            return QToolTip.showText(ev.globalPosition().toPoint(), texto, self) if texto else QToolTip.hideText()
        if self._arrastre:   # arrastrar una nota arriba o abajo cambia su altura, un paso por línea o espacio
            i, y0, pos0, ultimo, primero, clave = self._arrastre
            pasos = round((y0 - ev.position().y()) / (ESP * self._z / 2))
            if pasos != ultimo:
                self._arrastre[3], self._arrastre[4] = pasos, False
                self.arrastrada.emit(i, partituras.midi_de(pos0 + pasos, clave), primero)

    def mouseReleaseEvent(self, _):
        if self._arrastre and self._arrastre[3]:   # al soltar se recalculan las zonas sensibles con la altura final
            self._componer()
            self.update()
        self._arrastre = None

    def keyPressEvent(self, ev):
        accion, ctrl, mayus = self.TECLAS.get(ev.key()), ev.modifiers() & Qt.ControlModifier, ev.modifiers() & Qt.ShiftModifier
        letra = chr(ev.key()) if Qt.Key_A <= ev.key() <= Qt.Key_G else ""
        numero = chr(ev.key()) if Qt.Key_0 <= ev.key() <= Qt.Key_9 else ""
        if ctrl and ev.key() == Qt.Key_L:
            accion = "letra"
        elif ctrl and (letra or accion in ("modo", "silencio", "puntillo")):
            accion = None                        # Ctrl+C y similares no escriben notas
        elif letra:
            accion = ("acorde:" if mayus else "nota:") + letra
        elif numero in partituras.TECLAS_FIGURA:
            accion = "fig:" + partituras.TECLAS_FIGURA[numero]
        elif ctrl and ev.key() == Qt.Key_Z:
            accion = "rehacer" if mayus else "deshacer"
        elif ctrl and ev.key() == Qt.Key_Y:
            accion = "rehacer"
        elif accion in ("arriba", "abajo") and ctrl:
            accion = "octava+" if accion == "arriba" else "octava-"
        elif accion in ("anterior", "siguiente") and mayus:
            accion = "antes" if accion == "anterior" else "despues"
        if accion:
            self.tecla.emit(accion)
        else:
            super().keyPressEvent(ev)
