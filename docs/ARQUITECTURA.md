# Arquitectura y decisiones

Proyecto nuevo, sin código heredado. Este documento recoge lo que se decidió y por qué.

## Estructura

```text
PartituraLibre/
  iniciar-linux.sh / iniciar-windows.bat   lanzadores (lo único que depende del sistema operativo)
  app/
    partitura_libre/
      lanzar.py        prepara y verifica los paquetes; abre la app (solo stdlib)
      rutas.py         todas las rutas salen de la carpeta del programa; entorno de los procesos hijo
      config.py        preferencias (config/ajustes.json)
      audio.py         captura: micrófonos, grabadora por bloques, escritor WAV
      proyectos.py     biblioteca: una carpeta por toma con su audio y sus resultados
      partituras.py    utilidades de notas (integración de trozos, filtro de armónicos)
      letras.py        modelos de voz, texto editable por segmentos
      exportar.py      TXT / SRT / VTT / LRC y su lectura
      editor.py        MuseScore portable o existente; PDF
      lector.py        Lector: Audiveris (PDF/imagen -> MusicXML), instrumento y letra en el MusicXML, sonido con MuseScore
      descargas.py     descargas con progreso, cancelación y sha256
      tareas.py        procesos de análisis en segundo plano, cancelables
      diagnostico.py   comprobaciones e informe
      limpieza.py      contenido de la carpeta y desinstalación
      actualizar.py    versiones nuevas desde GitHub: consulta, descarga, aplicación y vuelta atrás
      separacion.py    separa la voz de los instrumentos (canciones)
      workers/notas.py audio -> notas -> MIDI -> MusicXML   (conjunto «partituras»)
      workers/voz.py   voz -> texto                         (conjunto «app»)
      ui/              interfaz Qt: tema, captura, pentagrama, partituras, letras, proyectos, ajustes, ventana
      recursos/        fuente de notación Bravura (SIL OFL) y modelo de Beat This! (MIT)
    requisitos/        *.in (lo pedido), *.txt (bloqueo con hashes para Linux y Windows), exclusiones.txt
  runtime/   uv, Python 3.11, site-app/, site-partituras/, musescore/, audiveris/   (descargado)
  models/    modelos de voz                                               (descargado a petición)
  data/      proyectos; datos de MuseScore portable
  config/  logs/  temp/
  tests/  herramientas/  docs/
```

## Decisiones

**1. Un solo intérprete, el del paquete, para todo.** El prototipo anterior abría la ventana con un Python y tenía `sounddevice`/`soundfile` en otro. Aquí no existe esa posibilidad:

- el lanzador solo ejecuta `runtime/python/…/python`;
- `lanzar.py` se niega a seguir si `sys.executable` no está dentro de `runtime/`;
- antes de abrir la ventana **importa de verdad** cada dependencia con ese intérprete y esas rutas; si algo falla lo nombra y propone `--reparar`, que reinstala dentro de la carpeta;
- la app y los motores se lanzan con `sys.executable`, nunca con un `python` del PATH.

Lo cubre `tests/test_dependencias.py`, incluido el caso de dependencia ausente y el de arrancar con el Python del sistema.

**2. Python 3.11 para todo, con dos conjuntos de paquetes aislados.** Debian 13 trae Python 3.13 y Basic Pitch 0.4.0 solo declara soporte hasta 3.11. En lugar de dos intérpretes se descarga uno (3.11, de python-build-standalone mediante `uv`) y dos carpetas de paquetes: `site-app` (interfaz, audio, voz) y `site-partituras` (Basic Pitch, music21). Basic Pitch corre siempre en un proceso aparte con su propia carpeta. El Python del sistema no se usa ni se modifica.

**3. Carpetas de paquetes en vez de entornos virtuales.** Un venv guarda rutas absolutas y se rompe al mover la carpeta. `uv pip install --target` deja paquetes sin rutas fijas y el intérprete de python-build-standalone es reubicable: la carpeta se puede mover (probado).

**4. `uv` confinado.** Vive en `runtime/uv`, con `UV_CACHE_DIR`, `UV_PYTHON_INSTALL_DIR` y `UV_NO_CONFIG` apuntando dentro; `python install --no-bin --no-registry` evita los enlaces en `~/.local/bin` y el registro de Windows. La caché de descarga se borra al terminar. Versión y sha256 fijados en los lanzadores.

