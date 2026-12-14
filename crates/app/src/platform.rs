//! Diferenças entre sistemas.

/// No Wayland o compositor não deixa o app esconder a própria janela;
/// nesse caso "fechar" minimiza em vez de esconder na bandeja.
pub fn can_hide_window() -> bool {
    if cfg!(target_os = "linux") {
        std::env::var_os("WAYLAND_DISPLAY").is_none()
    } else {
        true
    }
}
