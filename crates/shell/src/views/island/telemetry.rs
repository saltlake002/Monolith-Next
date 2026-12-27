/// Formats the temperature and power shown at the right of a hardware card title.
pub(super) fn label(degrees: Option<f32>, watts: Option<f32>) -> String {
    let degrees = degrees.filter(|value| value.is_finite()).map(|value| {
        let value = if value == 0.0 { 0.0 } else { value };
        format!("{value:.0}°")
    });
    let watts = watts.filter(|value| value.is_finite() && *value >= 0.0).map(|value| {
        let value = if value == 0.0 { 0.0 } else { value };
        format!("{value:.0}W")
    });

    match (degrees, watts) {
        (Some(degrees), Some(watts)) => format!("{degrees} · {watts}"),
        (Some(degrees), None) => degrees,
        (None, Some(watts)) => watts,
        (None, None) => "—".to_owned(),
    }
}

/// Formats hardware load, falling back to the local fraction when the hardware percentage is unusable.
pub(super) fn load_label(percent: Option<f32>, fraction: Option<f32>) -> String {
    let percent = percent.filter(|value| value.is_finite() && (0.0..=100.0).contains(value));
    let fraction = fraction.filter(|value| value.is_finite() && (0.0..=1.0).contains(value));
    let Some(value) = percent.or_else(|| fraction.map(|value| value * 100.0)) else { return "—".to_owned() };
    let value = if value == 0.0 { 0.0 } else { value };
    format!("{value:.0}%")
}

pub(super) fn compact(temp: Option<f32>, percent: Option<f32>, fraction: Option<f32>) -> String {
    match temp {
        Some(v) if v.is_finite() => label(Some(v), None),
        _ => load_label(percent, fraction),
    }
}

/// Normalizes the contiguous valid suffix of at most 24 samples into `out`.
pub(super) fn sparkline<'a>(history: &std::collections::VecDeque<f32>, out: &'a mut [f32; 24]) -> &'a [f32] {
    let mut len = 0;
    for &value in history.iter().rev().take(24) {
        if !value.is_finite() || !(0.0..=1.0).contains(&value) {
            break;
        }
        out[23 - len] = value;
        len += 1;
    }
    let start = 24 - len;
    let peak = out[start..].iter().copied().fold(0.12_f32, f32::max) * 1.15;
    for value in &mut out[start..] {
        *value /= peak;
    }
    &out[start..]
}

#[cfg(test)]
mod tests {
    use super::{label, load_label, sparkline};
    use std::collections::VecDeque;

    #[test]
    fn invalid_temperature_falls_back_to_load_in_the_pill() {
        assert_eq!(super::compact(Some(f32::NAN), Some(23.), None), "23%");
        assert_eq!(super::compact(Some(f32::INFINITY), None, Some(0.2)), "20%");
        assert_eq!(super::compact(Some(-0.), Some(23.), None), "0°");
        assert_eq!(super::compact(Some(47.), None, None), "47°");
    }

    fn deque(values: &[f32]) -> VecDeque<f32> {
        values.iter().copied().collect()
    }

    fn bits(values: &[f32]) -> Vec<u32> {
        values.iter().map(|value| value.to_bits()).collect()
    }

    fn normalized(values: &[f32]) -> Vec<f32> {
        let mut values = values.to_vec();
        let peak = values.iter().copied().fold(0.12_f32, f32::max) * 1.15;
        for value in &mut values {
            *value /= peak;
        }
        values
    }

    fn old_sparkline(history: &VecDeque<f32>) -> Vec<f32> {
        let mut values: Vec<_> = history.iter().skip(history.len().saturating_sub(24)).copied().collect();
        if values.len() > 1 {
            let peak = values.iter().copied().fold(0.12_f32, f32::max) * 1.15;
            for value in &mut values {
                *value /= peak;
            }
        }
        values
    }

    #[test]
    fn formats_missing_and_finite_telemetry() {
        let cases = [
            (Some(48.0), Some(54.0), "48° · 54W"),
            (Some(48.7), Some(54.2), "49° · 54W"),
            (None, Some(92.0), "92W"),
            (Some(51.0), None, "51°"),
            (None, None, "—"),
            (Some(f32::NAN), Some(0.0), "0W"),
            (Some(f32::INFINITY), Some(f32::NEG_INFINITY), "—"),
            (Some(-3.0), Some(-1.0), "-3°"),
            (Some(-0.0), Some(-0.0), "0° · 0W"),
        ];

        for (degrees, watts, expected) in cases {
            assert_eq!(label(degrees, watts), expected, "degrees={degrees:?}, watts={watts:?}");
        }
    }

