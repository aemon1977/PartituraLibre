//! Pegamento fino entre los controladores y los `.slint`: copia las vistas a las propiedades y reenvía los callbacks.
use std::path::PathBuf;
use std::sync::{Arc, OnceLock};
use std::sync::atomic::{AtomicBool, Ordering};

use slint::{ComponentHandle, ModelRc, SharedString, VecModel};

use super::ajustes::{ControlAjustes, Servicios};
use super::modal::{Clase, Modal, Modo, Tipo};
use super::lector::{ControlLector, Lectura, LecturaReal};
use super::letras::ControlLetras;
use super::partituras::{self, ControlPartituras};
use super::proyectos::ControlProyectos;
use super::sistema::Sistema;
use super::Aviso;
use crate::ui::{Aplicacion, AjustesEstado, BotonModal, ClaseBoton, FilaModelo, LectorEstado, LetrasEstado, ModalEstado, PartiturasEstado, ProyectosEstado};

/// Todos los controladores de la ventana (clones baratos).
#[derive(Clone)]
pub struct Controladores {
    pub aviso: Aviso,
    pub modal: Modal,
    pub proyectos: ControlProyectos,
    pub ajustes: ControlAjustes,
    pub partituras: ControlPartituras,
    pub letras: ControlLetras,
    pub lector: ControlLector,
}

impl Controladores {
    /// `al_abrir(carpeta, tipo)`: petición de abrir un proyecto; `cerrar_app`: salir tras desinstalar o reiniciar;
    /// `ocupada`: hay una grabación o un análisis en curso.
    pub fn nuevos(sistema: Arc<dyn Sistema>, servicios: Servicios, ocupada: Arc<dyn Fn() -> bool + Send + Sync>,
                  al_abrir: Arc<dyn Fn(PathBuf, String) + Send + Sync>, cerrar_app: Arc<dyn Fn() + Send + Sync>) -> Self {
        Self::nuevos_con(sistema, servicios, partituras::Servicios::reales(), ocupada, al_abrir, cerrar_app)
    }

    /// Como `nuevos`, con los servicios de la página Partituras (sonido, motores y reloj) a elegir: las pruebas ponen falsos.
    /// `ocupada` cuenta además la grabación y el análisis de Partituras.
    pub fn nuevos_con(sistema: Arc<dyn Sistema>, servicios: Servicios, svc: partituras::Servicios, ocupada: Arc<dyn Fn() -> bool + Send + Sync>,
                      al_abrir: Arc<dyn Fn(PathBuf, String) + Send + Sync>, cerrar_app: Arc<dyn Fn() + Send + Sync>) -> Self {
        Self::nuevos_con_lectura(sistema, servicios, svc, Arc::new(LecturaReal), ocupada, al_abrir, cerrar_app)
    }

    /// Como `nuevos_con`, con la lectura de partituras del Lector (Audiveris y MuseScore) a elegir.
    pub fn nuevos_con_lectura(sistema: Arc<dyn Sistema>, servicios: Servicios, svc: partituras::Servicios, lectura: Arc<dyn Lectura>,
                              ocupada: Arc<dyn Fn() -> bool + Send + Sync>, al_abrir: Arc<dyn Fn(PathBuf, String) + Send + Sync>,
                              cerrar_app: Arc<dyn Fn() + Send + Sync>) -> Self {
        let aviso = Aviso::default();
        let modal = Modal::nuevo(aviso.clone());
        let lista: Arc<OnceLock<ControlProyectos>> = Arc::default();
        let l2 = lista.clone();
        let recargar: Arc<dyn Fn() + Send + Sync> = Arc::new(move || { if let Some(p) = l2.get() { p.recargar(); } });
        let salida = svc.salida.clone();
        let part = ControlPartituras::nuevo(modal.clone(), sistema.clone(), svc.clone(), aviso.clone(), recargar.clone());
        let letras = ControlLetras::nuevo(modal.clone(), sistema.clone(), svc, aviso.clone(), recargar);
        let lector = ControlLector::nuevo(modal.clone(), sistema.clone(), salida, lectura, aviso.clone());
        let (p1, l1, k1, ocupada) = (part.clone(), letras.clone(), lector.clone(), ocupada);
        let ocupada: Arc<dyn Fn() -> bool + Send + Sync> = Arc::new(move || ocupada() || p1.ocupada() || l1.ocupada() || k1.ocupada());
        let (p2, l2, al_abrir_ext) = (part.clone(), letras.clone(), al_abrir);
        let al_abrir: Arc<dyn Fn(PathBuf, String) + Send + Sync> = Arc::new(move |carpeta, tipo| {
            if tipo == "letra" { l2.abrir_proyecto(&carpeta); } else { p2.abrir_proyecto(&carpeta); }
            al_abrir_ext(carpeta, tipo);
        });
        let proyectos = ControlProyectos::nuevo(modal.clone(), sistema.clone(), ocupada.clone(), al_abrir, aviso.clone());
        let _ = lista.set(proyectos.clone());
        let p2 = proyectos.clone();
        let ajustes = ControlAjustes::nuevo(modal.clone(), sistema, servicios, ocupada, cerrar_app, Arc::new(move || p2.recargar()), aviso.clone());
        Self { aviso, modal, proyectos, ajustes, partituras: part, letras, lector }
    }
}

