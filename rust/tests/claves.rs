//! Sin voz: un pentagrama, o dos (Sol y Fa) cuando las notas son de piano (no caben en una clave).
use partitura_libre::{midi, partituras as p};

#[test]
fn dos_claves_solo_si_las_notas_no_caben_en_una() {
    let mid = std::fs::read(std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/datos/minueto-bach.mid")).unwrap();
    let (n, ..) = midi::importar(&mid).unwrap();
    assert!(p::necesita_dos_claves(&n), "el minueto a dos manos va en Sol y Fa");
    let derecha: Vec<_> = n.iter().copied().filter(|x| x[2] >= 60.0).collect();
    let izquierda: Vec<_> = n.iter().copied().filter(|x| x[2] < 60.0).collect();
    assert!(!p::necesita_dos_claves(&derecha), "una melodía aguda cabe en Sol");
    assert!(!p::necesita_dos_claves(&izquierda), "una línea grave cabe en Fa");
    assert!(!p::necesita_dos_claves(&[]));
}
