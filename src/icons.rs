//! Icon extraction: exe / lnk / folder -> premultiplied RGBA bitmaps with a
//! mip chain (for clean downscaling). Extraction runs on a worker thread so
//! the UI thread never blocks; results wake the dock via a window message.

use crate::gfx::canvas::Bitmap;
use std::collections::HashMap;
use std::sync::mpsc::{Sender, channel};
use std::sync::{Arc, Mutex, OnceLock};

/// A set of mip levels: [0] = original (<=256px), halving afterwards.
pub struct MipSet {
    pub levels: Vec<Bitmap>,
}

impl MipSet {
    /// Pick the level whose width is the smallest one that is still
    /// comfortably larger than the destination (quality with low cost).
    pub fn pick(&self, dst_w: i32) -> &Bitmap {
        let target = (dst_w as f32 * 1.4).max(8.0) as i32;
        for l in self.levels.iter().rev() {
            if l.w >= target {
                return l;
            }
        }
        &self.levels[0]
    }
}

enum Entry {
    Pending,
    Ready(Option<Arc<MipSet>>),
}

static CACHE: OnceLock<Mutex<HashMap<String, Entry>>> = OnceLock::new();
static TX: OnceLock<Sender<String>> = OnceLock::new();
static NOTIFY: OnceLock<Mutex<Vec<isize>>> = OnceLock::new();

fn cache() -> &'static Mutex<HashMap<String, Entry>> {
    CACHE.get_or_init(|| Mutex::new(HashMap::new()))
}

/// HWNDs (as isize) to poke when icons finish loading.
pub fn set_notify_hwnds(hwnds: Vec<HWNDish>) {
    let list: Vec<isize> = hwnds.into_iter().map(|h| h.0).collect();
    NOTIFY.get_or_init(|| Mutex::new(Vec::new())).lock().unwrap().clone_from(&list);
}

/// Cheap wrapper so callers don't import windows types just for this.
pub struct HWNDish(pub isize);

/// Ask for the icon of `path`; cheap, idempotent, non-blocking.
pub fn request(path: &str) {
    let key = path.to_ascii_lowercase();
    {
        let mut c = cache().lock().unwrap();
        match c.get(&key) {
            Some(Entry::Pending) | Some(Entry::Ready(_)) => return,
            None => {
                c.insert(key.clone(), Entry::Pending);
            }
        }
    }
    let tx = TX.get_or_init(start_worker);
    let _ = tx.send(key);
}

/// Ready icon, if extracted. `None` while pending or on failure.
pub fn get(path: &str) -> Option<Arc<MipSet>> {
    let key = path.to_ascii_lowercase();
    match cache().lock().unwrap().get(&key) {
        Some(Entry::Ready(m)) => m.clone(),
        _ => None,
    }
}

fn start_worker() -> Sender<String> {
    let (tx, rx) = channel::<String>();
    std::thread::Builder::new()
        .name("opendock-icons".into())
        .spawn(move || {
            unsafe {
                // MTA: shell link resolution without a message pump.
                let _ = windows::Win32::System::Com::CoInitializeEx(
                    None,
                    windows::Win32::System::Com::COINIT_MULTITHREADED,
                );
            }
            while let Ok(key) = rx.recv() {
                let mips = extract(&key).map(|bm| Arc::new(build_mips(bm)));
                if mips.is_none() {
                    crate::logging::warn(&format!("icon extraction failed: {key}"));
                }
                cache().lock().unwrap().insert(key, Entry::Ready(mips));
                notify();
            }
        })
        .expect("spawn icon worker");
    tx
}

fn notify() {
    let Some(list) = NOTIFY.get() else { return };
    let list = list.lock().unwrap();
    for &h in list.iter() {
        let hwnd = windows::Win32::Foundation::HWND(h as *mut _);
        unsafe {
            let _ = windows::Win32::UI::WindowsAndMessaging::PostMessageW(
                Some(hwnd),
                crate::dock::win::WM_APP_ICON_READY,
                windows::Win32::Foundation::WPARAM(0),
                windows::Win32::Foundation::LPARAM(0),
            );
        }
    }
}

/// Split a possibly "path,index" spec.
fn split_spec(spec: &str) -> (String, i32) {
    match spec.rfind(',') {
        Some(pos) if spec[pos + 1..].trim().chars().all(|c| c.is_ascii_digit()) => {
            let idx = spec[pos + 1..].trim().parse().unwrap_or(0);
            (spec[..pos].to_string(), idx)
        }
        _ => (spec.to_string(), 0),
    }
}

