use std::ptr;
use windows::Win32::Foundation::{
    COLORREF, HINSTANCE, HWND, LPARAM, LRESULT, POINT, RECT, SIZE, WPARAM,
};
use windows::Win32::Graphics::Gdi::{
    AC_SRC_ALPHA, AC_SRC_OVER, BI_RGB, BITMAPINFO, BITMAPINFOHEADER, BLENDFUNCTION,
    CLEARTYPE_QUALITY, CreateCompatibleDC, CreateDIBSection, CreateFontW, DIB_RGB_COLORS, DT_LEFT,
    DT_SINGLELINE, DT_VCENTER, DeleteDC, DeleteObject, DrawTextW, FONT_CHARSET,
    FONT_CLIP_PRECISION, FONT_OUTPUT_PRECISION, FW_SEMIBOLD, GetMonitorInfoW,
    GetTextExtentPoint32W, MONITOR_DEFAULTTOPRIMARY, MONITORINFO, MonitorFromPoint, SelectObject,
    SetBkMode, SetTextColor, TRANSPARENT,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::HiDpi::GetDpiForWindow;
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, HWND_TOPMOST, KillTimer, RegisterClassW,
    SW_HIDE, SWP_NOACTIVATE, SWP_SHOWWINDOW, SetTimer, SetWindowPos, ULW_ALPHA,
    UpdateLayeredWindow, WM_TIMER, WNDCLASSW, WS_EX_LAYERED, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW,
    WS_EX_TOPMOST, WS_EX_TRANSPARENT, WS_POPUP,
};
use windows::core::{PCWSTR, w};

use crate::audio::MicState;
use crate::icon::render_mic_glyph_scaled;

const OSD_CLASS_NAME: PCWSTR = w!("HushRsOsdWindowClass");
const TIMER_HOLD_ID: usize = 1;
const TIMER_FADE_ID: usize = 2;

const HOLD_TOGGLE_MS: u32 = 1350;
const HOLD_PTT_RELEASE_MS: u32 = 900;
const FADE_TICK_MS: u32 = 16;
const FADE_STEP: u8 = 20;

const BASE_HEIGHT: i32 = 40;
const BASE_MARGIN_X: i32 = 34;
const BASE_MARGIN_Y: i32 = 28;
const BASE_ICON_SIZE: f32 = 20.0;
const BASE_PAD_LEFT: f32 = 13.0;
const BASE_ICON_GAP: f32 = 8.0;
const BASE_PAD_RIGHT: f32 = 15.0;

/// Click-through, non-focus-stealing topmost layered OSD pill placed near the top-left of the
/// primary monitor (inset from the very corner so it stays readable over fullscreen games and
/// desktop apps without any DLL injection).
pub struct OsdOverlay {
    hwnd: HWND,
    width: i32,
    height: i32,
    last_state: Option<MicState>,
}

struct OsdWindowState {
    opacity: u8,
}

impl OsdOverlay {
    pub fn create() -> windows::core::Result<Self> {
        unsafe {
            let hmodule = GetModuleHandleW(None)?;
            let hinstance: HINSTANCE = hmodule.into();

            let wc = WNDCLASSW {
                lpfnWndProc: Some(osd_wnd_proc),
                hInstance: hinstance,
                lpszClassName: OSD_CLASS_NAME,
                ..Default::default()
            };
            // Ignore ERROR_CLASS_ALREADY_EXISTS if registered earlier in the same process.
            let _ = RegisterClassW(&raw const wc);

            let state_ptr = Box::into_raw(Box::new(OsdWindowState { opacity: 255 }));
            let hwnd = CreateWindowExW(
                WS_EX_TOPMOST
                    | WS_EX_TOOLWINDOW
                    | WS_EX_NOACTIVATE
                    | WS_EX_TRANSPARENT
                    | WS_EX_LAYERED,
                OSD_CLASS_NAME,
                w!("hush-rs OSD"),
                WS_POPUP,
                BASE_MARGIN_X,
                BASE_MARGIN_Y,
                120,
                BASE_HEIGHT,
                None,
                None,
                Some(hinstance),
                Some(state_ptr.cast()),
            );

            match hwnd {
                Ok(hwnd) => Ok(Self {
                    hwnd,
                    width: 120,
                    height: BASE_HEIGHT,
                    last_state: None,
                }),
                Err(err) => {
                    drop(Box::from_raw(state_ptr));
                    Err(err)
                }
            }
        }
    }

