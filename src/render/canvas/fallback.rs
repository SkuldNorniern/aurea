//! Why a canvas that wanted the GPU draws on the CPU, and the `AUREA_RENDERER` override.

use std::env;
use std::sync::OnceLock;

/// Why a canvas that wanted the GPU draws on the CPU, from [`Canvas::gpu_fallback`](super::Canvas::gpu_fallback).
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub enum GpuFallback {
    /// No device opened: no adapter, or ZenGPU refused to open one. Holds ZenGPU's message.
    NoDevice(String),
    /// The device is open, but the window's surface or swap chain could not be made.
    Surface(String),
    /// The device was lost and could not be opened again.
    Lost,
    /// `AUREA_RENDERER=cpu` asked for the CPU, so no device was opened.
    Disabled,
}

/// What `AUREA_RENDERER` asks of [`Canvas::new_preferring_gpu`](super::Canvas::new_preferring_gpu).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum RendererChoice {
    Auto,
    Cpu,
    Gpu,
}

/// The choice a value of `AUREA_RENDERER` names, `None` when it names none.
pub(super) fn parse_choice(value: &str) -> Option<RendererChoice> {
    let value = value.trim();
    if value.is_empty() {
        Some(RendererChoice::Auto)
    } else if value.eq_ignore_ascii_case("cpu") {
        Some(RendererChoice::Cpu)
    } else if value.eq_ignore_ascii_case("gpu") {
        Some(RendererChoice::Gpu)
    } else {
        None
    }
}

/// `AUREA_RENDERER`, read on the first ask.
pub(super) fn renderer_choice() -> RendererChoice {
    static CHOICE: OnceLock<RendererChoice> = OnceLock::new();
    *CHOICE.get_or_init(|| {
        let Ok(value) = env::var("AUREA_RENDERER") else {
            return RendererChoice::Auto;
        };
        parse_choice(&value).unwrap_or_else(|| {
            log::warn!("AUREA_RENDERER={value:?} is not `cpu` or `gpu`, choosing as usual");
            RendererChoice::Auto
        })
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn choice_names_cpu_or_gpu_in_any_case() {
        assert_eq!(parse_choice("cpu"), Some(RendererChoice::Cpu));
        assert_eq!(parse_choice("CPU"), Some(RendererChoice::Cpu));
        assert_eq!(parse_choice("gpu"), Some(RendererChoice::Gpu));
        assert_eq!(parse_choice(""), Some(RendererChoice::Auto));
        assert_eq!(parse_choice("junk"), None);
    }
}
