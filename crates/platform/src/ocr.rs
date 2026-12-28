//! Offline local OCR using Windows' built-in WinRT OcrEngine (zero external models, zero network).
use crate::image::Pixels;
use windows::core::{Result, HSTRING};
use windows::Globalization::Language;
use windows::Graphics::Imaging::{BitmapAlphaMode, BitmapPixelFormat, SoftwareBitmap};
use windows::Media::Ocr::OcrEngine;
use windows::Storage::Streams::DataWriter;
use windows::Win32::System::WinRT::{RoInitialize, RoUninitialize, RO_INIT_MULTITHREADED};

/// Recognizes text inside an opaque/premultiplied BGRA pixel buffer using the local Windows OCR engine.
/// Intended to run on a background worker thread (never the UI thread).
pub fn recognize(pixels: &Pixels) -> Option<String> {
    if pixels.w < 2 || pixels.h < 2 || pixels.bgra.len() < (pixels.w as usize).saturating_mul(pixels.h as usize).saturating_mul(4) {
        return None;
    }
    let init = unsafe { RoInitialize(RO_INIT_MULTITHREADED) };
    let out = recognize_inner(pixels).ok().flatten();
    if init.is_ok() {
        unsafe { RoUninitialize() };
    }
    out
}

fn recognize_inner(pixels: &Pixels) -> Result<Option<String>> {
    let max_dim = OcrEngine::MaxImageDimension().unwrap_or(2600).max(64);
    let opaque = flatten_over_white(pixels);
    let prepared = prepare_for_ocr(&opaque, max_dim);
    let bitmap = to_software_bitmap(&prepared)?;

    let primary = pick_engine(None)?;
    let primary_tag = primary.RecognizerLanguage().ok().and_then(|l| l.LanguageTag().ok()).map(|s| s.to_string()).unwrap_or_default();
    let mut text = run_engine(&primary, &bitmap)?;

    // On English-UI Windows that also has a Chinese OCR pack installed, try zh-Hans whenever
    // the primary pass was non-CJK and found no CJK text, keeping the richer output.
    if !primary_tag.to_ascii_lowercase().starts_with("zh") && !text.chars().any(is_cjk) {
        if let Ok(fallback) = pick_engine(Some("zh")) {
            if let Ok(alt) = run_engine(&fallback, &bitmap) {
                if alt.chars().any(is_cjk) || (text.is_empty() && !alt.is_empty()) {
                    text = alt;
                }
            }
        }
    }

    Ok((!text.is_empty()).then_some(text))
}

/// Flattens premultiplied BGRA onto opaque white so transparent PNGs with dark text stay readable.
fn flatten_over_white(p: &Pixels) -> Pixels {
    if p.bgra.as_chunks::<4>().0.iter().all(|q| q[3] == 255) {
        return p.clone();
    }
    let mut bgra = Vec::with_capacity(p.bgra.len());
    for q in p.bgra.as_chunks::<4>().0 {
        let rest = 255 - q[3];
        bgra.extend_from_slice(&[q[0].saturating_add(rest), q[1].saturating_add(rest), q[2].saturating_add(rest), 255]);
    }
    Pixels { w: p.w, h: p.h, bgra }
}

fn pick_engine(prefer_prefix: Option<&str>) -> Result<OcrEngine> {
    if let Some(prefix) = prefer_prefix {
        let langs = OcrEngine::AvailableRecognizerLanguages()?;
        for i in 0..langs.Size()? {
            let lang = langs.GetAt(i)?;
            let tag = lang.LanguageTag()?.to_string().to_ascii_lowercase();
            if tag.starts_with(prefix) {
                if let Ok(engine) = OcrEngine::TryCreateFromLanguage(&lang) {
                    return Ok(engine);
                }
            }
        }
        return Err(windows::core::Error::empty());
    }
    if let Ok(engine) = OcrEngine::TryCreateFromUserProfileLanguages() {
        return Ok(engine);
    }
    let langs = OcrEngine::AvailableRecognizerLanguages()?;
    let n = langs.Size()?;
    for prefix in ["zh-hans", "zh", "en"] {
        for i in 0..n {
            let lang = langs.GetAt(i)?;
            let tag = lang.LanguageTag()?.to_string().to_ascii_lowercase();
            if tag.starts_with(prefix) {
                if let Ok(engine) = OcrEngine::TryCreateFromLanguage(&lang) {
                    return Ok(engine);
                }
            }
        }
    }
    if n > 0 {
        let lang = langs.GetAt(0)?;
        return OcrEngine::TryCreateFromLanguage(&lang);
    }
    OcrEngine::TryCreateFromLanguage(&Language::CreateLanguage(&HSTRING::from("en-US"))?)
}

