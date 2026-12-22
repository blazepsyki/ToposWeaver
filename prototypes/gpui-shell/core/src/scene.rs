//! 시험용 합성 화면. 시험 서버와 UI 벤치가 같은 그림을 씁니다.
//! 왼쪽 위에 밀리초 시각을 흑백 칸으로 새겨 화면이 도착할 때까지의 지연을 잽니다.

use std::time::{SystemTime, UNIX_EPOCH};

pub const CELL: usize = 16;
pub const CLOCK_BITS: usize = 40; // 시각 32비트 + 검사값 8비트

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    /// 화면 전체가 매 프레임 바뀝니다(동영상에 가까운 최악 조건).
    Full,
    /// 640x360 영역만 움직입니다(일반 업무 화면).
    Partial,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Rect {
    pub x: usize,
    pub y: usize,
    pub w: usize,
    pub h: usize,
}

pub fn now_ms() -> u32 {
    SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_millis() as u32
}

fn check(v: u32) -> u8 {
    v.to_le_bytes().iter().fold(0x5A, |a, b| a.rotate_left(3) ^ b)
}

pub struct Scene {
    pub w: usize,
    pub h: usize,
    pub mode: Mode,
    pub data: Vec<u8>, // BGRA
    pattern: Vec<u8>,  // 높이 h + PERIOD인 BGRA 무늬
    tick: usize,
    block: Rect,
}

const PERIOD: usize = 256;

impl Scene {
    pub fn new(w: usize, h: usize, mode: Mode) -> Self {
        let mut pattern = vec![0u8; w * (h + PERIOD) * 4];
        for y in 0..h + PERIOD {
            for x in 0..w {
                let i = (y * w + x) * 4;
                let line = if x % 64 == 0 || y % 64 == 0 { 60 } else { 0 };
                pattern[i] = (y as u8).wrapping_add(line);
                pattern[i + 1] = (x * 160 / w) as u8 + line;
                pattern[i + 2] = ((x + y) as u8) / 2 + line;
                pattern[i + 3] = 255;
            }
        }
        let data = pattern[..w * h * 4].to_vec();
        let block = Rect { x: 0, y: 64, w: 640.min(w), h: 360.min(h - 64) };
        Self { w, h, mode, data, pattern, tick: 0, block }
    }

    /// 다음 프레임을 만들고 바뀐 영역을 돌려줍니다.
    pub fn advance(&mut self) -> Vec<Rect> {
        self.tick += 1;
        let full = Rect { x: 0, y: 0, w: self.w, h: self.h };
        let mut dirty = match self.mode {
            Mode::Full => {
                let off = (self.tick * 3 % PERIOD) * self.w * 4;
                let n = self.data.len();
                self.data.copy_from_slice(&self.pattern[off..off + n]);
                vec![full]
            }
            Mode::Partial => {
                let old = self.block;
                self.copy_pattern(old, 0);
                let mut b = old;
                b.x = (self.tick * 8) % (self.w - b.w + 1);
                self.copy_pattern(b, 128);
                self.block = b;
                let x0 = old.x.min(b.x);
                let x1 = (old.x + old.w).max(b.x + b.w);
                vec![Rect { x: x0, y: b.y, w: x1 - x0, h: b.h }]
            }
        };
        self.stamp(now_ms());
        if self.mode == Mode::Partial {
            dirty.push(Rect { x: 0, y: 0, w: CELL * CLOCK_BITS, h: CELL });
        }
        dirty
    }

    fn copy_pattern(&mut self, r: Rect, yoff: usize) {
        for y in r.y..r.y + r.h {
            let d = (y * self.w + r.x) * 4;
            let s = ((y + yoff) * self.w + r.x) * 4;
            self.data[d..d + r.w * 4].copy_from_slice(&self.pattern[s..s + r.w * 4]);
        }
    }

    fn stamp(&mut self, v: u32) {
        let bits = (v as u64) | ((check(v) as u64) << 32);
        for b in 0..CLOCK_BITS {
            let c = if bits >> b & 1 == 1 { 255 } else { 0 };
            for y in 0..CELL {
                let s = (y * self.w + b * CELL) * 4;
                for px in self.data[s..s + CELL * 4].chunks_exact_mut(4) {
                    px.copy_from_slice(&[c, c, c, 255]);
                }
            }
        }
    }

    pub fn extract(&self, r: Rect) -> Vec<u8> {
        let mut out = Vec::with_capacity(r.w * r.h * 4);
        for y in r.y..r.y + r.h {
            let s = (y * self.w + r.x) * 4;
            out.extend_from_slice(&self.data[s..s + r.w * 4]);
        }
        out
    }
}

/// 화면에 새겨진 시각을 읽습니다. 검사값이 맞지 않으면 None.
pub fn read_clock(data: &[u8], w: usize) -> Option<u32> {
    if w < CELL * CLOCK_BITS {
        return None;
    }
    let mut bits = 0u64;
    for b in 0..CLOCK_BITS {
        let i = (CELL / 2 * w + b * CELL + CELL / 2) * 4;
        if *data.get(i + 1)? > 127 {
            bits |= 1 << b;
        }
    }
    let v = bits as u32;
    (check(v) == (bits >> 32) as u8).then_some(v)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clock_round_trips_and_detects_damage() {
        let mut s = Scene::new(800, 600, Mode::Partial);
        s.stamp(0xDEAD_BEEF);
        assert_eq!(read_clock(&s.data, 800), Some(0xDEAD_BEEF));
        for y in 0..CELL {
            for x in 0..CELL {
                let i = (y * 800 + x) * 4;
                for c in 0..3 {
                    s.data[i + c] = 255 - s.data[i + c];
                }
            }
        }
        assert_eq!(read_clock(&s.data, 800), None);
    }

    #[test]
    fn partial_dirty_rects_cover_every_changed_pixel() {
        let mut s = Scene::new(1920, 1080, Mode::Partial);
        for _ in 0..200 {
            let before = s.data.clone();
            let rects = s.advance();
            for (i, (a, b)) in before.chunks_exact(4).zip(s.data.chunks_exact(4)).enumerate() {
                if a != b {
                    let (x, y) = (i % 1920, i / 1920);
                    assert!(rects.iter().any(|r| x >= r.x && x < r.x + r.w && y >= r.y && y < r.y + r.h));
                }
            }
        }
    }
}
