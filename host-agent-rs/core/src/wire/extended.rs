//! X5 carries typed operation IDs, length-prefixed fields and bounded binary streams.
use super::*;
use crate::Target;

pub fn packet((ch, op): (u8, u16), seq: u32, data: &[u8]) -> Vec<u8> {
    let mut frame = Frame::new(ch, op, seq);
    frame.push(data);
    frame.finish()
}

fn sanitize_label(s: &str, max_len: usize, fallback: &str, strip_pipe: bool) -> String {
    let cleaned: String = s
        .chars()
        .filter(|&c| {
            c.is_ascii()
                && !c.is_ascii_control()
                && c != ','
                && c != '*'
                && c != '$'
                && (!strip_pipe || c != '|')
        })
        .take(max_len)
        .collect();
    let trimmed = cleaned.trim();
    if trimmed.is_empty() {
        fallback.to_string()
    } else {
        trimmed.to_string()
    }
}

fn sanitize_optional_ascii(s: &str, max_len: usize, strip_pipe: bool) -> String {
    s.chars()
        .filter(|&c| {
            c.is_ascii()
                && !c.is_ascii_control()
                && c != ','
                && c != '*'
                && c != '$'
                && (!strip_pipe || c != '|')
        })
        .take(max_len)
        .collect::<String>()
        .trim()
        .to_string()
}

struct FieldWriter {
    buf: Vec<u8>,
}

impl FieldWriter {
    fn new() -> Self {
        Self {
            buf: Vec::with_capacity(64),
        }
    }

    fn u32(&mut self, value: u32) {
        self.buf.push(255);
        self.buf.extend_from_slice(&value.to_le_bytes());
    }

    fn u64(&mut self, value: u64) -> Result<(), String> {
        if let Ok(small) = u32::try_from(value) {
            self.u32(small);
            Ok(())
        } else {
            self.str(&value.to_string())
        }
    }

    fn i8(&mut self, value: i8) -> Result<(), String> {
        if value >= 0 {
            self.u32(value as u32);
            Ok(())
        } else {
            self.str(&value.to_string())
        }
    }

    fn str(&mut self, value: &str) -> Result<(), String> {
        if value.len() >= 255 {
            return Err("字段超长".into());
        }
        if value.bytes().any(|b| b < 32) {
            return Err("字段含控制字符".into());
        }
        self.buf.push(value.len() as u8);
        self.buf.extend_from_slice(value.as_bytes());
        Ok(())
    }

    fn finish(self, id: (u8, u16), seq: u32) -> Result<Vec<u8>, String> {
        if self.buf.len() > MAX_PAYLOAD {
            return Err("命令超长".into());
        }
        Ok(packet(id, seq, &self.buf))
    }
}

struct FieldReader<'a> {
    data: &'a [u8],
}

impl<'a> FieldReader<'a> {
    fn new(data: &'a [u8]) -> Self {
        Self { data }
    }

    fn is_empty(&self) -> bool {
        self.data.is_empty()
    }

    fn next_u32(&mut self) -> Option<u32> {
        let (&tag, rest) = self.data.split_first()?;
        if tag == 255 {
            let bytes = rest.get(..4)?;
            self.data = &rest[4..];
            Some(u32::from_le_bytes(bytes.try_into().ok()?))
        } else {
            let slice = rest.get(..tag as usize)?;
            self.data = &rest[tag as usize..];
            std::str::from_utf8(slice).ok()?.parse::<u32>().ok()
        }
    }

