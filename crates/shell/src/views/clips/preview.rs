//! Lightweight previews for clipboard text.

use super::{BIG, SHOT_FOOT, SHOT_PAD, SHOT_W};

pub(super) fn short_text(text: &str) -> bool {
    let text = text.trim();
    text.chars().take(91).count() <= 90 && text.lines().take(4).count() <= 3
}

pub(super) fn text_excerpt(text: &str) -> String {
    let text = text.trim_matches(['\r', '\n']);
    let mut out = String::new();
    let mut len = 0usize;
    for c in text.chars() {
        if c == '\t' {
            let spaces = (1600 - len).min(4);
            for _ in 0..spaces {
                out.push(' ');
            }
            len += spaces;
            if len == 1600 {
                break;
            }
        } else {
            out.push(c);
            len += 1;
            if len == 1600 {
                break;
            }
        }
    }
    out
}

pub(super) fn shot_height(size: Option<(u32, u32)>) -> f32 {
    let shape = size.filter(|&(w, h)| w != 0 && h != 0).map_or(0.6, |(w, h)| h as f32 / w as f32);
    SHOT_PAD + ((SHOT_W - 2.0 * SHOT_PAD) * shape).clamp(96.0, 250.0).round() + 8.0 + SHOT_FOOT + SHOT_PAD
}

pub(super) fn fit_size(image: (u32, u32), area: (f32, f32)) -> Option<(f32, f32)> {
    let (iw, ih) = image;
    let (aw, ah) = area;
    if iw == 0 || ih == 0 || !aw.is_finite() || !ah.is_finite() || aw < 1.0 || ah < 1.0 {
        return None;
    }
    let (w, h) = (iw as f32, ih as f32);
    let k = (aw / w).min(ah / h).min(2.0);
    Some(((w * k).min(aw), (h * k).min(ah)))
}

pub(super) fn select_image<T>(path: &str, mut load: impl FnMut(&str) -> Option<T>, size: impl Fn(&T) -> (u32, u32)) -> Option<T> {
    let valid = |image: &T| {
        let (w, h) = size(image);
        w > 0 && h > 0
    };
    load(&format!("{BIG}{path}")).filter(&valid).or_else(|| load(&format!("preview:{path}")).filter(&valid))
}

#[cfg(test)]
mod tests {
    use super::{fit_size, select_image, short_text, shot_height, text_excerpt};

    fn legacy_short(text: &str) -> bool {
        let text = text.trim();
        text.chars().count() <= 90 && text.lines().count() <= 3
    }

    fn legacy_excerpt(text: &str) -> String {
        text.trim_matches(['\r', '\n']).replace('\t', "    ").chars().take(1600).collect()
    }

    #[test]
    fn short_text_matches_legacy_length_and_line_limits() {
        let ninety = "a".repeat(90);
        let ninety_one = "a".repeat(91);
        let cases = [
            (String::new(), true),
            (" \t\r\n\u{3000}".to_owned(), true),
            (format!("  {ninety}  "), true),
            (format!("  {ninety_one}  "), false),
            ("a\nb\nc".to_owned(), true),
            ("a\nb\nc\nd".to_owned(), false),
            ("a\r\nb\r\nc\r\n".to_owned(), true),
            ("a\r\nb\r\nc\r\nd".to_owned(), false),
            ("你好😀".repeat(30), true),
            (format!("{}a", "你好😀".repeat(30)), false),
            ("a".repeat(100_000), false),
        ];
        for (text, expected) in cases {
            assert_eq!(short_text(&text), legacy_short(&text), "short_text mismatch for {text:?}");
            assert_eq!(short_text(&text), expected, "unexpected short_text for {text:?}");
        }
    }

    #[test]
    fn text_excerpt_matches_legacy_tabs_spaces_and_crlf() {
        let cases = [
            String::new(),
            "\r\n\r\n".to_owned(),
            "  keep  ".to_owned(),
            "\r\n  hi\r\n\t😀  \n\r".to_owned(),
            "中文😀\t尾".to_owned(),
            "\t".repeat(500),
            "a\t\tb".to_owned(),
            format!("{}\t", "a".repeat(1599)),
            format!("{}界", "x".repeat(99_999)),
            "界\t".repeat(50_000),
        ];
        for text in cases {
            let got = text_excerpt(&text);
            assert_eq!(got, legacy_excerpt(&text), "text_excerpt mismatch for {text:?}");
            assert!(got.chars().count() <= 1600);
            assert!(!got.ends_with('…'));
        }

        assert_eq!(text_excerpt("  keep  "), "  keep  ");
        assert_eq!(text_excerpt("\r\n  hi\r\n\t😀  \n\r"), "  hi\r\n    😀  ");
        assert_eq!(text_excerpt("中文😀\t尾"), "中文😀    尾");
        assert_eq!(text_excerpt("a\t\tb"), "a        b");
        assert_eq!(text_excerpt(&"\t".repeat(500)), " ".repeat(1600));
        let boundary = format!("{}\t", "a".repeat(1599));
        let excerpt = text_excerpt(&boundary);
        assert_eq!(excerpt.chars().count(), 1600);
        assert!(excerpt.ends_with(' '));
        assert_eq!(text_excerpt(&format!("{}界", "x".repeat(99_999))), "x".repeat(1600));
    }