**5. Interfaz con Qt (PySide6), no Tkinter.** Se probó primero Tkinter: el Tk de python-build-standalone no incluye Xft, así que en Linux solo ofrece fuentes de mapa de bits sin suavizado. No se puede empaquetar limpiamente sin instalar `python3-tk`, por lo que se eligió PySide6-Essentials, que va entero en un wheel. Requisitos del sistema en Linux: en sesiones X11, `libxcb-cursor0`; en Wayland, ninguno adicional.

**6. Basic Pitch con ONNX, sin TensorFlow.** El paquete trae su modelo también en ONNX. Se excluye TensorFlow (`exclusiones.txt`): 1,5 GB menos y los mismos wheels en Linux y Windows.

**7. Captura que no pierde audio en silencio.** Callback mínimo → cola acotada → hilo escritor. Si la cola se llena o PortAudio avisa de desbordamiento, se cuenta y la toma queda marcada como incompleta con el motivo. El WAV se escribe con un escritor propio que **corrige la cabecera cada segundo**: tras un cierre brusco el archivo es válido hasta ese punto y el proyecto aparece como «interrumpido». No hay límite de duración; el único tope es el del formato WAV (4 GB ≈ 13 h en mono), que se avisa y cierra bien la toma.

**7 bis. Elección de micrófono por su nombre real.** En Linux, PortAudio solo ve dispositivos ALSA (`default`, `pulse`, `hw:…`) y los `hw:` están ocupados por PipeWire. La lista se obtiene del servidor de sonido (`pactl list sources`, herramienta del propio sistema, solo lectura) y la grabación se abre por el dispositivo `pulse` indicando la fuente elegida con `PULSE_SOURCE`. Sin servidor de sonido, o en Windows, se usa la lista de PortAudio. La misma lista ofrece una única entrada «Sonido del equipo», para capturar lo que reproduce otra aplicación sin pasar por altavoces y micrófono; al empezar a grabar se resuelve a la fuente *monitor* de la salida por la que está sonando algo (`audio.salida_que_suena`), o de la predeterminada; en Windows, donde el PortAudio de `sounddevice` no ofrece esa captura, se usa PyAudioWPatch (una variante de PortAudio con WASAPI *loopback*) mediante `audio.FlujoDelEquipo`, que entrega los bloques a la misma grabadora; como Windows no envía nada mientras hay silencio, la grabadora escribe ese silencio para conservar el tiempo. En Windows los micrófonos se listan por WASAPI (nombres completos) y se abren con conversión automática de formato.

**7 ter. Partitura en vivo.** Mientras se graba, la grabadora entrega segmentos de 3 s a un motor de notas persistente (`workers/notas.py`, orden `vivo`); sus notas se integran con la misma regla que el troceado y se dibujan como borrador. Al detener se analiza la toma entera, que es la que se guarda. El borrador no se puede exportar.

**7 sexies. Interfaz de editor de partituras (1.1).** Las secciones son pestañas en una barra superior. Partituras tiene una barra de archivo, una barra de introducción de notas (figuras, alteraciones, octavas, letra, clave, zoom), la partitura en el centro y dos paneles plegables (grabación y lista de notas). La partitura se compone en sistemas según el ancho disponible, cortando por compases cuando caben, con compás de 4/4, barras y números de compás calculados a partir del tempo (`partituras.compas`). Se edita con el ratón, la barra y el teclado. La versión anterior queda en la etiqueta `v1.0-clasica`.

