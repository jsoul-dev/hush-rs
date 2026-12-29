use std::ptr;
use windows::Win32::Graphics::Gdi::{
    BI_RGB, BITMAPINFO, BITMAPINFOHEADER, CreateBitmap, CreateDIBSection, DIB_RGB_COLORS,
    DeleteObject, HDC,
};
use windows::Win32::UI::WindowsAndMessaging::{CreateIconIndirect, DestroyIcon, HICON, ICONINFO};

use crate::audio::MicState;

struct OwnedIcon(HICON);

impl Drop for OwnedIcon {
    fn drop(&mut self) {
        unsafe {
            let _ = DestroyIcon(self.0);
        }
    }
}

pub struct TrayIcons {
    live: OwnedIcon,
    muted: OwnedIcon,
    no_device: OwnedIcon,
}

impl TrayIcons {
    pub fn create() -> windows::core::Result<Self> {
        Ok(Self {
            live: OwnedIcon(create_mic_icon(MicState::Live)?),
            muted: OwnedIcon(create_mic_icon(MicState::Muted)?),
            no_device: OwnedIcon(create_mic_icon(MicState::NoDevice)?),
        })
    }

    #[must_use]
    pub fn for_state(&self, state: MicState) -> HICON {
        match state {
            MicState::Live => self.live.0,
            MicState::Muted => self.muted.0,
            MicState::NoDevice => self.no_device.0,
        }
    }
}

const ICON_SIZE: usize = 32;

/// Renders a crisp, anti-aliased 32x32 ARGB microphone icon directly into memory.
fn create_mic_icon(state: MicState) -> windows::core::Result<HICON> {
    let pixels = render_mic_pixels(state);

    let bmi = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: ICON_SIZE as i32,
            biHeight: -(ICON_SIZE as i32), // top-down DIB
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB.0,
            ..Default::default()
        },
        ..Default::default()
    };

    // Deterministic zeroed 1bpp AND mask (32x32 / 8 = 128 bytes); alpha channel carries transparency.
    let mask_bits = [0u8; (ICON_SIZE / 8) * ICON_SIZE];

    unsafe {
        let mut bits: *mut core::ffi::c_void = ptr::null_mut();
        let hbm_color = CreateDIBSection(
            Some(HDC::default()),
            &raw const bmi,
            DIB_RGB_COLORS,
            &raw mut bits,
            None,
            0,
        )?;

        if bits.is_null() {
            let _ = DeleteObject(hbm_color.into());
            return Err(windows::core::Error::from_thread());
        }

        ptr::copy_nonoverlapping(pixels.as_ptr(), bits.cast::<u32>(), pixels.len());

        let hbm_mask = CreateBitmap(
            ICON_SIZE as i32,
            ICON_SIZE as i32,
            1,
            1,
            Some(mask_bits.as_ptr().cast::<core::ffi::c_void>()),
        );
        if hbm_mask.is_invalid() {
            let err = windows::core::Error::from_thread();
            let _ = DeleteObject(hbm_color.into());
            return Err(err);
        }

        let icon_info = ICONINFO {
            fIcon: true.into(),
            xHotspot: 0,
            yHotspot: 0,
            hbmMask: hbm_mask,
            hbmColor: hbm_color,
        };

        let icon = CreateIconIndirect(&raw const icon_info);

        let _ = DeleteObject(hbm_color.into());
        let _ = DeleteObject(hbm_mask.into());

        icon
    }
}

/// Renders premultiplied 32x32 ARGB pixels on a transparent background (no badge circle).
fn render_mic_pixels(state: MicState) -> [u32; ICON_SIZE * ICON_SIZE] {
    let mut pixels = [0u32; ICON_SIZE * ICON_SIZE];
    render_mic_glyph_scaled(state, &mut pixels, ICON_SIZE, 0, 0, ICON_SIZE);
    pixels
}