fn run_engine(engine: &OcrEngine, bitmap: &SoftwareBitmap) -> Result<String> {
    let result = engine.RecognizeAsync(bitmap)?.join()?;
    let lines = result.Lines()?;
    let mut out = Vec::new();
    for i in 0..lines.Size()? {
        let line = lines.GetAt(i)?;
        let words = line.Words()?;
        let mut tokens = Vec::with_capacity(words.Size()? as usize);
        for j in 0..words.Size()? {
            let w = words.GetAt(j)?.Text()?.to_string();
            if !w.is_empty() {
                tokens.push(w);
            }
        }
        let joined = join_words(&tokens);
        if !joined.is_empty() {
            out.push(joined);
        }
    }
    Ok(out.join("\n"))
}

fn to_software_bitmap(p: &Pixels) -> Result<SoftwareBitmap> {
    let writer = DataWriter::new()?;
    writer.WriteBytes(&p.bgra)?;
    let buffer = writer.DetachBuffer()?;
    SoftwareBitmap::CreateCopyWithAlphaFromBuffer(&buffer, BitmapPixelFormat::Bgra8, p.w as i32, p.h as i32, BitmapAlphaMode::Premultiplied)
}

/// Scales oversized crops within `OcrEngine::MaxImageDimension`, upscales tiny UI text crops 2x,
/// and adds a small edge-clamped margin so glyphs touching the crop border are never clipped.
fn prepare_for_ocr(p: &Pixels, max_dim: u32) -> Pixels {
    let base = if p.w.max(p.h) <= 420 && p.w.min(p.h) <= 160 && p.w.max(p.h) * 2 + 24 <= max_dim {
        upscale_2x(p)
    } else if p.w.max(p.h) > max_dim.saturating_sub(24).max(32) {
        let limit = max_dim.saturating_sub(24).max(32) as f32;
        let k = limit / p.w.max(p.h) as f32;
        p.shrink(((p.w as f32 * k).round() as u32).max(2), ((p.h as f32 * k).round() as u32).max(2))
    } else {
        p.clone()
    };
    pad_edge(&base, 12.min((max_dim.saturating_sub(base.w.max(base.h))) / 2))
}

fn upscale_2x(p: &Pixels) -> Pixels {
    let (sw, sh) = (p.w as usize, p.h as usize);
    let (dw, dh) = (sw * 2, sh * 2);
    let mut bgra = vec![0u8; dw * dh * 4];
    let sample = |x: usize, y: usize| -> [u8; 4] {
        let i = (y.min(sh - 1) * sw + x.min(sw - 1)) * 4;
        [p.bgra[i], p.bgra[i + 1], p.bgra[i + 2], 255]
    };
    for y in 0..dh {
        let sy = y / 2;
        let sy1 = (sy + 1).min(sh - 1);
        let fy = (y & 1) as u32;
        for x in 0..dw {
            let sx = x / 2;
            let sx1 = (sx + 1).min(sw - 1);
            let fx = (x & 1) as u32;
            let a = sample(sx, sy);
            let b = sample(sx1, sy);
            let c = sample(sx, sy1);
            let d = sample(sx1, sy1);
            let out = &mut bgra[(y * dw + x) * 4..(y * dw + x) * 4 + 4];
            for ch in 0..3 {
                let top = a[ch] as u32 * (2 - fx) + b[ch] as u32 * fx;
                let bot = c[ch] as u32 * (2 - fx) + d[ch] as u32 * fx;
                out[ch] = ((top * (2 - fy) + bot * fy + 2) / 4) as u8;
            }
            out[3] = 255;
        }
    }
    Pixels { w: dw as u32, h: dh as u32, bgra }
}

fn pad_edge(p: &Pixels, pad: u32) -> Pixels {
    if pad == 0 {
        return p.clone();
    }
    let (sw, sh, pad) = (p.w as usize, p.h as usize, pad as usize);
    let (dw, dh) = (sw + pad * 2, sh + pad * 2);
    let mut bgra = vec![0u8; dw * dh * 4];
    for y in 0..dh {
        let sy = y.saturating_sub(pad).min(sh - 1);
        let src_row = &p.bgra[sy * sw * 4..(sy + 1) * sw * 4];
        let dst_row = &mut bgra[y * dw * 4..(y + 1) * dw * 4];
        let left = &src_row[0..4];
        let right = &src_row[(sw - 1) * 4..sw * 4];
        for px in dst_row[..pad * 4].as_chunks_mut::<4>().0 {
            px.copy_from_slice(left);
            px[3] = 255;
        }
        dst_row[pad * 4..(pad + sw) * 4].copy_from_slice(src_row);
        for px in dst_row[(pad + sw) * 4..].as_chunks_mut::<4>().0 {
            px.copy_from_slice(right);
            px[3] = 255;
        }
    }
    Pixels { w: dw as u32, h: dh as u32, bgra }
}