    /// Shows the pill near the top-left of the primary monitor.
    ///
    /// When `persistent` is `true` (Push-to-Talk held), the pill remains visible until
    /// `show(..., false)` or `hide()` is called.
    pub fn show(&mut self, state: MicState, persistent: bool, short_hold: bool) {
        unsafe {
            let _ = KillTimer(Some(self.hwnd), TIMER_HOLD_ID);
            let _ = KillTimer(Some(self.hwnd), TIMER_FADE_ID);

            let dpi = GetDpiForWindow(self.hwnd).max(96);
            let scale = dpi as f32 / 96.0;
            let width = measure_pill_width(state, scale);
            let height = (BASE_HEIGHT as f32 * scale).round() as i32;
            let margin_x = (BASE_MARGIN_X as f32 * scale).round() as i32;
            let margin_y = (BASE_MARGIN_Y as f32 * scale).round() as i32;

            let (mon_x, mon_y) = primary_monitor_origin();
            let pos_x = mon_x + margin_x;
            let pos_y = mon_y + margin_y;

            let size_changed = width != self.width || height != self.height;
            self.width = width;
            self.height = height;

            if self.last_state != Some(state) || size_changed {
                let pixels = render_osd_pill(state, width as usize, height as usize, scale);
                update_layered_pixels(self.hwnd, pos_x, pos_y, width, height, &pixels, 255);
                self.last_state = Some(state);
            } else {
                update_layered_opacity(self.hwnd, Some((pos_x, pos_y)), 255);
            }

            if let Some(win_state) = get_window_state(self.hwnd) {
                win_state.opacity = 255;
            }

            let _ = SetWindowPos(
                self.hwnd,
                Some(HWND_TOPMOST),
                pos_x,
                pos_y,
                width,
                height,
                SWP_NOACTIVATE | SWP_SHOWWINDOW,
            );

            if !persistent {
                let hold_ms = if short_hold {
                    HOLD_PTT_RELEASE_MS
                } else {
                    HOLD_TOGGLE_MS
                };
                let _ = SetTimer(Some(self.hwnd), TIMER_HOLD_ID, hold_ms, None);
            }
        }
    }

    pub fn hide(&mut self) {
        unsafe {
            let _ = KillTimer(Some(self.hwnd), TIMER_HOLD_ID);
            let _ = KillTimer(Some(self.hwnd), TIMER_FADE_ID);
            let _ = windows::Win32::UI::WindowsAndMessaging::ShowWindow(self.hwnd, SW_HIDE);
        }
    }
}

impl Drop for OsdOverlay {
    fn drop(&mut self) {
        if !self.hwnd.is_invalid() {
            unsafe {
                let _ = KillTimer(Some(self.hwnd), TIMER_HOLD_ID);
                let _ = KillTimer(Some(self.hwnd), TIMER_FADE_ID);
                let _ = DestroyWindow(self.hwnd);
            }
            self.hwnd = HWND::default();
        }
    }
}