    #[test]
    fn formats_hardware_and_local_loads() {
        let cases = [
            (Some(32.0), Some(0.7), "32%"),
            (Some(0.5), None, "0%"),
            (Some(0.0), Some(0.9), "0%"),
            (Some(-0.0), None, "0%"),
            (Some(100.0), None, "100%"),
            (None, Some(0.375), "38%"),
            (Some(f32::NAN), Some(0.23), "23%"),
            (Some(101.0), Some(1.0), "100%"),
            (Some(-1.0), Some(1.1), "—"),
            (Some(f32::INFINITY), None, "—"),
            (None, None, "—"),
        ];

        for (percent, fraction, expected) in cases {
            assert_eq!(load_label(percent, fraction), expected, "percent={percent:?}, fraction={fraction:?}");
        }
    }

    #[test]
    fn sparkline_handles_empty_single_and_zero_samples() {
        let mut out = [f32::NAN; 24];
        assert!(sparkline(&deque(&[]), &mut out).is_empty());

        let single = deque(&[0.48]);
        let got = sparkline(&single, &mut out);
        assert_eq!(got.len(), 1);
        let expected = 0.48_f32 / (0.48_f32.max(0.12_f32) * 1.15);
        assert_eq!(got[0].to_bits(), expected.to_bits());

        let zeros = deque(&[0.0; 3]);
        let got = sparkline(&zeros, &mut out);
        assert_eq!(got.len(), 3);
        assert!(got.iter().all(|value| value.to_bits() == 0));
        assert_eq!(bits(got), bits(&normalized(&[0.0; 3])));
    }

    #[test]
    fn sparkline_keeps_the_last_24_samples_in_order_across_storage() {
        let mut out = [0.0_f32; 24];
        let exactly: Vec<f32> = (1..=24).map(|i| i as f32 / 100.0).collect();
        let history = deque(&exactly);
        let got = sparkline(&history, &mut out);
        assert_eq!(got.len(), 24);
        assert_eq!(bits(got), bits(&normalized(&exactly)));
        assert_eq!(bits(got), bits(&old_sparkline(&history)));

        let mut twenty_five = vec![1.0_f32];
        twenty_five.extend((1..=24).map(|i| 0.01 + i as f32 * 0.01));
        let history = deque(&twenty_five);
        let got = sparkline(&history, &mut out);
        assert_eq!(got.len(), 24);
        assert_eq!(bits(got), bits(&normalized(&twenty_five[1..])));
        assert_eq!(bits(got), bits(&old_sparkline(&history)));

        let mut history = VecDeque::with_capacity(32);
        for i in 0..24 {
            history.push_back(i as f32 / 100.0);
        }
        for i in 24..48 {
            history.pop_front();
            history.push_back(i as f32 / 100.0);
        }
        assert!(!history.as_slices().1.is_empty(), "the queue should wrap around its buffer");
        let expected: Vec<f32> = (24..48).map(|i| i as f32 / 100.0).collect();
        let got = sparkline(&history, &mut out);
        assert_eq!(bits(got), bits(&normalized(&expected)));
        assert_eq!(bits(got), bits(&old_sparkline(&history)));
    }

    #[test]
    fn sparkline_stops_at_the_first_invalid_or_out_of_range_sample() {
        let mut out = [f32::NAN; 24];
        let cases: &[(&[f32], &[f32])] = &[
            (&[0.2, 0.4, f32::NAN], &[]),
            (&[0.1, 0.2, f32::NAN, 0.4, 0.5], &[0.4, 0.5]),
            (&[0.9, -0.1, 0.4], &[0.4]),
            (&[0.9, 0.2, 1.01], &[]),
            (&[0.9, 0.2, f32::INFINITY], &[]),
            (&[0.9, 0.2, -0.01], &[]),
            (&[-0.1, 0.0, 1.0], &[0.0, 1.0]),
        ];
        for (history, suffix) in cases {
            let got = sparkline(&deque(history), &mut out);
            assert_eq!(bits(got), bits(&normalized(suffix)), "history={history:?}");
        }
    }

    #[test]
    fn sparkline_matches_the_old_formula_for_sixty_samples() {
        let values: Vec<f32> = (0..60).map(|i| ((i * 37 + 11) % 101) as f32 / 100.0).collect();
        let history = deque(&values);
        let mut out = [0.0_f32; 24];
        let got = sparkline(&history, &mut out);
        let old = old_sparkline(&history);
        assert_eq!(got.len(), 24);
        assert_eq!(old.len(), 24);
        for (index, (new, old)) in got.iter().zip(&old).enumerate() {
            assert_eq!(new.to_bits(), old.to_bits(), "sample {index}");
        }
    }
}
