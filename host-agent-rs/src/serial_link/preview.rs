//! A partial or out-of-order capture never replaces the last complete frame.
use std::sync::Arc;

#[derive(Default)]
pub(super) struct Assembler {
    seq: u32,
    pixels: Vec<u8>,
    ready: Option<Arc<[u8]>>,
}

impl Assembler {
    pub fn start(&mut self, seq: u32) {
        self.seq = seq;
        self.pixels.clear();
    }
    pub fn rows(&mut self, seq: u32, data: &[u8]) {
        const SIZE: usize = 88 * 384 * 2;
        if seq == 0 || seq != self.seq || data.len() < 6 || data.len() % 2 != 0 {
            return;
        }
        let offset = u32::from_le_bytes(data[..4].try_into().unwrap()) as usize;
        let bytes = &data[4..];
        if offset != self.pixels.len() / 2 || offset + bytes.len() > SIZE {
            return;
        }
        self.pixels.reserve(bytes.len() * 2);
        for px in bytes.chunks_exact(2) {
            let rgb = u16::from_le_bytes([px[0], px[1]]);
            let b = (rgb << 3) as u8;
            let g = ((rgb >> 3) & 252) as u8;
            let r = ((rgb >> 8) & 248) as u8;
            self.pixels
                .extend_from_slice(&[b | (b >> 5), g | (g >> 6), r | (r >> 5), 255]);
        }
        if self.pixels.len() == SIZE * 2 {
            self.ready = Some(Arc::from(self.pixels.as_slice()));
            self.seq = 0;
        }
    }
    pub fn take(&mut self) -> Option<Arc<[u8]>> {
        self.ready.take()
    }
}
