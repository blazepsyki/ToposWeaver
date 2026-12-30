// SPDX-License-Identifier: MIT OR Apache-2.0

//! 원격 화면을 타일로 나눠 바뀐 타일만 GPU에 올립니다.

use std::sync::Arc;

use gpui::{App, Bounds, Corners, Pixels, Point, RenderImage, Window, point, px};
use topos_core::display::RemoteDisplayState;

const TILE: usize = 256;

#[derive(Default)]
pub struct Tiles {
    width: usize,
    height: usize,
    tiles: Vec<Tile>,
}

#[derive(Clone)]
struct Tile {
    image: Option<Arc<RenderImage>>,
    dirty: bool,
}

/// 원격 화면이 놓인 자리와 배율입니다.
#[derive(Clone, Copy)]
pub struct Fit {
    pub origin: Point<Pixels>,
    pub scale: f32,
}

impl Fit {
    pub fn new(bounds: Bounds<Pixels>, width: usize, height: usize) -> Self {
        let (w, h) = (f32::from(bounds.size.width), f32::from(bounds.size.height));
        let scale = (w / width.max(1) as f32).min(h / height.max(1) as f32);
        let origin = bounds.origin + point(px((w - width as f32 * scale) / 2.), px((h - height as f32 * scale) / 2.));
        Self { origin, scale }
    }

    /// 창 위의 위치를 원격 화면의 좌표로 바꿉니다. 화면 밖은 가장자리로 맞춥니다.
    pub fn to_remote(self, p: Point<Pixels>, width: u16, height: u16) -> (u16, u16) {
        let at = |v: Pixels, max: u16| {
            (f32::from(v) / self.scale.max(0.001)).clamp(0., f32::from(max.saturating_sub(1))) as u16
        };
        (at(p.x - self.origin.x, width), at(p.y - self.origin.y, height))
    }
}

impl Tiles {
    fn cols(&self) -> usize {
        self.width.div_ceil(TILE)
    }

    fn rect(&self, index: usize) -> (usize, usize, usize, usize) {
        let (x, y) = (index % self.cols() * TILE, index / self.cols() * TILE);
        (x, y, TILE.min(self.width - x), TILE.min(self.height - y))
    }

    /// 방금 받은 갱신에서 바뀐 타일을 표시합니다. 갱신을 받을 때마다 불러야 합니다.
    pub fn mark(&mut self, display: &RemoteDisplayState) {
        let (width, height) = (display.width as usize, display.height as usize);
        let resized = (width, height) != (self.width, self.height);
        if resized {
            (self.width, self.height) = (width, height);
            // 이전 타일은 크기가 달라도 다음 그리기에서 GPU 메모리를 돌려줘야 하므로 남겨 둡니다.
            let count = self.cols() * height.div_ceil(TILE);
            let empty = Tile { image: None, dirty: true };
            self.tiles.resize(count.max(self.tiles.len()), empty);
        }
        if resized || display.full_upload {
            self.tiles.iter_mut().for_each(|tile| tile.dirty = true);
            return;
        }
        for r in &display.dirty_rects {
            let (x, y, w, h) = (r.x as usize, r.y as usize, r.width as usize, r.height as usize);
            let (right, bottom) = ((x + w).min(width), (y + h).min(height));
            if x >= right || y >= bottom {
                continue;
            }
            for row in y / TILE..=(bottom - 1) / TILE {
                for col in x / TILE..=(right - 1) / TILE {
                    let index = row * self.cols() + col;
                    self.tiles[index].dirty = true;
                }
            }
        }
    }

    /// 세션을 닫을 때 GPU 메모리를 돌려줍니다.
    pub fn clear(&mut self, cx: &mut App) {
        for image in self.tiles.drain(..).filter_map(|tile| tile.image) {
            cx.drop_image(image, None);
        }
        (self.width, self.height) = (0, 0);
    }

    pub fn paint(&mut self, display: &RemoteDisplayState, fit: Fit, window: &mut Window, cx: &mut App) {
        if self.width == 0 || self.height == 0 {
            return;
        }
        let count = self.cols() * self.height.div_ceil(TILE);
        for tile in self.tiles.drain(count.min(self.tiles.len())..) {
            if let Some(image) = tile.image {
                cx.drop_image(image, Some(window));
            }
        }
        // 타일 경계를 장치 픽셀에 맞춰 틈이 보이지 않게 합니다.
        let device = window.scale_factor();
        let edge = |origin: Pixels, at: usize| {
            px(((f32::from(origin) + at as f32 * fit.scale) * device).round() / device)
        };
        for index in 0..self.tiles.len() {
            let (x, y, w, h) = self.rect(index);
            if std::mem::take(&mut self.tiles[index].dirty) {
                let pixels = bgra(&display.rgba, self.width, (x, y, w, h));
                let image = pixels.and_then(|p| image::RgbaImage::from_raw(w as u32, h as u32, p));
                let image = image.map(|i| Arc::new(RenderImage::new([image::Frame::new(i)])));
                if let Some(old) = std::mem::replace(&mut self.tiles[index].image, image) {
                    cx.drop_image(old, Some(window));
                }
            }
            if let Some(image) = &self.tiles[index].image {
                let corner = |x, y| point(edge(fit.origin.x, x), edge(fit.origin.y, y));
                let bounds = Bounds::from_corners(corner(x, y), corner(x + w, y + h));
                let _ = window.paint_image(bounds, bounds, Corners::default(), image.clone(), 0, false);
            }
        }
    }
}

