use lowk_types::{AppError, CaptureMonitors, ErrorCode, Rect, Result};

pub mod area;
pub mod frames;
pub mod geometry;
#[cfg(target_os = "macos")]
mod mac;
pub mod prep;
#[cfg(target_os = "macos")]
pub use mac::{grab_scaled, keep_window_titled, last_grab_json, SckGrab, SckSampler};
#[cfg(all(target_os = "macos", feature = "qa"))]
pub use mac::film;
#[cfg(windows)]
mod win;

pub struct DisplayShot {
    pub primary: bool,
    pub rgba: Vec<u8>,
    pub width: u32,
    pub height: u32,
}

#[derive(Debug, Clone)]
pub struct CapturedShot {
    pub id: u64,
    pub index: u32,
    pub primary: bool,
    pub width: u32,
    pub height: u32,
    pub png: std::sync::Arc<Vec<u8>>,
    pub send: lowk_types::SentImage,
    pub thumb: String,
}

pub const MAX_EDGE: u32 = 2048;
pub const THUMB_W: u32 = 160;

pub fn select_displays(
    displays: &[Rect],
    mode: CaptureMonitors,
    focus: Option<Rect>,
    mouse: Option<(f64, f64)>,
) -> Vec<usize> {
    if displays.is_empty() {
        return vec![];
    }
    let primary = displays
        .iter()
        .position(|d| d.x == 0.0 && d.y == 0.0)
        .unwrap_or(0);
    match mode {
        CaptureMonitors::All => (0..displays.len()).collect(),
        CaptureMonitors::Primary => vec![primary],
        CaptureMonitors::Active => {
            if let Some(i) = focus.and_then(|f| geometry::pick_display(&f, displays)) {
                return vec![i];
            }
            if let Some((mx, my)) = mouse {
                if let Some(i) = displays
                    .iter()
                    .position(|d| mx >= d.x && mx < d.x + d.w && my >= d.y && my < d.y + d.h)
                {
                    return vec![i];
                }
            }
            vec![primary]
        }
    }
}

pub fn capture_all(
    own_windows: &[isize],
    mode: CaptureMonitors,
    mouse: Option<(f64, f64)>,
) -> Result<Vec<CapturedShot>> {
    #[cfg(target_os = "macos")]
    let raw = {
        let _ = own_windows;
        mac::capture_displays(MAX_EDGE, mode, mouse)?
    };
    #[cfg(windows)]
    let raw = win::capture_displays(MAX_EDGE, own_windows, mode, mouse)?;
    #[cfg(not(any(target_os = "macos", windows)))]
    {
        let _ = (own_windows, mode, mouse);
        Err(AppError::new(ErrorCode::Unsupported))
    }
    #[cfg(any(target_os = "macos", windows))]
    {
        raw.into_iter()
            .enumerate()
            .map(|(i, d)| encode_shot(i as u32, d))
            .collect()
    }
}

pub fn capture_area(own_windows: &[isize], rect: Rect) -> Result<CapturedShot> {
    if rect.w < 4.0 || rect.h < 4.0 {
        return Err(AppError::new(ErrorCode::InvalidArgument).with_detail("area too small"));
    }
    #[cfg(target_os = "macos")]
    let raw = {
        let _ = own_windows;
        mac::capture_rect(rect, MAX_EDGE)?
    };
    #[cfg(windows)]
    let raw = win::capture_area(rect, MAX_EDGE, own_windows)?;
    #[cfg(not(any(target_os = "macos", windows)))]
    {
        let _ = own_windows;
        Err(AppError::new(ErrorCode::Unsupported))
    }
    #[cfg(any(target_os = "macos", windows))]
    {
        encode_shot(0, raw)
    }
}

pub fn encode_shot(index: u32, d: DisplayShot) -> Result<CapturedShot> {
    let (png, send) = std::thread::scope(|s| {
        let send = s.spawn(|| prep::prepare_rgba(&d.rgba, d.width, d.height, prep::SEND_EDGE));
        let png = encode_png(&d.rgba, d.width, d.height);
        (png, send.join())
    });
    let png = png?;
    let send = send.map_err(|_| AppError::new(ErrorCode::Unknown).with_detail("prepare panicked"))??;
    let tw = THUMB_W.min(d.width).max(1);
    let th = ((u64::from(d.height) * u64::from(tw) / u64::from(d.width.max(1))) as u32).max(1);
    let small = fit(&d.rgba, d.width, d.height, tw, th);
    let thumb = format!("data:image/png;base64,{}", base64(&encode_png(&small, tw, th)?));
    Ok(CapturedShot {
        id: 0,
        index,
        primary: d.primary,
        width: d.width,
        height: d.height,
        png: std::sync::Arc::new(png),
        send: lowk_types::SentImage {
            id: 0,
            ext: send.ext,
            bytes: std::sync::Arc::new(send.bytes),
            width: send.width,
            height: send.height,
        },
        thumb,
    })
}