**7 septies. Edición y PDF sin MuseScore.** El zoom es el tamaño en la hoja impresa (1.10.1): la hoja se reparte en sistemas y páginas en unidades de la hoja A4, como el PDF (`Pentagrama._repartir` y `_por_pagina`), y después se escala al ancho de la ventana; así la pantalla muestra las mismas páginas y los mismos compases por sistema que se imprimirán, y el número de hojas se ve junto al zoom (lo comprueba `test_el_zoom_es_el_tamano_en_la_hoja_impresa`). La hoja es el editor: clic para elegir, arrastre vertical para la altura, modo de introducción (clic en el pentagrama → `partituras.midi_de`), desplazamiento por semicorcheas, deshacer/rehacer (pila de estados de notas y letra), silencios dibujados a partir de los huecos (`partituras.figuras`) y reproducción con un sintetizador mínimo por la salida predeterminada (`audio.reproducir`). El PDF lo escribe la propia hoja con `QPdfWriter` en A4, paginando sistemas. Las partituras existentes (MusicXML, MXL, MIDI) se abren con el motor (`importar`), que las convierte en notas editables; la línea de nombres Do-Re-Mi se marca en el MusicXML para no confundirla con la letra al volver a abrirlo. MuseScore queda como botón opcional. Los atajos y el flujo de introducción son los de MuseScore (N, cifras de figura que en modo introducir se aplican a la próxima nota, letras A-G con la octava más cercana a la nota anterior, 0 silencio, punto, Mayús+letra para acordes, Ctrl+L para la letra); introducir en medio desplaza lo que sigue. Para que editar sea fluido con partituras largas, un cambio en una sola nota actualiza solo su fila de la tabla (`_nota_cambiada`), el arrastre no recompone la hoja sino que repinta el sistema afectado, y la hoja solo dibuja los sistemas visibles.

**7 decies. Compases exactos y barras alineadas.** `partituras.ritmo` ajusta las notas a la semicorchea sin solapes y `partituras.figuras` llena cada duración o hueco con figuras que no cruzan la barra, así que todo compás suma 4 tiempos (en piano, en cada pentagrama). Lo usan la hoja, el PDF y el MusicXML (a music21 le llega un MIDI intermedio ya ajustado; el MIDI que se guarda conserva los segundos reales y las notas editables no cambian). `Pentagrama._medir` calcula el ancho mínimo de un compás y `_repartir` los coloca en una cuadrícula igual en todas las líneas, de al menos dos casillas, en la que caben de una en una al menos el 90 % o el 75 % (`REGULARES`: la opción que ocupe menos líneas); los demás ocupan varias casillas. Con una sola canción densa, usar el ancho del peor compás para todos casi doblaba el papel. Las sílabas se asignan por tono y semicorchea, sin contar los `ChordSymbol`, que para music21 también son notas y se quedaban con alguna.

**7 undecies. Repeticiones.** `workers/notas.detectar_repeticiones` compara cada par de compases con tres medidas, admitiendo una semicorchea de deriva: cromagrama suavizado (acordes), cromagrama fino de la mezcla y melodía. La melodía es el cromagrama de la voz aislada (solo donde se canta en las dos; si solo se canta en una, son distintos) o, sin canto, las notas detectadas. Se midió con una canción real: las notas de una voz se parecen como mucho un 72 % entre una vez y otra, así que no sirven; los acordes solos habrían unido cinco compases con otra melodía; y con la voz el desfase correcto da 0,60 de media frente a 0,22 del siguiente. `partituras.elegir_repeticiones` decide con esos compases iguales, sin audio y con pruebas propias. Se guardan en `.notas.json` junto a los tempos con que se buscaron: si cambian, los compases son otros y no se usan; si se insertan notas en medio, se anulan. `Pentagrama._plegar` quita las piezas repetidas, mueve las de la 2.ª vez detrás de las de la 1.ª y reparte la otra letra; `_escrita` y `_pulso_escrito` llevan la selección, la nota que suena y el cursor a lo escrito. Cada sistema tiene su alto (`_de_mas`), y solo los que llevan corchetes o más letra ocupan más.

**7 duodecies. Compases donde suenan (Beat This!).** `pulso.py` detecta pulsos y primeros tiempos con el modelo pequeño de Beat This! (small0, ONNX de 10 MB incluido), sin PyTorch: ONNX Runtime ya estaba en `site-partituras` y el espectrograma de torchaudio se reproduce con librosa. En una canción real dio exactamente los mismos pulsos que el original (595 pulsos y 149 primeros tiempos), y el modelo grande de 78 MB coincidió a menos de 50 ms. Para reproducir el `.onnx` (sha256 0d2f99a5…32cb2): `torch.onnx.export` con opset 17, `dynamo=False`, entrada `espectro` (1 × t × 128, t dinámico) y salidas `pulso` y `compas`, desde `small0.ckpt` (sha256 6074be2c…7d47b). `partituras.rejilla` pasa los pulsos a `tempos`: corrige los que faltan o sobran, elige en qué pulso empieza el compás y usa los tramos rectos más largos con un error de menos de `AJUSTE_S`. El primer tempo está en el segundo (≤ 0) en que empieza el primer compás, y la indicación `None` marca un ajuste fino que no se escribe. Si hay pocos pulsos, son irregulares o no van de 4 en 4, devuelve None y se usa `detectar_tempos`. El detector anterior había dado 103 en esa canción, que va a 156 (⅔), y un cambio falso a 78 (½). Los inicios de las notas cantadas siguen siendo igual de imprecisos respecto a la semicorchea: esto coloca los compases, no las notas.