fn textos(v: &[String]) -> ModelRc<SharedString> {
    ModelRc::new(VecModel::from(v.iter().map(|s| SharedString::from(s.as_str())).collect::<Vec<_>>()))
}

/// Copia el diálogo actual a `ModalEstado` (también lo usa la ventana de pruebas de los diálogos).
pub fn refrescar_modal(g: ModalEstado<'_>, m: &super::modal::Vista) {
    if m.visible {
        if !g.get_visible() || g.get_titulo() != m.titulo.as_str() {
            g.set_texto(m.texto.as_str().into()); // el texto escrito solo se pisa al abrirse un diálogo nuevo
        }
        g.set_tipo(match m.tipo { Tipo::Info => 0, Tipo::Aviso => 1, Tipo::Error => 2, Tipo::Pregunta => 3 });
        g.set_modo(match m.modo { Modo::Botones => 0, Modo::Texto => 1, Modo::Progreso => 2 });
        g.set_titulo(m.titulo.as_str().into());
        g.set_mensaje(m.mensaje.as_str().into());
        g.set_progreso(m.progreso);
        g.set_botones(ModelRc::new(VecModel::from(m.botones.iter().map(|b| BotonModal {
            texto: b.texto.as_str().into(),
            clase: match b.clase { Clase::Normal => ClaseBoton::Normal, Clase::Primario => ClaseBoton::Primario, Clase::Peligro => ClaseBoton::Peligro },
        }).collect::<Vec<_>>())));
    }
    g.set_visible(m.visible);
}

/// Copia el estado de los controladores a las propiedades de la ventana (hilo de la interfaz).
pub fn refrescar(ui: &Aplicacion, c: &Controladores) {
    refrescar_modal(ui.global::<ModalEstado>(), &c.modal.vista());

    let v = c.proyectos.vista();
    let g = ui.global::<ProyectosEstado>();
    g.set_filas(ModelRc::new(VecModel::from(v.filas.iter().map(|f| textos(f)).collect::<Vec<_>>())));
    g.set_anchos(ModelRc::new(VecModel::from(v.anchos)));
    g.set_seleccion(v.seleccion.map_or(-1, |i| i as i32));
    g.set_pie(v.pie.as_str().into());
    g.set_abrir_activo(v.abrir_activo);
    g.set_eliminar_activo(v.eliminar_activo);

    let v = c.ajustes.vista();
    let g = ui.global::<AjustesEstado>();
    g.set_modelos(ModelRc::new(VecModel::from(v.modelos.iter().map(|m| FilaModelo {
        nombre: m.nombre.as_str().into(), descripcion: m.descripcion.as_str().into(), tamano: m.tamano.as_str().into(), puesto: m.puesto,
    }).collect::<Vec<_>>())));
    g.set_texto_editor(v.texto_editor.into());
    g.set_ms_bajar(v.ms_bajar.into());
    g.set_ms_bajar_activo(v.ms_bajar_activo);
    g.set_ms_quitar_activo(v.ms_quitar_activo);
    g.set_ms_abrir_activo(v.ms_abrir_activo);
    g.set_texto_audiveris(v.texto_audiveris.into());
    g.set_av_bajar(v.av_bajar.into());
    g.set_av_bajar_activo(v.av_bajar_activo);
    g.set_av_quitar_activo(v.av_quitar_activo);
    g.set_diag_texto(v.diag_texto.into());
    g.set_diag_activo(v.diag_activo);
    g.set_contenido(v.contenido.into());
    g.set_raiz(v.raiz.into());
    g.set_version(v.version.into());
    g.set_licencias(super::ajustes::LICENCIAS.into());
    g.set_texto_actualizacion(v.texto_actualizacion.into());
    g.set_act_activo(v.act_activo);
    g.set_auto_actualizar(v.auto);
    g.set_solo_actualizar(v.solo);
    ui.set_version(v.version.into());
    refrescar_partituras(ui, c);
    refrescar_letras(ui, c);
    refrescar_lector(ui, c);
}

