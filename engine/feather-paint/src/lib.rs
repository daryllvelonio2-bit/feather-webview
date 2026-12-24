//! `feather-paint` — paint list, software rasterizer and the `Surface`
//! trait (COMPONENTS.md §feather-paint, ARCHITECTURE.md §6).
//!
//! The rasterizer never knows which host it paints into: desktop presents
//! via `softbuffer`, mobile hosts (ADR-006) plug into the same trait.
//! Foundation stub (W-0011): paint ops land with feature A8 (P0).

#![forbid(unsafe_code)]
#![cfg_attr(test, allow(clippy::unwrap_used, clippy::expect_used, clippy::panic))]

/// Errors returned by presenting to a surface.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    /// The host surface rejected the frame (e.g. surface lost).
    #[error("surface error: {0}")]
    Present(String),
}

/// Host-provided pixel surface the engine rasterizes into (ARCHITECTURE §6).
///
/// `present` receives tightly packed `u32` RGBA pixels, row-major.
/// Bedrock contract for desktop `softbuffer` and mobile host surfaces —
/// exact signatures are frozen with the A8/M1 implementations.
pub trait Surface {
    /// Present `width`×`height` u32 RGBA pixels.
    ///
    /// # Errors
    ///
    /// Returns [`Error::Present`] if the host surface is unavailable.
    fn present(&mut self, pixels: &[u32], width: u32, height: u32) -> Result<(), Error>;
    /// Notify the surface that its size changed.
    fn resize(&mut self, width: u32, height: u32);
}

/// In-memory surface used by headless rendering/tests (no window).
#[derive(Debug, Default)]
pub struct MemorySurface {
    width: u32,
    height: u32,
    pixels: Vec<u32>,
}

impl MemorySurface {
    /// Create an empty memory surface.
    pub fn new() -> Self {
        Self::default()
    }

    /// Currently stored pixels (row-major u32 RGBA).
    pub fn pixels(&self) -> &[u32] {
        &self.pixels
    }

    /// Current surface size `(width, height)`.
    pub fn size(&self) -> (u32, u32) {
        (self.width, self.height)
    }
}

impl Surface for MemorySurface {
    fn present(&mut self, pixels: &[u32], width: u32, height: u32) -> Result<(), Error> {
        self.width = width;
        self.height = height;
        self.pixels.clear();
        self.pixels.extend_from_slice(pixels);
        Ok(())
    }

    fn resize(&mut self, width: u32, height: u32) {
        self.width = width;
        self.height = height;
        self.pixels = vec![0; (width as usize).saturating_mul(height as usize)];
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn memory_surface_round_trips_present_and_resize() {
        let mut surface = MemorySurface::new();
        surface.resize(2, 2);
        surface.present(&[1, 2, 3, 4], 2, 2).expect("present");
        assert_eq!(surface.size(), (2, 2));
        assert_eq!(surface.pixels(), &[1, 2, 3, 4]);
    }
}
