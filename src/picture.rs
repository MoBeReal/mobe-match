//! Tells how much two pictures look alike, to find an official picture of an episode in a file.

use std::cell::RefCell;
use std::rc::Rc;

use image::{GrayImage, RgbaImage, imageops};

const WIDTH: u32 = 32;
const HEIGHT: u32 = 18;
/// Below this variance a picture is plain.
const PLAIN: f32 = 10.0;

/// A picture made ready to be compared: grey, without black bars.
pub struct Look {
    grey: GrayImage,
    /// The parts made so far. A picture is compared with many others, nearly all of one shape.
    parts: RefCell<Vec<(f32, Rc<[f32]>)>>,
}

impl Look {
    pub fn new(image: &RgbaImage) -> Self {
        let grey = imageops::grayscale(image);
        let (w, h) = grey.dimensions();
        let row = |y: u32| (0..w).all(|x| grey[(x, y)][0] < 24);
        let column = |x: u32| (0..h).all(|y| grey[(x, y)][0] < 24);
        // Bars take at most a third of the picture on each side; more than that is a dark scene.
        let top = (0..h / 3).take_while(|y| row(*y)).count() as u32;
        let bottom = (0..h / 3).take_while(|y| row(h - 1 - y)).count() as u32;
        let left = (0..w / 3).take_while(|x| column(*x)).count() as u32;
        let right = (0..w / 3).take_while(|x| column(w - 1 - x)).count() as u32;
        // Bars come in equal pairs.
        let (tall, wide) = (top.min(bottom), left.min(right));
        let grey = imageops::crop_imm(&grey, wide, tall, w - 2 * wide, h - 2 * tall).to_image();
        Self { grey, parts: RefCell::default() }
    }

    fn shape(&self) -> f32 {
        self.grey.width() as f32 / self.grey.height() as f32
    }

    /// Whether it's black, or so even that it looks like nothing in particular.
    pub fn is_plain(&self) -> bool {
        let part = self.part(self.shape());
        let mean = part.iter().sum::<f32>() / part.len() as f32;
        part.iter().map(|v| (v - mean) * (v - mean)).sum::<f32>() < PLAIN * part.len() as f32
    }

    /// The middle part with the given width-to-height ratio, shrunk.
    fn part(&self, shape: f32) -> Rc<[f32]> {
        // Hardly different shapes give the same part.
        let shape = (shape * 50.0).round().max(1.0) / 50.0;
        let mut parts = self.parts.borrow_mut();
        if let Some((_, part)) = parts.iter().find(|p| p.0 == shape) {
            return part.clone();
        }
        // Dark scenes, where the bars can't be told, have all kinds of shapes.
        if parts.len() >= 16 {
            parts.clear();
        }
        let part = self.make_part(shape);
        parts.push((shape, part.clone()));
        part
    }

    fn make_part(&self, shape: f32) -> Rc<[f32]> {
        let (w, h) = self.grey.dimensions();
        let (cw, ch) = if self.shape() > shape {
            ((h as f32 * shape).round() as u32, h)
        } else {
            (w, (w as f32 / shape).round() as u32)
        };
        let (cw, ch) = (cw.clamp(1, w), ch.clamp(1, h));
        let cut = imageops::crop_imm(&self.grey, (w - cw) / 2, (h - ch) / 2, cw, ch).to_image();
        let small = imageops::resize(&cut, WIDTH, HEIGHT, imageops::FilterType::Triangle);
        small.pixels().map(|p| p[0] as f32).collect()
    }

    /// 1 for the same picture, around 0 for unrelated ones. Brightness and contrast don't matter.
    pub fn likeness(&self, other: &Look) -> f32 {
        // Both cut to the same shape, because one may be a wide version of the other.
        let shape = (self.shape() * other.shape()).sqrt();
        let same_shape = (self.shape() / other.shape() - 1.0).abs() < 0.04;
        let direct = correlation(&self.part(shape), &other.part(shape));
        if same_shape {
            return direct;
        }
        let narrow = self.shape().min(other.shape());
        let wide = self.shape().max(other.shape());
        [narrow, wide].iter().map(|s| correlation(&self.part(*s), &other.part(*s))).fold(direct, f32::max)
    }
}

fn correlation(a: &[f32], b: &[f32]) -> f32 {
    let mean = |v: &[f32]| v.iter().sum::<f32>() / v.len() as f32;
    let (ma, mb) = (mean(a), mean(b));
    let (mut ab, mut aa, mut bb) = (0.0, 0.0, 0.0);
    for (x, y) in a.iter().zip(b) {
        let (x, y) = (x - ma, y - mb);
        ab += x * y;
        aa += x * x;
        bb += y * y;
    }
    // A plain black or white frame looks like nothing in particular.
    if aa < PLAIN * a.len() as f32 || bb < PLAIN * a.len() as f32 {
        return 0.0;
    }
    ab / (aa * bb).sqrt()
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::Rgba;

    fn scene(seed: f32, w: u32, h: u32) -> RgbaImage {
        RgbaImage::from_fn(w, h, |x, y| {
            let (u, v) = (x as f32 / w as f32, y as f32 / h as f32);
            let value =
                128.0 + 60.0 * (u * 9.0 * seed + v * 4.0).sin() + 50.0 * (v * 11.0 - u * 3.0 * seed + seed * 2.0).cos();
            let value = value.clamp(40.0, 255.0) as u8;
            Rgba([value, value, value, 255])
        })
    }

    #[test]
    fn same_and_different() {
        let a = Look::new(&scene(1.0, 300, 169));
        let mut darker = scene(1.0, 256, 144);
        for p in darker.pixels_mut() {
            let v = (p[0] as f32 * 0.7 + 10.0) as u8;
            *p = Rgba([v, v, v, 255]);
        }
        assert!(a.likeness(&Look::new(&darker)) > 0.98);
        assert!(a.likeness(&Look::new(&scene(1.7, 256, 144))) < 0.6);
    }

    #[test]
    fn black_bars_are_ignored() {
        let wide = scene(1.0, 256, 107);
        let mut boxed = RgbaImage::from_pixel(256, 144, Rgba([0, 0, 0, 255]));
        imageops::overlay(&mut boxed, &wide, 0, 18);
        assert!(Look::new(&wide).likeness(&Look::new(&boxed)) > 0.97);
    }

    #[test]
    fn black_frame_matches_nothing() {
        let black = Look::new(&RgbaImage::from_pixel(256, 144, Rgba([0, 0, 0, 255])));
        assert_eq!(black.likeness(&Look::new(&scene(1.0, 256, 144))), 0.0);
        assert_eq!(black.likeness(&black), 0.0);
        assert!(black.is_plain() && !Look::new(&scene(1.0, 256, 144)).is_plain());
    }
}
