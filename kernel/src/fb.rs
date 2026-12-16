//! Linear framebuffer backend.
//!
//! Deliberately thin: the compositor and rasteriser will be built on top of
//! this in later milestones, so the only job here is to own the scanout memory
//! safely and offer correct primitive writes (including format-independent
//! colour packing and a simple area-averaged circle for the boot splash).

use aum_bootinfo::{FramebufferInfo, PixelFormat};

/// Packed 8-bit-per-channel colour, independent of the framebuffer layout.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Rgb {
    pub r: u8,
    pub g: u8,
    pub b: u8,
}

impl Rgb {
    pub const fn new(r: u8, g: u8, b: u8) -> Self {
        Self { r, g, b }
    }

    /// Blend `self` over `other` with 8-bit alpha (0 = all `other`).
    pub const fn blend_over(self, other: Rgb, alpha: u8) -> Rgb {
        Rgb {
            r: channel_mix(self.r, other.r, alpha),
            g: channel_mix(self.g, other.g, alpha),
            b: channel_mix(self.b, other.b, alpha),
        }
    }
}

/// A mapped, writable framebuffer.
pub struct Framebuffer {
    base: *mut u32,
    pub width: u32,
    pub height: u32,
    pub stride: u32,
    shift_r: u32,
    shift_g: u32,
    shift_b: u32,
}

impl Framebuffer {
    /// Build a framebuffer view over the loader-provided descriptor.
    ///
    /// # Safety
    /// `info` must describe memory that is mapped, writable and owned by the
    /// display controller for the lifetime of this value.
    pub unsafe fn new(info: &FramebufferInfo) -> Option<Self> {
        if !info.is_valid() {
            return None;
        }
        // `is_valid` guarantees the span is computable and bounded; recompute it
        // so the pixel writers can rely on `stride >= width` and a real buffer.
        info.byte_span()?;
        let shift_r = mask_shift(info.red_mask, 0x00FF_0000);
        let shift_g = mask_shift(info.green_mask, 0x0000_FF00);
        let shift_b = mask_shift(info.blue_mask, 0x0000_00FF);
        Some(Self {
            base: info.address as *mut u32,
            width: info.width,
            height: info.height,
            stride: info.stride,
            shift_r,
            shift_g,
            shift_b,
        })
    }

    /// Pack a colour into the framebuffer's native word layout.
    #[inline]
    pub fn pack(&self, color: Rgb) -> u32 {
        ((color.r as u32) << self.shift_r)
            | ((color.g as u32) << self.shift_g)
            | ((color.b as u32) << self.shift_b)
    }

    /// Unpack a native word back to an `Rgb` colour (used by tests/blending).
    #[inline]
    pub fn unpack(&self, word: u32) -> Rgb {
        Rgb {
            r: ((word >> self.shift_r) & 0xFF) as u8,
            g: ((word >> self.shift_g) & 0xFF) as u8,
            b: ((word >> self.shift_b) & 0xFF) as u8,
        }
    }

    /// Write one pixel (bounds checked).
    #[inline]
    pub fn put(&mut self, x: u32, y: u32, color: Rgb) {
        if x >= self.width || y >= self.height {
            return;
        }
        let packed = self.pack(color);
        // SAFETY: bounds checked against width/height; `stride * height` words
        // were declared writable by the firmware descriptor.
        unsafe {
            // usize arithmetic: `y * stride + x` in u32 would wrap for very wide
            // modes, turning a bounds-checked write into an OOB one.
            let offset = y as usize * self.stride as usize + x as usize;
            core::ptr::write_volatile(self.base.add(offset), packed);
        }
    }

    /// Alpha-blend one pixel over the current contents.
    #[inline]
    pub fn blend(&mut self, x: u32, y: u32, color: Rgb, alpha: u8) {
        if x >= self.width || y >= self.height || alpha == 0 {
            return;
        }
        let existing = self.unpack(self.read(x, y));
        self.put(x, y, color.blend_over(existing, alpha));
    }

    /// Read one pixel.
    #[inline]
    pub fn read(&self, x: u32, y: u32) -> u32 {
        if x >= self.width || y >= self.height {
            return 0;
        }
        // SAFETY: bounds checked; read-only volatile access to scanout memory.
        unsafe {
            core::ptr::read_volatile(self.base.add(y as usize * self.stride as usize + x as usize))
        }
    }