**7 quater. Pentagrama propio.** La revisión se hace sobre un pentagrama dibujado por la app (`ui/pentagrama.py`) con la fuente de notación Bravura (SIL OFL, incluida en `app/partitura_libre/recursos/` para que se vea igual en Linux y Windows). La posición de cada nota en cada clave se calcula en `partituras.posicion` y está cubierta por pruebas. Las notas se colocan en columnas (los acordes, apilados) y las figuras, los silencios y las ligaduras salen del ritmo escrito (ver 7 decies); el MusicXML lo genera music21 con ese mismo ritmo y recibe la misma clave y, si se pide, los nombres como letra.

**7 quinquies. Partitura con letra.** De un mismo audio: primero el motor de voz devuelve las frases con el tiempo de cada palabra; después el motor de notas coloca cada palabra en la nota que suena cuando empieza (`partituras.asignar_letra`; con varias notas a la vez, en la más aguda; una palabra a más de 1 s de toda nota se queda solo en el texto). La letra se guarda junto a las notas (`letra` en `.notas.json`), se edita por nota y se escribe como letra en el MusicXML. Las partituras se cuantizan a semicorcheas (`quarterLengthDivisors=(4,)`): los tresillos que deducía music21 hacían que MuseScore 4.7.5 se cerrase al abrir el archivo.

**7 octies. Canción: melodía cantada y letra a la vez (1.3).** Paso 1, motor de voz: separa la voz de los instrumentos, guarda la voz aislada en el proyecto y reconoce la letra en modo cantado, con tiempos por palabra y el modelo más preciso disponible (`letras.para_canto`). Paso 2, motor de notas sobre la voz aislada: detección afinada al registro de una voz (65–1050 Hz, notas desde 70 ms, umbrales más bajos), reducción a una sola línea (`partituras.melodia`: gana la nota más intensa, se unen trozos de la misma nota, se cierran los respiros cortos) y colocación de una palabra por nota (`partituras.letra_cantada`: si dos palabras caen en la misma nota, una nota larga se divide y una corta cede la palabra a la siguiente libre). Si no se reconoce letra, se usa el camino normal sobre todo el audio.

**7 nonies. Sílabas, tonalidad y escucha (1.4).** `silabas.py` divide en sílabas según las reglas del español (grupos inseparables, hiatos, «gu/qu» con u muda). `partituras.letra_cantada` da una sílaba por nota a partir del principio y el final de cada palabra; si faltan notas toma las libres siguientes, divide notas largas o crea notas con la altura que da pYIN sobre la voz aislada (`workers/notas.afinacion`); la letra nunca retrocede y las notas lejos de toda letra se descartan. La tonalidad se estima con los perfiles de Krumhansl-Kessler (`partituras.tonalidad`) y `deletrear` escribe cada nota según la armadura; la hoja lleva armadura, alteraciones por compás y ligaduras entre compases, y el MusicXML, `KeySignature` y notas deletreadas. La reproducción del audio original o de la voz aislada se sigue con un temporizador que resalta la nota que suena. `.github/workflows/pruebas.yml` instala y prueba el programa en Windows y Linux reales de GitHub.

**8. Audio largo por trozos con solape.** `workers/notas.py` lee 120 s cada vez (nunca el archivo entero) con 2 s de contexto a cada lado. Solo cuentan las notas que empiezan dentro del trozo; una nota que sigue sonando en el siguiente se alarga en vez de partirse (`partituras.integrar`). Se descartan notas «fantasma» que son armónicos débiles de otra simultánea (`quitar_armonicos`).