fn extract(path: &str) -> Option<Bitmap> {
    // Directories: use the folder icon.
    let meta = std::fs::metadata(path);
    if matches!(&meta, Ok(m) if m.is_dir()) {
        return extract_hicon_path(path, 0);
    }
    let lower = path.to_ascii_lowercase();
    if lower.ends_with(".lnk") {
        if let Some((icon_path, index)) = resolve_lnk_icon(path) {
            if let Some(bm) = extract_hicon_path(&icon_path, index) {
                return Some(bm);
            }
        }
        // Fall back to the lnk's own icon.
        return extract_hicon_path(path, 0);
    }
    let (p, idx) = split_spec(path);
    extract_hicon_path(&p, idx)
}

/// Resolve a .lnk to its target path (for exe-name matching).
pub fn resolve_lnk_target(lnk: &str) -> Option<String> {
    use windows::core::{Interface, PCWSTR};
    use windows::Win32::System::Com::{
        CoCreateInstance, CLSCTX_INPROC_SERVER, IPersistFile, STGM_READ,
    };
    use windows::Win32::UI::Shell::{IShellLinkW, ShellLink, SLGP_UNCPRIORITY};

    unsafe {
        let wide: Vec<u16> = wide0(lnk);
        let link: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER).ok()?;
        let pf: IPersistFile = link.cast().ok()?;
        pf.Load(PCWSTR(wide.as_ptr()), STGM_READ).ok()?;
        let mut target = [0u16; 1024];
        link.GetPath(
            &mut target,
            core::ptr::null_mut(),
            SLGP_UNCPRIORITY.0 as u32,
        )
        .ok()?;
        let s = wide_to_string(&target);
        if s.is_empty() {
            None
        } else {
            Some(s)
        }
    }
}

/// Resolve a .lnk to its icon location (custom icon preferred, else target).
fn resolve_lnk_icon(lnk: &str) -> Option<(String, i32)> {
    use windows::core::{Interface, PCWSTR};
    use windows::Win32::System::Com::{
        CoCreateInstance, CLSCTX_INPROC_SERVER, IPersistFile, STGM_READ,
    };
    use windows::Win32::UI::Shell::{IShellLinkW, ShellLink, SLGP_UNCPRIORITY};

    unsafe {
        let wide: Vec<u16> = wide0(lnk);
        let link: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER).ok()?;
        let pf: IPersistFile = link.cast().ok()?;
        pf.Load(PCWSTR(wide.as_ptr()), STGM_READ).ok()?;

        // Icon location first.
        let mut icon_path = [0u16; 1024];
        let mut index = 0i32;
        if link
            .GetIconLocation(&mut icon_path, &mut index)
            .is_ok()
        {
            let s = wide_to_string(&icon_path);
            if !s.is_empty() {
                return Some((s, index));
            }
        }

        // Fall back to the target path.
        let mut target = [0u16; 1024];
        link.GetPath(
            &mut target,
            core::ptr::null_mut(),
            SLGP_UNCPRIORITY.0 as u32,
        )
        .ok()?;
        let s = wide_to_string(&target);
        if s.is_empty() {
            None
        } else {
            Some((s, 0))
        }
    }
}

fn wide_to_string(buf: &[u16]) -> String {
    let len = buf.iter().position(|c| *c == 0).unwrap_or(buf.len());
    String::from_utf16_lossy(&buf[..len])
}

fn pwstr_to_string(p: windows::core::PWSTR) -> String {
    if p.is_null() {
        return String::new();
    }
    unsafe {
        let mut len = 0usize;
        while *p.as_ptr().offset(len as isize) != 0 {
            len += 1;
        }
        String::from_utf16_lossy(std::slice::from_raw_parts(p.as_ptr(), len))
    }
}