/// 타일 하나를 불투명한 BGRA로 꺼냅니다. GPUI는 BGRA 순서를 씁니다.
fn bgra(rgba: &[u8], width: usize, (x, y, w, h): (usize, usize, usize, usize)) -> Option<Vec<u8>> {
    let mut out = vec![0; w * h * 4];
    for (row, line) in (y..y + h).zip(out.chunks_exact_mut(w * 4)) {
        let start = (row * width + x) * 4;
        convert(line, rgba.get(start..start + w * 4)?);
    }
    Some(out)
}

/// 화면이 모두 바뀌는 4K에서는 1초에 5억 픽셀 가까이 바꾸므로 여러 픽셀을 한꺼번에 바꿉니다.
fn convert(to: &mut [u8], from: &[u8]) {
    #[cfg(target_arch = "x86_64")]
    if is_x86_feature_detected!("avx2") {
        // SAFETY: AVX2를 쓸 수 있는지 확인했습니다.
        return unsafe { convert_avx2(to, from) };
    }
    convert_any(to, from);
}

/// 하는 일은 [`convert_any`]와 같고, 컴파일러가 AVX2 명령을 쓰게 합니다.
#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2")]
fn convert_avx2(to: &mut [u8], from: &[u8]) {
    convert_any(to, from);
}

#[inline(always)]
fn convert_any(to: &mut [u8], from: &[u8]) {
    for (to, from) in to.as_chunks_mut::<4>().0.iter_mut().zip(from.as_chunks::<4>().0) {
        let v = u32::from_le_bytes(*from);
        *to = (v & 0xff00 | v >> 16 & 0xff | (v & 0xff) << 16 | 0xff00_0000).to_le_bytes();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::size;
    use topos_core::display::FrameUpdate;

    fn dirty(tiles: &mut Tiles) -> Vec<usize> {
        let found = (0..tiles.tiles.len()).filter(|i| tiles.tiles[*i].dirty).collect();
        tiles.tiles.iter_mut().for_each(|t| t.dirty = false);
        found
    }

    #[test]
    fn marks_only_the_tiles_that_changed() {
        let mut display = RemoteDisplayState::new(600, 300);
        let mut tiles = Tiles::default();
        let rect = |x, y, width: u16, height: u16| FrameUpdate::Rect {
            x,
            y,
            width,
            height,
            rgba: vec![9; width as usize * height as usize * 4],
        };
        display.apply_batch([rect(0, 0, 1, 1)]);
        tiles.mark(&display);
        assert_eq!(dirty(&mut tiles), [0, 1, 2, 3, 4, 5]);
        display.apply_batch([rect(255, 10, 2, 2)]);
        tiles.mark(&display);
        assert_eq!(dirty(&mut tiles), [0, 1]);
        display.apply_batch([rect(599, 299, 1, 1)]);
        tiles.mark(&display);
        assert_eq!(dirty(&mut tiles), [5]);
        assert_eq!(tiles.rect(5), (512, 256, 88, 44));
        display.apply_batch([FrameUpdate::Full { width: 100, height: 100, rgba: vec![0; 40_000] }]);
        tiles.mark(&display);
        assert_eq!((tiles.width, tiles.height, tiles.cols()), (100, 100, 1));
    }

    #[test]
    fn converts_pixels_and_positions() {
        let rgba = [1, 2, 3, 0, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15];
        assert_eq!(bgra(&rgba, 2, (1, 0, 1, 2)).unwrap(), [6, 5, 4, 255, 14, 13, 12, 255]);
        assert!(bgra(&rgba, 2, (0, 0, 2, 3)).is_none());
        // 여러 픽셀을 한꺼번에 바꿔도 하나씩 바꾼 것과 같아야 합니다.
        let line: Vec<u8> = (0..37 * 4).map(|v| (v * 7) as u8).collect();
        let one: Vec<u8> = line.chunks(4).flat_map(|p| [p[2], p[1], p[0], 255]).collect();
        let mut any = vec![0; line.len()];
        convert_any(&mut any, &line);
        assert_eq!((bgra(&line, 37, (0, 0, 37, 1)).unwrap(), any), (one.clone(), one));

        let fit = Fit::new(Bounds::new(point(px(10.), px(20.)), size(px(200.), px(200.))), 100, 50);
        assert_eq!((fit.scale, fit.origin), (2., point(px(10.), px(70.))));
        assert_eq!(fit.to_remote(point(px(30.), px(90.)), 100, 50), (10, 10));
        assert_eq!(fit.to_remote(point(px(0.), px(900.)), 100, 50), (0, 49));
    }
}
