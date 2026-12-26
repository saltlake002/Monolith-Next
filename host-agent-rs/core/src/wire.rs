//! B5/X5 binary frames coexist with the printable `$PING`/`$PONG` discovery line on one CDC stream.
#[path = "generated.rs"]
mod generated;
pub use generated::*;

mod extended;
pub use extended::*;

struct Frame(Vec<u8>);

impl Frame {
    fn new(channel: u8, kind: u16, seq: u32) -> Self {
        let mut buf = Vec::with_capacity(96);
        buf.extend_from_slice(&[b'M', b'O', VERSION, channel]);
        buf.extend_from_slice(&kind.to_le_bytes());
        buf.extend_from_slice(&[0, 0]);
        buf.extend_from_slice(&seq.to_le_bytes());
        buf.extend_from_slice(&[0; 4]);
        Self(buf)
    }
    fn push(&mut self, bytes: &[u8]) {
        self.0.extend_from_slice(bytes);
    }
    fn finish(mut self) -> Vec<u8> {
        let n = self.0.len() - 16;
        assert!(n <= MAX_PAYLOAD);
        self.0[12..16].copy_from_slice(&(n as u32).to_le_bytes());
        self.push(&crc32(&self.0).to_le_bytes());
        let mut out = Vec::with_capacity(self.0.len() + 8);
        out.push(254);
        for b in self.0 {
            if b >= 253 {
                out.extend_from_slice(&[253, b ^ 32]);
            } else {
                out.push(b);
            }
        }
        out.push(255);
        out
    }
}

const CRC32_TABLE: [u32; 256] = {
    let mut table = [0u32; 256];
    let mut i = 0usize;
    while i < 256 {
        let mut crc = i as u32;
        let mut bit = 0;
        while bit < 8 {
            crc = (crc >> 1) ^ ((crc & 1).wrapping_neg() & 0xedb8_8320);
            bit += 1;
        }
        table[i] = crc;
        i += 1;
    }
    table
};

pub(crate) fn crc32(bytes: &[u8]) -> u32 {
    let mut crc = !0u32;
    for &b in bytes {
        crc = (crc >> 8) ^ CRC32_TABLE[((crc as u8) ^ b) as usize];
    }
    !crc
}

#[test]
fn matches_reference_vectors() {
    let bytes: Vec<u8> = (128..=255).collect();
    let expected: std::collections::HashMap<&str, &str> =
        include_str!("../../../protocol/vectors.txt")
            .lines()
            .filter_map(|line| line.split_once(' '))
            .collect();

    let encode_hex = |v: &[u8]| v.iter().map(|b| format!("{b:02x}")).collect::<String>();

    let b5_samples = [
        ("Heartbeat", Heartbeat {}.encode(42)),
        (
            "Scene",
            Scene {
                preferred: 3,
                mode: 1,
                face: 2,
                dim: 1,
            }
            .encode(42),
        ),
        (
            "Telemetry",
            Telemetry {
                valid: 0x3fff,
                cpu_usage: 0.,
                cpu_temp: 1.,
                cpu_clock_mhz: 2.,
                cpu_power_w: 3.,
                gpu_usage: 4.,
                gpu_temp: 5.,
                gpu_clock_mhz: 6.,
                gpu_power_w: 7.,
                vram_used_gb: 8.,
                vram_total_gb: 9.,
                ram_used_gb: 10.,
                ram_total_gb: 11.,
                fps: 12.,
                fps_1p_low: 13.,
            }
            .encode(42),
        ),
        (
            "Artwork",
            Artwork {
                total: 128,
                offset: 0,
                width: 0,
                height: 0,
                data: &bytes,
            }
            .encode(42),
        ),
    ];
    for (name, frame) in &b5_samples {
        assert_eq!(encode_hex(frame), expected[name], "vector mismatch: {name}");
    }

    let x5_cmds = [
        (
            "X5CmdTheme",
            Command::Theme {
                accent_rgb: 0x001234,
                cpu_alert_c: 82,
                gpu_alert_c: 85,
            }
            .encode_x5(42)
            .unwrap(),
        ),
        (
            "X5CmdAiQuota",
            Command::AiQuota {
                slot: 0,
                provider: 1,
                rem_pct: -1,
                pace_pct: 80,
                reset_str: "2H15M".into(),
                label: "GEMINI 5H".into(),
            }
            .encode_x5(42)
            .unwrap(),
        ),
        (
            "X5CmdAiUsageBig",
            Command::AiUsage {
                period: 0,
                data: Some(AiUsageData {
                    total_k: 5_000_000_000,
                    agy_k: 100,
                    cdx_k: 200,
                    in_k: 150,
                    cache_k: 100,
                    out_k: 50,
                    sessions: 12,
                    cost_cents: 340,
                    saved_cents: 120,
                }),
            }
            .encode_x5(42)
            .unwrap(),
        ),
    ];
    for (name, frame) in &x5_cmds {
        assert_eq!(encode_hex(frame), expected[name], "vector mismatch: {name}");
    }

    let decode_hex_event = |hex: &str| -> Event {
        let raw: Vec<u8> = (0..hex.len())
            .step_by(2)
            .map(|i| u8::from_str_radix(&hex[i..i + 2], 16).unwrap())
            .collect();
        let mut dec = Decoder::default();
        for b in raw {
            if let Incoming::Message(id, _, payload) = dec.feed(b) {
                return Event::decode_x5(id, payload).unwrap();
            }
        }
        panic!("expected valid X5 event frame");
    };

    assert_eq!(
        decode_hex_event(expected["X5EvtState"]),
        Event::State {
            face: 3,
            brightness: 75,
            light_theme: true,
            rot180: false,
            mode: Some(2),
        }
    );
    assert_eq!(
        decode_hex_event(expected["X5EvtAct"]),
        Event::Action("VOL_SET,68".into())
    );
}