**9. Análisis en procesos aparte.** Interfaz siempre libre; cancelar es terminar el proceso. Los resultados se escriben como `.parcial` y solo se renombran al acabar; al cancelar se borran. El motor de voz es un proceso persistente (carga el modelo una vez) que recibe órdenes por la entrada estándar.

**10. Voz a texto con faster-whisper en CPU (int8).** Sin GPU ni claves. Los modelos se bajan a `models/whisper/` solo al pulsar el botón, con tamaño, memoria y progreso; se verifica el sha256 que publica el repositorio. `HF_HUB_OFFLINE=1` impide que ninguna biblioteca descargue por su cuenta. Voz cantada: sin filtro de silencios ni arrastre de contexto y umbral de duda más estricto. **Separación de voz para canciones** (`separacion.py`): un modelo MDX-Net en ONNX (UVR-MDX-NET-Voc_FT, 64 MB, a petición) ejecutado con ONNX Runtime y una transformada de Fourier hecha con numpy, sin PyTorch. El motor de voz aísla la voz en un WAV temporal y transcribe ese. Se adoptó tras medir con tomas reales del usuario que mejora la letra con los tres modelos.

**11. MuseScore, opcional.** La edición y el PDF se hacen en la app (ver 7 septies). Quien quiera puede abrir además el MusicXML en MuseScore Studio, descargado a `runtime/musescore/` (AppImage extraído en Linux, PortableApps en Windows) o uno ya instalado, que se usa sin modificarlo. El instalador de PortableApps no tiene modo silencioso (ignora `/SILENT=true` y `/S`; comprobado en Windows): sin más, pregunta el idioma y muestra un asistente. Se le pasa el idioma en las variables de entorno con las que lo lanza la Plataforma PortableApps y el asistente se avanza solo pulsando su botón principal (el 1 de NSIS) con la API de Windows (`editor._avanzar_asistente`). A la copia portable se le fijan `HOME` y `XDG_*` dentro de la carpeta, porque de otro modo crea `~/Documents/MuseScore4`.

**11 quater. Lector de partituras (1.10).** Toca una partitura con el instrumento elegido, solo las notas. No se reimplementa nada que ya hagan bien programas libres: un PDF o una imagen lo reconoce **Audiveris** (`-batch -export`, a MXL) y la conversión y el sonido los hace **MuseScore** (`-o`, a MusicXML y a WAV, sin ventana). Entre medias, la app reescribe el MusicXML: quita la letra y pone en cada parte el instrumento elegido por su sonido estándar (`instrument-sound`) y su nombre en MuseScore; se quita `midi-instrument`, porque su número de programa haría elegir otro. No se hace por MIDI: al importarlo, MuseScore toma el primer instrumento con ese programa (la trompeta salía como «Vuvuzela»). Los 35 instrumentos se comprobaron uno a uno: MuseScore elige el correcto y las notas suenan a la misma altura que con piano, también los transpositores. Audiveris se descarga a petición, con sha256: en Linux, el `.deb` de Ubuntu 22.04 (el de bibliotecas más antiguas) extraído con `dpkg-deb` o, sin dpkg, abriendo el archivo «ar» en Python y descomprimiendo con `tar --zstd`; en Windows, la variante de consola del `.msi`, extraída con `msiexec /a` (instalación administrativa: solo copia archivos). Su configuración va a `data/audiveris` (HOME, XDG y APPDATA del proceso). En Windows, para exportar se usa `App/MuseScore/bin/MuseScore4.exe` de la copia de PortableApps, que guarda su configuración en su propia carpeta (`Data/settings`), con `QT_QPA_PLATFORM` quitado del entorno (en Windows no hay modo «offscreen»: MuseScore abría un aviso y esperaba); solo crea `Documentos\MuseScore4` con carpetas vacías, que se quita si no existía y sigue sin archivos. En Linux, MuseScore no hace caso de `QT_QPA_PLATFORM`, sino de `MU_QT_QPA_PLATFORM=offscreen`; sin ella, en un equipo sin pantalla se abortaba. Los dos se ejecutan en grupo de procesos propio: cancelar los corta con sus hijos. `tests/test_lector.py` comprueba con un PDF real (Mutopia, dominio público) que las notas leídas son las del MIDI de la misma edición y que nada se escribe en el perfil; la CI lo pasa en Windows y Linux reales.