fn primary_monitor_origin() -> (i32, i32) {
    unsafe {
        let hmon = MonitorFromPoint(POINT { x: 0, y: 0 }, MONITOR_DEFAULTTOPRIMARY);
        let mut info = MONITORINFO {
            cbSize: std::mem::size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        if GetMonitorInfoW(hmon, &raw mut info).as_bool() {
            (info.rcMonitor.left, info.rcMonitor.top)
        } else {
            (0, 0)
        }
    }
}

unsafe fn get_window_state<'a>(hwnd: HWND) -> Option<&'a mut OsdWindowState> {
    let raw = unsafe {
        windows::Win32::UI::WindowsAndMessaging::GetWindowLongPtrW(
            hwnd,
            windows::Win32::UI::WindowsAndMessaging::GWLP_USERDATA,
        )
    };
    if raw == 0 {
        None
    } else {
        Some(unsafe { &mut *(raw as *mut OsdWindowState) })
    }
}

unsafe extern "system" fn osd_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    use windows::Win32::UI::WindowsAndMessaging::{
        CREATESTRUCTW, GWLP_USERDATA, SetWindowLongPtrW, ShowWindow, WM_CREATE, WM_NCDESTROY,
    };
    match msg {
        WM_CREATE => {
            if lparam.0 != 0 {
                let cs = unsafe { &*(lparam.0 as *const CREATESTRUCTW) };
                unsafe {
                    SetWindowLongPtrW(hwnd, GWLP_USERDATA, cs.lpCreateParams as isize);
                }
            }
            LRESULT(0)
        }
        WM_TIMER => {
            match wparam.0 {
                TIMER_HOLD_ID => unsafe {
                    let _ = KillTimer(Some(hwnd), TIMER_HOLD_ID);
                    let _ = SetTimer(Some(hwnd), TIMER_FADE_ID, FADE_TICK_MS, None);
                },
                TIMER_FADE_ID => unsafe {
                    if let Some(st) = get_window_state(hwnd) {
                        st.opacity = st.opacity.saturating_sub(FADE_STEP);
                        if st.opacity == 0 {
                            let _ = KillTimer(Some(hwnd), TIMER_FADE_ID);
                            let _ = ShowWindow(hwnd, SW_HIDE);
                        } else {
                            update_layered_opacity(hwnd, None, st.opacity);
                        }
                    } else {
                        let _ = KillTimer(Some(hwnd), TIMER_FADE_ID);
                        let _ = ShowWindow(hwnd, SW_HIDE);
                    }
                },
                _ => {}
            }
            LRESULT(0)
        }
        WM_NCDESTROY => {
            let raw = unsafe { SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0) };
            if raw != 0 {
                unsafe {
                    drop(Box::from_raw(raw as *mut OsdWindowState));
                }
            }
            LRESULT(0)
        }
        _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
    }
}

unsafe fn update_layered_opacity(hwnd: HWND, pos: Option<(i32, i32)>, opacity: u8) {
    let pt_dst = pos.map(|(x, y)| POINT { x, y });
    let blend = BLENDFUNCTION {
        BlendOp: AC_SRC_OVER as u8,
        BlendFlags: 0,
        SourceConstantAlpha: opacity,
        AlphaFormat: AC_SRC_ALPHA as u8,
    };
    unsafe {
        let _ = UpdateLayeredWindow(
            hwnd,
            None,
            pt_dst.as_ref().map(ptr::from_ref),
            None,
            None,
            None,
            COLORREF(0),
            Some(&raw const blend),
            ULW_ALPHA,
        );
    }
}

unsafe fn update_layered_pixels(
    hwnd: HWND,
    pos_x: i32,
    pos_y: i32,
    width: i32,
    height: i32,
    pixels: &[u32],
    opacity: u8,
) {
    let bmi = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: width,
            biHeight: -height,
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB.0,
            ..Default::default()
        },
        ..Default::default()
    };

    unsafe {
        let hdc = CreateCompatibleDC(None);
        if hdc.is_invalid() {
            return;
        }
        let mut bits: *mut core::ffi::c_void = ptr::null_mut();
        let Ok(hbmp) = CreateDIBSection(
            Some(hdc),
            &raw const bmi,
            DIB_RGB_COLORS,
            &raw mut bits,
            None,
            0,
        ) else {
            let _ = DeleteDC(hdc);
            return;
        };
        if !bits.is_null() {
            ptr::copy_nonoverlapping(pixels.as_ptr(), bits.cast::<u32>(), pixels.len());
            let prev = SelectObject(hdc, hbmp.into());

            let pt_dst = POINT { x: pos_x, y: pos_y };
            let sz = SIZE {
                cx: width,
                cy: height,
            };
            let pt_src = POINT { x: 0, y: 0 };
            let blend = BLENDFUNCTION {
                BlendOp: AC_SRC_OVER as u8,
                BlendFlags: 0,
                SourceConstantAlpha: opacity,
                AlphaFormat: AC_SRC_ALPHA as u8,
            };
            let _ = UpdateLayeredWindow(
                hwnd,
                None,
                Some(&raw const pt_dst),
                Some(&raw const sz),
                Some(hdc),
                Some(&raw const pt_src),
                COLORREF(0),
                Some(&raw const blend),
                ULW_ALPHA,
            );

            let _ = SelectObject(hdc, prev);
        }
        let _ = DeleteObject(hbmp.into());
        let _ = DeleteDC(hdc);
    }
}