/// Conecta los callbacks de la ventana con los controladores y hace que cualquier cambio (desde cualquier hilo) repinte.
pub fn conectar(ui: &Aplicacion, c: &Controladores) {
    // Los avisos se agrupan: mientras hay un repintado pendiente, los demás no hacen nada (el progreso de una descarga avisa mil veces).
    let pendiente = Arc::new(AtomicBool::new(false));
    let (w, c2) = (ui.as_weak(), c.clone());
    c.aviso.conectar(move || {
        if pendiente.swap(true, Ordering::SeqCst) { return; }
        let (c3, p) = (c2.clone(), pendiente.clone());
        let _ = w.upgrade_in_event_loop(move |ui| { p.store(false, Ordering::SeqCst); refrescar(&ui, &c3); });
    });

    // Cerrar la ventana cancela todas las tareas (Python dejaba procesos hijo y el proceso vivo); el binario termina tras `run()`.
    ui.window().on_close_requested(|| { super::cierre::cerrar_motores(); slint::CloseRequestResponse::HideWindow });

    let (w, c2) = (ui.as_weak(), c.clone());
    ui.on_pestana_elegida(move |i| {
        if let Some(ui) = w.upgrade() { ui.set_pestana(i); }
        if i == 3 { c2.proyectos.recargar(); }
    });

    let g = ui.global::<ModalEstado>();
    let (w, m) = (ui.as_weak(), c.modal.clone());
    g.on_pulsado(move |i| {
        let texto = w.upgrade().map(|u| u.global::<ModalEstado>().get_texto().to_string()).unwrap_or_default();
        m.pulsar(i as usize, &texto);
    });

    let g = ui.global::<ProyectosEstado>();
    let p = c.proyectos.clone();
    g.on_elegir({ let p = p.clone(); move |i| p.elegir(i.max(0) as usize) });
    g.on_abrir({ let p = p.clone(); move || p.abrir() });
    g.on_ver_carpeta({ let p = p.clone(); move || p.ver_carpeta() });
    g.on_exportar({ let p = p.clone(); move || p.exportar() });
    g.on_actualizar({ let p = p.clone(); move || p.recargar() });
    g.on_eliminar(move || p.eliminar());

    let g = ui.global::<AjustesEstado>();
    let a = c.ajustes.clone();
    // los nombres de la rejilla: 0..4 = modelos Whisper, 5 = separador, 6 = GAME
    g.on_bajar_modelo({ let a = a.clone(); move |i| match i {
        5 => a.bajar_separador(),
        6 => a.bajar_canto(),
        i => if let Some(m) = crate::letras::MODELOS.get(i as usize) { a.bajar_modelo(m.nombre) },
    } });
    g.on_borrar_modelo({ let a = a.clone(); move |i| match i {
        5 => a.borrar_separador(),
        6 => a.borrar_canto(),
        i => if let Some(m) = crate::letras::MODELOS.get(i as usize) { a.borrar_modelo(m.nombre) },
    } });
    g.on_ms_bajar_pulsado({ let a = a.clone(); move || a.bajar_musescore() });
    g.on_ms_elegir({ let a = a.clone(); move || a.elegir_musescore() });
    g.on_ms_quitar({ let a = a.clone(); move || a.quitar_musescore() });
    g.on_ms_abrir({ let a = a.clone(); move || a.abrir_musescore() });
    g.on_av_bajar_pulsado({ let a = a.clone(); move || a.bajar_audiveris() });
    g.on_av_quitar({ let a = a.clone(); move || a.quitar_audiveris() });
    g.on_diagnosticar({ let a = a.clone(); move || a.diagnosticar() });
    g.on_abrir_logs({ let a = a.clone(); move || a.abrir_logs() });
    g.on_medir({ let a = a.clone(); move || a.medir() });
    g.on_vaciar({ let a = a.clone(); move || a.vaciar() });
    g.on_abrir_raiz({ let a = a.clone(); move || a.abrir_raiz() });
    g.on_desinstalar({ let a = a.clone(); move || a.desinstalar() });
    g.on_buscar_actualizacion({ let a = a.clone(); move || a.buscar_actualizacion(true) });
    g.on_auto_cambiado({ let a = a.clone(); move |si| a.guardar_opcion("actualizaciones", si) });
    g.on_solo_cambiado({ let a = a.clone(); move |si| a.guardar_opcion("actualizar_solo", si) });
    g.on_abrir_enlace(move |u| a.abrir_enlace(&u));

    conectar_partituras(ui, c);
    conectar_letras(ui, c);
    conectar_lector(ui, c);
    refrescar(ui, c);
}