fn is_cjk(c: char) -> bool {
    matches!(
        c as u32,
        0x3000..=0x303F // CJK symbols & punctuation
        | 0x3040..=0x30FF // Hiragana & Katakana
        | 0x3400..=0x4DBF // CJK Unified Ideographs Extension A
        | 0x4E00..=0x9FFF // CJK Unified Ideographs
        | 0xF900..=0xFAFF // CJK Compatibility Ideographs
        | 0xFF00..=0xFFEF // Fullwidth ASCII & punctuation
    )
}

/// Joins WinRT OcrWord tokens cleanly: strips Windows OCR's spurious spaces between CJK glyphs
/// while keeping normal spaces between Latin/numeric words.
pub fn join_words(words: &[String]) -> String {
    let mut out = String::new();
    let mut prev_last: Option<char> = None;
    for raw in words {
        let w = raw.trim();
        if w.is_empty() {
            continue;
        }
        let first = w.chars().next().unwrap();
        if let Some(prev) = prev_last {
            let omit_space = is_cjk(prev) || is_cjk(first) || matches!(first, '.' | ',' | ':' | ';' | '!' | '?' | ')' | ']' | '}') || matches!(prev, '(' | '[' | '{');
            if !omit_space {
                out.push(' ');
            }
        }
        out.push_str(w);
        prev_last = w.chars().last();
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn join_words_removes_cjk_spaces_and_preserves_latin_spaces() {
        let s = |v: &[&str]| v.iter().map(|x| (*x).to_string()).collect::<Vec<_>>();
        assert_eq!(join_words(&s(&["你", "好", "，", "世", "界", "！"])), "你好，世界！");
        assert_eq!(join_words(&s(&["Hello", "World", "2026"])), "Hello World 2026");
        assert_eq!(join_words(&s(&["截", "图", "工", "具", "Monolith", "v1.0", "已", "就", "绪"])), "截图工具Monolith v1.0已就绪");
        assert_eq!(join_words(&s(&["Error", ":", "502", "Bad", "Gateway"])), "Error: 502 Bad Gateway");
        assert_eq!(join_words(&s(&["2026", "年", "12", "月", "28", "日"])), "2026年12月28日");
        assert_eq!(join_words(&s(&[])), "");
    }

    #[test]
    fn prepare_for_ocr_upscales_small_and_shrinks_huge_within_limit() {
        let small = Pixels { w: 80, h: 24, bgra: [240, 240, 240, 255].repeat(80 * 24) };
        let prep_s = prepare_for_ocr(&small, 2600);
        assert_eq!((prep_s.w, prep_s.h), (160 + 24, 48 + 24));

        let huge = Pixels { w: 4000, h: 1000, bgra: [120, 120, 120, 255].repeat(4000 * 1000) };
        let prep_h = prepare_for_ocr(&huge, 2600);
        assert!(prep_h.w <= 2600 && prep_h.h <= 2600);
    }

    #[test]
    fn windows_ocr_recognizes_rendered_text_locally() {
        use windows::Win32::Graphics::Gdi::*;
        let (w, h) = (420i32, 100i32);
        let pixels = unsafe {
            let screen = GetDC(None);
            let dc = CreateCompatibleDC(Some(screen));
            let bmp = CreateCompatibleBitmap(screen, w, h);
            let old_bmp = SelectObject(dc, bmp.into());
            let bg = CreateSolidBrush(windows::Win32::Foundation::COLORREF(0x00ff_ffff));
            let rc = windows::Win32::Foundation::RECT { left: 0, top: 0, right: w, bottom: h };
            FillRect(dc, &rc, bg);
            let _ = DeleteObject(bg.into());
            let font = CreateFontW(-42, 0, 0, 0, 600, 0, 0, 0, DEFAULT_CHARSET, OUT_DEFAULT_PRECIS, CLIP_DEFAULT_PRECIS, ANTIALIASED_QUALITY, 0, windows::core::w!("Segoe UI"));
            let old_font = SelectObject(dc, font.into());
            SetBkMode(dc, TRANSPARENT);
            SetTextColor(dc, windows::Win32::Foundation::COLORREF(0x0010_1010));
            let mut text: Vec<u16> = "Monolith 2026".encode_utf16().collect();
            let mut trc = rc;
            DrawTextW(dc, &mut text, &mut trc, DT_CENTER | DT_VCENTER | DT_SINGLELINE);
            SelectObject(dc, old_font);
            let _ = DeleteObject(font.into());
            SelectObject(dc, old_bmp);
            let mut px = crate::image::from_hbitmap(bmp).expect("hbitmap pixels");
            for q in px.bgra.as_chunks_mut::<4>().0 {
                q[3] = 255;
            }
            let _ = DeleteObject(bmp.into());
            let _ = DeleteDC(dc);
            ReleaseDC(None, screen);
            px
        };
        if OcrEngine::AvailableRecognizerLanguages().is_ok_and(|l| l.Size().unwrap_or(0) > 0) {
            let recognized = recognize(&pixels).unwrap_or_default();
            assert!(recognized.contains("Monolith") || recognized.contains("2026"), "unexpected OCR output: {recognized:?}");
        }
    }
}