fn osd_label(state: MicState) -> &'static str {
    match state {
        MicState::Live => "Mic ON",
        MicState::Muted => "Mic MUTED",
        MicState::NoDevice => "No Mic",
    }
}

/// Computes a snug pill width tailored to the exact GDI-measured label width at `scale` so
/// shorter labels (`Mic ON`, `No Mic`) never have leftover blank space on the right.
fn measure_pill_width(state: MicState, scale: f32) -> i32 {
    let label = osd_label(state);
    let measured_text_w = measure_gdi_text_width(label, scale).unwrap_or_else(|| {
        let fallback_base = match state {
            MicState::Muted => 88.0,
            MicState::Live | MicState::NoDevice => 56.0,
        };
        (fallback_base * scale).round() as i32
    });
    let chrome =
        ((BASE_PAD_LEFT + BASE_ICON_SIZE + BASE_ICON_GAP + BASE_PAD_RIGHT) * scale).round() as i32;
    (chrome + measured_text_w).max((96.0 * scale).round() as i32)
}

fn measure_gdi_text_width(label: &str, scale: f32) -> Option<i32> {
    unsafe {
        let hdc = CreateCompatibleDC(None);
        if hdc.is_invalid() {
            return None;
        }
        let font_height = -((15.0 * scale).round() as i32);
        let hfont = CreateFontW(
            font_height,
            0,
            0,
            0,
            FW_SEMIBOLD.0 as i32,
            0,
            0,
            0,
            FONT_CHARSET(0),
            FONT_OUTPUT_PRECISION(0),
            FONT_CLIP_PRECISION(0),
            CLEARTYPE_QUALITY,
            0,
            w!("Segoe UI"),
        );
        let prev_font = if hfont.is_invalid() {
            None
        } else {
            Some(SelectObject(hdc, hfont.into()))
        };

        let wide: Vec<u16> = label.encode_utf16().collect();
        let mut sz = SIZE::default();
        let ok = GetTextExtentPoint32W(hdc, &wide, &raw mut sz).as_bool();

        if let Some(pf) = prev_font {
            let _ = SelectObject(hdc, pf);
        }
        if !hfont.is_invalid() {
            let _ = DeleteObject(hfont.into());
        }
        let _ = DeleteDC(hdc);

        ok.then_some(sz.cx)
    }
}