fn fit(px: &[u8], iw: u32, ih: u32, ow: u32, oh: u32) -> Vec<u8> {
    let mut out = Vec::with_capacity((ow * oh * 4) as usize);
    for y in 0..oh {
        for x in 0..ow {
            let (sx, sy) = (x * iw / ow, y * ih / oh);
            let i = ((sy * iw + sx) * 4) as usize;
            out.extend_from_slice(&px[i..i + 4]);
        }
    }
    out
}

pub fn encode_png(rgba: &[u8], w: u32, h: u32) -> Result<Vec<u8>> {
    let bad = |e: png::EncodingError| AppError::new(ErrorCode::Unknown).with_detail(format!("png: {e}"));
    let mut out = Vec::new();
    let mut enc = png::Encoder::new(&mut out, w, h);
    enc.set_color(png::ColorType::Rgba);
    enc.set_depth(png::BitDepth::Eight);
    enc.set_compression(png::Compression::Fast);
    let mut wr = enc.write_header().map_err(bad)?;
    wr.write_image_data(rgba).map_err(bad)?;
    wr.finish().map_err(bad)?;
    Ok(out)
}

pub fn base64(b: &[u8]) -> String {
    const T: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut s = String::with_capacity(b.len().div_ceil(3) * 4);
    for c in b.chunks(3) {
        let n = (u32::from(c[0]) << 16)
            | (u32::from(*c.get(1).unwrap_or(&0)) << 8)
            | u32::from(*c.get(2).unwrap_or(&0));
        s.push(T[(n >> 18) as usize & 63] as char);
        s.push(T[(n >> 12) as usize & 63] as char);
        s.push(if c.len() > 1 {
            T[(n >> 6) as usize & 63] as char
        } else {
            '='
        });
        s.push(if c.len() > 2 {
            T[n as usize & 63] as char
        } else {
            '='
        });
    }
    s
}

#[cfg(test)]
mod tests {
    use super::*;

    fn r(x: f64, y: f64, w: f64, h: f64) -> Rect {
        Rect { x, y, w, h }
    }

    #[test]
    fn display_selection() {
        let d = [
            r(1920.0, 0.0, 1920.0, 1080.0),
            r(0.0, 0.0, 1920.0, 1080.0),
            r(-1280.0, 0.0, 1280.0, 1024.0),
        ];
        let m = CaptureMonitors::Active;
        assert_eq!(
            select_displays(&d, CaptureMonitors::All, None, None),
            vec![0, 1, 2]
        );
        assert_eq!(select_displays(&d, CaptureMonitors::Primary, None, None), vec![1]);
        assert_eq!(
            select_displays(&d, m, Some(r(-900.0, 100.0, 1000.0, 600.0)), Some((1000.0, 10.0))),
            vec![2]
        );
        assert_eq!(select_displays(&d, m, None, Some((2500.0, 500.0))), vec![0]);
        assert_eq!(
            select_displays(&d, m, Some(r(9000.0, 9000.0, 10.0, 10.0)), Some((5.0, 5.0))),
            vec![1]
        );
        assert_eq!(select_displays(&d, m, None, None), vec![1]);
        assert_eq!(select_displays(&d, m, None, Some((-5000.0, 0.0))), vec![1]);
        assert!(select_displays(&[], m, None, None).is_empty());
        assert_eq!(
            select_displays(
                &[r(100.0, 0.0, 800.0, 600.0)],
                CaptureMonitors::Primary,
                None,
                None
            ),
            vec![0]
        );
    }

    #[test]
    fn base64_rfc_vectors() {
        assert_eq!(base64(b""), "");
        assert_eq!(base64(b"f"), "Zg==");
        assert_eq!(base64(b"fo"), "Zm8=");
        assert_eq!(base64(b"foo"), "Zm9v");
        assert_eq!(base64(b"foobar"), "Zm9vYmFy");
    }

    #[test]
    fn shot_encodes_png_and_thumbnail() {
        let rgba = vec![200u8; 640 * 400 * 4];
        let s = encode_shot(
            0,
            DisplayShot {
                primary: true,
                rgba,
                width: 640,
                height: 400,
            },
        )
        .unwrap();
        assert_eq!(&s.png[1..4], b"PNG");
        assert_eq!((s.send.width, s.send.height), (640, 400));
        assert!(s.thumb.starts_with("data:image/png;base64,"));
        assert_eq!((s.width, s.height), (640, 400));
    }
}