/// Pestaña de la aplicación que atiende un proyecto de ese tipo (ventana._abrir_proyecto).
pub fn pestana_de(tipo: &str) -> i32 {
    if tipo == "letra" { 1 } else { 0 }
}


/// Copia la página Partituras (y el panel de captura) a `PartiturasEstado`.
pub fn refrescar_partituras(ui: &Aplicacion, c: &Controladores) {
    let (v, k) = (c.partituras.vista(), c.partituras.captura.vista());
    let g = ui.global::<PartiturasEstado>();
    g.set_nueva_activo(v.nueva_activo);
    g.set_abrir_activo(v.abrir_activo);
    g.set_guardar_texto(v.guardar_texto.as_str().into());
    g.set_guardar_activo(v.guardar_activo);
    g.set_deshacer_activo(v.deshacer_activo);
    g.set_rehacer_activo(v.rehacer_activo);
    g.set_reproducir_texto(v.reproducir_texto.as_str().into());
    g.set_reproducir_activo(v.reproducir_activo);
    g.set_mover_activo(v.mover_activo);
    g.set_tiempo(v.tiempo.as_str().into());
    g.set_posicion(v.posicion);
    g.set_oir(textos(&v.oir));
    g.set_oir_actual(v.oir_actual as i32);
    g.set_reconocer_activo(v.reconocer_activo);
    g.set_escribir_activo(v.escribir_activo);
    g.set_pdf_activo(v.pdf_activo);
    g.set_midi_activo(v.midi_activo);
    g.set_xml_activo(v.xml_activo);
    g.set_musescore_visible(v.musescore_visible);
    g.set_musescore_activo(v.musescore_activo);
    g.set_carpeta_activo(v.carpeta_activo);
    g.set_panel_izq(v.panel_izq);
    g.set_panel_der(v.panel_der);
    g.set_insertar(v.insertar);
    g.set_insertar_activo(v.insertar_activo);
    g.set_figuras(ModelRc::new(VecModel::from(v.figuras.to_vec())));
    g.set_figuras_activo(v.figuras_activo);
    g.set_puntillo(v.puntillo);
    g.set_puntillo_activo(v.puntillo_activo);
    g.set_elegida(v.elegida);
    g.set_anadir_activo(v.anadir_activo);
    if g.get_letra_nota() != v.letra_nota.as_str() { g.set_letra_nota(v.letra_nota.as_str().into()); }
    g.set_nombres(v.nombres);
    g.set_destino(v.destino.as_str().into());
    g.set_en_vivo(v.en_vivo);
    g.set_en_vivo_activo(v.en_vivo_activo);
    g.set_importar_activo(v.importar_activo);
    let (negrita, resto) = match v.toma.strip_prefix("<b>").and_then(|t| t.split_once("</b>")) { Some((n, r)) => (n, r), None => ("", v.toma.as_str()) };
    g.set_toma_negrita(negrita.into());
    g.set_toma(resto.into());
    g.set_tempo(v.tempo);
    g.set_tempo_activo(v.tempo_activo);
    g.set_pulso_texto(v.pulso_texto.as_str().into());
    g.set_oir_audio_activo(v.oir_audio_activo);
    g.set_con_letra(v.con_letra);
    g.set_con_letra_activo(v.con_letra_activo);
    g.set_modelos(textos(&v.modelos));
    g.set_modelo_actual(v.modelo_actual as i32);
    g.set_modelo_activo(v.modelo_activo);
    g.set_modelo_info(v.modelo_info.as_str().into());
    g.set_canto_texto(v.canto_texto.as_str().into());
    g.set_canto_boton_visible(v.canto_boton_visible);
    g.set_canto_boton(v.canto_boton.as_str().into());
    g.set_canto_activo(v.canto_activo);
    g.set_instrumental(v.instrumental);
    g.set_transcribir_activo(v.transcribir_activo);
    g.set_cancelar_activo(v.cancelar_activo);
    g.set_barra(v.barra);
    g.set_estado(v.estado.as_str().into());
    g.set_clase_estado(v.clase_estado);
    g.set_ias(v.ias.as_str().into());
    g.set_micros(textos(&k.micros));
    g.set_micro(k.micro as i32);
    g.set_micro_activo(k.micro_activo);
    g.set_actualizar_activo(k.actualizar_activo);
    g.set_probar_texto(k.probar_texto.as_str().into());
    g.set_probar_activo(k.probar_activo);
    g.set_sistema_visible(k.sistema_visible);
    g.set_sistema_activo(k.sistema_activo);
    g.set_nivel(k.nivel);
    g.set_nivel_clase(k.nivel_clase);
    g.set_reloj(k.reloj.as_str().into());
    g.set_captura_texto(k.texto.as_str().into());
    g.set_captura_clase(k.texto_clase);
    g.set_grabar_activo(k.grabar_activo);
    g.set_pausa_texto(k.pausa_texto.as_str().into());
    g.set_pausa_activo(k.pausa_activo);
    g.set_detener_activo(k.detener_activo);
    g.set_descartar_activo(k.descartar_activo);
    g.set_filas(ModelRc::new(VecModel::from(v.filas.iter().map(|f| textos(f)).collect::<Vec<_>>())));
    g.set_seleccion(v.sel);
    g.set_claves(textos(&v.claves));
    g.set_clave_actual(v.clave_actual as i32);
    g.set_tonalidades(textos(&v.tonalidades));
    g.set_tonalidad_actual(v.tonalidad_actual as i32);
    g.set_tempo_boton_activo(v.tempo_boton_activo);
    g.set_compases_activo(v.compases_activo);
    g.set_instrumentos_activo(v.instrumentos_activo);
    g.set_plegar(v.plegar);
    g.set_zoom(v.zoom.as_str().into());
    let (imagen, alto, desp) = c.partituras.imagen();
    g.set_hoja(imagen);
    g.set_alto_documento(alto);
    g.set_desplazamiento(desp);
}

