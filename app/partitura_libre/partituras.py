"""Utilidades de notas para la revisión de partituras (sin dependencias pesadas)."""
import json
import math
from pathlib import Path

NOMBRES = ["Do", "Do♯", "Re", "Re♯", "Mi", "Fa", "Fa♯", "Sol", "Sol♯", "La", "La♯", "Si"]
AUDIO = "*.wav *.mp3 *.flac *.ogg"
PARTITURAS = "*.musicxml *.mxl *.xml *.mid *.midi"
AVISO_BREVE = "Detección automática y aproximada: va mejor con una melodía o un instrumento solo. Revisa siempre el resultado."
LIMITACIONES = ("La detección es automática y aproximada: funciona mejor con una melodía o un instrumento "
                "aislado. Con varios instrumentos, acordes densos o batería aparecerán notas falsas o faltarán "
                "notas. Revisa el resultado en la tabla o en MuseScore antes de darlo por bueno.")

UNION_S = 0.06       # dos inicios más cercanos que esto son la misma nota
ARMONICOS = (12, 19, 24, 28, 31)  # semitonos sobre la fundamental de los armónicos 2.º a 6.º


def integrar(hechas, ultima, nuevas, a0, c0, c1):
    """Añade a `hechas` las notas de un trozo de audio sin duplicar ni partir ninguna.

    El trozo empieza en `a0` (con audio de contexto antes de `c0` y después de `c1`).
    Solo se aceptan notas que empiezan en el núcleo [c0, c1); las que ya sonaban antes
    sirven para alargar la nota que venía del trozo anterior. `ultima` recuerda la
    última nota aceptada de cada tono.
    """
    for n in sorted(nuevas):
        previa = ultima.get(n[2])
        if previa and abs(previa[0] - n[0]) <= UNION_S:          # la misma nota vista en dos trozos
            previa[1], previa[3] = max(previa[1], n[1]), max(previa[3], n[3])
        elif a0 > 0 and n[0] <= a0 + UNION_S and previa and previa[0] < n[0] and previa[1] >= n[0] - UNION_S:
            previa[1] = max(previa[1], n[1])                     # ya sonaba al empezar este trozo: se alarga
        elif c0 <= n[0] < c1:                                    # empieza dentro del núcleo: nota nueva
            nota = list(n)
            hechas.append(nota)
            ultima[n[2]] = nota
    return hechas


CORTE_S = 0.09   # una nota cantada más corta que esto es un resto de la detección, no una nota
LEGATO_S = 0.2   # hueco entre dos notas cantadas por debajo del cual se unen (no se escribe silencio)


def melodia(notas):
    """Reduce lo detectado en una voz aislada a UNA línea melódica, como se canta: sin notas a la vez.
    - Cuando dos notas se pisan, gana la más intensa (la otra suele ser un armónico o un eco).
    - Si la que gana empieza después, la anterior se acorta hasta ese punto en vez de borrarse.
    - Los trozos de la misma nota separados por un respiro mínimo (vibrato, consonantes) se unen.
    - Se descartan los restos más cortos que CORTE_S, y los huecos menores que LEGATO_S se cierran."""
    linea = []
    for n in sorted((list(n) for n in notas), key=lambda n: (n[0], -n[3])):
        if linea and n[0] < linea[-1][1] - 1e-6:                  # se pisa con la anterior
            p = linea[-1]
            if n[3] <= p[3]:                                       # la anterior es más fuerte: esta sobra
                continue
            if n[0] - p[0] >= CORTE_S:                             # la anterior se queda con su principio
                p[1] = n[0]
            else:
                linea.pop()
        if linea and linea[-1][2] == n[2] and n[0] - linea[-1][1] <= UNION_S + 0.04:
            linea[-1][1], linea[-1][3] = max(linea[-1][1], n[1]), max(linea[-1][3], n[3])
            continue
        linea.append(n)
    return legato(linea)


def legato(linea):
    """Quita los restos más cortos que CORTE_S de una línea melódica y cierra los huecos menores que LEGATO_S. No une
    las notas seguidas del mismo tono: GAME las separa donde cambia la sílaba."""
    linea = [list(n) for n in linea if n[1] - n[0] >= CORTE_S]
    for a, b in zip(linea, linea[1:]):   # un respiro corto al cantar no es un silencio escrito: legato
        if 0 < b[0] - a[1] <= LEGATO_S:
            a[1] = b[0]
    return linea


# Canciones: donde nadie canta se escribe la línea más aguda de los instrumentos (una introducción, un solo…), y se
# guarda en qué trozos es instrumental ([[segundo inicial, segundo final], …]) para no ponerles letra.
SIN_VOZ_S = 4.0       # hueco sin voz a partir del cual se escriben los instrumentos (menos es un respiro)
REGISTRO = 7          # semitonos por debajo de la línea aguda de alrededor en los que una nota aún es de ella


def sin_voz(notas, hasta):
    """Huecos [(inicio, fin), …] de al menos SIN_VOZ_S entre las notas cantadas, también al principio y al final."""
    salida, t = [], 0.0
    for a, b in [*sorted(n[:2] for n in notas), (hasta, hasta)]:
        if a - t >= SIN_VOZ_S:
            salida.append((t, a))
        t = max(t, b)
    return salida


