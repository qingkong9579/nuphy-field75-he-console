//! 屏幕同步（环境光同步）：用 GDI BitBlt 抓主屏幕，按灯位坐标取平均色。
//!
//! 只读桌面画面，不接触任何其他进程，属于 OBS / 录屏同一类桌面采集。

#[cfg(windows)]
mod imp {
    use std::ffi::c_void;

    use windows_sys::Win32::Foundation::{GetLastError, HWND};
    use windows_sys::Win32::Graphics::Gdi::{
        BI_RGB, BITMAPINFO, BITMAPINFOHEADER, BitBlt, CreateCompatibleBitmap, CreateCompatibleDC,
        DIB_RGB_COLORS, DeleteDC, DeleteObject, GetDC, GetDIBits, HDC, HGDIOBJ, ReleaseDC, SRCCOPY,
        SelectObject,
    };
    use windows_sys::Win32::UI::WindowsAndMessaging::{GetSystemMetrics, SM_CXSCREEN, SM_CYSCREEN};

    pub struct ScreenCapturer {
        screen_dc: HDC,
        mem_dc: HDC,
        bmp: HGDIOBJ,
        old: HGDIOBJ,
        buf: Vec<u8>,
        screen_w: i32,
        screen_h: i32,
    }

    impl ScreenCapturer {
        pub fn new() -> Result<Self, String> {
            unsafe {
                let screen_w = GetSystemMetrics(SM_CXSCREEN);
                let screen_h = GetSystemMetrics(SM_CYSCREEN);
                if screen_w <= 0 || screen_h <= 0 {
                    return Err("无法读取主屏幕尺寸".into());
                }
                let screen_dc = GetDC(std::ptr::null_mut::<c_void>() as HWND);
                if screen_dc.is_null() {
                    return Err("GetDC(屏幕) 失败".into());
                }
                let mem_dc = CreateCompatibleDC(screen_dc);
                if mem_dc.is_null() {
                    ReleaseDC(std::ptr::null_mut(), screen_dc);
                    return Err("CreateCompatibleDC 失败".into());
                }
                // 与屏幕 DC 兼容的设备相关位图 —— BitBlt 最稳的组合。
                let bmp = CreateCompatibleBitmap(screen_dc, screen_w, screen_h);
                if bmp.is_null() {
                    DeleteDC(mem_dc);
                    ReleaseDC(std::ptr::null_mut(), screen_dc);
                    return Err("CreateCompatibleBitmap 失败".into());
                }
                let old = SelectObject(mem_dc, bmp);
                let buf = vec![0u8; (screen_w as usize) * (screen_h as usize) * 4];
                Ok(Self { screen_dc, mem_dc, bmp, old, buf, screen_w, screen_h })
            }
        }

        /// 抓一帧主屏幕到内部 BGRX 缓冲（屏幕同步与视觉识别共用）。
        pub fn grab(&mut self) -> Result<(), String> {
            let ok = unsafe {
                BitBlt(
                    self.mem_dc,
                    0,
                    0,
                    self.screen_w,
                    self.screen_h,
                    self.screen_dc,
                    0,
                    0,
                    SRCCOPY,
                )
            };
            if ok == 0 {
                let code = unsafe { GetLastError() };
                return Err(format!("BitBlt 抓屏失败（Win32 错误 {code}）"));
            }
            // GetDIBits 要求位图未选入 DC：先换回旧对象，读完再选回来。
            let w = self.screen_w;
            let h = self.screen_h;
            unsafe {
                SelectObject(self.mem_dc, self.old);
                let mut bmi: BITMAPINFO = std::mem::zeroed();
                bmi.bmiHeader = BITMAPINFOHEADER {
                    biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                    biWidth: w,
                    biHeight: -h,
                    biPlanes: 1,
                    biBitCount: 32,
                    biCompression: BI_RGB,
                    biSizeImage: 0,
                    biXPelsPerMeter: 0,
                    biYPelsPerMeter: 0,
                    biClrUsed: 0,
                    biClrImportant: 0,
                };
                let lines = GetDIBits(
                    self.mem_dc,
                    self.bmp,
                    0,
                    h as u32,
                    self.buf.as_mut_ptr() as *mut c_void,
                    &mut bmi,
                    DIB_RGB_COLORS,
                );
                SelectObject(self.mem_dc, self.bmp);
                if lines == 0 {
                    let code = GetLastError();
                    return Err(format!("GetDIBits 失败（Win32 错误 {code}）"));
                }
            }
            Ok(())
        }

        /// 最近一次 `grab()` 的像素（BGRX，自上而下）与尺寸。
        pub fn frame(&self) -> (&[u8], i32, i32) {
            (&self.buf, self.screen_w, self.screen_h)
        }

        /// 抓一帧主屏幕并采样到 88 个灯位。`softness` 0..1 控制取样邻域大小。
        pub fn sample(
            &mut self,
            positions: &[Option<(f32, f32)>],
            softness: f32,
        ) -> Result<[[u8; 3]; 88], String> {
            self.grab()?;
            let w = self.screen_w;
            let h = self.screen_h;
            let soft = softness.clamp(0.0, 1.0);
            // 在 160 宽缩略图上 0.35–2.55 px 的邻域，换算到主屏像素。
            let radius = (0.35 + soft * 2.2) * (w as f32 / 160.0).max(1.0);
            let mut out = [[0u8; 3]; 88];
            for (led, pos) in positions.iter().enumerate() {
                let Some((u, v)) = pos else { continue };
                let cx = u.clamp(0.0, 1.0) * (w as f32 - 1.0);
                let cy = v.clamp(0.0, 1.0) * (h as f32 - 1.0);
                out[led] = average_at(&self.buf, w, h, cx, cy, radius);
            }
            Ok(out)
        }
    }

