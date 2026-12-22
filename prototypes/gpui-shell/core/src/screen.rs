//! 원격 화면 버퍼(BGRA). 타일 단위로 바뀐 곳을 기록합니다.

use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};

static TILE: AtomicUsize = AtomicUsize::new(256);

/// 새로 만드는 화면의 타일 크기(측정용). 기본 256.
pub fn set_tile(n: usize) {
    TILE.store(n.max(16), Relaxed);
}

pub struct Screen {
    pub w: usize,
    pub h: usize,
    pub data: Vec<u8>,
    dirty: Vec<bool>,
    tile: usize,
    pub cols: usize,
    pub rows: usize,
    /// 크기가 바뀔 때마다 증가합니다.
    pub generation: u64,
}

impl Screen {
    pub fn new(w: usize, h: usize) -> Self {
        let mut s = Self { w: 0, h: 0, data: vec![], dirty: vec![], tile: TILE.load(Relaxed), cols: 0, rows: 0, generation: 0 };
        s.resize(w, h);
        s
    }

    pub fn resize(&mut self, w: usize, h: usize) {
        self.w = w;
        self.h = h;
        self.cols = w.div_ceil(self.tile);
        self.rows = h.div_ceil(self.tile);
        self.data = vec![0; w * h * 4];
        self.dirty = vec![true; self.cols * self.rows];
        self.generation += 1;
    }

    pub fn mark_all(&mut self) {
        self.dirty.fill(true);
    }

    pub fn mark(&mut self, x: usize, y: usize, w: usize, h: usize) {
        if w == 0 || h == 0 || x >= self.w || y >= self.h {
            return;
        }
        let x1 = (x + w - 1).min(self.w - 1) / self.tile;
        let y1 = (y + h - 1).min(self.h - 1) / self.tile;
        for ty in y / self.tile..=y1 {
            for tx in x / self.tile..=x1 {
                self.dirty[ty * self.cols + tx] = true;
            }
        }
    }

    /// `src`(한 줄 `stride`바이트)의 (sx, sy)부터 w x h를 (x, y)에 복사합니다. 화면 밖은 잘라냅니다.
    #[allow(clippy::too_many_arguments)]
    pub fn blit(&mut self, src: &[u8], stride: usize, sx: usize, sy: usize, x: usize, y: usize, w: usize, h: usize) {
        if x >= self.w || y >= self.h {
            return;
        }
        let w = w.min(self.w - x);
        let h = h.min(self.h - y);
        for row in 0..h {
            let s = (sy + row) * stride + sx * 4;
            let d = ((y + row) * self.w + x) * 4;
            let Some(line) = src.get(s..s + w * 4) else { break };
            self.data[d..d + w * 4].copy_from_slice(line);
        }
        self.mark(x, y, w, h);
    }

    pub fn copy_within(&mut self, sx: usize, sy: usize, x: usize, y: usize, w: usize, h: usize) {
        if sx + w > self.w || x + w > self.w || sy + h > self.h || y + h > self.h {
            return;
        }
        let mut tmp = Vec::with_capacity(w * h * 4);
        for row in sy..sy + h {
            let s = (row * self.w + sx) * 4;
            tmp.extend_from_slice(&self.data[s..s + w * 4]);
        }
        self.blit(&tmp, w * 4, 0, 0, x, y, w, h);
    }

    pub fn take_dirty(&mut self) -> Vec<usize> {
        let out = (0..self.dirty.len()).filter(|&i| self.dirty[i]).collect();
        self.dirty.fill(false);
        out
    }

    /// 타일 번호의 (x, y, w, h).
    pub fn tile_rect(&self, i: usize) -> (usize, usize, usize, usize) {
        let (x, y) = (i % self.cols * self.tile, i / self.cols * self.tile);
        (x, y, self.tile.min(self.w - x), self.tile.min(self.h - y))
    }

    /// 타일 픽셀을 불투명 BGRA로 꺼냅니다.
    pub fn tile_pixels(&self, i: usize) -> Vec<u8> {
        let (x, y, w, h) = self.tile_rect(i);
        let mut out = Vec::with_capacity(w * h * 4);
        for row in y..y + h {
            let s = (row * self.w + x) * 4;
            out.extend_from_slice(&self.data[s..s + w * 4]);
        }
        for px in out.as_chunks_mut::<4>().0 {
            px[3] = 255;
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn blit_marks_only_touched_tiles_and_clips() {
        let mut s = Screen::new(1920, 1080);
        assert_eq!(s.take_dirty().len(), 8 * 5);
        let src = vec![7u8; 300 * 10 * 4];
        s.blit(&src, 300 * 4, 0, 0, 200, 250, 300, 10);
        assert_eq!(s.take_dirty(), vec![0, 1, 8, 9]);
        s.blit(&src, 300 * 4, 0, 0, 1900, 1075, 300, 10);
        assert_eq!(s.take_dirty(), vec![8 * 4 + 7]);
        assert_eq!(s.data[(1079 * 1920 + 1919) * 4], 7);
        assert_eq!(s.tile_pixels(39).len(), 128 * 56 * 4);
    }
}