fn conectar_partituras(ui: &Aplicacion, c: &Controladores) {
    let p = c.partituras.clone();
    let g = ui.global::<PartiturasEstado>();
    let (w, c2) = (ui.as_weak(), c.clone());
    g.on_zona(move |ancho, alto| {
        if let Some(ui) = w.upgrade() {
            c2.partituras.set_zona(ancho, alto, ui.window().scale_factor());
            refrescar_partituras(&ui, &c2);
        }
    });
    g.on_nueva({ let p = p.clone(); move || p.nueva() });
    g.on_abrir({ let p = p.clone(); move || p.abrir_existente() });
    g.on_guardar({ let p = p.clone(); move || p.regenerar() });
    g.on_deshacer({ let p = p.clone(); move || p.deshacer(false) });
    g.on_rehacer({ let p = p.clone(); move || p.deshacer(true) });
    g.on_reproducir({ let p = p.clone(); move || p.reproducir() });
    g.on_detener({ let p = p.clone(); move || p.detener() });
    g.on_atras({ let p = p.clone(); move || p.saltar_segundos(-5.0) });
    g.on_adelante({ let p = p.clone(); move || p.saltar_segundos(5.0) });
    g.on_saltar({ let p = p.clone(); move |r| p.saltar(r as f64) });
    g.on_fuente_elegida({ let p = p.clone(); move |i| p.elegir_fuente(i.max(0) as usize) });
    g.on_reconocer_letra({ let p = p.clone(); move || p.poner_letra() });
    g.on_escribir_letra({ let p = p.clone(); move || p.escribir_letra() });
    g.on_exportar_pdf({ let p = p.clone(); move || p.exportar_pdf() });
    g.on_exportar_midi({ let p = p.clone(); move || p.copiar("midi") });
    g.on_exportar_xml({ let p = p.clone(); move || p.copiar("musicxml") });
    g.on_abrir_musescore({ let p = p.clone(); move || p.abrir_musescore() });
    g.on_ver_carpeta({ let p = p.clone(); move || p.ver_carpeta() });
    g.on_panel_izq_cambiado({ let p = p.clone(); move |si| p.panel_izq(si) });
    g.on_panel_der_cambiado({ let p = p.clone(); move |si| p.panel_der(si) });
    g.on_modo_insertar({ let p = p.clone(); move || p.atajo("modo") });
    g.on_figura({ let p = p.clone(); move |i| p.figura(partituras::FIGURAS.get(i as usize).copied().unwrap_or("negra")) });
    g.on_alternar_puntillo({ let p = p.clone(); move || p.alternar_puntillo() });
    g.on_mover({ let p = p.clone(); move |s| p.mover(s as i64) });
    g.on_desplazar_nota({ let p = p.clone(); move |s| p.desplazar_nota(s as i64) });
    g.on_anadir({ let p = p.clone(); move || p.anadir() });
    g.on_borrar({ let p = p.clone(); move || p.borrar() });
    g.on_letra_editada({ let p = p.clone(); move |t| p.letra_editada(&t) });
    g.on_nombres_cambiado({ let p = p.clone(); move |si| p.poner_nombres(si) });
    g.on_nombre_cambiado({ let p = p.clone(); move |t| p.poner_nombre(&t) });
    g.on_elegir_destino({ let p = p.clone(); move || p.elegir_destino() });
    g.on_en_vivo_cambiado({ let p = p.clone(); move |si| p.poner_en_vivo(si) });
    g.on_importar({ let p = p.clone(); move || p.importar() });
    g.on_tempo_cambiado({ let p = p.clone(); move |v| p.poner_tempo(v) });
    g.on_marcar_pulso({ let p = p.clone(); move || p.marcar_pulso() });
    g.on_escuchar_audio({ let p = p.clone(); move || p.abrir_audio() });
    g.on_con_letra_cambiado({ let p = p.clone(); move |si| p.poner_con_letra(si) });
    g.on_modelo_elegido({ let p = p.clone(); move |i| p.elegir_modelo_letra(i.max(0) as usize) });
    g.on_canto_bajar({ let p = p.clone(); move || p.bajar_canto() });
    g.on_instrumental_cambiado({ let p = p.clone(); move |si| p.poner_instrumental(si) });
    g.on_transcribir({ let p = p.clone(); move || p.transcribir() });
    g.on_cancelar({ let p = p.clone(); move || p.cancelar() });
    let k = p.captura.clone();
    g.on_micro_elegido({ let k = k.clone(); move |i| k.elegir_micro(i.max(0) as usize) });
    g.on_micros_actualizar({ let k = k.clone(); move || k.cargar_micros() });
    g.on_probar({ let k = k.clone(); move || k.probar() });
    g.on_sistema({ let k = k.clone(); move || k.usar_sonido_del_equipo() });
    g.on_grabar({ let k = k.clone(); move || k.grabar() });
    g.on_pausar({ let k = k.clone(); move || k.pausar() });
    g.on_detener_grabacion({ let k = k.clone(); move || k.detener() });
    g.on_descartar(move || k.cancelar());
    g.on_fila_elegida({ let p = p.clone(); move |i| p.elegir(i as i64) });
    g.on_atajos({ let p = p.clone(); move || p.atajos() });
    g.on_clave_elegida({ let p = p.clone(); move |i| p.elegir_clave(i.max(0) as usize) });
    g.on_tonalidad_elegida({ let p = p.clone(); move |i| p.elegir_tonalidad(i.max(0) as usize) });
    g.on_editar_tempo({ let p = p.clone(); move || p.editar_tempo() });
    g.on_ajustar_compases({ let p = p.clone(); move || p.ajustar_compases() });
    g.on_anadir_instrumentos({ let p = p.clone(); move || p.anadir_instrumental() });
    g.on_plegar_cambiado({ let p = p.clone(); move |si| p.poner_plegar(si) });
    g.on_zoom_paso({ let p = p.clone(); move |d| p.zoom(d) });
    g.on_hoja_pulsar({ let p = p.clone(); move |x, y| p.pulsar_hoja(x, y) });
    g.on_hoja_mover({ let p = p.clone(); move |y| p.mover_hoja(y) });
    g.on_hoja_soltar({ let p = p.clone(); move || p.soltar_hoja() });
    g.on_hoja_desplazar({ let p = p.clone(); move |d| p.desplazar(d) });
    g.on_hoja_desplazar_a({ let p = p.clone(); move |d| p.desplazar_a(d) });
    g.on_tecla({ let p = p.clone(); move |t, ctrl, mayus| p.tecla(&t, ctrl, mayus) });
    // reloj de la reproducción (40 ms) y de la captura (60 ms ≈ cada vuelta y media); solo hacen algo si suena o se graba
    let timer = slint::Timer::default();
    let (p, k, w) = (c.partituras.clone(), c.partituras.captura.clone(), ui.as_weak());
    let (mut vueltas, mut libre) = (0u32, std::time::Instant::now());
    timer.start(slint::TimerMode::Repeated, std::time::Duration::from_millis(40), move || {
        // Pintar la hoja cuesta (≈24 ms aquí, el doble en un equipo modesto): tras cada repintado se deja libre la mitad
        // de lo que costó, para que la ventana y el sonido no se queden sin tiempo; en un equipo lento la hoja va a saltos.
        if std::time::Instant::now() >= libre && p.tic() && let Some(ui) = w.upgrade() {
            let inicio = std::time::Instant::now();
            let g = ui.global::<PartiturasEstado>();
            let (tiempo, posicion) = p.reloj_de_reproduccion();
            g.set_tiempo(tiempo.into());
            g.set_posicion(posicion);
            let (imagen, alto, desp) = p.imagen();
            g.set_hoja(imagen);
            g.set_alto_documento(alto);
            g.set_desplazamiento(desp);
            libre = inicio + inicio.elapsed() * 3 / 2;
        }
        vueltas += 1;
        if vueltas % 3 == 2 { k.tic(); }
    });
    std::mem::forget(timer); // vive tanto como la ventana (una por proceso)
}


