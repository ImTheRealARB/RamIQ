//! What a program file says about itself: name, maker and icon, plus device-path translation.
//! Runs on a worker thread only, since each question reads the file from disk.

use super::*;
use windows_sys::Win32::Graphics::Gdi::{
    CreateCompatibleDC, DeleteDC, DeleteObject, GetDIBits, GetObjectW, BITMAP, BITMAPINFO,
    BITMAPINFOHEADER, BI_RGB, DIB_RGB_COLORS, HBITMAP,
};

/// Translates kernel device paths (`\Device\HarddiskVolume3\Windows\...`) to drive letters.
/// Built once per scan, because asking Windows for every path would be wasteful.
pub struct DriveMap(Vec<(String, String)>);

impl DriveMap {
    pub fn read() -> Self {
        let mask = unsafe { GetLogicalDrives() };
        let mut map = Vec::new();
        for idx in (0..26u8).filter(|i| mask & (1 << i) != 0) {
            let letter = format!("{}:", (b'A' + idx) as char);
            let mut buf = [0u16; 512];
            let len = unsafe {
                QueryDosDeviceW(to_wide(&letter).as_ptr(), buf.as_mut_ptr(), buf.len() as u32)
            };
            if len > 0 {
                map.push((format!("{}\\", from_wide_slice(&buf)), format!("{letter}\\")));
            }
        }
        Self(map)
    }

    /// `None` when the path is on no known drive (a mounted image, a network volume).
    pub fn to_dos_path(&self, device_path: &str) -> Option<String> {
        self.0.iter().find_map(|(device, drive)| {
            let head = device_path.get(..device.len())?;
            head.eq_ignore_ascii_case(device).then(|| format!("{drive}{}", &device_path[device.len()..]))
        })
    }
}

/// One text field ("FileDescription", "CompanyName") from a file's version details.
pub fn version_string(path: &str, field: &str) -> Option<String> {
    let wide = to_wide(path);
    unsafe {
        let size = GetFileVersionInfoSizeW(wide.as_ptr(), null_mut());
        if size == 0 {
            return None;
        }
        // u32 storage keeps the block aligned for the structs inside it.
        let mut block = vec![0u32; (size as usize).div_ceil(4)];
        if GetFileVersionInfoW(wide.as_ptr(), 0, size, block.as_mut_ptr().cast()) == 0 {
            return None;
        }
        let query = |name: &str| -> Option<(*const u16, usize)> {
            let mut ptr = null_mut();
            let mut len = 0u32;
            let ok = VerQueryValueW(block.as_ptr().cast(), to_wide(name).as_ptr(), &mut ptr, &mut len);
            (ok != 0 && !ptr.is_null() && len > 0).then_some((ptr as *const u16, len as usize))
        };
        // The first translation is the file's own language; the fixed pair covers files that name none.
        let mut languages = Vec::new();
        if let Some((ptr, bytes)) = query(r"\VarFileInfo\Translation") {
            if bytes >= 4 {
                languages.push((read_unaligned(ptr), read_unaligned(ptr.add(1))));
            }
        }
        languages.extend([(0x0409, 0x04B0), (0x0409, 0x04E4)]);
        languages.into_iter().find_map(|(lang, page)| {
            let (ptr, len) = query(&format!(r"\StringFileInfo\{lang:04x}{page:04x}\{field}"))?;
            let text = from_wide_slice(std::slice::from_raw_parts(ptr, len));
            let text = text.trim();
            (!text.is_empty()).then(|| text.to_string())
        })
    }
}

/// An icon as plain pixels: RGBA, top row first, colours not multiplied by alpha.
#[derive(Clone, PartialEq, Eq)]
pub struct IconPixels {
    pub width: usize,
    pub height: usize,
    pub rgba: Vec<u8>,
}

/// The program's own icon, as close to `size` pixels as the file offers. `None` when it has none.
pub fn file_icon(path: &str, size: i32) -> Option<IconPixels> {
    let mut icon: HICON = null_mut();
    unsafe {
        let found =
            PrivateExtractIconsW(to_wide(path).as_ptr(), 0, size, size, &mut icon, null_mut(), 1, 0);
        if found == 0 || found == u32::MAX || icon.is_null() {
            return None;
        }
        let pixels = icon_pixels(icon);
        DestroyIcon(icon);
        pixels
    }
}