/// Composites the vector microphone glyph at an arbitrary square size (`size x size`) onto a
/// premultiplied ARGB buffer using 4x4 supersampling. Shared by both the tray icon and OSD pill.
pub(crate) fn render_mic_glyph_scaled(
    state: MicState,
    buf: &mut [u32],
    stride: usize,
    dst_x: usize,
    dst_y: usize,
    size: usize,
) {
    if size == 0 {
        return;
    }
    assert!(
        dst_x.saturating_add(size) <= stride
            && dst_y.saturating_add(size).saturating_mul(stride) <= buf.len(),
        "mic glyph destination rectangle out of bounds"
    );

    let (fg_r, fg_g, fg_b, slash) = match state {
        MicState::Live => (34.0f32, 211.0, 118.0, None), // Emerald green
        MicState::Muted => (239.0f32, 68.0, 68.0, Some((255.0f32, 92.0, 92.0))), // Crimson red + slash
        MicState::NoDevice => (125.0f32, 139.0, 158.0, Some((162.0f32, 176.0, 194.0))), // Slate gray + slash
    };

    let scale = 32.0 / size as f32;

    for y in 0..size {
        for x in 0..size {
            let mut sum_r = 0.0f32;
            let mut sum_g = 0.0f32;
            let mut sum_b = 0.0f32;
            let mut sum_a = 0.0f32;

            for sy in 0..4 {
                for sx in 0..4 {
                    let px = (x as f32 + (sx as f32 + 0.5) * 0.25) * scale;
                    let py = (y as f32 + (sy as f32 + 0.5) * 0.25) * scale;

                    if let Some((sr, sg, sb)) = slash {
                        let d_slash = dist_to_segment(px, py, 3.8, 3.8, 28.2, 28.2);
                        if d_slash <= 2.0 {
                            sum_r += sr;
                            sum_g += sg;
                            sum_b += sb;
                            sum_a += 1.0;
                            continue;
                        }
                        if d_slash <= 3.8 {
                            continue;
                        }
                    }

                    if inside_mic_glyph(px, py) {
                        sum_r += fg_r;
                        sum_g += fg_g;
                        sum_b += fg_b;
                        sum_a += 1.0;
                    }
                }
            }

            let src_a = (sum_a / 16.0).clamp(0.0, 1.0);
            if src_a <= 0.0 {
                continue;
            }
            let src_pr = (sum_r / 16.0).clamp(0.0, 255.0);
            let src_pg = (sum_g / 16.0).clamp(0.0, 255.0);
            let src_pb = (sum_b / 16.0).clamp(0.0, 255.0);

            let idx = (dst_y + y) * stride + (dst_x + x);
            let dst = buf[idx];
            let dst_a = ((dst >> 24) & 0xFF) as f32 / 255.0;
            let dst_pr = ((dst >> 16) & 0xFF) as f32;
            let dst_pg = ((dst >> 8) & 0xFF) as f32;
            let dst_pb = (dst & 0xFF) as f32;

            let inv = 1.0 - src_a;
            let out_a = (src_a + dst_a * inv).clamp(0.0, 1.0);
            let alpha = (out_a * 255.0).round() as u32;
            let pr = ((src_pr + dst_pr * inv).round() as u32).min(alpha);
            let pg = ((src_pg + dst_pg * inv).round() as u32).min(alpha);
            let pb = ((src_pb + dst_pb * inv).round() as u32).min(alpha);

            buf[idx] = (alpha << 24) | (pr << 16) | (pg << 8) | pb;
        }
    }
}

fn inside_mic_glyph(x: f32, y: f32) -> bool {
    let capsule = dist_to_segment(x, y, 16.0, 6.2, 16.0, 13.4) <= 4.7;

    let dx = x - 16.0;
    let dy = y - 13.4;
    let r = dx.hypot(dy);
    let cradle_arc = dy >= 0.0 && (r - 8.8).abs() <= 1.65;

    let cradle_left = dist_to_segment(x, y, 7.2, 11.2, 7.2, 13.4) <= 1.65;
    let cradle_right = dist_to_segment(x, y, 24.8, 11.2, 24.8, 13.4) <= 1.65;

    let stem = dist_to_segment(x, y, 16.0, 22.2, 16.0, 28.8) <= 1.65;
    let base = dist_to_segment(x, y, 10.0, 28.8, 22.0, 28.8) <= 1.65;

    capsule || cradle_arc || cradle_left || cradle_right || stem || base
}

fn dist_to_segment(px: f32, py: f32, x1: f32, y1: f32, x2: f32, y2: f32) -> f32 {
    let vx = x2 - x1;
    let vy = y2 - y1;
    let wx = px - x1;
    let wy = py - y1;
    let len_sq = vx * vx + vy * vy;
    let t = if len_sq <= 1e-6 {
        0.0
    } else {
        ((wx * vx + wy * vy) / len_sq).clamp(0.0, 1.0)
    };
    let cx = x1 + t * vx;
    let cy = y1 + t * vy;
    (px - cx).hypot(py - cy)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tray_icons_have_transparent_background_and_full_size_glyph() {
        for state in [MicState::Live, MicState::Muted, MicState::NoDevice] {
            let pixels = render_mic_pixels(state);

            // Background outside the glyph must stay fully transparent (no circle backdrop).
            assert_eq!(pixels[0] >> 24, 0, "top-left corner must be transparent");
            assert_eq!(
                pixels[ICON_SIZE - 1] >> 24,
                0,
                "top-right corner must be transparent"
            );
            assert_eq!(
                pixels[5 * ICON_SIZE + 26] >> 24,
                0,
                "upper-right backdrop area must be transparent"
            );

            // Premultiplied alpha invariant: every RGB channel <= alpha.
            let mut min_y = ICON_SIZE;
            let mut max_y = 0usize;
            for y in 0..ICON_SIZE {
                for x in 0..ICON_SIZE {
                    let px = pixels[y * ICON_SIZE + x];
                    let a = (px >> 24) & 0xFF;
                    let r = (px >> 16) & 0xFF;
                    let g = (px >> 8) & 0xFF;
                    let b = px & 0xFF;
                    assert!(r <= a && g <= a && b <= a);
                    if a > 0 {
                        min_y = min_y.min(y);
                        max_y = max_y.max(y);
                    }
                }
            }

            let glyph_height = max_y - min_y + 1;
            assert!(
                glyph_height >= 28,
                "expected larger tray glyph (>= 28px of 32px), got {glyph_height}px"
            );
        }

        assert_ne!(
            render_mic_pixels(MicState::Live),
            render_mic_pixels(MicState::Muted)
        );
        assert_ne!(
            render_mic_pixels(MicState::Muted),
            render_mic_pixels(MicState::NoDevice)
        );
    }
}