/// Copia la página Letras (y su panel de captura) a `LetrasEstado`.
pub fn refrescar_letras(ui: &Aplicacion, c: &Controladores) {
    let (v, k) = (c.letras.vista(), c.letras.captura.vista());
    let g = ui.global::<LetrasEstado>();
    g.set_micros(textos(&k.micros));
    g.set_micro(k.micro as i32);
    g.set_micro_activo(k.micro_activo);
    g.set_actualizar_activo(k.actualizar_activo);
    g.set_probar_texto(k.probar_texto.as_str().into());
    g.set_probar_activo(k.probar_activo);
    g.set_sistema_visible(k.sistema_visible);
    g.set_sistema_activo(k.sistema_activo);
    g.set_nivel(k.nivel);
    g.set_nivel_clase(k.nivel_clase);
    g.set_reloj(k.reloj.as_str().into());
    g.set_captura_texto(k.texto.as_str().into());
    g.set_captura_clase(k.texto_clase);
    g.set_grabar_activo(k.grabar_activo);
    g.set_pausa_texto(k.pausa_texto.as_str().into());
    g.set_pausa_activo(k.pausa_activo);
    g.set_detener_activo(k.detener_activo);
    g.set_descartar_activo(k.descartar_activo);
    g.set_en_vivo(v.en_vivo);
    g.set_en_vivo_activo(v.en_vivo_activo);
    g.set_importar_activo(v.importar_activo);
    g.set_modelos(textos(&v.modelos));
    g.set_modelo_actual(v.modelo_actual as i32);
    g.set_modelo_activo(v.modelo_activo);
    g.set_modelo_info(v.modelo_info.as_str().into());
    g.set_descargar_activo(v.descargar_activo);
    g.set_idiomas(textos(&v.idiomas));
    g.set_idioma_actual(v.idioma_actual as i32);
    g.set_cantada(v.cantada);
    g.set_separar(v.separar);
    g.set_separar_activo(v.separar_activo);
    g.set_separador_visible(v.separador_visible);
    g.set_separador_activo(v.separador_activo);
    g.set_separador_texto(v.separador_texto.as_str().into());
    g.set_consejo(v.consejo.as_str().into());
    g.set_toma_negrita(v.toma_negrita.as_str().into());
    g.set_toma(v.toma.as_str().into());
    g.set_transcribir_activo(v.transcribir_activo);
    g.set_cancelar_activo(v.cancelar_activo);
    g.set_oir_activo(v.oir_activo);
    g.set_barra(v.barra);
    g.set_estado(v.estado.as_str().into());
    g.set_clase_estado(v.clase_estado);
    g.set_marcas(v.marcas);
    if g.get_texto() != v.texto.as_str() { g.set_texto(v.texto.as_str().into()); } // no se pisa lo que el usuario está escribiendo
    g.set_poner_n(v.poner_n);
    g.set_solo_lectura(v.solo_lectura);
    g.set_nota(v.nota.as_str().into());
    g.set_copiar_activo(v.copiar_activo);
    g.set_exportar_activo(v.exportar_activo);
    g.set_guardar_activo(v.guardar_activo);
    g.set_seleccion_inicio(v.seleccion.0);
    g.set_seleccion_fin(v.seleccion.1);
    g.set_seleccion_n(v.seleccion_n);
}

