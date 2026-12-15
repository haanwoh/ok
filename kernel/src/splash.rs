//! AUM OS boot mark and first frame.
//!
//! This is the visual seed of the AUM design language: a near-black ink field,
//! a single electric-cyan aperture ring and one warm amber "bindu" accent. The
//! mark is drawn procedurally (no assets) so it stays sharp at any resolution
//! and exercises the anti-aliased circle rasteriser that the compositor uses.

use crate::fb::Framebuffer;

/// Design tokens (v0). Later shared with the compositor and applications.
pub mod tokens {
    use crate::fb::Rgb;

    /// Deepest background: the "ink" of AUM OS.
    pub const INK: Rgb = Rgb::new(0x07, 0x0B, 0x10);
    /// Slightly lifted background used for gradients and surfaces.
    pub const INK_RAISED: Rgb = Rgb::new(0x0E, 0x16, 0x20);
    /// Primary accent: electric cyan of the AUM aperture.
    pub const ACCENT: Rgb = Rgb::new(0x4C, 0xD6, 0xFF);
    /// Secondary accent: warm amber "bindu".
    pub const ACCENT_WARM: Rgb = Rgb::new(0xFF, 0xB3, 0x5C);
    /// Primary text colour on ink surfaces.
    pub const TEXT: Rgb = Rgb::new(0xE8, 0xEF, 0xF5);
}

/// Paint the boot frame: background, mark, and the initial progress hairline.
pub fn paint(fb: &mut Framebuffer, progress: u32) {
    fb.gradient_v(tokens::INK, tokens::INK_RAISED);

    let cx = (fb.width / 2) as i32;
    let cy = (fb.height / 2) as i32 - (fb.height as i32 / 12);
    let radius = (fb.height.min(fb.width) / 6).max(48) as i32;

    // Soft halo: concentric translucent rings approximate a one-pass glow.
    let mut halo = radius + (radius * 3) / 4;
    while halo > radius {
        fb.ring(cx, cy, halo, halo - (radius / 6).max(2), tokens::ACCENT, 12);
        halo -= (radius / 8).max(3);
    }

    // Aperture ring + inner glow.
    fb.ring(cx, cy, radius, radius - (radius / 8).max(2), tokens::ACCENT, 255);
    fb.disc(cx, cy, (radius * 3) / 5, tokens::ACCENT, 22);

    // Bindu: the amber point at the upper right of the aperture.
    let bx = cx + (radius as f32 * 0.72) as i32;
    let by = cy - (radius as f32 * 0.72) as i32;
    fb.disc(bx, by, (radius / 5).max(3), tokens::ACCENT_WARM, 255);

    // Progress hairline: width proportional to (approximate) boot progress.
    let track_h = 2u32.max(fb.height / 640);
    let track_y = fb.height - fb.height / 6;
    let track_w = fb.width / 3;
    let track_x = (fb.width - track_w) / 2;
    fb.fill_rect(track_x, track_y, track_w, track_h, tokens::TEXT.blend_over(tokens::INK_RAISED, 20));
    let filled = (track_w as u64 * progress.min(100) as u64 / 100) as u32;
    fb.fill_rect(track_x, track_y, filled, track_h, tokens::ACCENT);
}
