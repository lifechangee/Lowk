pub(crate) fn rgba(color: Option<&[u8]>, mask: &[u8]) -> Vec<u8> {
    let Some(color) = color else {
        let (and, xor) = mask.split_at(mask.len() / 2);
        return and
            .chunks_exact(4)
            .zip(xor.chunks_exact(4))
            .flat_map(|(a, x)| match (a[0] != 0, x[0] != 0) {
                (true, false) => [0, 0, 0, 0],
                (true, true) => [0, 0, 0, 255],
                (false, _) => [x[2], x[1], x[0], 255],
            })
            .collect();
    };
    let has_alpha = color.chunks_exact(4).any(|p| p[3] != 0);
    color
        .chunks_exact(4)
        .zip(mask.chunks_exact(4))
        .flat_map(|(c, m)| {
            let a = match (has_alpha, m[0]) {
                (true, _) => c[3],
                (false, 0) => 255,
                (false, _) => 0,
            };
            [c[2], c[1], c[0], a]
        })
        .collect()
}

#[cfg(windows)]
pub(crate) use win32::of_exe;

#[cfg(windows)]
mod win32 {
    use std::collections::HashMap;
    use std::sync::{Mutex, OnceLock};
    use windows::Win32::Graphics::Gdi::{
        CreateCompatibleDC, DeleteDC, DeleteObject, GetDIBits, GetObjectW, BITMAP, BITMAPINFO,
        BITMAPINFOHEADER, DIB_RGB_COLORS, HBITMAP, HDC,
    };
    use windows::Win32::UI::WindowsAndMessaging::{
        DestroyIcon, GetIconInfo, PrivateExtractIconsW, HICON, ICONINFO,
    };

    const SIZE: i32 = 64;

    pub(crate) fn of_exe(exe: &str) -> Option<String> {
        static CACHE: OnceLock<Mutex<HashMap<String, Option<String>>>> = OnceLock::new();
        let cache = CACHE.get_or_init(Default::default);
        if let Some(c) = cache.lock().unwrap().get(exe) {
            return c.clone();
        }
        let r = extract(exe);
        cache.lock().unwrap().insert(exe.to_string(), r.clone());
        r
    }

    fn extract(exe: &str) -> Option<String> {
        let mut path = [0u16; 260];
        let wide: Vec<u16> = exe.encode_utf16().collect();
        if wide.is_empty() || wide.len() >= path.len() {
            return None;
        }
        path[..wide.len()].copy_from_slice(&wide);
        let mut icons = [HICON::default()];
        // SAFETY: `path` is NUL-terminated and `icons` has room for the one icon asked for.
        let n = unsafe { PrivateExtractIconsW(&path, 0, SIZE, SIZE, Some(&mut icons), None, 0) };
        if n == 0 || n == u32::MAX || icons[0].is_invalid() {
            return None;
        }
        let r = png_b64(icons[0]);
        // SAFETY: the icon was created for us above and is not used afterwards.
        let _ = unsafe { DestroyIcon(icons[0]) };
        r
    }

    fn png_b64(icon: HICON) -> Option<String> {
        let mut info = ICONINFO::default();
        // SAFETY: `icon` is a live icon and `info` is a writable ICONINFO.
        unsafe { GetIconInfo(icon, &mut info) }.ok()?;
        // SAFETY: creating a memory DC has no preconditions.
        let dc = unsafe { CreateCompatibleDC(None) };
        let mask = bits(dc, info.hbmMask);
        let color = (!info.hbmColor.is_invalid()).then(|| bits(dc, info.hbmColor));
        // SAFETY: the DC and both bitmaps belong to us and are not used afterwards.
        unsafe {
            let _ = DeleteDC(dc);
            let _ = DeleteObject(info.hbmColor.into());
            let _ = DeleteObject(info.hbmMask.into());
        }
        let (w, mask_h, mask) = mask?;
        let (h, rgba) = match color {
            Some(c) => {
                let (cw, ch, c) = c?;
                if (cw, ch) != (w, mask_h) {
                    return None;
                }
                (ch, super::rgba(Some(&c), &mask))
            }
            None => (mask_h / 2, super::rgba(None, &mask)),
        };
        let mut out = Vec::new();
        let mut enc = png::Encoder::new(&mut out, w, h);
        enc.set_color(png::ColorType::Rgba);
        enc.set_depth(png::BitDepth::Eight);
        enc.write_header().ok()?.write_image_data(&rgba).ok()?;
        use base64::Engine;
        Some(base64::engine::general_purpose::STANDARD.encode(out))
    }

    fn bits(dc: HDC, bmp: HBITMAP) -> Option<(u32, u32, Vec<u8>)> {
        let mut b = BITMAP::default();
        let size = size_of::<BITMAP>() as i32;
        // SAFETY: `b` is a writable BITMAP of exactly `size` bytes.
        let got = unsafe { GetObjectW(bmp.into(), size, Some((&raw mut b).cast())) };
        if got == 0 || !(1..=256).contains(&b.bmWidth) || !(1..=512).contains(&b.bmHeight) {
            return None;
        }
        let mut bi = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: b.bmWidth,
                biHeight: -b.bmHeight,
                biPlanes: 1,
                biBitCount: 32,
                ..Default::default()
            },
            ..Default::default()
        };
        let mut buf = vec![0u8; b.bmWidth as usize * b.bmHeight as usize * 4];
        // SAFETY: `buf` holds the whole 32-bit image described by `bi`; `bmp` is not selected into any DC.
        let lines = unsafe {
            GetDIBits(
                dc,
                bmp,
                0,
                b.bmHeight as u32,
                Some(buf.as_mut_ptr().cast()),
                &mut bi,
                DIB_RGB_COLORS,
            )
        };
        (lines == b.bmHeight).then_some((b.bmWidth as u32, b.bmHeight as u32, buf))
    }
}

#[cfg(test)]
mod tests {
    use super::rgba;

    const WHITE: [u8; 4] = [255, 255, 255, 0];
    const BLACK: [u8; 4] = [0, 0, 0, 0];

    #[test]
    fn swaps_channels_and_keeps_alpha() {
        let color = [[10, 20, 30, 128], [10, 20, 30, 0]].concat();
        let got = rgba(Some(&color), &[BLACK, BLACK].concat());
        assert_eq!(got, [[30, 20, 10, 128], [30, 20, 10, 0]].concat());
    }

    #[test]
    fn empty_alpha_comes_from_the_mask() {
        let color = [[10, 20, 30, 0], [0, 0, 0, 0]].concat();
        let got = rgba(Some(&color), &[BLACK, WHITE].concat());
        assert_eq!(got, [[30, 20, 10, 255], [0, 0, 0, 0]].concat());
    }

    #[test]
    fn mask_only_icon_uses_both_halves() {
        let and = [BLACK, BLACK, WHITE, WHITE].concat();
        let xor = [BLACK, WHITE, BLACK, WHITE].concat();
        let got = rgba(None, &[and, xor].concat());
        let want = [[0, 0, 0, 255], [255, 255, 255, 255], [0, 0, 0, 0], [0, 0, 0, 255]];
        assert_eq!(got, want.concat());
    }
}