unsafe fn icon_pixels(icon: HICON) -> Option<IconPixels> {
    let mut info: ICONINFO = std::mem::zeroed();
    if GetIconInfo(icon, &mut info) == 0 {
        return None;
    }
    // Black-and-white icons have no colour bitmap; they are too rare to be worth decoding.
    let pixels = if info.hbmColor.is_null() { None } else { decode(info.hbmColor, info.hbmMask) };
    // GetIconInfo hands out copies that the caller must delete.
    if !info.hbmColor.is_null() {
        DeleteObject(info.hbmColor);
    }
    if !info.hbmMask.is_null() {
        DeleteObject(info.hbmMask);
    }
    pixels
}

unsafe fn decode(color: HBITMAP, mask: HBITMAP) -> Option<IconPixels> {
    let mut bitmap: BITMAP = std::mem::zeroed();
    if GetObjectW(color, size_of::<BITMAP>() as i32, (&mut bitmap as *mut BITMAP).cast()) == 0 {
        return None;
    }
    let (width, height) = (bitmap.bmWidth, bitmap.bmHeight);
    if !(1..=512).contains(&width) || !(1..=512).contains(&height) {
        return None;
    }
    let mut rgba = read_bitmap(color, width, height)?;
    // Icons from before Windows XP carry no alpha: every byte is 0 and the mask says what shows.
    if rgba.chunks_exact(4).all(|px| px[3] == 0) {
        let mask = read_bitmap(mask, width, height)?;
        for (px, m) in rgba.chunks_exact_mut(4).zip(mask.chunks_exact(4)) {
            px[3] = if m[0] == 0 { 255 } else { 0 };
        }
    }
    Some(IconPixels { width: width as usize, height: height as usize, rgba })
}

/// Copies a bitmap out of Windows as 32-bit RGBA.
unsafe fn read_bitmap(bitmap: HBITMAP, width: i32, height: i32) -> Option<Vec<u8>> {
    let mut info: BITMAPINFO = std::mem::zeroed();
    info.bmiHeader = BITMAPINFOHEADER {
        biSize: size_of::<BITMAPINFOHEADER>() as u32,
        biWidth: width,
        biHeight: -height, // negative = top row first
        biPlanes: 1,
        biBitCount: 32,
        biCompression: BI_RGB,
        ..std::mem::zeroed()
    };
    let mut pixels = vec![0u8; width as usize * height as usize * 4];
    let dc = CreateCompatibleDC(null_mut());
    if dc.is_null() {
        return None;
    }
    let rows = GetDIBits(dc, bitmap, 0, height as u32, pixels.as_mut_ptr().cast(), &mut info, DIB_RGB_COLORS);
    DeleteDC(dc);
    if rows != height {
        return None;
    }
    for px in pixels.chunks_exact_mut(4) {
        px.swap(0, 2); // Windows stores blue first
    }
    Some(pixels)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn explorer_has_a_name_a_maker_and_an_icon() {
        let path = format!(r"{}\explorer.exe", std::env::var("SystemRoot").unwrap());
        assert!(version_string(&path, "FileDescription").is_some());
        assert!(version_string(&path, "CompanyName").unwrap().contains("Microsoft"));
        let icon = file_icon(&path, 32).expect("explorer has an icon");
        assert_eq!(icon.rgba.len(), icon.width * icon.height * 4);
        assert!(icon.rgba.chunks_exact(4).any(|p| p[3] > 0), "something is visible");
        assert!(version_string(r"C:\no\such\file.exe", "CompanyName").is_none());
    }

    #[test]
    fn this_process_path_translates_to_a_drive_letter() {
        let raw = process_image_path(std::process::id()).expect("own path");
        let dos = DriveMap::read().to_dos_path(&raw).expect("on a lettered drive");
        assert!(std::path::Path::new(&dos).exists(), "{dos}");
    }
}