fn conectar_letras(ui: &Aplicacion, c: &Controladores) {
    let l = c.letras.clone();
    let g = ui.global::<LetrasEstado>();
    g.on_nombre_cambiado({ let l = l.clone(); move |t| l.poner_nombre(&t) });
    g.on_importar({ let l = l.clone(); move || l.importar() });
    g.on_en_vivo_cambiado({ let l = l.clone(); move |si| l.poner_en_vivo(si) });
    g.on_modelo_elegido({ let l = l.clone(); move |i| l.elegir_modelo(i.max(0) as usize) });
    g.on_descargar({ let l = l.clone(); move || l.descargar() });
    g.on_idioma_elegido({ let l = l.clone(); move |i| l.elegir_idioma(i.max(0) as usize) });
    g.on_cantada_cambiado({ let l = l.clone(); move |si| l.poner_cantada(si) });
    g.on_separar_cambiado({ let l = l.clone(); move |si| l.poner_separar(si) });
    g.on_descargar_separador({ let l = l.clone(); move || l.descargar_separador() });
    g.on_transcribir({ let l = l.clone(); move || l.transcribir() });
    g.on_cancelar({ let l = l.clone(); move || l.cancelar() });
    g.on_escuchar({ let l = l.clone(); move || l.abrir_audio() });
    g.on_marcas_cambiado({ let l = l.clone(); move |si| l.cambiar_marcas(si) });
    g.on_buscar_siguiente({ let l = l.clone(); move |t| l.buscar(&t) });
    g.on_texto_editado({ let l = l.clone(); move |t| l.texto_editado(&t) });
    g.on_abrir_texto({ let l = l.clone(); move || l.abrir_texto() });
    g.on_exportar({ let l = l.clone(); move || l.exportar() });
    g.on_guardar({ let l = l.clone(); move || l.guardar() });
    let k = l.captura.clone();
    g.on_micro_elegido({ let k = k.clone(); move |i| k.elegir_micro(i.max(0) as usize) });
    g.on_micros_actualizar({ let k = k.clone(); move || k.cargar_micros() });
    g.on_probar({ let k = k.clone(); move || k.probar() });
    g.on_sistema({ let k = k.clone(); move || k.usar_sonido_del_equipo() });
    g.on_grabar({ let k = k.clone(); move || k.grabar() });
    g.on_pausar({ let k = k.clone(); move || k.pausar() });
    g.on_detener_grabacion({ let k = k.clone(); move || k.detener() });
    g.on_descartar({ let k = k.clone(); move || k.cancelar() });
    // nivel y reloj de la captura (60 ms); solo hacen algo si se prueba o se graba
    let timer = slint::Timer::default();
    timer.start(slint::TimerMode::Repeated, std::time::Duration::from_millis(60), move || k.tic());
    std::mem::forget(timer); // vive tanto como la ventana (una por proceso)
}

