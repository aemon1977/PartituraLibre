# Dependencias y licencias

El código propio de Partitura Libre es MIT (`LICENSE`). Las bibliotecas de Rust van compiladas dentro del ejecutable; la lista completa, con versiones, está en `rust/Cargo.lock`. Los modelos grandes y los programas opcionales no van en el paquete: se descargan a petición desde su origen oficial, con tamaño fijado.

| Componente | Para qué | Licencia | Origen |
|---|---|---|---|
| Slint 1.19 | Interfaz gráfica | Slint Royalty-free 2.0 (una de sus tres licencias: GPL v3, Royalty-free o comercial) | slint.dev |
| cpal | Captura y reproducción de audio (WASAPI, ALSA/PulseAudio) | Apache 2.0 | crates.io |
| Symphonia | Decodificar audio importado (MP3, FLAC, OGG, WAV…) | MPL 2.0 | crates.io |
| rubato, rustfft, realfft, ndarray | Remuestreo y cálculo | MIT / Apache 2.0 | crates.io |
| ort + ONNX Runtime | Ejecutar los modelos | MIT / Apache 2.0; ONNX Runtime: MIT | crates.io, github.com/microsoft/onnxruntime |
| whisper-rs + whisper.cpp | Voz a texto en CPU | Unlicense; whisper.cpp: MIT | crates.io, github.com/ggml-org/whisper.cpp |
| ureq + rustls + webpki-roots | Descargas y búsqueda de actualizaciones (certificados propios, no los del sistema) | MIT / Apache 2.0 / ISC; webpki-roots: CDLA-Permissive 2.0 | crates.io |
| krilla, tiny-skia, rustybuzz, ttf-parser | PDF y dibujo de la partitura | MIT / Apache 2.0 / BSD 3 | crates.io |
| midly, quick-xml, zip, rfd | MIDI, MusicXML, archivos .mxl y diálogos de archivos | Unlicense / MIT | crates.io |
| Modelo de Basic Pitch (Spotify), `nmp.onnx` | Audio a notas; **sí va incluido** en `rust/recursos/` con su licencia | Apache 2.0 | github.com/spotify/basic-pitch |
| Modelos Whisper (formato ggml) | Voz a texto; descarga a petición | MIT | huggingface.co |
| Modelo UVR-MDX-NET-Voc_FT, de Ultimate Vocal Remover (Anjok07, aufr33 y colaboradores) | Separar la voz de los instrumentos; descarga a petición | MIT (con mención a UVR y sus autores) | github.com/TRvlvr/model_repo |
| GAME 1.0, modelo «small» (OpenVPI) | Notas de la voz cantada. **Opcional y solo para uso no comercial**: no va incluido, se descarga de su página oficial al pedirlo, después de mostrar sus condiciones. El código que lo usa en este programa es propio | Código: MIT. **Modelo: CC BY-NC-SA 4.0** | github.com/openvpi/GAME |
| Beat This!, modelo «small0» (Instituto de Percepción Computacional, JKU Linz) | Pulso y compases de una canción. Convertido a ONNX sin cambiar los pesos; **sí va incluido** en `rust/recursos/`, con su licencia. Los autores avisan de que parte de la música con la que se entrenó tiene derechos de autor o licencias Creative Commons limitadas, y que cada uno debe valorar si afecta a su uso | MIT (código y pesos) | github.com/CPJKU/beat_this |
| Fuente Bravura (Steinberg) | Claves y figuras del pentagrama; **sí va incluida** en `rust/recursos/fuentes/` | SIL Open Font License 1.1 | github.com/steinbergmedia/bravura |
| Fuentes Noto Sans / Noto Serif y DejaVu | Textos de la interfaz y del PDF; **sí van incluidas** en `rust/recursos/fuentes/` | SIL OFL 1.1; DejaVu: licencia Bitstream Vera | fonts.google.com/noto, dejavu-fonts.github.io |
| MuseScore Studio 4.7.5 (opcional) | Edición gráfica y PDF; en el Lector, convertir la partitura y darle sonido; programa aparte | GPL v3 | github.com/musescore/MuseScore |
| Audiveris 5.11.0 (opcional) | Lector: reconocer partituras en PDF o imagen; programa aparte con su propio Java | AGPL v3 | github.com/Audiveris/audiveris |

Notas:

- **MuseScore** se ejecuta como proceso independiente (no se enlaza), por lo que su GPL no afecta al código del programa. No se redistribuye: se baja de su página oficial.
- **Audiveris**, igual: proceso independiente que se ejecuta por línea de órdenes, no se enlaza ni se modifica, y no se redistribuye (se baja de su página oficial a petición del usuario). Su AGPL no afecta al código del programa.
- Partitura de prueba del Lector (`rust/tests/datos/minueto-bach.pdf`): edición del Mutopia Project en dominio público.
- Audios de prueba: ver `rust/tests/datos/LICENCIAS.txt`.