**11 bis. Actualización desde GitHub** (`actualizar.py`). La app consulta la última *release* del repositorio público (una petición sin datos del usuario; se puede desactivar). Si hay una versión mayor y el usuario acepta, descarga el paquete de su sistema, verifica el sha256 que publica GitHub y que la versión de dentro es la anunciada, y lo deja en `runtime/actualizacion`. El cambio lo hace el lanzador en el arranque siguiente, antes de abrir nada: `app/` pasa a `app.anterior/` y entra la nueva; después se reinicia con el código nuevo, que reinstala paquetes si su bloqueo cambió. No se tocan `runtime/`, `models/`, `data/`, `config/` ni `logs/`. Los paquetes se extraen rechazando rutas fuera de la carpeta. En Windows no se sustituye el `.bat`, porque está en ejecución.

**11 ter. Actualización completa por sistema (1.6).** El paquete pequeño de cada sistema lleva también su lanzador (en Windows, el `.exe` que compila GitHub), y `aplicar` lo sustituye junto a `app/` con reintentos (el `.exe` termina en cuanto abre Python). Con «instalar solo» activado, la descarga se hace en segundo plano. Al publicar cada versión, `paquetes.yml` toma una copia del paquete completo, le pone la versión 0.0.1 y comprueba en Windows y Linux que se actualiza sola a la publicada.

**12. PortAudio en Linux es el del sistema.** El wheel de `sounddevice` solo lo incluye en Windows. No hay forma limpia de distribuirlo sin instalar nada, así que se usa `libportaudio2` si existe y, si no, el diagnóstico lo explica y la importación de archivos sigue funcionando.

**13. Nada en el perfil.** Cachés y temporales (`XDG_CACHE_HOME`, `TMPDIR`, `NUMBA_CACHE_DIR`, `MPLCONFIGDIR`, `HF_HOME`) apuntan a la carpeta. Los motores, que no usan audio, reciben además `XDG_CONFIG_HOME`/`XDG_DATA_HOME` propios. Si no existe la cookie de PulseAudio del usuario, se indica una dentro de `config/` para que la biblioteca del sistema no la cree en el perfil.

## Funciones y criterio de aceptación

| Función | Se acepta cuando | Evidencia |
|---|---|---|
| Arranque portable | Instala en carpeta nueva con espacios y tildes, sin escribir fuera; funciona tras moverla y sin red | Informe, apartados 2–4 |
| Dependencias coherentes | Un módulo ausente se detecta antes de la ventana y se nombra | `test_dependencias` |
| Grabación | Señal conocida se guarda idéntica; pausa, cancelación, disco lleno y desbordes se notifican | `test_audio` |
| Sesión larga | 40 min sin pérdidas por la misma vía que una toma real | `test_audio` |
| Audio → MIDI → MusicXML | Una escala conocida produce exactamente esas notas | `test_partitura_flujo` |
| Corrección de notas | Editar crea una versión nueva y no altera la anterior | `test_partitura_flujo`, `test_ui` |
| Voz → texto | Idioma detectado, tiempos crecientes, exportación y reimportación | `test_letras_flujo` |
| Exportación de letras | TXT/SRT/VTT/LRC exactos y de ida y vuelta | `test_exportar` |
| Proyectos | Nombres únicos, audio asociado a resultados, tomas interrumpidas marcadas | `test_rutas_proyectos` |
| Partitura en vivo | Las notas de una melodía conocida aparecen antes de detener; al detener queda la definitiva | `test_ui` |
| Elección de micrófono | Cada opción graba del micrófono pedido | Informe, apartado 5 |
| Pentagrama y claves | Cada nota en su línea o espacio en las cuatro claves; clave y nombres llegan al MusicXML | `test_partitura_flujo` |
| Partitura con letra | De un único audio salen notas y palabras bajo ellas; la corrección de una palabra llega al MusicXML | `test_ui`, `test_partitura_flujo` |
| Interfaz | Botones bloqueados según el estado; errores explicados; cancelación limpia | `test_ui` |
| PDF | La app escribe el PDF en A4 por sí sola, paginado | `test_ui`, informe |
| Edición sin MuseScore | Escribir a mano, deshacer, arrastrar, guardar y reabrir un MusicXML | `test_ui` |
| Desinstalación | Borra la carpeta y solo la carpeta | `test_limpieza`, informe apartado 4 |