    #[test]
    fn shot_height_matches_the_layout_table() {
        let cases: [(Option<(u32, u32)>, f32); 8] = [
            (None, 284.0),
            (Some((0, 0)), 284.0),
            (Some((0, 200)), 284.0),
            (Some((200, 0)), 284.0),
            (Some((1920, 1080)), 271.0),
            (Some((100, 100)), 318.0),
            (Some((1, 4000)), 318.0),
            (Some((4000, 1)), 164.0),
        ];
        for (size, expected) in cases {
            assert_eq!(shot_height(size), expected, "size={size:?}");
        }
    }

    #[test]
    fn fit_size_preserves_ratio_and_fits_valid_containers() {
        let cases = [
            ((200, 100), (100.0, 100.0), (100.0, 50.0)),
            ((100, 200), (100.0, 100.0), (50.0, 100.0)),
            ((1, 1), (100.0, 100.0), (2.0, 2.0)),
            ((4000, 1), (100.0, 200.0), (100.0, 0.025)),
            ((1, 4000), (100.0, 200.0), (0.05, 200.0)),
        ];
        for (image, area, expected) in cases {
            let got = fit_size(image, area).expect("valid image and container");
            assert!(got.0 > 0.0 && got.1 > 0.0, "{image:?} in {area:?} produced {got:?}");
            assert!(got.0 <= area.0 && got.1 <= area.1, "{image:?} in {area:?} overflowed: {got:?}");
            assert!((got.0 - expected.0).abs() <= 1e-4 * expected.0.abs().max(1.0), "{image:?} width {got:?}");
            assert!((got.1 - expected.1).abs() <= 1e-4 * expected.1.abs().max(1.0), "{image:?} height {got:?}");
        }

        let framed = |image, area: (f32, f32)| fit_size(image, area).map(|(w, h)| (w.round().clamp(1.0, area.0), h.round().clamp(1.0, area.1)));
        assert_eq!(framed((4000, 1), (100.0, 200.0)), Some((100.0, 1.0)));
        assert_eq!(framed((1, 4000), (100.0, 200.0)), Some((1.0, 200.0)));
    }

    #[test]
    fn fit_size_rejects_invalid_images_and_containers() {
        let cases = [
            ((0, 100), (100.0, 100.0)),
            ((100, 0), (100.0, 100.0)),
            ((0, 0), (100.0, 100.0)),
            ((100, 100), (f32::NAN, 100.0)),
            ((100, 100), (100.0, f32::INFINITY)),
            ((100, 100), (0.0, 100.0)),
            ((100, 100), (-5.0, 100.0)),
            ((100, 100), (100.0, 0.5)),
            ((100, 100), (0.99, 100.0)),
        ];
        for (image, area) in cases {
            assert_eq!(fit_size(image, area), None, "image={image:?}, area={area:?}");
        }
    }

    fn select(images: &[(String, (u32, u32))], path: &str, calls: &mut Vec<String>) -> Option<(u32, u32)> {
        select_image(
            path,
            |key| {
                calls.push(key.to_owned());
                images.iter().find(|(name, _)| name == key).map(|(_, size)| *size)
            },
            |size| *size,
        )
    }

    #[test]
    fn select_image_prefers_a_valid_large_image_and_is_lazy() {
        let images = [("big:fake.png".to_owned(), (720, 480)), ("preview:fake.png".to_owned(), (256, 256))];
        let mut calls = Vec::new();
        assert_eq!(select(&images, "fake.png", &mut calls), Some((720, 480)));
        assert_eq!(calls, ["big:fake.png"]);
    }

    #[test]
    fn select_image_falls_back_to_preview_only_when_needed() {
        let images = [("preview:fake.png".to_owned(), (256, 256))];
        let mut calls = Vec::new();
        assert_eq!(select(&images, "fake.png", &mut calls), Some((256, 256)));
        assert_eq!(calls, ["big:fake.png", "preview:fake.png"]);

        let mut calls = Vec::new();
        assert_eq!(select(&[], "fake.png", &mut calls), None);
        assert_eq!(calls, ["big:fake.png", "preview:fake.png"]);

        for large in [(0, 200), (200, 0)] {
            let images = [("big:fake.png".to_owned(), large), ("preview:fake.png".to_owned(), (256, 256))];
            let mut calls = Vec::new();
            assert_eq!(select(&images, "fake.png", &mut calls), Some((256, 256)));
            assert_eq!(calls, ["big:fake.png", "preview:fake.png"]);
        }

        let images = [("big:fake.png".to_owned(), (0, 0)), ("preview:fake.png".to_owned(), (0, 256))];
        let mut calls = Vec::new();
        assert_eq!(select(&images, "fake.png", &mut calls), None);
        assert_eq!(calls, ["big:fake.png", "preview:fake.png"]);
    }

    #[test]
    fn select_image_prefers_the_large_image_once_it_arrives() {
        let mut images = [("preview:fake.png".to_owned(), (256, 256))].to_vec();
        let mut calls = Vec::new();
        assert_eq!(select(&images, "fake.png", &mut calls), Some((256, 256)));
        assert_eq!(calls, ["big:fake.png", "preview:fake.png"]);

        calls.clear();
        images.insert(0, ("big:fake.png".to_owned(), (720, 480)));
        assert_eq!(select(&images, "fake.png", &mut calls), Some((720, 480)));
        assert_eq!(calls, ["big:fake.png"]);
    }
}