    impl Drop for ScreenCapturer {
        fn drop(&mut self) {
            unsafe {
                SelectObject(self.mem_dc, self.old);
                DeleteObject(self.bmp);
                DeleteDC(self.mem_dc);
                ReleaseDC(std::ptr::null_mut(), self.screen_dc);
            }
        }
    }

    fn pixel_at(pixels: &[u8], sw: i32, sh: i32, x: i32, y: i32) -> [f32; 3] {
        let x = x.clamp(0, sw - 1) as usize;
        let y = y.clamp(0, sh - 1) as usize;
        let o = (y * sw as usize + x) * 4;
        [pixels[o + 2] as f32, pixels[o + 1] as f32, pixels[o] as f32]
    }

    fn average_at(pixels: &[u8], sw: i32, sh: i32, cx: f32, cy: f32, radius: f32) -> [u8; 3] {
        let x0 = (cx - radius).floor() as i32;
        let x1 = (cx + radius).ceil() as i32;
        let y0 = (cy - radius).floor() as i32;
        let y1 = (cy + radius).ceil() as i32;
        // 采样点太多时按步长抽稀，保证每颗灯珠最多 ~81 个采样点。
        let span = (x1 - x0 + 1).max(y1 - y0 + 1).max(1);
        let step = (span / 9).max(1);
        let mut sum = [0f32; 3];
        let mut wsum = 0f32;
        let mut y = y0;
        while y <= y1 {
            let mut x = x0;
            while x <= x1 {
                let dx = x as f32 - cx;
                let dy = y as f32 - cy;
                let d = (dx * dx + dy * dy).sqrt();
                let w = (1.0 - d / (radius + 0.5)).max(0.0);
                if w > 0.0 {
                    let p = pixel_at(pixels, sw, sh, x, y);
                    sum[0] += p[0] * w;
                    sum[1] += p[1] * w;
                    sum[2] += p[2] * w;
                    wsum += w;
                }
                x += step;
            }
            y += step;
        }
        if wsum <= 0.0 {
            let p = pixel_at(pixels, sw, sh, cx.round() as i32, cy.round() as i32);
            return [p[0] as u8, p[1] as u8, p[2] as u8];
        }
        [
            (sum[0] / wsum).round().clamp(0.0, 255.0) as u8,
            (sum[1] / wsum).round().clamp(0.0, 255.0) as u8,
            (sum[2] / wsum).round().clamp(0.0, 255.0) as u8,
        ]
    }
}

#[cfg(windows)]
pub use imp::ScreenCapturer;

#[cfg(windows)]
#[allow(dead_code)]
pub fn diag() {
    use std::ffi::c_void;
    use windows_sys::Win32::Foundation::{GetLastError, SetLastError, HWND};
    use windows_sys::Win32::Graphics::Gdi::*;
    use windows_sys::Win32::UI::WindowsAndMessaging::*;
    unsafe {
        let sw = GetSystemMetrics(SM_CXSCREEN);
        let sh = GetSystemMetrics(SM_CYSCREEN);
        SetLastError(0);
        let sdc = GetDC(std::ptr::null_mut::<c_void>() as HWND);
        let e1 = GetLastError();
        SetLastError(0);
        let hwnd = GetDesktopWindow();
        let sdc2 = GetDC(hwnd);
        let e2 = GetLastError();
        SetLastError(0);
        let mdc = CreateCompatibleDC(sdc);
        let e3 = GetLastError();
        SetLastError(0);
        let bmp = CreateCompatibleBitmap(sdc, sw, sh);
        let e4 = GetLastError();
        SetLastError(0);
        let old = SelectObject(mdc, bmp);
        let e5 = GetLastError();
        SetLastError(0);
        let ok = BitBlt(mdc, 0, 0, sw, sh, sdc, 0, 0, SRCCOPY);
        let e6 = GetLastError();
        SetLastError(0);
        let ok2 = BitBlt(mdc, 0, 0, sw, sh, sdc2, 0, 0, SRCCOPY);
        let e7 = GetLastError();
        println!(
            "screen::diag sw={sw} sh={sh} sdc={sdc:?} e1={e1} hwnd={hwnd:?} sdc2={sdc2:?} e2={e2} mdc={mdc:?} e3={e3} bmp={bmp:?} e4={e4} old={old:?} e5={e5} bitblt={ok} e6={e6} bitblt2={ok2} e7={e7}"
        );
        if !old.is_null() {
            SelectObject(mdc, old);
        }
        if !bmp.is_null() {
            DeleteObject(bmp);
        }
        if !mdc.is_null() {
            DeleteDC(mdc);
        }
        if !sdc.is_null() {
            ReleaseDC(std::ptr::null_mut(), sdc);
        }
        if !sdc2.is_null() {
            ReleaseDC(hwnd, sdc2);
        }
    }
}

#[cfg(not(windows))]
pub struct ScreenCapturer;

#[cfg(not(windows))]
impl ScreenCapturer {
    pub fn new() -> Result<Self, String> {
        Err("屏幕同步目前只支持 Windows".into())
    }
    pub fn sample(
        &mut self,
        _positions: &[Option<(f32, f32)>],
        _softness: f32,
    ) -> Result<[[u8; 3]; 88], String> {
        Err("屏幕同步目前只支持 Windows".into())
    }
    pub fn grab(&mut self) -> Result<(), String> {
        Err("屏幕同步目前只支持 Windows".into())
    }
    pub fn frame(&self) -> (&[u8], i32, i32) {
        (&[], 0, 0)
    }
}