    fn next_str(&mut self) -> Option<String> {
        let (&tag, rest) = self.data.split_first()?;
        if tag == 255 {
            let bytes = rest.get(..4)?;
            self.data = &rest[4..];
            Some(u32::from_le_bytes(bytes.try_into().ok()?).to_string())
        } else {
            let slice = rest.get(..tag as usize)?;
            self.data = &rest[tag as usize..];
            Some(std::str::from_utf8(slice).ok()?.to_owned())
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AiUsageData {
    pub total_k: u64,
    pub agy_k: u64,
    pub cdx_k: u64,
    pub in_k: u64,
    pub cache_k: u64,
    pub out_k: u64,
    pub sessions: u32,
    pub cost_cents: u32,
    pub saved_cents: u32,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AiHistData {
    pub curve_agy: String,
    pub curve_cdx: String,
    pub heat_98: String,
    pub months: [String; 4],
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Command {
    Time {
        year: u16,
        mon: u8,
        day: u8,
        hour: u8,
        min: u8,
        sec: u8,
        wday: u8,
    },
    Brightness(u8),
    Theme {
        accent_rgb: u32,
        cpu_alert_c: u8,
        gpu_alert_c: u8,
    },
    Nameplates {
        cpu_short: String,
        cpu_full: String,
        gpu_short: String,
        gpu_full: String,
    },
    Sleep(bool),
    Rot180(bool),
    LightTheme(bool),
    TouchLock(bool),
    Dim(bool),
    Face(u8),
    Mode(u8),
    AudioSpectrum {
        bands: [u8; 32],
        peak_l: u8,
        peak_r: u8,
        volume: u8,
        muted: bool,
    },
    Media {
        playing: bool,
        pos_sec: u32,
        dur_sec: u32,
        title: String,
        artist: String,
        source: String,
    },
    ArtClear,
    NpClear,
    AiBeacon {
        state: u8,
        active: u8,
        run_sec: u32,
        agy_state: u8,
        agy_age: u32,
        cdx_state: u8,
        cdx_age: u32,
        today_k: u64,
        cost_cents: u32,
        agy_model: String,
        cdx_model: String,
        headline: String,
    },
    AiQuota {
        slot: u8,
        provider: u8,
        rem_pct: i8,
        pace_pct: i8,
        reset_str: String,
        label: String,
    },
    AiUsage {
        period: u8,
        data: Option<AiUsageData>,
    },
    AiModel {
        idx: u8,
        provider: u8,
        tok_k: u64,
        cost_cents: u32,
        pct: u8,
        name: String,
    },
    AiHist(Option<AiHistData>),
    GalList,
    GalClear,
    GalDel(u8),
    ClipDel,
    GalPut {
        slot: u8,
        total_size: u32,
        sha256_hex: String,
    },
    ClipPut {
        total_size: u32,
        sha256_hex: String,
    },
    GalShow(u8),
    OtaBegin {
        total_size: u32,
        sha256_hex: String,
    },
    Perf,
}

fn encode_bands_b36(bands: &[u8; 32]) -> String {
    const B36: &[u8; 36] = b"0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZ";
    let mut out = String::with_capacity(32);
    for &b in bands {
        out.push(B36[(b.min(AUDIO_BAND_MAX as u8)) as usize] as char);
    }
    out
}

impl Command {
    pub fn encode_x5(&self, seq: u32) -> Result<Vec<u8>, String> {
        let mut w = FieldWriter::new();
        let id = match self {
            Self::Time {
                year,
                mon,
                day,
                hour,
                min,
                sec,
                wday,
            } => {
                w.u32(*year as u32);
                w.u32(*mon as u32);
                w.u32(*day as u32);
                w.u32(*hour as u32);
                w.u32(*min as u32);
                w.u32(*sec as u32);
                w.u32(*wday as u32);
                CMD_TIME
            }
            Self::Brightness(pct) => {
                w.u32((*pct).min(BRIGHTNESS_MAX as u8) as u32);
                CMD_B
            }
            Self::Theme {
                accent_rgb,
                cpu_alert_c,
                gpu_alert_c,
            } => {
                w.str(&format!("{:06X}", accent_rgb & 0x00FF_FFFF))?;
                w.u32((*cpu_alert_c).clamp(ALERT_MIN as u8, ALERT_MAX as u8) as u32);
                w.u32((*gpu_alert_c).clamp(ALERT_MIN as u8, ALERT_MAX as u8) as u32);
                CMD_C
            }
            Self::Nameplates {
                cpu_short,
                cpu_full,
                gpu_short,
                gpu_full,
            } => {
                w.str(&sanitize_label(cpu_short, 23, "CPU", false))?;
                w.str(&sanitize_label(cpu_full, 35, "CPU", false))?;
                w.str(&sanitize_label(gpu_short, 23, "GPU", false))?;
                w.str(&sanitize_label(gpu_full, 35, "GPU", false))?;
                CMD_N
            }
            Self::Sleep(sleep) => {
                w.str(if *sleep { "SLEEP" } else { "WAKE" })?;
                CMD_S
            }
            Self::Rot180(rot) => {
                w.str("ROT")?;
                w.u32(*rot as u32);
                CMD_S
            }
            Self::LightTheme(light) => {
                w.str("LIGHT")?;
                w.u32(*light as u32);
                CMD_S
            }
            Self::TouchLock(locked) => {
                w.str("LOCK")?;
                w.u32(*locked as u32);
                CMD_S
            }
            Self::Dim(dim) => {
                w.u32(*dim as u32);
                CMD_DIM
            }
            Self::Face(face) => {
                w.u32((*face).min(FACE_MAX as u8) as u32);
                CMD_P
            }
            Self::Mode(mode) => {
                w.u32((*mode).min(MODE_MAX as u8) as u32);
                CMD_MODE
            }
            Self::AudioSpectrum {
                bands,
                peak_l,
                peak_r,
                volume,
                muted,
            } => {
                w.str(&encode_bands_b36(bands))?;
                w.u32((*peak_l).min(AUDIO_LEVEL_MAX as u8) as u32);
                w.u32((*peak_r).min(AUDIO_LEVEL_MAX as u8) as u32);
                w.u32((*volume).min(AUDIO_LEVEL_MAX as u8) as u32);
                w.u32(*muted as u32);
                CMD_A
            }
            Self::Media {
                playing,
                pos_sec,
                dur_sec,
                title,
                artist,
                source,
            } => {
                let t = sanitize_label(
                    title,
                    56,
                    if *playing {
                        "NOW PLAYING"
                    } else {
                        "AUDIO STANDBY"
                    },
                    true,
                );
                let a = sanitize_label(artist, 40, "SYSTEM AUDIO", true);
                let src = sanitize_label(source, 20, "WASAPI", true);
                w.u32(*playing as u32);
                w.u32(*pos_sec);
                w.u32(*dur_sec);
                w.str(&format!("{t}|{a}|{src}"))?;
                CMD_MEDIA
            }
            Self::ArtClear => CMD_ART_CLR,
            Self::NpClear => CMD_NP_CLR,
            Self::AiBeacon {
                state,
                active,
                run_sec,
                agy_state,
                agy_age,
                cdx_state,
                cdx_age,
                today_k,
                cost_cents,
                agy_model,
                cdx_model,
                headline,
            } => {
                let am = sanitize_optional_ascii(agy_model, 32, true);
                let cm = sanitize_optional_ascii(cdx_model, 32, true);
                let hd = sanitize_optional_ascii(headline, 64, true);
                w.u32(*state as u32);
                w.u32(*active as u32);
                w.u32(*run_sec);
                w.u32(*agy_state as u32);
                w.u32(*agy_age);
                w.u32(*cdx_state as u32);
                w.u32(*cdx_age);
                w.u64(*today_k)?;
                w.u32(*cost_cents);
                w.str(&format!("{am}|{cm}|{hd}"))?;
                CMD_AI_BEACON
            }
            Self::AiQuota {
                slot,
                provider,
                rem_pct,
                pace_pct,
                reset_str,
                label,
            } => {
                if (*slot as usize) >= AI_QUOTA_SLOTS {
                    return Err("无效配额槽位".into());
                }
                w.u32(*slot as u32);
                w.u32(*provider as u32);
                w.i8(*rem_pct)?;
                w.i8(*pace_pct)?;
                w.str(&sanitize_optional_ascii(reset_str, 32, false))?;
                w.str(&sanitize_optional_ascii(label, 32, false))?;
                CMD_AI_QUOTA
            }
            Self::AiUsage { period, data } => {
                if (*period as usize) >= AI_PERIOD_COUNT {
                    return Err("无效统计周期".into());
                }
                w.u32(*period as u32);
                if let Some(d) = data {
                    w.u64(d.total_k)?;
                    w.u64(d.agy_k)?;
                    w.u64(d.cdx_k)?;
                    w.u64(d.in_k)?;
                    w.u64(d.cache_k)?;
                    w.u64(d.out_k)?;
                    w.u32(d.sessions);
                    w.u32(d.cost_cents);
                    w.u32(d.saved_cents);
                } else {
                    w.str("NA")?;
                }
                CMD_AI_USAGE
            }
            Self::AiModel {
                idx,
                provider,
                tok_k,
                cost_cents,
                pct,
                name,
            } => {
                if (*idx as usize) >= AI_MODEL_SLOTS {
                    return Err("无效模型槽位".into());
                }
                w.u32(*idx as u32);
                w.u32(*provider as u32);
                w.u64(*tok_k)?;
                w.u32(*cost_cents);
                w.u32(*pct as u32);
                w.str(&sanitize_optional_ascii(name, 48, false))?;
                CMD_AI_MODEL
            }
            Self::AiHist(data) => {
                if let Some(h) = data {
                    if h.curve_agy.len() != AI_CURVE_DAYS
                        || h.curve_cdx.len() != AI_CURVE_DAYS
                        || h.heat_98.len() != AI_HEAT_DAYS
                    {
                        return Err("无效 AI 历史长度".into());
                    }
                    w.str(&h.curve_agy)?;
                    w.str(&h.curve_cdx)?;
                    w.str(&h.heat_98)?;
                    for m in &h.months {
                        w.str(&sanitize_optional_ascii(m, 16, false))?;
                    }
                } else {
                    w.str("NA")?;
                }
                CMD_AI_HIST
            }
            Self::GalList => CMD_GAL_LIST,
            Self::GalClear => CMD_GAL_CLEAR,
            Self::GalDel(slot) => {
                w.u32((*slot).min((GALLERY_SLOTS - 1) as u8) as u32);
                CMD_GAL_DEL
            }
            Self::ClipDel => CMD_CLIP_DEL,
            Self::GalPut {
                slot,
                total_size,
                sha256_hex,
            } => {
                w.u32((*slot).min((GALLERY_SLOTS - 1) as u8) as u32);
                w.u32(*total_size);
                w.str(sha256_hex)?;
                CMD_GAL_PUT
            }
            Self::ClipPut {
                total_size,
                sha256_hex,
            } => {
                w.u32(*total_size);
                w.str(sha256_hex)?;
                CMD_CLIP_PUT
            }
            Self::GalShow(slot) => {
                if *slot >= GALLERY_SLOTS as u8
                    && *slot != GALLERY_CLOCK_SLOT as u8
                    && *slot != GALLERY_CLIP_SLOT as u8
                {
                    return Err("gallery slot out of range".into());
                }
                w.u32(*slot as u32);
                CMD_GAL_SHOW
            }
            Self::OtaBegin {
                total_size,
                sha256_hex,
            } => {
                w.u32(*total_size);
                w.str(sha256_hex)?;
                CMD_OTA_BEGIN
            }
            Self::Perf => CMD_PERF,
        };
        w.finish(id, seq)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Event {
    Pong(String),
    Applied {
        seq: u32,
        target: Target,
    },
    Action(String),
    State {
        face: u8,
        brightness: u8,
        light_theme: bool,
        rot180: bool,
        mode: Option<u8>,
    },
    AssetOk {
        seq: u32,
    },
    ArtOk,
    ArtErr,
    NpOk,
    NpErr,
    GalList {
        mask: u16,
        clip: bool,
    },
    GalCleared,
    GalDeleted,
    GalErr(String),
    GalReady {
        chunk_size: u32,
        slot: u8,
    },
    GalAck {
        offset: u32,
    },
    GalOk {
        slot: u8,
        count: u8,
    },
    OtaReady {
        chunk_size: u32,
        slot: String,
    },
    OtaAck {
        offset: u32,
    },
    OtaOk {
        slot: String,
    },
    OtaErr(String),
    Perf(String),
}

impl Event {
    pub fn parse_pong(line: &str) -> Option<Self> {
        let trimmed = line.trim();
        trimmed
            .starts_with("$PONG,")
            .then(|| Self::Pong(trimmed.to_owned()))
    }

    pub fn decode_x5(id: (u8, u16), data: &[u8]) -> Option<Self> {
        let mut r = FieldReader::new(data);
        match id {
            EVT_APPLIED => {
                let seq = r.next_u32()?;
                let preferred = r.next_u32()?;
                let mode = r.next_u32()?;
                let face = r.next_u32()?;
                let dim = r.next_u32()?;
                if !r.is_empty()
                    || preferred > MODE_MAX as u32
                    || mode > MODE_MAX as u32
                    || face > FACE_MAX as u32
                    || dim > 1
                {
                    return None;
                }
                Some(Self::Applied {
                    seq,
                    target: Target {
                        preferred: preferred as u8,
                        mode: mode as u8,
                        face: face as u8,
                        dim: dim == 1,
                    },
                })
            }
            EVT_ACT => {
                let first = r.next_str()?;
                let act = if r.is_empty() {
                    first
                } else {
                    let second = r.next_str()?;
                    if !r.is_empty() {
                        return None;
                    }
                    format!("{first},{second}")
                };
                let trimmed = act.trim();
                if trimmed.is_empty() || trimmed.len() > ACTION_MAX_LEN {
                    return None;
                }
                Some(Self::Action(trimmed.to_owned()))
            }
            EVT_STATE => {
                let face = r.next_u32()?;
                let bl = r.next_u32()?;
                let light = r.next_u32()?;
                let rot = r.next_u32()?;
                let mode = if r.is_empty() {
                    None
                } else {
                    let m = r.next_u32()?;
                    if m > MODE_MAX as u32 || !r.is_empty() {
                        return None;
                    }
                    Some(m as u8)
                };
                if face > FACE_MAX as u32 || bl > BRIGHTNESS_MAX as u32 || light > 1 || rot > 1 {
                    return None;
                }
                Some(Self::State {
                    face: face as u8,
                    brightness: bl as u8,
                    light_theme: light == 1,
                    rot180: rot == 1,
                    mode,
                })
            }
            EVT_ASSET_OK => {
                let seq = r.next_u32()?;
                r.is_empty().then_some(Self::AssetOk { seq })
            }
            EVT_ART_OK => r.is_empty().then_some(Self::ArtOk),
            EVT_ART_ERR => r.is_empty().then_some(Self::ArtErr),
            EVT_NP_OK => r.is_empty().then_some(Self::NpOk),
            EVT_NP_ERR => r.is_empty().then_some(Self::NpErr),
            EVT_GAL_LIST => {
                let mask = r.next_u32()?;
                let clip = r.next_u32()?;
                if !r.is_empty() || mask >= (1 << GALLERY_SLOTS) || clip > 1 {
                    return None;
                }
                Some(Self::GalList {
                    mask: mask as u16,
                    clip: clip == 1,
                })
            }
            EVT_GAL_CLEARED => r.is_empty().then_some(Self::GalCleared),
            EVT_GAL_DELETED => r.is_empty().then_some(Self::GalDeleted),
            EVT_GAL_ERR => {
                let reason = r.next_str()?;
                r.is_empty().then_some(Self::GalErr(reason))
            }
            EVT_GAL_READY => {
                let chunk_size = r.next_u32()?;
                let slot = r.next_u32()?;
                if !r.is_empty()
                    || (slot >= GALLERY_SLOTS as u32 && slot != GALLERY_CLIP_SLOT as u32)
                {
                    return None;
                }
                Some(Self::GalReady {
                    chunk_size,
                    slot: slot as u8,
                })
            }
            EVT_GAL_ACK => {
                let offset = r.next_u32()?;
                r.is_empty().then_some(Self::GalAck { offset })
            }
            EVT_GAL_OK => {
                let slot = r.next_u32()?;
                let count = r.next_u32()?;
                if !r.is_empty()
                    || (slot >= GALLERY_SLOTS as u32 && slot != GALLERY_CLIP_SLOT as u32)
                    || count > GALLERY_SLOTS as u32
                {
                    return None;
                }
                Some(Self::GalOk {
                    slot: slot as u8,
                    count: count as u8,
                })
            }
            EVT_OTA_READY => {
                let chunk_size = r.next_u32()?;
                let slot = r.next_str()?;
                r.is_empty().then_some(Self::OtaReady { chunk_size, slot })
            }
            EVT_OTA_ACK => {
                let offset = r.next_u32()?;
                r.is_empty().then_some(Self::OtaAck { offset })
            }
            EVT_OTA_OK => {
                let slot = r.next_str()?;
                r.is_empty().then_some(Self::OtaOk { slot })
            }
            EVT_OTA_ERR => {
                let reason = r.next_str()?;
                r.is_empty().then_some(Self::OtaErr(reason))
            }
            EVT_PERF => {
                let mut fields = Vec::new();
                while !r.is_empty() {
                    fields.push(r.next_str()?);
                }
                Some(Self::Perf(fields.join(",")))
            }
            _ => None,
        }
    }
}

#[derive(Default)]
pub struct Decoder {
    active: bool,
    escaped: bool,
    damaged: bool,
    data: Vec<u8>,
}

pub enum Incoming<'a> {
    Text,
    More,
    Invalid,
    Message((u8, u16), u32, &'a [u8]),
}

impl Decoder {
    pub fn feed(&mut self, b: u8) -> Incoming<'_> {
        if b == 254 {
            self.active = true;
            self.escaped = false;
            self.damaged = false;
            self.data.clear();
            return Incoming::More;
        }
        if !self.active {
            return Incoming::Text;
        }
        if b == 255 {
            self.active = false;
            let p = &self.data;
            let len = p.len();
            if self.escaped
                || self.damaged
                || len < 20
                || p[..3] != [b'M', b'O', VERSION]
                || p[6..8] != [0, 0]
                || p[12..16] != ((len - 20) as u32).to_le_bytes()
                || p[len - 4..] != crc32(&p[..len - 4]).to_le_bytes()
            {
                return Incoming::Invalid;
            }
            return Incoming::Message(
                (p[3], u16::from_le_bytes([p[4], p[5]])),
                u32::from_le_bytes(p[8..12].try_into().unwrap()),
                &p[16..len - 4],
            );
        }
        if self.data.len() >= MAX_PAYLOAD + 20 {
            self.damaged = true;
        } else if self.escaped {
            self.escaped = false;
            self.damaged |= (b ^ 32) < 253;
            self.data.push(b ^ 32);
        } else if b == 253 {
            self.escaped = true;
        } else {
            self.data.push(b);
        }
        Incoming::More
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn x5_command_and_event_roundtrip_and_bounds() {
        let raw = Command::Brightness(75).encode_x5(7).unwrap();
        let mut dec = Decoder::default();
        let mut got = None;
        for b in raw {
            if let Incoming::Message(id, seq, data) = dec.feed(b) {
                got = Some((id, seq, data.to_vec()));
            }
        }
        let (id, seq, payload) = got.unwrap();
        assert_eq!(id, CMD_B);
        assert_eq!(seq, 7);
        assert_eq!(payload, vec![255, 75, 0, 0, 0]);

        assert!(Command::GalShow(0).encode_x5(8).is_ok());
        assert!(Command::GalShow(GALLERY_CLOCK_SLOT as u8)
            .encode_x5(9)
            .is_ok());
        assert!(Command::GalShow(GALLERY_CLIP_SLOT as u8)
            .encode_x5(10)
            .is_ok());
        assert!(Command::GalShow(10).encode_x5(11).is_err());

        // Full u16 kind (kind > 255) roundtrips without aliasing low byte
        let hi_pkt = packet((1, 0x0182), 99, &[255, 1, 0, 0, 0]);
        let mut dec = Decoder::default();
        let mut hi_id = None;
        for b in hi_pkt {
            if let Incoming::Message(id, seq, _) = dec.feed(b) {
                hi_id = Some((id, seq));
            }
        }
        assert_eq!(hi_id, Some(((1, 0x0182), 99)));
        assert_eq!(Event::decode_x5((1, 0x0182), &[255, 1, 0, 0, 0]), None);

        // STATE enforces FACE_MAX (3), rejecting face == 4
        let mut w_ok = FieldWriter::new();
        w_ok.u32(3);
        w_ok.u32(75);
        w_ok.u32(1);
        w_ok.u32(0);
        w_ok.u32(1);
        assert_eq!(
            Event::decode_x5(EVT_STATE, &w_ok.buf),
            Some(Event::State {
                face: 3,
                brightness: 75,
                light_theme: true,
                rot180: false,
                mode: Some(1)
            })
        );

        let mut w_bad_face = FieldWriter::new();
        w_bad_face.u32(4);
        w_bad_face.u32(75);
        w_bad_face.u32(1);
        w_bad_face.u32(0);
        assert_eq!(Event::decode_x5(EVT_STATE, &w_bad_face.buf), None);

        // APPLIED event decode
        let mut w = FieldWriter::new();
        w.u32(42);
        w.u32(3);
        w.u32(1);
        w.u32(2);
        w.u32(1);
        assert_eq!(
            Event::decode_x5(EVT_APPLIED, &w.buf),
            Some(Event::Applied {
                seq: 42,
                target: Target {
                    preferred: 3,
                    mode: 1,
                    face: 2,
                    dim: true
                }
            })
        );
    }
}
