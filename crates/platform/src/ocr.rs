//! Offline local OCR using Windows' built-in WinRT OcrEngine (zero external models, zero network).
use crate::image::Pixels;
use windows::core::{Result, HSTRING};
use windows::Foundation::Rect;
use windows::Globalization::Language;
use windows::Graphics::Imaging::{BitmapAlphaMode, BitmapPixelFormat, SoftwareBitmap};
use windows::Media::Ocr::OcrEngine;
use windows::Storage::Streams::DataWriter;
use windows::Win32::System::WinRT::{RoInitialize, RoUninitialize, RO_INIT_MULTITHREADED};

/// A single recognized word with its bounding box mapped back to original `Pixels` coordinates.
#[derive(Clone, Debug, PartialEq)]
pub struct Word {
    pub text: String,
    pub line: usize,
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
    pub space_before: bool,
}

/// Recognizes text inside an opaque/premultiplied BGRA pixel buffer using the local Windows OCR engine.
/// Intended to run on a background worker thread (never the UI thread).
pub fn recognize(pixels: &Pixels) -> Option<String> {
    recognize_words(pixels).map(|words| words_to_text(&words)).filter(|s| !s.is_empty())
}

/// Recognizes words and bounding boxes (in original `pixels` coordinates) in top-to-bottom,
/// within-line reading order using the local Windows OCR engine.
/// Intended to run on a background worker thread (never the UI thread).
pub fn recognize_words(pixels: &Pixels) -> Option<Vec<Word>> {
    if !has_valid_buffer(pixels) {
        return None;
    }
    let init = unsafe { RoInitialize(RO_INIT_MULTITHREADED) };
    let out = recognize_words_inner(pixels).ok().flatten();
    if init.is_ok() {
        unsafe { RoUninitialize() };
    }
    out
}

fn has_valid_buffer(pixels: &Pixels) -> bool {
    pixels.w >= 2 && pixels.h >= 2 && (pixels.w as usize).checked_mul(pixels.h as usize).and_then(|n| n.checked_mul(4)).is_some_and(|need| pixels.bgra.len() >= need)
}

fn recognize_words_inner(pixels: &Pixels) -> Result<Option<Vec<Word>>> {
    let max_dim = OcrEngine::MaxImageDimension().unwrap_or(2600).max(64);
    let opaque = flatten_over_white(pixels);
    let (prepared, map) = prepare_for_ocr(&opaque, max_dim);
    let bitmap = to_software_bitmap(&prepared)?;

    let primary = pick_engine(None)?;
    let primary_tag = primary.RecognizerLanguage().ok().and_then(|l| l.LanguageTag().ok()).map(|s| s.to_string()).unwrap_or_default();
    let mut words = run_engine_words(&primary, &bitmap, map)?;

    // On English-UI Windows that also has a Chinese OCR pack installed, try zh-Hans whenever
    // the primary pass was non-CJK and found no CJK text, keeping the richer output.
    if !primary_tag.to_ascii_lowercase().starts_with("zh") && !has_cjk_words(&words) {
        if let Ok(fallback) = pick_engine(Some("zh")) {
            if let Ok(alt) = run_engine_words(&fallback, &bitmap, map) {
                if has_cjk_words(&alt) || (words.is_empty() && !alt.is_empty()) {
                    words = alt;
                }
            }
        }
    }

    Ok((!words.is_empty()).then_some(words))
}

fn has_cjk_words(words: &[Word]) -> bool {
    words.iter().any(|w| w.text.chars().any(is_cjk))
}