    /// Fill a rectangle with a solid colour.
    pub fn fill_rect(&mut self, x: u32, y: u32, w: u32, h: u32, color: Rgb) {
        let packed = self.pack(color);
        let x_end = (x + w).min(self.width);
        let y_end = (y + h).min(self.height);
        let mut yy = y;
        while yy < y_end {
            let row = yy as usize * self.stride as usize;
            let mut xx = x;
            while xx < x_end {
                // SAFETY: xx < width and yy < height guaranteed by the clamps.
                unsafe { core::ptr::write_volatile(self.base.add(row + xx as usize), packed) };
                xx += 1;
            }
            yy += 1;
        }
    }

    /// Vertical linear gradient between two colours.
    pub fn gradient_v(&mut self, top: Rgb, bottom: Rgb) {
        for y in 0..self.height {
            let t = if self.height > 1 { (y * 255) / (self.height - 1) } else { 0 } as u8;
            let row_color = top.blend_over(bottom, 255 - t as u8);
            self.fill_rect(0, y, self.width, 1, row_color);
        }
    }

    /// Anti-aliased filled disc (coverage from the distance field). Used by the
    /// boot mark; the full rasteriser arrives with the rendering engine.
    pub fn disc(&mut self, cx: i32, cy: i32, radius: i32, color: Rgb, alpha: u8) {
        self.ring(cx, cy, radius, 0, color, alpha);
    }

    /// Anti-aliased annulus with inner radius `inner`, outer radius `outer` and
    /// a global opacity multiplier.
    pub fn ring(&mut self, cx: i32, cy: i32, outer: i32, inner: i32, color: Rgb, alpha: u8) {
        if outer <= 0 {
            return;
        }
        let x0 = (cx - outer - 2).max(0) as u32;
        let y0 = (cy - outer - 2).max(0) as u32;
        let x1 = ((cx + outer + 2) as u32).min(self.width);
        let y1 = ((cy + outer + 2) as u32).min(self.height);
        let r_out = (outer * 256) as i64;
        let r_in = (inner * 256) as i64;
        for y in y0..y1 {
            let dy = ((y as i32 - cy) * 256) as i64;
            for x in x0..x1 {
                let dx = ((x as i32 - cx) * 256) as i64;
                // `dx`/`dy` are in 1/256 px units, so the square root is too.
                let dist = isqrt_u64((dx * dx + dy * dy) as u64) as i64;
                let outer_cov = coverage(r_out, dist);
                let inner_cov = coverage(r_in, dist);
                let cov = outer_cov.saturating_sub(inner_cov);
                if cov > 0 {
                    let effective = ((cov as u32 * alpha as u32) / 255) as u8;
                    self.blend(x, y, color, effective);
                }
            }
        }
    }
}

/// Anti-aliasing coverage for a circular edge at distance `d` (1/256 px units).
/// Returns 0..=255 coverage inside the circle of radius `r`.
#[inline]
fn coverage(r: i64, d: i64) -> i32 {
    // 1 px transition band centred on the ideal radius.
    let edge = 128; // half of 256 = 0.5 px
    let delta = r - d; // >0 means inside
    if delta >= edge {
        255
    } else if delta <= -edge {
        0
    } else {
        let t = (delta + edge) * 255 / (edge * 2);
        t.clamp(0, 255) as i32
    }
}

/// Integer square root (Newton's method), exact for u64 inputs.
fn isqrt_u64(value: u64) -> u64 {
    if value < 2 {
        return value;
    }
    let mut x = value;
    let mut y = (x + 1) / 2;
    while y < x {
        x = y;
        y = (x + value / x) / 2;
    }
    x
}

/// Integer alpha mix of one colour channel (const-evaluable).
pub const fn channel_mix(src: u8, dst: u8, alpha: u8) -> u8 {
    let a = alpha as u32;
    let inv = 255 - a;
    (((src as u32 * a) + (dst as u32 * inv)) / 255) as u8
}

/// Bit offset of an 8-bit channel inside a pixel word.
fn mask_shift(mask: u32, fallback: u32) -> u32 {
    let mask = if mask == 0 { fallback } else { mask };
    mask.trailing_zeros()
}

/// Validate that a `FramebufferInfo` describes a layout this backend supports.
pub fn describe(info: &FramebufferInfo) -> &'static str {
    match info.format {
        f if f == PixelFormat::Rgb as u32 => "RGB",
        f if f == PixelFormat::Bgr as u32 => "BGR",
        _ => "unknown",
    }
}