fn wide0(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

fn extract_hicon_path(path: &str, index: i32) -> Option<Bitmap> {
    use windows::Win32::UI::WindowsAndMessaging::{DestroyIcon, PrivateExtractIconsW, HICON};
    let wide = wide0(path);
    let mut buf = [0u16; 260];
    let n = wide.len().min(259);
    buf[..n].copy_from_slice(&wide[..n]);
    let mut hicons = [HICON::default(); 1];
    let got = unsafe { PrivateExtractIconsW(&buf, index, 256, 256, Some(&mut hicons), None, 0) };
    if got == 0 {
        return extract_via_shgetfileinfo(path);
    }
    let bm = icon_to_rgba(hicons[0]);
    unsafe {
        let _ = DestroyIcon(hicons[0]);
    }
    bm.or_else(|| extract_via_shgetfileinfo(path))
}

/// Last resort: 32px shell icon.
fn extract_via_shgetfileinfo(path: &str) -> Option<Bitmap> {
    use windows::Win32::UI::Shell::{SHGetFileInfoW, SHFILEINFOW, SHGFI_ICON};
    use windows::Win32::Storage::FileSystem::FILE_ATTRIBUTE_NORMAL;
    use windows::Win32::UI::WindowsAndMessaging::DestroyIcon;
    let wide = wide0(path);
    let mut info = SHFILEINFOW::default();
    let ok = unsafe {
        SHGetFileInfoW(
            windows::core::PCWSTR(wide.as_ptr()),
            FILE_ATTRIBUTE_NORMAL,
            Some(&mut info as *mut _ as *mut _),
            std::mem::size_of::<SHFILEINFOW>() as u32,
            SHGFI_ICON,
        )
    };
    if ok == 0 || info.hIcon.is_invalid() {
        return None;
    }
    let bm = icon_to_rgba(info.hIcon);
    unsafe {
        let _ = DestroyIcon(info.hIcon);
    }
    bm
}

/// HICON -> premultiplied RGBA Bitmap, fixing legacy icons whose alpha is 0
/// by consulting the AND mask.
fn icon_to_rgba(hicon: windows::Win32::UI::WindowsAndMessaging::HICON) -> Option<Bitmap> {
        use windows::Win32::Graphics::Gdi::{
        CreateCompatibleDC, DeleteDC, DeleteObject, GetDIBits, GetObjectW, BITMAP, BITMAPINFO,
        BITMAPINFOHEADER, BI_RGB, DIB_RGB_COLORS,
    };
    use windows::Win32::UI::WindowsAndMessaging::{GetIconInfo, ICONINFO};

    unsafe {
        let mut info = ICONINFO::default();
        GetIconInfo(hicon, &mut info).ok()?;
        let color_bm = info.hbmColor;
        let mask_bm = info.hbmMask;

        let hdc = CreateCompatibleDC(None);
        let mut bmp = BITMAP::default();
        let has_color = !color_bm.is_invalid();
        let mut w = 0i32;
        let mut h = 0i32;
        if has_color {
            let got = GetObjectW(
                color_bm.into(),
                std::mem::size_of::<BITMAP>() as i32,
                Some(&mut bmp as *mut _ as *mut _),
            );
            if got != 0 {
                w = bmp.bmWidth;
                h = bmp.bmHeight;
            }
        } else if !mask_bm.is_invalid() {
            let got = GetObjectW(
                mask_bm.into(),
                std::mem::size_of::<BITMAP>() as i32,
                Some(&mut bmp as *mut _ as *mut _),
            );
            if got != 0 {
                w = bmp.bmWidth;
                h = bmp.bmHeight / 2; // mask holds color+mask stacked
            }
        }
        if w <= 0 || h <= 0 {
            let _ = DeleteDC(hdc);
            return None;
        }

        // Color bits (32bpp, top-down).
        let mut color: Vec<[u8; 4]> = Vec::new();
        if has_color {
            let mut bmi = BITMAPINFO::default();
            bmi.bmiHeader.biSize = std::mem::size_of::<BITMAPINFOHEADER>() as u32;
            bmi.bmiHeader.biWidth = w;
            bmi.bmiHeader.biHeight = -h;
            bmi.bmiHeader.biPlanes = 1;
            bmi.bmiHeader.biBitCount = 32;
            bmi.bmiHeader.biCompression = BI_RGB.0;
            let mut buf = vec![0u8; (w * h * 4) as usize];
            let got = GetDIBits(
                hdc,
                color_bm,
                0,
                h as u32,
                Some(buf.as_mut_ptr() as *mut _),
                &mut bmi,
                DIB_RGB_COLORS,
            );
            if got != 0 {
                // Keep the DIB's BGRA order; the canvas surface is BGRA too.
                color = buf
                    .chunks_exact(4)
                    .map(|c| [c[0], c[1], c[2], c[3]])
                    .collect();
            }
        }

        // Mask bits (1bpp, rows DWORD-aligned). Height doubles for color icons.
        let mut mask: Vec<bool> = Vec::new();
        if !mask_bm.is_invalid() {
            let mut mb = BITMAP::default();
            let got = GetObjectW(
                mask_bm.into(),
                std::mem::size_of::<BITMAP>() as i32,
                Some(&mut mb as *mut _ as *mut _),
            );
            if got != 0 {
                let mh = mb.bmHeight;
                let mw = mb.bmWidth;
                let stride = ((mw + 31) / 32) * 4;
                let mut buf = vec![0u8; (stride * mh) as usize];
                let mut bmi = BITMAPINFO::default();
                bmi.bmiHeader.biSize = std::mem::size_of::<BITMAPINFOHEADER>() as u32;
                bmi.bmiHeader.biWidth = mw;
                bmi.bmiHeader.biHeight = -mh;
                bmi.bmiHeader.biPlanes = 1;
                bmi.bmiHeader.biBitCount = 1;
                bmi.bmiHeader.biCompression = BI_RGB.0;
                let got = GetDIBits(
                    hdc,
                    mask_bm,
                    0,
                    mh as u32,
                    Some(buf.as_mut_ptr() as *mut _),
                    &mut bmi,
                    DIB_RGB_COLORS,
                );
                if got != 0 {
                    // Keep only the first `h` rows (mask part).
                    for y in 0..h as usize {
                        for x in 0..w as usize {
                            let byte = buf[y * stride as usize + x / 8];
                            // MSB first.
                            let bit = (byte >> (7 - (x % 8))) & 1;
                            mask.push(bit == 0); // 0 = opaque
                        }
                    }
                }
            }
        }

        // Legacy alpha fix.
        let all_zero = color.iter().all(|p| p[3] == 0);
        let mut px = Vec::with_capacity((w * h) as usize);
        for y in 0..h as usize {
            for x in 0..w as usize {
                let i = y * w as usize + x;
                let mut p = color.get(i).copied().unwrap_or([0, 0, 0, 0]);
                if all_zero {
                    let a = mask.get(i).copied().unwrap_or(true);
                    p[3] = if a { 255 } else { 0 };
                }
                px.push(crate::util::premultiply(p));
            }
        }

        let _ = DeleteObject(color_bm.into());
        let _ = DeleteObject(mask_bm.into());
        let _ = DeleteDC(hdc);
        Some(Bitmap { w, h, px })
    }
}

/// Box-filter mip chain (halving each step) for clean bilinear downscale.
pub fn build_mips(bm: Bitmap) -> MipSet {
    let mut levels = vec![bm];
    loop {
        let cur = levels.last().unwrap();
        if cur.w <= 32 || cur.h <= 32 {
            break;
        }
        let nw = (cur.w / 2).max(1);
        let nh = (cur.h / 2).max(1);
        let mut px = vec![[0, 0, 0, 0]; (nw * nh) as usize];
        for y in 0..nh {
            for x in 0..nw {
                let x0 = (x * 2) as usize;
                let y0 = (y * 2) as usize;
                let w = cur.w as usize;
                let mut acc = [0u32; 4];
                for (dy, dx) in [(0usize, 0usize), (0, 1), (1, 0), (1, 1)] {
                    let p = cur.px[(y0 + dy) * w + x0 + dx];
                    for i in 0..4 {
                        acc[i] += p[i] as u32;
                    }
                }
                px[(y * nw + x) as usize] = [
                    (acc[0] / 4) as u8,
                    (acc[1] / 4) as u8,
                    (acc[2] / 4) as u8,
                    (acc[3] / 4) as u8,
                ];
            }
        }
        levels.push(Bitmap { w: nw, h: nh, px });
    }
    MipSet { levels }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn spec_split() {
        assert_eq!(split_spec(r"C:\a.dll,3"), (r"C:\a.dll".into(), 3));
        assert_eq!(split_spec(r"C:\a.dll"), (r"C:\a.dll".into(), 0));
        // Not a numeric tail: keep whole path.
        assert_eq!(
            split_spec(r"D:\app,tools"),
            (r"D:\app,tools".into(),
            0)
        );
    }

    #[test]
    fn mips_halve() {
        let bm = Bitmap::new(64, 64);
        let m = build_mips(bm);
        let ws: Vec<i32> = m.levels.iter().map(|l| l.w).collect();
        assert_eq!(ws, vec![64, 32]);
        assert_eq!(m.pick(20).w, 32);
        assert_eq!(m.pick(40).w, 64);
        assert_eq!(m.pick(8).w, 32);
    }
}
