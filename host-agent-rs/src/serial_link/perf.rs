//! Device measurements, separate from Windows collection and painting times.
#[derive(Clone, Copy, PartialEq, Debug)]
pub(crate) struct DevicePerf {
    pub frames: u32,
    pub frame_us: [u32; 3],
    pub touches: u32,
    pub input_us: u32,
    pub touch_us: u32,
    pub used: u32,
    pub free: u32,
    pub largest: u32,
    pub tx_failures: u32,
    pub tx_dropped: u32,
}

impl DevicePerf {
    pub(super) fn parse(fields: &str) -> Option<Self> {
        // The original swipe fields (including fmax) have different semantics.
        let get = |key| {
            fields
                .split(',')
                .filter_map(|s| s.split_once('='))
                .find(|(k, _)| *k == key)?
                .1
                .parse::<u32>()
                .ok()
        };
        let sample = Self {
            frames: get("fn")?,
            frame_us: [get("f50")?, get("f95")?, get("fpeak")?],
            touches: get("tn")?,
            input_us: get("input95")?,
            touch_us: get("touch95")?,
            used: get("psused")?,
            free: get("psfree")?,
            largest: get("psblock")?,
            tx_failures: get("txfail")?,
            tx_dropped: get("txdrop")?,
        };
        (sample.frame_us[0] <= sample.frame_us[1]
            && sample.frame_us[1] <= sample.frame_us[2]
            && sample.largest <= sample.free)
            .then_some(sample)
    }
}

#[cfg(test)]
mod tests {
    use super::super::{wire, RxLines};
    use super::DevicePerf;

    const SAMPLE: &str = "fn=120,f50=8123,f95=17500,fpeak=30000,tn=2,input95=2030,touch95=16821,psused=1000000,psfree=2000000,psblock=1300000,txfail=1,txdrop=0";

    #[test]
    fn fragmented_perf_works_for_x5() {
        let fields = format!("{}fmax=70000,{}", "unknown=1234,".repeat(15), SAMPLE);
        let mut payload = Vec::new();
        for s in fields.split(',') {
            payload.push(s.len() as u8);
            payload.extend_from_slice(s.as_bytes());
        }
        let bytes = wire::packet(wire::EVT_PERF, 0, &payload);
        assert!(bytes.len() > 256);
        let mut rx = RxLines::default();
        for piece in bytes.chunks(7) {
            rx.feed(piece).unwrap();
        }
        let Some(wire::Event::Perf(body)) = rx.take(|_| true) else {
            panic!()
        };
        let p = DevicePerf::parse(&body).unwrap();
        assert_eq!(p.frame_us, [8123, 17500, 30000]);
        assert_eq!((p.touches, p.touch_us, p.largest), (2, 16821, 1300000));
    }

    #[test]
    fn old_partial_and_invalid_reports_do_not_fabricate_metrics() {
        assert!(DevicePerf::parse("frames=3,fmax=5000,first=1200").is_none());
        assert!(DevicePerf::parse(&SAMPLE.replace("tn=2,", "")).is_none());
        assert!(DevicePerf::parse(&SAMPLE.replace("17500", "0")).is_none());
        assert!(DevicePerf::parse(&SAMPLE.replace("1300000", "3000000")).is_none());
    }
}