def linea_aguda(notas):
    """La melodía de varios instrumentos a la vez, aproximada: la línea más aguda. Se quitan los armónicos de otra
    nota (parecen la más aguda), las que suenan casi siempre debajo de otra y las sueltas muy por debajo de la línea
    (el acompañamiento, cuando ella calla)."""
    juntas = lambda n, o: max(0.0, min(n[1], o[1]) - max(n[0], o[0])) / max(n[1] - n[0], 1e-6)
    notas = [n for n in notas if not any(n[2] - o[2] in ARMONICOS and n[3] < 0.75 * o[3] and juntas(n, o) >= 0.8 for o in notas)]
    notas, agudas = sorted(notas, key=lambda n: (n[0], -n[2])), []
    for n in notas:
        tapada = sum(min(n[1], o[1]) - max(n[0], o[0]) for o in notas
                     if o[2] > n[2] and o[0] < n[1] and o[1] > n[0] and o[3] >= 0.6 * n[3])
        if tapada < 0.5 * (n[1] - n[0]):
            agudas.append(list(n))
    linea = []
    for n in agudas:
        cerca = sorted(o[2] for o in agudas if abs(o[0] - n[0]) < 4)
        if n[2] < cerca[len(cerca) // 2] - REGISTRO:
            continue
        if linea and n[0] < linea[-1][1]:
            if n[0] - linea[-1][0] < CORTE_S:         # casi a la vez: se queda la más aguda
                if n[2] > linea[-1][2]:
                    linea[-1] = n
                continue
            linea[-1][1] = n[0]
        linea.append(n)
    return legato(linea)


def es_instrumental(t, tramos):
    return any(a - 0.01 <= t < b for a, b in tramos)


def rotulos(notas, tramos):
    """[(segundo, «Instrumental» o «Voz»), …]: dónde empieza cada trozo instrumental y dónde vuelve la voz."""
    salida = []
    for a, b in sorted(tramos):
        salida.append((a, "Instrumental"))
        vuelve = min((n[0] for n in notas if n[0] >= b - 0.01 and not es_instrumental(n[0], tramos)), default=None)
        if vuelve is not None and not any(b <= c < vuelve for c, _ in tramos):
            salida.append((vuelve, "Voz"))
    return salida


def cantadas(notas, tramos):
    """Las notas de la voz: de ellas salen la tonalidad y la clave (un acompañamiento que insiste en dos o tres notas
    las cambiaría). Si no hay ninguna, todas."""
    return [n for n in notas if not es_instrumental(n[0], tramos)] or notas


SALTO_S = 0.7         # una palabra puede tomar notas libres que empiecen hasta esto después de su final
DURACION_MAX_S = 2.0  # con el canto el reconocedor adelanta el principio de las palabras: se recorta a esto


def unidades(texto):
    """Sílabas de un texto, en orden: «no beberé» -> ['no', 'be-', 'be-', 'ré']. Una palabra que ya trae
    guiones («be-be-ré») se divide por ahí: así quien escribe la letra manda sobre el silabeo automático."""
    from .silabas import silabas
    salida = []
    for palabra in texto.split():
        partes = [p for p in palabra.split("-") if p] if "-" in palabra.strip("-") else silabas(palabra)
        salida += [p + ("-" if n < len(partes) - 1 else "") for n, p in enumerate(partes)]
    return salida


def juntar(unidades_):
    """Lo contrario: ['be-', 'ré', 'sí'] -> «beré sí»."""
    return "".join(u[:-1] if u.endswith("-") else u + " " for u in unidades_).strip()


def letra_cantada(notas, palabras):
    """Letra de una canción sobre su melodía: (notas, letra) con UNA SÍLABA por nota.
    LA PARTITURA MANDA: las notas no se dividen, ni se crean, ni se quitan; la letra se adapta a ellas.
    - Las notas de una palabra son las libres que suenan mientras se canta (con el canto el reconocedor
      adelanta el principio de las palabras: se considera como mucho DURACION_MAX_S).
    - Si faltan notas se toman las libres que siguen, antes de la palabra siguiente; si aún faltan, las
      sílabas que sobran se escriben juntas en la última nota de la palabra.
    - Notas de sobra en una palabra quedan sin texto (melisma). La letra nunca retrocede.
    - Una palabra sin ninguna nota cerca se añade a la sílaba anterior, para no perder texto."""
    notas = sorted(list(n) for n in notas)
    letra = [""] * len(notas)
    siguiente_libre = 0
    palabras = sorted(p for p in palabras if p[2].strip())
    for k, (ini, fin, texto) in enumerate(palabras):
        a = max(ini, fin - DURACION_MAX_S)
        b = max(fin, a + 0.05)
        proxima = palabras[k + 1][0] if k + 1 < len(palabras) else float("inf")
        libres = range(siguiente_libre, len(notas))
        suena = lambda i: a - 0.05 <= notas[i][0] < b or min(notas[i][1], b) - max(notas[i][0], a) >= 0.5 * (notas[i][1] - notas[i][0])
        suyas = [i for i in libres if suena(i)]
        ocupada = siguiente_libre - 1                   # la nota con la última sílaba puesta
        if not suyas and ocupada >= 0 and notas[ocupada][0] - 0.05 <= a < notas[ocupada][1]:
            # se canta mientras sigue sonando esa nota (dos palabras sobre una nota larga): la comparten
            letra[ocupada] = letra[ocupada] + juntar(unidades(texto)) if letra[ocupada].endswith("-") \
                else juntar([letra[ocupada], *unidades(texto)])
            continue
        if not suyas:
            cerca = [i for i in libres if a - LEJOS_S <= notas[i][0] <= b + LEJOS_S]
            suyas = [min(cerca, key=lambda i: abs(notas[i][0] - a))] if cerca else []
        silabas_ = unidades(texto)
        if not suyas:                                   # sin nota: junto a la sílaba anterior
            previa = max((i for i in range(siguiente_libre) if letra[i]), default=None)
            if previa is not None:
                letra[previa] = juntar([letra[previa], *silabas_]) if not letra[previa].endswith("-") else letra[previa] + juntar(silabas_)
            continue
        j = suyas[-1] + 1
        while len(suyas) < len(silabas_) and j < len(notas) and notas[j][0] < proxima - 0.1 and notas[j][0] - b <= SALTO_S:
            suyas.append(j)
            j += 1
        for n, i in enumerate(suyas):
            letra[i] = silabas_[n] if n < len(silabas_) else ""
        if len(silabas_) > len(suyas):                  # no caben: lo que sobra, junto en la última
            letra[suyas[-1]] = "".join(u[:-1] if u.endswith("-") else u + " " for u in silabas_[len(suyas) - 1:-1]) + silabas_[-1]
        siguiente_libre = suyas[-1] + 1
    return notas, letra


def repartir_texto(texto, n_notas, desde=0):
    """Letra escrita a mano: una sílaba por nota a partir de la nota `desde`. Devuelve (sílabas por nota,
    cuántas sobraron); las que no caben se escriben juntas en la última nota."""
    silabas_ = unidades(texto)
    huecos = max(0, n_notas - desde)
    if not huecos:
        return [], len(silabas_)
    asignadas = silabas_[:huecos]
    sobran = len(silabas_) - huecos
    if sobran > 0:
        asignadas[-1] = "".join(u[:-1] if u.endswith("-") else u + " " for u in silabas_[huecos - 1:-1]) + silabas_[-1]
    return asignadas, max(0, sobran)


def quitar_armonicos(notas):
    """Descarta notas «fantasma»: mucho más débiles que otra simultánea de la que son un armónico.
    Es conservador (exige casi todo el solape y menos de la mitad de intensidad)."""
    por_tono = {}
    for n in notas:
        por_tono.setdefault(n[2], []).append(n)
    def es_fantasma(g):
        dur = max(g[1] - g[0], 1e-6)
        return any(f[3] > 2 * g[3] and min(f[1], g[1]) - max(f[0], g[0]) >= 0.8 * dur
                   for d in ARMONICOS for f in por_tono.get(g[2] - d, ()))
    return [n for n in notas if not es_fantasma(n)]


# Claves: nombre visible, grado diatónico de la línea inferior del pentagrama (Do0 = 0, un paso por
# nota natural) y posición de la línea a la que da nombre la clave (0 = línea inferior, 2 = segunda…).
CLAVES = {
    "sol": ("Clave de Sol", 30, 2),            # línea inferior Mi4; el Sol4 está en la 2.ª línea
    "sol8": ("Clave de Sol 8ª baja (voz)", 23, 2),  # suena una octava más grave: la de tenores y voces graves
    "fa": ("Clave de Fa (4.ª línea)", 18, 6),  # línea inferior Sol2; el Fa3 está en la 4.ª línea
    "do3": ("Clave de Do (3.ª línea)", 24, 4), # línea inferior Fa3; el Do4 está en la 3.ª línea
    "do4": ("Clave de Do (4.ª línea)", 22, 6), # línea inferior Re3; el Do4 está en la 4.ª línea
}
_LETRA = [0, 0, 1, 1, 2, 3, 3, 4, 4, 5, 5, 6]          # Do Do♯ Re Re♯ Mi Fa Fa♯ Sol Sol♯ La La♯ Si
_SOSTENIDO = [False, True, False, True, False, False, True, False, True, False, True, False]


def clave_adecuada(notas, voz=False):
    """Clave (Sol, Fa, Do en 3.ª o Do en 4.ª) que deja las notas dentro del pentagrama con menos líneas
    adicionales. A igualdad se prefiere la más habitual: Sol, luego Fa, luego las de Do, que solo ganan
    cuando ahorran claramente (instrumentos de registro medio, como la viola).
    Con `voz` (una canción) se escribe como en los cancioneros: Sol, o Sol 8ª baja si la voz es grave."""
    if not notas:
        return "sol"
    def coste(clave):
        total = 0.0
        for ini, fin, tono, _v in notas:
            pos = posicion(tono, clave)[0]
            lineas = (-pos) // 2 if pos <= -2 else (pos - 8) // 2 if pos >= 10 else 0   # líneas adicionales
            total += (max(0, lineas - 1) + 0.2 * min(lineas, 1)) * max(fin - ini, 0.05)   # una sola es normal
        return total
    preferencia = {"sol": 0.0, "sol8": 0.02, "fa": 0.02, "do3": 0.15, "do4": 0.2}   # peso de la costumbre
    duracion = sum(max(f - i, 0.05) for i, f, _t, _v in notas)
    return min(("sol", "sol8") if voz else ("sol", "fa", "do3", "do4"), key=lambda c: coste(c) / duracion + preferencia[c])


def posicion(midi, clave, armadura=0):
    """(posición en el pentagrama, lleva sostenido). 0 es la línea inferior, 1 el primer espacio,
    8 la línea superior; valores negativos o mayores de 8 necesitan líneas adicionales.
    Con `armadura` (quintas: +n sostenidos, −n bemoles) la nota se deletrea según la tonalidad."""
    letra, alteracion, octava = deletrear(midi, armadura)
    return (octava + 1) * 7 + letra - CLAVES[clave][1] - 7, alteracion == 1


# -- tonalidad -----------------------------------------------------------------
_BASE = [0, 2, 4, 5, 7, 9, 11]                 # Do Re Mi Fa Sol La Si
_LETRAS = ["Do", "Re", "Mi", "Fa", "Sol", "La", "Si"]
ORDEN_SOSTENIDOS = [3, 0, 4, 1, 5, 2, 6]       # Fa Do Sol Re La Mi Si
ORDEN_BEMOLES = [6, 2, 5, 1, 4, 0, 3]          # Si Mi La Re Sol Do Fa
MAYORES = {-6: "Sol♭", -5: "Re♭", -4: "La♭", -3: "Mi♭", -2: "Si♭", -1: "Fa", 0: "Do", 1: "Sol", 2: "Re", 3: "La", 4: "Mi", 5: "Si", 6: "Fa♯"}
MENORES = {-6: "Mi♭", -5: "Si♭", -4: "Fa", -3: "Do", -2: "Sol", -1: "Re", 0: "La", 1: "Mi", 2: "Si", 3: "Fa♯", 4: "Do♯", 5: "Sol♯", 6: "Re♯"}
# Perfiles de Krumhansl-Kessler: cuánto «pertenece» cada grado a una tonalidad mayor y a una menor
_PERFIL_MAYOR = [6.35, 2.23, 3.48, 2.33, 4.38, 4.09, 2.52, 5.19, 2.39, 3.66, 2.29, 2.88]
_PERFIL_MENOR = [6.33, 2.68, 3.52, 5.38, 2.60, 3.53, 2.54, 4.75, 3.98, 2.69, 3.34, 3.17]


def nombre_armadura(armadura):
    """«Re mayor / Si menor» para una armadura dada a mano."""
    return f"{MAYORES[armadura]} mayor / {MENORES[armadura]} menor"


def alteraciones(armadura):
    """{letra: +1 o −1} de una armadura (en quintas)."""
    orden = ORDEN_SOSTENIDOS if armadura > 0 else ORDEN_BEMOLES
    return {l: (1 if armadura > 0 else -1) for l in orden[:abs(armadura)]}


def deletrear(midi, armadura=0):
    """(letra 0-6 desde Do, alteración −1/0/+1, octava) de una nota según la tonalidad: se prefiere la
    forma que pide la armadura, luego la natural, y para las notas ajenas a la tonalidad, sostenidos en
    tonalidades con sostenidos (o Do) y bemoles en las de bemoles."""
    pc, arm = midi % 12, alteraciones(armadura)
    opciones = [(l, alt) for l in range(7) for alt in (-1, 0, 1) if (_BASE[l] + alt) % 12 == pc]
    letra, alt = min(opciones, key=lambda o: (arm.get(o[0], 0) != o[1], o[1] != 0, o[1] != (-1 if armadura < 0 else 1)))
    return letra, alt, (midi - alt) // 12 - 1


def tonalidad(notas):
    """(armadura en quintas, nombre) más probable para esas notas, pesando cada nota por su duración."""
    peso = [0.0] * 12
    for ini, fin, tono, _v in notas:
        peso[tono % 12] += max(fin - ini, 0.05)
    if not any(peso):
        return 0, "Do mayor"

    def correlacion(perfil, tonica):
        x = [perfil[(i - tonica) % 12] for i in range(12)]
        mx, mp = sum(x) / 12, sum(peso) / 12
        num = sum((a - mx) * (b - mp) for a, b in zip(x, peso))
        den = (sum((a - mx) ** 2 for a in x) * sum((b - mp) ** 2 for b in peso)) ** 0.5
        return num / den if den else 0
    mejor = max([(correlacion(_PERFIL_MAYOR, t), t, True) for t in range(12)] + [(correlacion(_PERFIL_MENOR, t), t, False) for t in range(12)])
    _, tonica, mayor = mejor
    relativa = tonica if mayor else (tonica + 3) % 12              # la menor comparte armadura con su relativa mayor
    armadura = min(range(-6, 7), key=lambda q: ((q * 7) % 12 != relativa, abs(q)))
    return armadura, (MAYORES[armadura] + " mayor") if mayor else (MENORES[armadura] + " menor")


def figura_y_puntillo(segundos, bpm):
    """(figura, lleva puntillo) más parecidos a esa duración. El puntillo (figura y media) solo se
    usa cuando la duración coincide exactamente (una nota escrita a mano); las duraciones detectadas
    en un audio nunca son tan exactas y se quedan en la figura simple más cercana."""
    negras = segundos * bpm / 60
    for fig, valor in (("blanca", 3), ("negra", 1.5), ("corchea", 0.75), ("semicorchea", 0.375)):
        if abs(negras - valor) <= 0.01 * valor:
            return fig, True
    return ("redonda" if negras >= 2.83 else "blanca" if negras >= 1.41 else "negra" if negras >= 0.71
            else "corchea" if negras >= 0.354 else "semicorchea"), False


def figura(segundos, bpm):
    """Figura aproximada según la duración: 'redonda', 'blanca', 'negra', 'corchea' o 'semicorchea'."""
    return figura_y_puntillo(segundos, bpm)[0]


NEGRAS = {"redonda": 4, "blanca": 2, "negra": 1, "corchea": 0.5, "semicorchea": 0.25}


def segundos_de(fig, bpm, puntillo=False):
    """Duración en segundos de una figura a ese tempo."""
    return NEGRAS[fig] * (1.5 if puntillo else 1) * 60 / bpm


LETRAS_NOTA = {"C": 0, "D": 2, "E": 4, "F": 5, "G": 7, "A": 9, "B": 11}   # teclas de nota, como en MuseScore
TECLAS_FIGURA = {"3": "semicorchea", "4": "corchea", "5": "negra", "6": "blanca", "7": "redonda"}


def tono_cercano(letra, referencia=67):
    """Nota de ese nombre (C, D, E, F, G, A, B) más cercana a la de referencia: así, al escribir una
    melodía con el teclado, cada nota cae en la octava natural respecto a la anterior."""
    base = LETRAS_NOTA[letra.upper()]
    return min((o * 12 + base for o in range(11) if o * 12 + base <= 127), key=lambda m: (abs(m - referencia), m))


_SEMITONO = [0, 2, 4, 5, 7, 9, 11]   # Do Re Mi Fa Sol La Si


def midi_de(pos, clave):
    """Nota natural que corresponde a una posición del pentagrama (inversa de `posicion`)."""
    grado = pos + CLAVES[clave][1]
    return max(0, min(127, (grado // 7 + 1) * 12 + _SEMITONO[grado % 7]))


# Tempo: [[segundo, pulsos/min, indicación], …], ordenado y empezando en 0. La indicación vacía se escribe
# sola según la velocidad. Los cambios empiezan siempre al principio de un compás. El primero está en el segundo
# en que empieza el primer compás: 0 o, si los compases se han ajustado a la música, algo antes (o hasta ORIGEN_S
# después: lo que suene antes va al principio del primero). Con indicación
# None es un ajuste fino de quien toca (no es un cambio de tempo): mueve los compases, pero no se escribe.
INDICACIONES = [(40, "Grave"), (60, "Largo"), (66, "Larghetto"), (76, "Adagio"), (108, "Andante"), (120, "Moderato"),
                (156, "Allegro"), (176, "Vivace"), (200, "Presto"), (10**6, "Prestissimo")]
ORIGEN_S = 0.3        # si el primer compás suena antes de esto, empieza ahí: no hace falta uno casi vacío delante
CAMBIO_TEMPO = 0.04   # un cambio de menos del 4 % es la oscilación normal de quien toca, no un cambio de tempo
SECCION_TEMPO_S = 15  # el tempo se mide por tramos de esta duración


def indicacion(bpm):
    """Andante, Allegro…: el nombre italiano habitual para esa velocidad."""
    return next(nombre for limite, nombre in INDICACIONES if bpm < limite)


def marca_tempo(bpm, texto=""):
    """«Andante ♩ = 99»: la indicación escrita (o la que corresponde a la velocidad) y el metrónomo."""
    return f"{texto or indicacion(bpm)} ♩ = {int(round(bpm))}"


def leer_marca(texto, bpm):
    """Lo escrito sobre la partitura -> (indicación, bpm): «Con brío» cambia solo el texto; «Allegro 120» o
    «Allegro ♩ = 120», también la velocidad; «♩ = 120» o «120», solo la velocidad. Si el texto es el que ya
    corresponde a esa velocidad, se deja automático ("")."""
    import re
    m = re.fullmatch(r"\s*(.*?)[\s♩=]*(\d{2,3})?\s*", texto)
    nombre = m.group(1).strip(" =♩")
    numero = max(20, min(300, int(m.group(2)))) if m.group(2) else bpm
    numero = bpm if numero == int(round(bpm)) else numero   # se muestra redondeado: si no se toca, no cambia
    return ("" if nombre == indicacion(numero) else nombre), numero


def tempos_de(bpm, tempos=None):
    """Lista de tempos completa: sin cambios, un solo tempo; con `bpm`, ese manda al principio."""
    tempos = sorted([list(t) + [""] * (3 - len(t)) for t in (tempos or [])], key=lambda t: t[0])
    if not tempos or tempos[0][0] > ORIGEN_S:
        tempos.insert(0, [0.0, bpm, ""])
    tempos[0][1] = bpm or tempos[0][1]
    return tempos


def negras_en(t, tempos):
    """Pulsos (negras) que han pasado en el segundo t, con esos cambios de tempo."""
    q, t0, bpm = 0.0, tempos[0][0], tempos[0][1]   # el primer compás puede empezar antes del segundo 0
    for ti, b, *_ in tempos[1:]:
        if t <= ti:
            break
        q += (ti - t0) * bpm / 60
        t0, bpm = ti, b
    return max(0.0, q + (t - t0) * bpm / 60)


def segundos_en(q, tempos):
    """Lo contrario de `negras_en`: el segundo en que se llega al pulso q."""
    q0, t0, bpm = 0.0, tempos[0][0], tempos[0][1]
    for ti, b, *_ in tempos[1:]:
        qi = q0 + (ti - t0) * bpm / 60
        if q <= qi:
            break
        q0, t0, bpm = qi, ti, b
    return t0 + (q - q0) * 60 / bpm


def a_compas(t, tempos, pulsos=4):
    """El principio del compás en que cae el segundo t (ahí se escribe un cambio de tempo)."""
    return segundos_en((negras_en(t, tempos) + 1e-3) // pulsos * pulsos, tempos)


def poner_tempo(tempos, t, bpm, texto=""):
    """Cambio de tempo desde el compás del segundo t (bpm 0: quitar el cambio de ese compás)."""
    origen = tempos[0][0]
    previos = [tempos[0]] + [x for x in tempos[1:] if x[0] > origen + 1e-6]
    inicio = a_compas(t, previos)
    if bpm and bpm != next(x for x in reversed(previos) if x[0] <= inicio + 0.01)[1]:   # otra velocidad: sin los ajustes finos que siguen
        hasta = next((x[0] for x in previos if x[0] > inicio + 0.01 and (len(x) < 3 or x[2] is not None)), float("inf"))
        previos = [x for x in previos if not inicio + 0.01 < x[0] < hasta]
    resto = [x for x in previos if abs(x[0] - inicio) > 0.01]
    if inicio < origen + 0.01:                     # en el primer compás se cambia el tempo inicial
        return [[origen, bpm, texto]] + resto if bpm else previos
    return sorted(resto + ([[round(inicio, 3), bpm, texto]] if bpm else []), key=lambda x: x[0])


def cambios_de_tempo(valores, bpm, seccion_s=SECCION_TEMPO_S):
    """Tempos de una canción a partir del tempo medido en cada tramo de `seccion_s` segundos. Solo cuentan los
    cambios de más de CAMBIO_TEMPO que se mantienen al menos dos tramos; los dobles y mitades (error típico de
    los detectores de pulso) se pliegan al tempo de la canción."""
    def plegar(v):
        while v > bpm * 1.5:
            v /= 2
        while v < bpm / 1.5:
            v *= 2
        return v
    lista = [plegar(v) for v in valores if v > 0]
    if lista:   # el tempo de la canción es el de su principio (medido en la mezcla, no el que se supuso)
        bpm = int(round(sorted(lista[:3])[len(lista[:3]) // 2]))
    tempos, actual = [[0.0, bpm, ""]], bpm
    for k in range(1, len(lista) - 1):
        v = round((lista[k] + lista[k + 1]) / 2)
        if all(abs(x - actual) / actual >= CAMBIO_TEMPO for x in lista[k:k + 2]) and abs(lista[k] - lista[k + 1]) / v < CAMBIO_TEMPO:
            tempos = poner_tempo(tempos, k * seccion_s, v)
            actual = v
    return tempos


AJUSTE_S = 0.03        # los compases se colocan con un error menor que esto
MIN_PULSOS = 32        # con menos no hay pulso del que fiarse


def _velocidad(saltos):
    """(separación habitual entre pulsos: la que dura más tiempo, la separación alrededor de cada pulso)"""
    local = [sorted(saltos[max(0, k - 4):k + 5]) for k in range(len(saltos))]
    local = [v[len(v) // 2] for v in local]
    mitad, suma = sum(saltos) / 2, 0.0
    for normal, dura in sorted(zip(local, saltos)):
        suma += dura
        if suma >= mitad:
            return normal, local


def sin_dobles(pulsos, primeros):
    """Los pulsos, todos a la misma velocidad: a veces el detector cuenta una parte de la canción al doble (los pulsos
    y las mitades). Ahí se queda uno de cada dos, los que incluyen los primeros tiempos de compás."""
    saltos = [b - a for a, b in zip(pulsos, pulsos[1:])]
    if not saltos:
        return list(pulsos)
    normal, local = _velocidad(saltos)
    dobles = grupos(k for k, v in enumerate(local) if 0.4 < v / normal < 0.625)
    quitar, fuertes = set(), set(primeros)
    for g in dobles:
        if len(g) >= 4:
            dentro = range(g[0], g[-1] + 2)
            par = max((0, 1), key=lambda r: sum(pulsos[k] in fuertes for k in dentro if k % 2 == r))
            quitar |= {k for k in dentro if k % 2 != par}
    return [t for k, t in enumerate(pulsos) if k not in quitar]


def en_su_sitio(primeros, tempos):
    """Parte de los primeros tiempos oídos que caen al principio de un compás (a menos de un tercio de pulso)."""
    lejos = [negras_en(t, tempos) % 4 for t in primeros]
    return sum(min(q, 4 - q) < 0.34 for q in lejos) / len(lejos)


def rejilla(pulsos, primeros):
    """Los tempos cuyos compases de 4 caen sobre los pulsos de la música, con el primer tiempo donde suena; o None
    si no es fiable (pocos pulsos o irregulares, o no va de 4 en 4). Primero se sigue a quien toca, pulso a pulso; si
    no encaja casi siempre, se busca un tempo fijo para toda la canción (el detector pudo perderse en un trozo)."""
    if len(pulsos) < MIN_PULSOS or not primeros:
        return None
    variable = _rejilla_variable(sin_dobles(pulsos, primeros), primeros)
    bien = en_su_sitio(primeros, variable) if variable else 0
    if bien >= 0.95:
        return variable
    fija = _rejilla_fija(pulsos, primeros)
    bien_fija = en_su_sitio(primeros, fija) if fija else 0
    tempos = fija if bien_fija > bien else variable
    return tempos if max(bien, bien_fija) >= 0.8 else None   # si no, mejor el método anterior que unos compases falsos


def _rejilla_fija(pulsos, primeros):
    """Un solo tempo en el que caen casi todos los pulsos (o sus mitades, si el detector contó al doble), o None."""
    import cmath
    normal, _ = _velocidad([b - a for a, b in zip(pulsos, pulsos[1:])])
    dura = pulsos[-1] - pulsos[0]

    def suma(paso):   # cuánto coinciden todos los pulsos en una cuadrícula de medios pulsos
        return sum(cmath.exp(2j * cmath.pi * t / (paso / 2)) for t in pulsos)
    ancho, mejor = 0.03 * normal, normal              # ±3 %, tan fino que al final de la canción no se note
    fino = normal * normal / dura / 16
    mejor = max((normal + k * fino for k in range(-int(ancho / fino), int(ancho / fino) + 1)), key=lambda p: abs(suma(p)))
    medio = mejor / 2
    origen = cmath.phase(suma(mejor)) / (2 * cmath.pi) * medio
    cerca = sum(abs((t - origen + medio / 2) % medio - medio / 2) <= 0.045 for t in pulsos)
    if cerca < 0.9 * len(pulsos):
        return None
    votos = [round((t - origen) / medio) % 8 for t in primeros]
    fase = max(range(8), key=votos.count)
    inicio = origen + fase * medio
    inicio = ORIGEN_S - (ORIGEN_S - inicio) % (8 * medio)   # el compás en que empieza el audio
    bpm = round(60 / mejor, 6)
    return [[round(inicio, 4), bpm, ""]] if 20 <= bpm <= 300 and votos.count(fase) >= 0.6 * len(votos) else None


def _rejilla_variable(pulsos, primeros):
    """Como `rejilla`, siguiendo los cambios de velocidad. Los pulsos que faltan o sobran se corrigen."""
    if len(pulsos) < MIN_PULSOS:
        return None
    saltos = [b - a for a, b in zip(pulsos, pulsos[1:])]
    numeros, raros = [0], 0                           # n.º de cada pulso; None: sobra
    referencia = 0                                    # último pulso bueno
    for k in range(1, len(pulsos)):
        cerca = sorted(saltos[max(0, k - 9):k + 8])
        pasos = (pulsos[k] - pulsos[referencia]) / cerca[len(cerca) // 2]
        raros += abs(pasos - 1) > 0.25
        if pasos < 0.6:
            numeros.append(None)
            continue
        numeros.append(numeros[referencia] + max(1, round(pasos)))
        referencia = k
    if raros > len(pulsos) * 0.1:
        return None
    numero_de = dict(zip(pulsos, numeros))
    votos = [numero_de[t] for t in primeros if numero_de.get(t) is not None]
    distancias = [b - a for a, b in zip(votos, votos[1:])]
    fase = max(range(4), key=lambda f: sum(n % 4 == f for n in votos))
    if sum(d % 4 == 0 for d in distancias) < 0.6 * max(len(distancias), 1) or sum(n % 4 == fase for n in votos) < 0.6 * len(votos):
        return None                                   # 3/4, 6/8… o compases cambiantes
    puntos = [(n, t) for n, t in zip(numeros, pulsos) if n is not None]

    def recta(ps):
        n, mx, my = len(ps), sum(p[0] for p in ps) / len(ps), sum(p[1] for p in ps) / len(ps)
        m = sum((x - mx) * (y - my) for x, y in ps) / sum((x - mx) ** 2 for x, _ in ps)
        return m, my - m * mx
    marcas = []                                       # (n.º de pulso, segundo) de cada principio de compás, sin el temblor de la detección
    for n in range(fase, puntos[-1][0] + 1, 4):
        rectas = []                                   # con los pulsos de los dos lados o, si ahí cambia el tempo, de uno
        for desde, hasta in ((n - 8, n + 8), (n - 8, n), (n, n + 8)):
            vecinos = [p for p in puntos if desde <= p[0] <= hasta]
            if len(vecinos) >= 4:
                m, b = recta(vecinos)
                rectas.append((max(abs(t - (m * k + b)) for k, t in vecinos), m * n + b))
        if rectas:
            marcas.append((n, rectas[0][1] if rectas[0][0] <= AJUSTE_S else min(rectas)[1]))
    m, b = recta(marcas)
    if all(abs(t - (m * n + b)) <= AJUSTE_S for n, t in marcas):   # tempo fijo
        nudos = [(marcas[0][0], m * marcas[0][0] + b), (marcas[-1][0], m * marcas[-1][0] + b)]
    else:                                             # si varía, los tramos rectos más largos que se ajustan
        nudos, k = [marcas[0]], 0
        while k < len(marcas) - 1:
            siguiente = k + 1
            for j in range(k + 2, len(marcas)):
                (n0, t0), (n1, t1) = marcas[k], marcas[j]
                if any(abs(t - (t0 + (n - n0) * (t1 - t0) / (n1 - n0))) > AJUSTE_S for n, t in marcas[k + 1:j]):
                    break
                siguiente = j
            k = siguiente
            nudos.append(marcas[k])
    paso = (nudos[1][1] - nudos[0][1]) / (nudos[1][0] - nudos[0][0])
    while nudos[0][1] > ORIGEN_S:                     # compases enteros hasta el principio del audio
        nudos[0] = (nudos[0][0] - 4, nudos[0][1] - 4 * paso)
    nudos = [(n, round(t, 4)) for n, t in nudos]
    tempos, escrito = [], None
    for (n0, t0), (n1, t1) in zip(nudos, nudos[1:]):
        bpm = round(60 * (n1 - n0) / (t1 - t0), 6)
        cambia = escrito is None or (abs(bpm - escrito) / escrito >= CAMBIO_TEMPO and n1 - n0 >= 32)
        escrito = bpm if cambia else escrito
        tempos.append([t0, bpm, "" if cambia else None])
    return tempos if all(20 <= t[1] <= 300 for t in tempos) else None


def pulso(t, bpm):
    """Instante en negras, ajustado a la semicorchea."""
    return round(t * bpm / 60 * 4) / 4


def ritmo(notas, tempos):
    """Las notas como se escriben: [[pulso inicial, pulso final, [índice, …]], …] ajustadas a la semicorchea, sin
    solaparse. Dos seguidas que caen en la misma semicorchea se escriben una tras otra; si eso retrasa la
    segunda más de media negra (pasaje más rápido que la semicorchea), se escribe con la anterior."""
    salida = []
    for col in columnas(notas):
        q = negras_en(notas[col[0]][0], tempos)
        inicio = round(q * 4) / 4
        final = round(max(negras_en(notas[i][1], tempos) for i in col) * 4) / 4
        if salida and inicio <= salida[-1][0]:
            if salida[-1][0] + 0.25 - q > 0.5:
                salida[-1][1] = max(salida[-1][1], final)
                salida[-1][2] = salida[-1][2] + col
                continue
            inicio = salida[-1][0] + 0.25
        salida.append([inicio, max(final, inicio + 0.25), col])
    for a, b in zip(salida, salida[1:]):
        a[1] = min(a[1], b[0])
    return salida


def figuras(inicio, final, silencio=False, pulsos=4):
    """Figuras que llenan exactamente de un pulso a otro (en semicorcheas), sin cruzar ninguna barra de compás:
    [(pulso, figura, puntillo), …]. Varias seguidas de una nota van ligadas. Los silencios no llevan puntillo
    y empiezan siempre en un múltiplo de su duración, como se escriben normalmente."""
    valores = [(v * (1.5 if pt else 1), fig, pt) for fig, v in NEGRAS.items() for pt in (False, True)
               if not (pt and (silencio or fig in ("redonda", "semicorchea")))]
    valores.sort(reverse=True)
    salida = []
    while final - inicio > 0.01:
        cabe = min(final - inicio, pulsos - inicio % pulsos)
        valor, fig, pt = next(v for v in valores if v[0] <= cabe and not (silencio and inicio % pulsos % v[0]))
        salida.append((inicio, fig, pt))
        inicio += valor
    return salida


# Repeticiones: [a, b, n, distintos] = los n compases desde el b (desde 0) suenan como los n desde el a. Si van
# seguidos (b = a + n) se escriben una vez entre 𝄆 y 𝄇, y los `distintos` (0 a n−1), dos veces (1.ª y 2.ª vez).
# Si no, en lugar de los segundos va una llamada a los primeros. Ante la duda no se unen: solo cuesta papel.
MIN_SEGUIDOS = 4       # compases que debe ahorrar una repetición entre 𝄆 y 𝄇
MIN_LLAMADA = 8        # y los que debe tener un trozo para sustituirlo por una llamada
LETRA_IGUAL = 0.85     # con un parecido menor, las dos letras son distintas y se escriben las dos


def grupos(numeros):
    """Números seguidos, juntos: [1, 2, 5] -> [[1, 2], [5]]."""
    salida = []
    for k in sorted(numeros):
        if salida and k == salida[-1][-1] + 1:
            salida[-1].append(k)
        else:
            salida.append([k])
    return salida


def elegir_repeticiones(total, igual, sin_unir=()):
    """Repeticiones de una partitura de `total` compases, de la que más ahorra a la que menos y sin encimarse.
    `igual(i, j)` dice si dos compases son la misma música; los de `sin_unir` (cambios de tempo) no se tocan."""
    sin_unir = set(sin_unir)
    iguales = [[j for j in range(total) if j > i and not {i, j} & sin_unir and igual(i, j)] for i in range(total)]
    iguales = [set(f) for f in iguales]
    seguidas = []
    for n in range(MIN_SEGUIDOS, total // 2 + 1):
        for a in range(total - 2 * n + 1):
            if a + n not in iguales[a] or sin_unir & set(range(a, a + 2 * n)):
                continue                              # empieza igual; el final puede cambiar (1.ª y 2.ª casilla)
            distintos = [k for k in range(n) if a + n + k not in iguales[a + k]]
            comunes = grupos(set(range(n)) - set(distintos))
            if n - len(distintos) >= MIN_SEGUIDOS and len(distintos) <= n // 4 and min(map(len, comunes)) >= 2:
                seguidas.append((n - len(distintos), -len(distintos), -a, [a, a + n, n, distintos]))
    # Compases que no se pueden volver a usar: los comunes de una 𝄆 𝄇 (sí sirven de origen a una llamada), los que no
    # se escriben o cambian en la 2.ª vez, y los que son origen de una llamada.
    elegidas, escritos, quitados, origenes = [], set(), set(), set()
    while True:                                       # cada vez, la que más compases ahorra; si empatan, 𝄆 𝄇
        mejor = None
        for ahorro, *desempate, r in seguidas:
            if not set(range(r[0], r[0] + 2 * r[2])) & (escritos | quitados | origenes):
                mejor = max(mejor or ((0,), None), ((ahorro, 1, *desempate), r), key=lambda m: m[0])
        for a in range(total):
            for b in iguales[a]:
                n = 0                                 # sin llegar a b: seguidas son las de arriba, y se dibujan con 𝄆 𝄇
                while (b + n < total and a + n + 1 < b and b + n in iguales[a + n] and a + n not in quitados
                       and b + n not in escritos | quitados | origenes and (not n or (a + n in escritos) == (a in escritos))):
                    n += 1
                if n >= MIN_LLAMADA:                  # la llamada ocupa un compás
                    mejor = max(mejor or ((0,), None), ((n - 1, 0, 0, -a), [a, b, n, []]), key=lambda m: m[0])
        if mejor is None:
            return sorted(elegidas, key=lambda r: r[1])
        a, b, n, distintos = mejor[1]
        elegidas.append(mejor[1])
        if b == a + n:
            escritos |= set(range(a, b)) - {a + k for k in distintos}
            quitados |= {a + k for k in distintos} | set(range(b, b + n))
        else:
            origenes |= set(range(a, a + n))
            quitados |= set(range(b, b + n))


def repeticiones_escritas(notas, tempos, letra=()):
    """Repeticiones de una partitura sin audio (escrita a mano o importada): solo compases exactamente iguales."""
    escrito = {}                                      # compás -> cada nota que suena en él: (desde, hasta, tono), sin recortar
    for ini, fin, tono, _v in notas:
        a, b = (round(negras_en(t, tempos) * 4) / 4 for t in (ini, fin))
        for k in range(int(a // 4), int(-(-max(b, a + 0.25) // 4))):
            escrito.setdefault(k, set()).add((max(a - 4 * k, -1), min(b - 4 * k, 5), tono))   # −1 y 5: viene de antes o sigue
    total = max(escrito, default=-1) + 1
    return elegir_repeticiones(total, lambda i, j: i in escrito and escrito[i] == escrito.get(j), compases_de_cambio(tempos))


def compases_de_cambio(tempos):
    return {int(round(negras_en(t[0], tempos)) // 4) for t in tempos[1:] if len(t) < 3 or t[2] is not None}


def misma_letra(una, otra):
    """¿Es el mismo texto, salvo errores de reconocimiento? (listas de sílabas)"""
    import difflib
    limpio = lambda silabas_: [c for c in "".join(silabas_).lower() if c.isalnum()]
    una, otra = limpio(una), limpio(otra)
    return not otra or difflib.SequenceMatcher(None, una, otra, autojunk=False).ratio() >= LETRA_IGUAL


def compas(inicio, bpm, pulsos=4):
    """Número de compás (desde 0) en el que cae un instante, con el inicio ajustado a la semicorchea."""
    return int(round(inicio * bpm / 60 * 4) / 4 // pulsos)


def columnas(notas):
    """Agrupa las notas que suenan a la vez (acordes): [[índice, …], …] en orden de inicio."""
    cols = []
    for i in sorted(range(len(notas)), key=lambda i: (notas[i][0], notas[i][2])):
        if cols and notas[i][0] - notas[cols[-1][0]][0] <= UNION_S:
            cols[-1].append(i)
        else:
            cols.append([i])
    return cols


def solfeo(midi, armadura=0):
    letra, alt, _ = deletrear(midi, armadura)
    return _LETRAS[letra] + {1: "♯", -1: "♭", 0: ""}[alt]


# Acordes: tríadas mayores y menores (los que se escriben en un cancionero). Cada trozo de audio se
# compara con sus plantillas; los de la tonalidad ganan ante la duda y un acorde suelto de un solo
# trozo entre dos iguales se toma por ruido (en la canción, casi siempre es una nota de paso).
INTERVALOS_ACORDE = {"": (0, 4, 7), "m": (0, 3, 7)}
DE_LA_TONALIDAD = 0.06   # ventaja de los acordes de la tonalidad
PARECIDO_MIN = 0.6       # por debajo no se escribe acorde (silencio, ruido o un solo instrumento)
SILENCIO = 0.08          # un trozo con menos energía que esto (respecto a la mediana) no lleva acorde


def acorde(croma, armadura=0):
    """(raíz 0–11, "" mayor | "m" menor) que mejor explica un cromagrama de 12 valores, o None."""
    norma = sum(c * c for c in croma) ** 0.5
    if not norma:
        return None
    tonica = (armadura * 7) % 12
    diatonicos = {((tonica + d) % 12, "") for d in (0, 5, 7)} | {((tonica + d) % 12, "m") for d in (2, 4, 9)}
    def parecido(raiz, tipo):
        return (sum(croma[(raiz + i) % 12] for i in INTERVALOS_ACORDE[tipo]) / (norma * 3 ** 0.5)
                + (DE_LA_TONALIDAD if (raiz, tipo) in diatonicos else 0))
    mejor = max(((r, t) for r in range(12) for t in INTERVALOS_ACORDE), key=lambda a: parecido(*a))
    return mejor if parecido(*mejor) >= PARECIDO_MIN else None


def acordes(cromas, trozo_s, armadura=0):
    """Acordes de una canción a partir de un cromagrama por trozo (`trozo_s` segundos cada uno, desde 0):
    [[segundo, raíz, tipo], …] solo donde cambia el acorde."""
    energias = sorted(sum(c) for c in cromas)
    mediana = energias[len(energias) // 2] if energias else 0
    lista = [acorde(c, armadura) if sum(c) > SILENCIO * mediana else None for c in cromas]
    for k in range(1, len(lista) - 1):              # uno suelto entre dos iguales: ruido
        if lista[k - 1] == lista[k + 1] and lista[k] != lista[k - 1] and lista[k - 1] is not None:
            lista[k] = lista[k - 1]
    salida, previo = [], None
    for k, a in enumerate(lista):
        if a is not None and a != previo:
            salida.append([round(k * trozo_s, 3), *a])
        previo = a
    return salida


def nombre_acorde(raiz, tipo, armadura=0):
    """«Do», «Lam», «Fa♯m», «Si♭»: la raíz, deletreada según la tonalidad, y «m» si es menor."""
    return solfeo(60 + raiz, armadura) + tipo


def descripcion(nota, bpm, letra=""):
    """Todo lo que es una nota, en una línea: «Sol4 · negra con puntillo · empieza en 1,20 s · dura 0,75 s · "sol"»."""
    ini, fin, tono, _v = nota
    fig, puntillo = figura_y_puntillo(fin - ini, bpm)
    partes = [nombre_nota(tono), fig + (" con puntillo" if puntillo else ""),
              f"empieza en {ini:.2f} s".replace(".", ","), f"dura {fin - ini:.2f} s".replace(".", ",")]
    return " · ".join(partes + ([f"«{letra}»"] if letra else []))


def nombre_nota(midi, armadura=0):
    return f"{solfeo(midi, armadura)}{deletrear(midi, armadura)[2]}"


LEJOS_S = 1.0   # una palabra a más de esto de cualquier nota no se canta: se queda fuera de la partitura


def asignar_letra(notas, palabras):
    """Coloca cada palabra ([inicio, fin, texto]) en la nota que suena cuando empieza, o en la más
    cercana. Devuelve una lista paralela a `notas` con el texto de cada una ('' si no lleva).
    Si varias notas suenan a la vez, la palabra va a la más aguda (la melodía)."""
    letra = [""] * len(notas)
    for ini, _fin, texto in sorted(palabras):
        def distancia(i):
            n = notas[i]
            return 0.0 if n[0] - UNION_S <= ini <= n[1] else min(abs(ini - n[0]), abs(ini - n[1]))
        if not notas or not texto.strip():
            continue
        i = min(range(len(notas)), key=lambda i: (round(distancia(i), 3), -notas[i][2]))
        if distancia(i) <= LEJOS_S:
            letra[i] = (letra[i] + " " + texto.strip()).strip()
    return letra


def leer_notas(ruta):
    """(bpm, [[inicio, fin, tono, intensidad], …])"""
    d = json.loads(Path(ruta).read_text(encoding="utf-8"))
    return d.get("bpm", 120), d["notas"]


def leer_letra(ruta):
    """Texto bajo cada nota (lista paralela a las notas), o lista vacía si la partitura no lleva letra."""
    return json.loads(Path(ruta).read_text(encoding="utf-8")).get("letra") or []


def leer_tempos(ruta):
    """Tempos guardados con la partitura ([[segundo, bpm, indicación], …]); sin cambios, el tempo único."""
    d = json.loads(Path(ruta).read_text(encoding="utf-8"))
    return tempos_de(d.get("bpm", 120), d.get("tempos"))


def leer_acordes(ruta):
    """[[segundo, raíz, tipo], …] guardados con la partitura (lista vacía si no lleva acordes)."""
    return json.loads(Path(ruta).read_text(encoding="utf-8")).get("acordes") or []


def leer_repeticiones(ruta):
    """Lo guardado sobre las repeticiones, o None si no se han buscado (ver `repeticiones_validas`)."""
    return json.loads(Path(ruta).read_text(encoding="utf-8")).get("repeticiones")


def repeticiones_validas(guardadas, tempos):
    """Las repeticiones guardadas, o None si no hay o se buscaron con otros tempos (los compases serían otros)."""
    return guardadas["tramos"] if guardadas and guardadas["tempos"] == [list(t[:2]) for t in tempos] else None


def leer_instrumental(ruta):
    """Trozos en los que las notas son de los instrumentos y no de la voz: [[inicio, fin], …]"""
    return json.loads(Path(ruta).read_text(encoding="utf-8")).get("instrumental") or []


def leer_piano(ruta):
    """Si la versión debe mostrarse como piano en dos pentagramas."""
    return bool(json.loads(Path(ruta).read_text(encoding="utf-8")).get("piano", False))


def guardar_notas(ruta, bpm, notas, letra=(), acordes=(), tempos=(), piano=False, repeticiones=None, instrumental=()):
    letra = list(letra) + [""] * (len(notas) - len(letra))
    filas = sorted(([round(float(a), 4), round(float(b), 4), int(t), float(v)], letra[i]) for i, (a, b, t, v) in enumerate(notas))
    datos = {"bpm": bpm, "notas": [f[0] for f in filas]}
    if any(letra):
        datos["letra"] = [f[1] for f in filas]
    if acordes:
        datos["acordes"] = [list(a) for a in acordes]
    if tempos and (len(tempos) > 1 or tempos[0][0] or tempos[0][2]):
        datos["tempos"] = [list(t) for t in tempos]
    if piano:
        datos["piano"] = True
    if instrumental:
        datos["instrumental"] = [[round(a, 4), round(b, 4)] for a, b in instrumental]
    if repeticiones is not None:   # [] también se guarda: ya se buscaron y no hay
        datos["repeticiones"] = {"tempos": [list(t[:2]) for t in tempos_de(bpm, tempos)], "tramos": repeticiones}
    Path(ruta).write_text(json.dumps(datos, ensure_ascii=False), encoding="utf-8")
