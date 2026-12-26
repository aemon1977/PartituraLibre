//! Si suena algo además de la voz (segundo pentagrama) o la voz está sola.
use partitura_libre::notas::resto_sin_voz;

#[test]
fn resto_sin_voz_distingue_voz_sola_de_voz_con_instrumento() {
    let voz: Vec<f32> = (0..22050).map(|i| (i as f32 * 0.05).sin() * 0.5).collect();
    let guitarra: Vec<f32> = (0..22050).map(|i| (i as f32 * 0.013).sin() * 0.4).collect();
    let casi_sola: Vec<f32> = voz.iter().map(|v| v * 1.02).collect(); // lo que deja una separación buena
    assert!(resto_sin_voz(&casi_sola, &voz).is_none(), "voz sola: un pentagrama");
    let mezcla: Vec<f32> = voz.iter().zip(&guitarra).map(|(a, b)| a + b).collect();
    let resto = resto_sin_voz(&mezcla, &voz).expect("voz y guitarra: hay acompañamiento");
    assert!(resto.iter().zip(&guitarra).all(|(a, b)| (a - b).abs() < 1e-5));
    assert!(resto_sin_voz(&mezcla, &[]).is_none());
}