/// Renders the complete premultiplied ARGB pill bitmap (rounded translucent backdrop + tinted
/// border + crisp vector mic glyph + antialiased status label).
fn render_osd_pill(state: MicState, width: usize, height: usize, scale: f32) -> Vec<u32> {
    let mut pixels = vec![0u32; width * height];

    let label = osd_label(state);
    let (border_rgb, text_rgb) = match state {
        MicState::Live => ((34.0f32, 211.0, 118.0), (240.0f32, 253.0, 244.0)),
        MicState::Muted => ((239.0f32, 68.0, 68.0), (254.0f32, 242.0, 242.0)),
        MicState::NoDevice => ((125.0f32, 139.0, 158.0), (226.0f32, 232.0, 240.0)),
    };

    let bg_rgb = (17.0f32, 19.0, 25.0);
    let bg_alpha = 0.90f32;
    let border_alpha = 0.65f32;
    let border_w = (1.3 * scale).max(1.0);
    let radius = (height as f32 * 0.5) - 0.5;
    let cx = width as f32 * 0.5;
    let cy = height as f32 * 0.5;
    let half_w = cx - 0.5;
    let half_h = cy - 0.5;

    // 4x4 supersampled rounded pill backdrop + border.
    for y in 0..height {
        for x in 0..width {
            let mut sum_r = 0.0f32;
            let mut sum_g = 0.0f32;
            let mut sum_b = 0.0f32;
            let mut sum_a = 0.0f32;

            for sy in 0..4 {
                for sx in 0..4 {
                    let px = x as f32 + (sx as f32 + 0.5) * 0.25;
                    let py = y as f32 + (sy as f32 + 0.5) * 0.25;
                    let d = sd_rounded_box(px - cx, py - cy, half_w, half_h, radius);
                    if d <= 0.0 {
                        if d >= -border_w {
                            // Border blended over dark backdrop
                            let out_a = border_alpha + bg_alpha * (1.0 - border_alpha);
                            let pr = border_rgb.0 * border_alpha
                                + bg_rgb.0 * bg_alpha * (1.0 - border_alpha);
                            let pg = border_rgb.1 * border_alpha
                                + bg_rgb.1 * bg_alpha * (1.0 - border_alpha);
                            let pb = border_rgb.2 * border_alpha
                                + bg_rgb.2 * bg_alpha * (1.0 - border_alpha);
                            sum_r += pr;
                            sum_g += pg;
                            sum_b += pb;
                            sum_a += out_a;
                        } else {
                            sum_r += bg_rgb.0 * bg_alpha;
                            sum_g += bg_rgb.1 * bg_alpha;
                            sum_b += bg_rgb.2 * bg_alpha;
                            sum_a += bg_alpha;
                        }
                    }
                }
            }

            let alpha = ((sum_a / 16.0).clamp(0.0, 1.0) * 255.0).round() as u32;
            let pr = ((sum_r / 16.0).clamp(0.0, 255.0).round() as u32).min(alpha);
            let pg = ((sum_g / 16.0).clamp(0.0, 255.0).round() as u32).min(alpha);
            let pb = ((sum_b / 16.0).clamp(0.0, 255.0).round() as u32).min(alpha);
            pixels[y * width + x] = (alpha << 24) | (pr << 16) | (pg << 8) | pb;
        }
    }

    // Composite vector mic icon on the left side of the pill.
    let icon_size = (BASE_ICON_SIZE * scale).round() as usize;
    let icon_x = (BASE_PAD_LEFT * scale).round() as usize;
    let icon_y = height.saturating_sub(icon_size) / 2;
    render_mic_glyph_scaled(state, &mut pixels, width, icon_x, icon_y, icon_size);

    // Composite crisp antialiased label via a white-on-black GDI luminance mask so GDI never
    // zeroes out the pill's alpha channel.
    let text_x = icon_x + icon_size + (BASE_ICON_GAP * scale).round() as usize;
    composite_gdi_text(&mut pixels, width, height, text_x, label, text_rgb, scale);

    pixels
}