pub fn words_to_text(words: &[Word]) -> String {
    let mut out = String::new();
    let mut prev_line: Option<usize> = None;
    for w in words {
        if let Some(pl) = prev_line {
            if w.line != pl {
                out.push('\n');
            } else if w.space_before {
                out.push(' ');
            }
        }
        out.push_str(&w.text);
        prev_line = Some(w.line);
    }
    out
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

fn run_engine_words(engine: &OcrEngine, bitmap: &SoftwareBitmap, map: CoordMap) -> Result<Vec<Word>> {
    let result = engine.RecognizeAsync(bitmap)?.join()?;
    let lines = result.Lines()?;
    let mut out = Vec::new();
    let mut line_idx = 0usize;

    for i in 0..lines.Size()? {
        let line = lines.GetAt(i)?;
        let line_text = line.Text().ok().map(|s| s.to_string());
        let words = line.Words()?;
        let count = words.Size()? as usize;
        let mut raw_words: Vec<(String, Rect)> = Vec::with_capacity(count);
        for j in 0..words.Size()? {
            let w = words.GetAt(j)?;
            let text = w.Text()?.to_string();
            let trimmed = text.trim();
            if !trimmed.is_empty() {
                let rect = w.BoundingRect()?;
                raw_words.push((trimmed.to_string(), rect));
            }
        }
        if raw_words.is_empty() {
            continue;
        }
        let token_refs: Vec<&str> = raw_words.iter().map(|(t, _)| t.as_str()).collect();
        let spaces = compute_line_spaces(line_text.as_deref(), &token_refs);
        for ((text, rect), space_before) in raw_words.into_iter().zip(spaces) {
            let (x, y, w, h) = map.map_rect(rect);
            out.push(Word { text, line: line_idx, x, y, w, h, space_before });
        }
        line_idx += 1;
    }

    Ok(out)
}

fn to_software_bitmap(p: &Pixels) -> Result<SoftwareBitmap> {
    let writer = DataWriter::new()?;
    writer.WriteBytes(&p.bgra)?;
    let buffer = writer.DetachBuffer()?;
    SoftwareBitmap::CreateCopyWithAlphaFromBuffer(&buffer, BitmapPixelFormat::Bgra8, p.w as i32, p.h as i32, BitmapAlphaMode::Premultiplied)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct CoordMap {
    src_w: u32,
    src_h: u32,
    base_w: u32,
    base_h: u32,
    pad: u32,
}

impl CoordMap {
    /// Maps a bounding rect from the scaled/padded OCR bitmap back to original `Pixels`
    /// coordinates, clamping edges to `[0, src_w]` / `[0, src_h]` without integer overflow.
    fn map_rect(&self, rect: Rect) -> (i32, i32, i32, i32) {
        let max_x = self.src_w.min(i32::MAX as u32) as i32;
        let max_y = self.src_h.min(i32::MAX as u32) as i32;
        if max_x == 0 || max_y == 0 || self.base_w == 0 || self.base_h == 0 || !rect.X.is_finite() || !rect.Y.is_finite() || !rect.Width.is_finite() || !rect.Height.is_finite() {
            return (0, 0, 0, 0);
        }

        let pad = self.pad as f64;
        let src_w = self.src_w as f64;
        let src_h = self.src_h as f64;
        let base_w = self.base_w as f64;
        let base_h = self.base_h as f64;
        let max_xf = max_x as f64;
        let max_yf = max_y as f64;

        let px0 = rect.X as f64;
        let py0 = rect.Y as f64;
        let px1 = px0 + (rect.Width.max(0.0) as f64);
        let py1 = py0 + (rect.Height.max(0.0) as f64);

        let ox0 = (px0 - pad) * src_w / base_w;
        let oy0 = (py0 - pad) * src_h / base_h;
        let ox1 = (px1 - pad) * src_w / base_w;
        let oy1 = (py1 - pad) * src_h / base_h;

        let x0 = ox0.floor().clamp(0.0, max_xf) as i32;
        let y0 = oy0.floor().clamp(0.0, max_yf) as i32;
        let x1 = ox1.ceil().clamp(0.0, max_xf) as i32;
        let y1 = oy1.ceil().clamp(0.0, max_yf) as i32;

        let w = x1.saturating_sub(x0).max(0);
        let h = y1.saturating_sub(y0).max(0);
        (x0, y0, w, h)
    }
}

/// Scales oversized crops within `OcrEngine::MaxImageDimension`, upscales tiny UI text crops 2x,
/// and adds a small edge-clamped margin so glyphs touching the crop border are never clipped.
fn prepare_for_ocr(p: &Pixels, max_dim: u32) -> (Pixels, CoordMap) {
    let base = if p.w.max(p.h) <= 420 && p.w.min(p.h) <= 160 && p.w.max(p.h) * 2 + 24 <= max_dim {
        upscale_2x(p)
    } else if p.w.max(p.h) > max_dim.saturating_sub(24).max(32) {
        let limit = max_dim.saturating_sub(24).max(32) as f32;
        let k = limit / p.w.max(p.h) as f32;
        p.shrink(((p.w as f32 * k).round() as u32).max(2), ((p.h as f32 * k).round() as u32).max(2))
    } else {
        p.clone()
    };
    let pad = 12.min((max_dim.saturating_sub(base.w.max(base.h))) / 2);
    let map = CoordMap { src_w: p.w, src_h: p.h, base_w: base.w, base_h: base.h, pad };
    (pad_edge(&base, pad), map)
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

fn needs_space(prev: char, first: char) -> bool {
    let omit_space = is_cjk(prev) || is_cjk(first) || matches!(first, '.' | ',' | ':' | ';' | '!' | '?' | ')' | ']' | '}' | '”' | '’') || matches!(prev, '(' | '[' | '{' | '“' | '‘');
    !omit_space
}

/// Computes `space_before` for each trimmed non-empty word in a single OCR line,
/// respecting gaps in `line_text` when aligned while stripping spurious spaces around
/// CJK characters and Chinese/English punctuation.
fn compute_line_spaces(line_text: Option<&str>, tokens: &[&str]) -> Vec<bool> {
    let mut out = Vec::with_capacity(tokens.len());
    let mut prev_last: Option<char> = None;
    let mut cursor = Some(0usize);

    for &w in tokens {
        let Some(first) = w.chars().next() else {
            out.push(false);
            continue;
        };

        let mut line_had_space: Option<bool> = None;
        if let (Some(lt), Some(pos)) = (line_text, cursor) {
            if let Some(rel) = lt[pos..].find(w) {
                let gap = &lt[pos..pos + rel];
                if gap.chars().all(char::is_whitespace) {
                    line_had_space = Some(!gap.is_empty());
                    cursor = Some(pos + rel + w.len());
                } else {
                    cursor = None;
                }
            } else {
                cursor = None;
            }
        }

        let space_before = match prev_last {
            None => false,
            Some(prev) => {
                let rule = needs_space(prev, first);
                match line_had_space {
                    Some(has_space) => has_space && rule,
                    None => rule,
                }
            }
        };

        out.push(space_before);
        prev_last = w.chars().last();
    }

    out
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
            if needs_space(prev, first) {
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
    fn compute_line_spaces_handles_cjk_latin_and_punctuation() {
        // CJK with spurious WinRT spaces and CJK punctuation
        assert_eq!(compute_line_spaces(Some("你 好 ， 世 界 ！"), &["你", "好", "，", "世", "界", "！"]), vec![false, false, false, false, false, false]);
        // English words with spaces
        assert_eq!(compute_line_spaces(Some("Hello World 2026"), &["Hello", "World", "2026"]), vec![false, true, true]);
        // Mixed CJK + Latin
        assert_eq!(
            compute_line_spaces(Some("截 图 工 具 Monolith v1.0 已 就 绪"), &["截", "图", "工", "具", "Monolith", "v1.0", "已", "就", "绪"]),
            vec![false, false, false, false, false, true, false, false, false]
        );
        // English & curly punctuation
        assert_eq!(compute_line_spaces(Some("Error : ( ok ) “ hi ” !"), &["Error", ":", "(", "ok", ")", "“", "hi", "”", "!"]), vec![false, false, true, false, false, true, false, false, false]);
        // Unspaced tokens in OCR line text stay unspaced
        assert_eq!(compute_line_spaces(Some("foo-bar"), &["foo", "-", "bar"]), vec![false, false, false]);
        assert_eq!(compute_line_spaces(Some("a(b)c"), &["a", "(", "b", ")", "c"]), vec![false, false, false, false, false]);
        // Fallback when line_text is absent or diverges
        assert_eq!(compute_line_spaces(None, &["Error", ":", "502"]), vec![false, false, true]);
        assert_eq!(compute_line_spaces(Some("unrelated text"), &["Hello", "World"]), vec![false, true]);
    }

    #[test]
    fn words_to_text_reconstructs_multiline_reading_order() {
        let mk = |text: &str, line: usize, space_before: bool| Word { text: text.to_string(), line, x: 0, y: 0, w: 10, h: 10, space_before };
        let words = vec![mk("截", 0, false), mk("图", 0, false), mk("Monolith", 0, false), mk("v1.0", 0, true), mk("Error", 1, false), mk(":", 1, false), mk("502", 1, true)];
        assert_eq!(words_to_text(&words), "截图Monolith v1.0\nError: 502");
    }

    #[test]
    fn prepare_for_ocr_upscales_small_and_shrinks_huge_within_limit() {
        let small = Pixels { w: 80, h: 24, bgra: [240, 240, 240, 255].repeat(80 * 24) };
        let (prep_s, map_s) = prepare_for_ocr(&small, 2600);
        assert_eq!((prep_s.w, prep_s.h), (160 + 24, 48 + 24));
        assert_eq!(map_s, CoordMap { src_w: 80, src_h: 24, base_w: 160, base_h: 48, pad: 12 });

        let huge = Pixels { w: 4000, h: 1000, bgra: [120, 120, 120, 255].repeat(4000 * 1000) };
        let (prep_h, map_h) = prepare_for_ocr(&huge, 2600);
        assert!(prep_h.w <= 2600 && prep_h.h <= 2600);
        assert_eq!((map_h.src_w, map_h.src_h), (4000, 1000));
        assert_eq!(prep_h.w, map_h.base_w + map_h.pad * 2);
        assert_eq!(prep_h.h, map_h.base_h + map_h.pad * 2);
    }

    #[test]
    fn coord_map_maps_upscaled_identity_and_shrunk_rects_accurately() {
        // 2x upscaled with 12px pad
        let up = CoordMap { src_w: 80, src_h: 24, base_w: 160, base_h: 48, pad: 12 };
        assert_eq!(up.map_rect(Rect { X: 32.0, Y: 20.0, Width: 60.0, Height: 28.0 }), (10, 4, 30, 14));
        // Odd half-pixel coords round outward so tiny glyphs never collapse to 0
        assert_eq!(up.map_rect(Rect { X: 33.0, Y: 21.0, Width: 1.0, Height: 1.0 }), (10, 4, 1, 1));

        // 1:1 identity with 12px pad
        let id = CoordMap { src_w: 800, src_h: 600, base_w: 800, base_h: 600, pad: 12 };
        assert_eq!(id.map_rect(Rect { X: 112.0, Y: 62.0, Width: 200.0, Height: 30.0 }), (100, 50, 200, 30));

        // Shrunk image (4000x1000 -> 2576x644, pad 12)
        let shrunk = CoordMap { src_w: 4000, src_h: 1000, base_w: 2576, base_h: 644, pad: 12 };
        assert_eq!(shrunk.map_rect(Rect { X: 656.0, Y: 173.0, Width: 322.0, Height: 161.0 }), (1000, 250, 500, 250));

        // Asymmetric rounding on shrink still maps bottom-right edge exactly
        let asym = CoordMap { src_w: 4000, src_h: 1001, base_w: 2576, base_h: 645, pad: 12 };
        assert_eq!(asym.map_rect(Rect { X: 12.0, Y: 12.0, Width: 2576.0, Height: 645.0 }), (0, 0, 4000, 1001));
    }

    #[test]
    fn coord_map_clamps_edges_and_prevents_overflow() {
        let map = CoordMap { src_w: 100, src_h: 50, base_w: 100, base_h: 50, pad: 12 };

        // Bleeding into left/top padding
        assert_eq!(map.map_rect(Rect { X: 4.0, Y: 2.0, Width: 20.0, Height: 18.0 }), (0, 0, 12, 8));
        // Bleeding into right/bottom padding
        assert_eq!(map.map_rect(Rect { X: 102.0, Y: 52.0, Width: 20.0, Height: 20.0 }), (90, 40, 10, 10));
        // Completely outside left/right padding
        assert_eq!(map.map_rect(Rect { X: 0.0, Y: 0.0, Width: 5.0, Height: 5.0 }), (0, 0, 0, 0));
        assert_eq!(map.map_rect(Rect { X: 115.0, Y: 65.0, Width: 5.0, Height: 5.0 }), (100, 50, 0, 0));

        // Negative size, extreme floats, and non-finite inputs never overflow or panic
        for rect in [
            Rect { X: 20.0, Y: 20.0, Width: -10.0, Height: -5.0 },
            Rect { X: -1e30, Y: -1e30, Width: 1e30, Height: 1e30 },
            Rect { X: f32::MAX, Y: f32::MAX, Width: f32::MAX, Height: f32::MAX },
            Rect { X: f32::NAN, Y: 0.0, Width: 10.0, Height: 10.0 },
            Rect { X: f32::INFINITY, Y: f32::NEG_INFINITY, Width: 10.0, Height: 10.0 },
        ] {
            let (x, y, w, h) = map.map_rect(rect);
            assert!(x >= 0 && y >= 0 && w >= 0 && h >= 0);
            assert!(x.checked_add(w).is_some_and(|r| r <= 100));
            assert!(y.checked_add(h).is_some_and(|b| b <= 50));
        }

        // Dimensions above i32::MAX clamp safely without signed wraparound
        let huge = CoordMap { src_w: u32::MAX, src_h: u32::MAX, base_w: 100, base_h: 100, pad: 0 };
        let (x, y, w, h) = huge.map_rect(Rect { X: 0.0, Y: 0.0, Width: 200.0, Height: 200.0 });
        assert_eq!((x, y, w, h), (0, 0, i32::MAX, i32::MAX));
    }

    #[test]
    fn recognize_words_rejects_invalid_buffers() {
        assert_eq!(recognize_words(&Pixels { w: 1, h: 10, bgra: vec![255; 40] }), None);
        assert_eq!(recognize_words(&Pixels { w: 10, h: 1, bgra: vec![255; 40] }), None);
        assert_eq!(recognize_words(&Pixels { w: 10, h: 10, bgra: vec![255; 100] }), None);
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

            let words = recognize_words(&pixels).expect("expected OCR words");
            assert!(!words.is_empty(), "expected non-empty OCR word list");
            assert_eq!(words_to_text(&words), recognized);
            assert!(!words[0].space_before, "first word on first line should not have space_before");

            for word in &words {
                assert!(!word.text.is_empty());
                assert!(word.x >= 0 && word.y >= 0, "negative word origin: {word:?}");
                assert!(word.w > 0 && word.h > 0, "non-positive word box: {word:?}");
                assert!(word.x + word.w <= w, "word x exceeds source width {w}: {word:?}");
                assert!(word.y + word.h <= h, "word y exceeds source height {h}: {word:?}");
            }

            if let (Some(mono), Some(year)) = (words.iter().find(|word| word.text.contains("Monolith")), words.iter().find(|word| word.text.contains("2026"))) {
                assert_eq!(mono.line, year.line, "expected words on same line: {mono:?} vs {year:?}");
                assert!(mono.x < year.x, "expected Monolith left of 2026: {mono:?} vs {year:?}");
                assert!(year.space_before, "expected space before 2026: {year:?}");
                assert!(mono.y < h / 2 && mono.y + mono.h > h / 2, "expected vertically centered box: {mono:?}");
                assert!(year.y < h / 2 && year.y + year.h > h / 2, "expected vertically centered box: {year:?}");
            }
        }
    }
}
