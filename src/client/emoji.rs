//! Color emoji. fontdue only rasterizes outlines and Apple Color Emoji is made of
//! bitmaps, so CoreText draws those glyphs into an RGBA buffer instead.

#[cfg(target_os = "macos")]
mod imp {
    use std::ffi::c_void;
    type Ref = *const c_void;

    #[repr(C)]
    #[derive(Clone, Copy, Default)]
    struct CGPoint {
        x: f64,
        y: f64,
    }
    #[repr(C)]
    #[derive(Clone, Copy, Default)]
    struct CGSize {
        w: f64,
        h: f64,
    }
    #[repr(C)]
    #[derive(Clone, Copy, Default)]
    struct CGRect {
        origin: CGPoint,
        size: CGSize,
    }

    #[link(name = "CoreText", kind = "framework")]
    unsafe extern "C" {
        fn CTFontCreateWithName(name: Ref, size: f64, matrix: *const c_void) -> Ref;
        fn CTFontGetGlyphsForCharacters(font: Ref, chars: *const u16, glyphs: *mut u16, count: isize) -> bool;
        fn CTFontGetBoundingRectsForGlyphs(font: Ref, orientation: u32, glyphs: *const u16, rects: *mut CGRect, count: isize) -> CGRect;
        fn CTFontDrawGlyphs(font: Ref, glyphs: *const u16, positions: *const CGPoint, count: usize, ctx: Ref);
    }
    #[link(name = "CoreGraphics", kind = "framework")]
    unsafe extern "C" {
        fn CGColorSpaceCreateDeviceRGB() -> Ref;
        fn CGColorSpaceRelease(cs: Ref);
        fn CGBitmapContextCreate(data: *mut c_void, w: usize, h: usize, bpc: usize, bpr: usize, cs: Ref, info: u32) -> Ref;
        fn CGContextRelease(ctx: Ref);
        fn CGContextTranslateCTM(ctx: Ref, tx: f64, ty: f64);
        fn CGContextScaleCTM(ctx: Ref, sx: f64, sy: f64);
    }
    #[link(name = "CoreFoundation", kind = "framework")]
    unsafe extern "C" {
        fn CFStringCreateWithBytes(alloc: Ref, bytes: *const u8, len: isize, encoding: u32, external: u8) -> Ref;
        fn CFRelease(r: Ref);
    }

    const K_CG_IMAGE_ALPHA_PREMULTIPLIED_LAST: u32 = 1;

    pub struct EmojiFont {
        font: Ref,
    }

    // The CTFont is immutable and only used from the render thread.
    unsafe impl Send for EmojiFont {}

    impl Drop for EmojiFont {
        fn drop(&mut self) {
            unsafe { CFRelease(self.font) }
        }
    }

    impl EmojiFont {
        pub fn new(px: f32) -> Option<EmojiFont> {
            let name = "AppleColorEmoji";
            unsafe {
                let s = CFStringCreateWithBytes(std::ptr::null(), name.as_ptr(), name.len() as isize, 0x0800_0100, 0);
                let font = CTFontCreateWithName(s, px as f64, std::ptr::null());
                CFRelease(s);
                (!font.is_null()).then_some(EmojiFont { font })
            }
        }

        fn glyph(&self, ch: char) -> Option<u16> {
            let mut units = [0u16; 2];
            let units = ch.encode_utf16(&mut units);
            let mut glyphs = [0u16; 2];
            let ok = unsafe {
                CTFontGetGlyphsForCharacters(self.font, units.as_ptr(), glyphs.as_mut_ptr(), units.len() as isize)
            };
            (ok && glyphs[0] != 0).then_some(glyphs[0])
        }

        pub fn has(&self, ch: char) -> bool {
            self.glyph(ch).is_some()
        }

        /// Straight-alpha RGBA bitmap of `ch`, centered and scaled to fit a `w`x`h` box.
        pub fn rasterize(&self, ch: char, w: u32, h: u32) -> Option<Vec<u8>> {
            let g = self.glyph(ch)?;
            if w == 0 || h == 0 {
                return None;
            }
            unsafe {
                let mut bb = CGRect::default();
                CTFontGetBoundingRectsForGlyphs(self.font, 0, &g, &mut bb, 1);
                if bb.size.w <= 0.0 || bb.size.h <= 0.0 {
                    return None;
                }
                let k = (w as f64 / bb.size.w).min(h as f64 / bb.size.h).min(1.0) * 0.95;
                let dx = (w as f64 - bb.size.w * k) / 2.0 - bb.origin.x * k;
                let dy = (h as f64 - bb.size.h * k) / 2.0 - bb.origin.y * k;
                let mut buf = vec![0u8; (w * h * 4) as usize];
                let cs = CGColorSpaceCreateDeviceRGB();
                let ctx = CGBitmapContextCreate(
                    buf.as_mut_ptr() as *mut c_void,
                    w as usize,
                    h as usize,
                    8,
                    w as usize * 4,
                    cs,
                    K_CG_IMAGE_ALPHA_PREMULTIPLIED_LAST,
                );
                CGColorSpaceRelease(cs);
                if ctx.is_null() {
                    return None;
                }
                CGContextTranslateCTM(ctx, dx, dy);
                CGContextScaleCTM(ctx, k, k);
                CTFontDrawGlyphs(self.font, &g, &CGPoint::default(), 1, ctx);
                CGContextRelease(ctx);
                // The shader blends straight alpha.
                for p in buf.chunks_exact_mut(4) {
                    let a = p[3] as u32;
                    if a != 0 && a != 255 {
                        for c in &mut p[..3] {
                            *c = ((*c as u32 * 255 + a / 2) / a).min(255) as u8;
                        }
                    }
                }
                Some(buf)
            }
        }
    }
}

#[cfg(not(target_os = "macos"))]
mod imp {
    pub struct EmojiFont;
    impl EmojiFont {
        pub fn new(_px: f32) -> Option<EmojiFont> {
            None
        }
        pub fn has(&self, _ch: char) -> bool {
            false
        }
        pub fn rasterize(&self, _ch: char, _w: u32, _h: u32) -> Option<Vec<u8>> {
            None
        }
    }
}

pub use imp::EmojiFont;

#[cfg(all(test, target_os = "macos"))]
mod tests {
    #[test]
    fn rasterizes_color_emoji() {
        let Some(f) = super::EmojiFont::new(28.0) else { return };
        assert!(f.has('😀'));
        let bm = f.rasterize('😀', 34, 34).expect("bitmap");
        // Some pixel should be opaque and not gray (a yellow face).
        assert!(bm.chunks_exact(4).any(|p| p[3] == 255 && p[0] > 150 && p[2] < 100));
    }
}