fn composite_gdi_text(
    dst: &mut [u32],
    width: usize,
    height: usize,
    text_x: usize,
    label: &str,
    rgb: (f32, f32, f32),
    scale: f32,
) {
    let bmi = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: width as i32,
            biHeight: -(height as i32),
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB.0,
            ..Default::default()
        },
        ..Default::default()
    };

    unsafe {
        let hdc = CreateCompatibleDC(None);
        if hdc.is_invalid() {
            return;
        }
        let mut bits: *mut core::ffi::c_void = ptr::null_mut();
        let Ok(hbmp) = CreateDIBSection(
            Some(hdc),
            &raw const bmi,
            DIB_RGB_COLORS,
            &raw mut bits,
            None,
            0,
        ) else {
            let _ = DeleteDC(hdc);
            return;
        };
        if bits.is_null() {
            let _ = DeleteObject(hbmp.into());
            let _ = DeleteDC(hdc);
            return;
        }

        let mask_slice = std::slice::from_raw_parts_mut(bits.cast::<u32>(), width * height);
        mask_slice.fill(0);

        let prev_bmp = SelectObject(hdc, hbmp.into());
        let font_height = -((15.0 * scale).round() as i32);
        let hfont = CreateFontW(
            font_height,
            0,
            0,
            0,
            FW_SEMIBOLD.0 as i32,
            0,
            0,
            0,
            FONT_CHARSET(0),
            FONT_OUTPUT_PRECISION(0),
            FONT_CLIP_PRECISION(0),
            CLEARTYPE_QUALITY,
            0,
            w!("Segoe UI"),
        );
        let prev_font = if hfont.is_invalid() {
            None
        } else {
            Some(SelectObject(hdc, hfont.into()))
        };

        let _ = SetBkMode(hdc, TRANSPARENT);
        let _ = SetTextColor(hdc, COLORREF(0x00FF_FFFF));

        let mut wide: Vec<u16> = label.encode_utf16().collect();
        let mut rc = RECT {
            left: text_x as i32,
            top: 0,
            right: width as i32 - (8.0 * scale).round() as i32,
            bottom: height as i32,
        };
        let _ = DrawTextW(
            hdc,
            &mut wide,
            &raw mut rc,
            DT_LEFT | DT_VCENTER | DT_SINGLELINE,
        );

        for (out_px, &mask_px) in dst.iter_mut().zip(mask_slice.iter()) {
            let mr = ((mask_px >> 16) & 0xFF) as f32;
            let mg = ((mask_px >> 8) & 0xFF) as f32;
            let mb = (mask_px & 0xFF) as f32;
            let cov = ((mr + mg + mb) / (3.0 * 255.0)).clamp(0.0, 1.0);
            if cov <= 0.0 {
                continue;
            }
            let dst_a = ((*out_px >> 24) & 0xFF) as f32 / 255.0;
            let dst_pr = ((*out_px >> 16) & 0xFF) as f32;
            let dst_pg = ((*out_px >> 8) & 0xFF) as f32;
            let dst_pb = (*out_px & 0xFF) as f32;

            let inv = 1.0 - cov;
            let out_a = (cov + dst_a * inv).clamp(0.0, 1.0);
            let alpha = (out_a * 255.0).round() as u32;
            let pr = ((rgb.0 * cov + dst_pr * inv).round() as u32).min(alpha);
            let pg = ((rgb.1 * cov + dst_pg * inv).round() as u32).min(alpha);
            let pb = ((rgb.2 * cov + dst_pb * inv).round() as u32).min(alpha);
            *out_px = (alpha << 24) | (pr << 16) | (pg << 8) | pb;
        }

        if let Some(pf) = prev_font {
            let _ = SelectObject(hdc, pf);
        }
        if !hfont.is_invalid() {
            let _ = DeleteObject(hfont.into());
        }
        let _ = SelectObject(hdc, prev_bmp);
        let _ = DeleteObject(hbmp.into());
        let _ = DeleteDC(hdc);
    }
}

fn sd_rounded_box(px: f32, py: f32, bx: f32, by: f32, r: f32) -> f32 {
    let qx = px.abs() - (bx - r);
    let qy = py.abs() - (by - r);
    qx.max(0.0).hypot(qy.max(0.0)) + qx.max(qy).min(0.0) - r
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn renders_premultiplied_rounded_pill_with_transparent_corners() {
        let live_w = measure_pill_width(MicState::Live, 1.0);
        let muted_w = measure_pill_width(MicState::Muted, 1.0);
        assert!(
            live_w < muted_w,
            "Mic ON pill ({live_w}px) should be narrower than Mic MUTED ({muted_w}px)"
        );

        for state in [MicState::Live, MicState::Muted, MicState::NoDevice] {
            let width = measure_pill_width(state, 1.0) as usize;
            let height = BASE_HEIGHT as usize;
            let pixels = render_osd_pill(state, width, height, 1.0);
            assert_eq!(pixels.len(), width * height);
            assert_eq!(pixels[0] >> 24, 0, "rounded corner must be transparent");
            assert_eq!(
                pixels[width - 1] >> 24,
                0,
                "top-right corner must be transparent"
            );

            // Center pixel must be opaque-ish dark pill.
            let center = pixels[(height / 2) * width + (width / 2)];
            assert!((center >> 24) >= 200);

            // Premultiplied alpha invariant holds for every pixel.
            for &px in &pixels {
                let a = (px >> 24) & 0xFF;
                let r = (px >> 16) & 0xFF;
                let g = (px >> 8) & 0xFF;
                let b = px & 0xFF;
                assert!(r <= a && g <= a && b <= a);
            }
        }
    }
}