/// Copia la página Lector a `LectorEstado`.
pub fn refrescar_lector(ui: &Aplicacion, c: &Controladores) {
    let v = c.lector.vista();
    let g = ui.global::<LectorEstado>();
    g.set_abrir_activo(v.abrir_activo);
    g.set_archivo(v.archivo.as_str().into());
    g.set_archivo_abierto(v.archivo_abierto);
    g.set_instrumentos(textos(&v.instrumentos));
    g.set_instrumento_actual(v.instrumento_actual as i32);
    g.set_instrumento_activo(v.instrumento_activo);
    g.set_tocar_activo(v.tocar_activo);
    g.set_parar_activo(v.parar_activo);
    g.set_guardar_activo(v.guardar_activo);
    g.set_ocupada(v.ocupada);
    g.set_estado(v.estado.as_str().into());
    g.set_clase_estado(v.clase_estado);
    g.set_ms_negrita(v.ms_negrita.as_str().into());
    g.set_ms_texto(v.ms_texto.as_str().into());
    g.set_ms_bajar_visible(v.ms_bajar_visible);
    g.set_ms_bajar(v.ms_bajar.as_str().into());
    g.set_av_negrita(v.av_negrita.as_str().into());
    g.set_av_texto(v.av_texto.as_str().into());
    g.set_av_bajar_visible(v.av_bajar_visible);
    g.set_av_bajar(v.av_bajar.as_str().into());
    g.set_licencias(v.licencias.as_str().into());
}

fn conectar_lector(ui: &Aplicacion, c: &Controladores) {
    let k = c.lector.clone();
    let g = ui.global::<LectorEstado>();
    g.on_abrir({ let k = k.clone(); move || k.abrir() });
    g.on_instrumento_elegido({ let k = k.clone(); move |i| k.elegir_instrumento(i.max(0) as usize) });
    g.on_tocar({ let k = k.clone(); move || k.tocar() });
    g.on_parar({ let k = k.clone(); move || k.parar() });
    g.on_guardar({ let k = k.clone(); move || k.guardar() });
    g.on_cancelar({ let k = k.clone(); move || k.cancelar() });
    g.on_ms_bajar_pulsado({ let k = k.clone(); move || k.bajar_musescore() });
    g.on_av_bajar_pulsado(move || k.bajar_audiveris());
}
