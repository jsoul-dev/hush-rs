use std::ptr;
use windows::Win32::Graphics::Gdi::{
    BI_RGB, BITMAPINFO, BITMAPINFOHEADER, CreateBitmap, CreateDIBSection, DIB_RGB_COLORS,
    DeleteObject, HDC,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateIconIndirect, DestroyIcon, HICON, ICONINFO,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IconKind {
    Live,
    Muted,
    Unavailable,
}

pub struct TrayIcons {
    pub live: HICON,
    pub muted: HICON,
    pub unavailable: HICON,
}

impl TrayIcons {
    pub fn create() -> windows::core::Result<Self> {
        Ok(Self {
            live: create_mic_icon(IconKind::Live)?,
            muted: create_mic_icon(IconKind::Muted)?,
            unavailable: create_mic_icon(IconKind::Unavailable)?,
        })
    }

    pub fn for_kind(&self, kind: IconKind) -> HICON {
        match kind {
            IconKind::Live => self.live,
            IconKind::Muted => self.muted,
            IconKind::Unavailable => self.unavailable,
        }
    }
}

impl Drop for TrayIcons {
    fn drop(&mut self) {
        unsafe {
            let _ = DestroyIcon(self.live);
            let _ = DestroyIcon(self.muted);
            let _ = DestroyIcon(self.unavailable);
        }
    }
}

/// Renders a crisp, anti-aliased 32x32 ARGB microphone icon directly into memory.
fn create_mic_icon(kind: IconKind) -> windows::core::Result<HICON> {
    const SIZE: usize = 32;
    let mut pixels = [0u32; SIZE * SIZE];

    let (fg_r, fg_g, fg_b, slash) = match kind {
        IconKind::Live => (34.0f32, 211.0, 118.0, false),        // Crisp emerald green
        IconKind::Muted => (239.0f32, 68.0, 68.0, true),         // Crisp crimson red + slash
        IconKind::Unavailable => (148.0f32, 163.0, 184.0, true), // Slate gray + slash
    };

    // Supersample 4x4 per pixel for clean anti-aliased edges at 16px and 32px DPI.
    for y in 0..SIZE {
        for x in 0..SIZE {
            let mut fg_cov = 0.0f32;
            let mut bg_cov = 0.0f32;
            let mut slash_cov = 0.0f32;
            let mut cutout_cov = 0.0f32;

            for sy in 0..4 {
                for sx in 0..4 {
                    let px = x as f32 + (sx as f32 + 0.5) * 0.25;
                    let py = y as f32 + (sy as f32 + 0.5) * 0.25;

                    // Subtle dark backing badge for contrast on both light and dark taskbars
                    let dx_c = px - 16.0;
                    let dy_c = py - 16.0;
                    if dx_c * dx_c + dy_c * dy_c <= 15.2 * 15.2 {
                        bg_cov += 1.0;
                    }

                    if inside_mic_glyph(px, py) {
                        fg_cov += 1.0;
                    }

                    if slash {
                        let d_slash = dist_to_segment(px, py, 6.0, 6.0, 26.0, 26.0);
                        if d_slash <= 1.75 {
                            slash_cov += 1.0;
                        } else if d_slash <= 3.1 {
                            cutout_cov += 1.0;
                        }
                    }
                }
            }

            fg_cov /= 16.0;
            bg_cov /= 16.0;
            slash_cov /= 16.0;
            cutout_cov /= 16.0;

            // Base dark translucent circle so the icon pops on both light and dark Windows themes.
            let mut r = 18.0f32;
            let mut g = 22.0f32;
            let mut b = 28.0f32;
            let mut a = bg_cov * 0.88;

            // Composite mic glyph (knocked out around the slash for legibility)
            let mic_alpha = fg_cov * (1.0 - cutout_cov * 0.95);
            if mic_alpha > 0.0 {
                r = r * (1.0 - mic_alpha) + fg_r * mic_alpha;
                g = g * (1.0 - mic_alpha) + fg_g * mic_alpha;
                b = b * (1.0 - mic_alpha) + fg_b * mic_alpha;
                a = a.max(mic_alpha);
            }

            // Composite bright slash on top when muted/unavailable
            if slash_cov > 0.0 {
                let (sr, sg, sb) = if kind == IconKind::Muted {
                    (255.0, 92.0, 92.0)
                } else {
                    (203.0, 213.0, 225.0)
                };
                r = r * (1.0 - slash_cov) + sr * slash_cov;
                g = g * (1.0 - slash_cov) + sg * slash_cov;
                b = b * (1.0 - slash_cov) + sb * slash_cov;
                a = a.max(slash_cov);
            }

            let alpha = (a.clamp(0.0, 1.0) * 255.0).round() as u32;
            // Premultiplied BGRA (Windows 32bpp DIB alpha format)
            let pr = ((r.clamp(0.0, 255.0) * a.clamp(0.0, 1.0)).round() as u32).min(255);
            let pg = ((g.clamp(0.0, 255.0) * a.clamp(0.0, 1.0)).round() as u32).min(255);
            let pb = ((b.clamp(0.0, 255.0) * a.clamp(0.0, 1.0)).round() as u32).min(255);

            pixels[y * SIZE + x] = (alpha << 24) | (pr << 16) | (pg << 8) | pb;
        }
    }

    let bmi = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: SIZE as i32,
            biHeight: -(SIZE as i32), // top-down DIB
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB.0,
            ..Default::default()
        },
        ..Default::default()
    };

    unsafe {
        let mut bits: *mut core::ffi::c_void = ptr::null_mut();
        let hbm_color = CreateDIBSection(
            Some(HDC::default()),
            &bmi,
            DIB_RGB_COLORS,
            &mut bits,
            None,
            0,
        )?;

        ptr::copy_nonoverlapping(pixels.as_ptr(), bits as *mut u32, pixels.len());

        let hbm_mask = CreateBitmap(SIZE as i32, SIZE as i32, 1, 1, None);

        let icon_info = ICONINFO {
            fIcon: true.into(),
            xHotspot: 0,
            yHotspot: 0,
            hbmMask: hbm_mask,
            hbmColor: hbm_color,
        };

        let icon = CreateIconIndirect(&icon_info);

        let _ = DeleteObject(hbm_color.into());
        let _ = DeleteObject(hbm_mask.into());

        icon
    }
}

fn inside_mic_glyph(x: f32, y: f32) -> bool {
    // Mic capsule (rounded pill centered at x=16, from y=6.5 to y=17.5, half-width=3.6)
    let capsule = dist_to_segment(x, y, 16.0, 9.8, 16.0, 14.5) <= 3.6;

    // U-shaped cradle arc centered at (16, 14.5), radius 6.6, bottom half (y >= 14.5)
    let dx = x - 16.0;
    let dy = y - 14.5;
    let r = (dx * dx + dy * dy).sqrt();
    let cradle_arc = dy >= 0.0 && (r - 6.6).abs() <= 1.25;

    // Short vertical arms of the U-cradle
    let cradle_left = dist_to_segment(x, y, 9.4, 13.0, 9.4, 14.8) <= 1.25;
    let cradle_right = dist_to_segment(x, y, 22.6, 13.0, 22.6, 14.8) <= 1.25;

    // Vertical stand stem
    let stem = dist_to_segment(x, y, 16.0, 21.1, 16.0, 25.0) <= 1.25;

    // Horizontal base foot
    let base = dist_to_segment(x, y, 11.8, 25.2, 20.2, 25.2) <= 1.25;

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
    ((px - cx).powi(2) + (py - cy).powi(2)).sqrt()
}
