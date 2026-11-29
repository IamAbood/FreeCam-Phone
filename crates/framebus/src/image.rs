//! NV12 frame helpers shared by the receiver and the virtual camera sources.

#[derive(Clone, Debug, PartialEq)]
pub struct Frame {
    pub width: usize,
    pub height: usize,
    /// NV12: `width*height` luma bytes, then `width*height/2` interleaved UV.
    pub data: Vec<u8>,
}

impl Frame {
    pub fn new(width: usize, height: usize) -> Frame {
        let mut data = vec![16u8; width * height * 3 / 2];
        data[width * height..].fill(128);
        Frame {
            width,
            height,
            data,
        }
    }

    /// Nearest-neighbour resize that keeps the aspect ratio by centre-cropping
    /// (a landscape frame into a portrait camera keeps its middle, and vice versa).
    /// ponytail: nearest only; bilinear if quality complaints.
    pub fn scaled(&self, w: usize, h: usize) -> Frame {
        if (w, h) == (self.width, self.height) {
            return self.clone();
        }
        let (sw, sh) = (self.width, self.height);
        let (cw, ch) = if sw * h > w * sh {
            (sh * w / h, sh)
        } else {
            (sw, sw * h / w)
        };
        let (x0, y0) = (((sw - cw) / 2) & !1, ((sh - ch) / 2) & !1);
        let mut out = Frame::new(w, h);
        let xs: Vec<usize> = (0..w).map(|x| x0 + x * cw / w).collect();
        for y in 0..h {
            let src = &self.data[(y0 + y * ch / h) * sw..];
            let dst = &mut out.data[y * w..(y + 1) * w];
            for (d, &sx) in dst.iter_mut().zip(&xs) {
                *d = src[sx];
            }
        }
        let (sw2, sh2, w2, h2) = (sw / 2, sh / 2, w / 2, h / 2);
        let (suv, duv) = (sw * sh, w * h);
        for y in 0..h2 {
            let sy = (y0 / 2 + y * (ch / 2) / h2).min(sh2.saturating_sub(1));
            for x in 0..w2 {
                let sx = (x0 / 2 + x * (cw / 2) / w2).min(sw2.saturating_sub(1));
                let s = suv + sy * sw + sx * 2;
                let d = duv + y * w + x * 2;
                out.data[d] = self.data[s];
                out.data[d + 1] = self.data[s + 1];
            }
        }
        out
    }

    pub fn mirror(&mut self) {
        let (w, h) = (self.width, self.height);
        for row in self.data[..w * h].chunks_exact_mut(w) {
            row.reverse();
        }
        for row in self.data[w * h..].chunks_exact_mut(w) {
            row.reverse();
            for uv in row.as_chunks_mut::<2>().0 {
                uv.swap(0, 1);
            }
        }
    }

    /// Colour grading: luma through `y_lut`; chroma scaled by `sat` around grey,
    /// then shifted by (`du`, `dv`) (+du = bluer, +dv = redder).
    pub fn grade(&mut self, y_lut: &[u8; 256], sat: f32, du: f32, dv: f32) {
        let wh = self.width * self.height;
        let (y, uv) = self.data.split_at_mut(wh);
        for p in y {
            *p = y_lut[*p as usize];
        }
        let shift = |v: u8, d: f32| (128.0 + (v as f32 - 128.0) * sat + d).clamp(0.0, 255.0) as u8;
        for p in uv.as_chunks_mut::<2>().0 {
            p[0] = shift(p[0], du);
            p[1] = shift(p[1], dv);
        }
    }

    /// Skin smoothing: luma blended half-and-half with a 3x3 box blur of itself.
    pub fn soften(&mut self) {
        let (w, h) = (self.width, self.height);
        if w < 3 || h < 3 {
            return;
        }
        let src = self.data[..w * h].to_vec();
        let mut row = vec![0u16; w]; // horizontal 3-tap sums of the current row
        let mut sums = vec![vec![0u16; w]; 3];
        let hsum = |y: usize, out: &mut [u16]| {
            let r = &src[y * w..(y + 1) * w];
            out[0] = r[0] as u16 * 2 + r[1] as u16;
            for x in 1..w - 1 {
                out[x] = r[x - 1] as u16 + r[x] as u16 + r[x + 1] as u16;
            }
            out[w - 1] = r[w - 2] as u16 + r[w - 1] as u16 * 2;
        };
        for y in 0..h {
            for (k, dy) in [-1isize, 0, 1].into_iter().enumerate() {
                let yy = (y as isize + dy).clamp(0, h as isize - 1) as usize;
                hsum(yy, &mut row);
                sums[k].copy_from_slice(&row);
            }
            for x in 0..w {
                let blur = (sums[0][x] + sums[1][x] + sums[2][x]) / 9;
                let o = y * w + x;
                self.data[o] = ((src[o] as u16 + blur) / 2) as u8;
            }
        }
    }

    pub fn rotate180(&mut self) {
        let wh = self.width * self.height;
        self.data[..wh].reverse();
        let uv = &mut self.data[wh..];
        uv.reverse();
        for p in uv.as_chunks_mut::<2>().0 {
            p.swap(0, 1);
        }
    }

    /// Top-down BGR24, the layout softcam's scSendFrame expects.
    pub fn to_bgr24(&self, out: &mut Vec<u8>) {
        self.convert(out, 3, |px, r, g, b| px.copy_from_slice(&[b, g, r]));
    }

    pub fn to_rgba(&self, out: &mut Vec<u8>) {
        self.convert(out, 4, |px, r, g, b| px.copy_from_slice(&[r, g, b, 255]));
    }

    fn convert(&self, out: &mut Vec<u8>, bpp: usize, put: impl Fn(&mut [u8], u8, u8, u8)) {
        let (w, h) = (self.width, self.height);
        out.resize(w * h * bpp, 0);
        let (y_plane, uv) = self.data.split_at(w * h);
        for y in 0..h {
            for x in 0..w {
                // BT.601 limited range, integer approximation.
                let c = y_plane[y * w + x] as i32 - 16;
                let i = (y / 2) * w + (x & !1);
                let d = uv[i] as i32 - 128;
                let e = uv[i + 1] as i32 - 128;
                let r = (298 * c + 409 * e + 128) >> 8;
                let g = (298 * c - 100 * d - 208 * e + 128) >> 8;
                let b = (298 * c + 516 * d + 128) >> 8;
                let o = (y * w + x) * bpp;
                put(
                    &mut out[o..o + bpp],
                    r.clamp(0, 255) as u8,
                    g.clamp(0, 255) as u8,
                    b.clamp(0, 255) as u8,
                );
            }
        }
    }

    /// The "FreeCam Phone — waiting for phone" card shown when no phone is connected.
    pub fn placeholder(w: usize, h: usize) -> Frame {
        Frame::card(w, h, "FreeCam Phone \u{2014} waiting for phone")
    }

    /// A grey card with one line of large white text (letters that `glyph` knows).
    pub fn card(w: usize, h: usize, text: &str) -> Frame {
        let mut f = Frame::new(w, h);
        f.data[..w * h].fill(40);
        let cols = text.chars().count() * 6;
        let scale = (w * 8 / 10 / cols).max(1);
        let x0 = (w.saturating_sub(cols * scale)) / 2;
        let y0 = (h.saturating_sub(7 * scale)) / 2;
        for (i, ch) in text.chars().enumerate() {
            let g = glyph(ch);
            for (gy, bits) in g.iter().enumerate() {
                for gx in 0..5 {
                    if bits >> (4 - gx) & 1 == 0 {
                        continue;
                    }
                    for dy in 0..scale {
                        let y = y0 + gy * scale + dy;
                        let x = x0 + (i * 6 + gx) * scale;
                        if y < h && x + scale <= w {
                            f.data[y * w + x..y * w + x + scale].fill(235);
                        }
                    }
                }
            }
        }
        f
    }
}

fn glyph(c: char) -> [u8; 7] {
    match c {
        'F' => [0x1F, 0x10, 0x10, 0x1E, 0x10, 0x10, 0x10],
        'B' => [0x1E, 0x11, 0x11, 0x1E, 0x11, 0x11, 0x1E],
        'b' => [0x10, 0x10, 0x16, 0x19, 0x11, 0x11, 0x1E],
        'c' => [0x00, 0x00, 0x0E, 0x10, 0x10, 0x11, 0x0E],
        'k' => [0x10, 0x10, 0x12, 0x14, 0x18, 0x14, 0x12],
        'C' => [0x0E, 0x11, 0x10, 0x10, 0x10, 0x11, 0x0E],
        'P' => [0x1E, 0x11, 0x11, 0x1E, 0x10, 0x10, 0x10],
        'r' => [0x00, 0x00, 0x16, 0x19, 0x10, 0x10, 0x10],
        'e' => [0x00, 0x00, 0x0E, 0x11, 0x1F, 0x10, 0x0E],
        'a' => [0x00, 0x00, 0x0E, 0x01, 0x0F, 0x11, 0x0F],
        'm' => [0x00, 0x00, 0x1A, 0x15, 0x15, 0x11, 0x11],
        'h' => [0x10, 0x10, 0x16, 0x19, 0x11, 0x11, 0x11],
        'o' => [0x00, 0x00, 0x0E, 0x11, 0x11, 0x11, 0x0E],
        'n' => [0x00, 0x00, 0x16, 0x19, 0x11, 0x11, 0x11],
        'w' => [0x00, 0x00, 0x11, 0x11, 0x15, 0x15, 0x0A],
        'i' => [0x04, 0x00, 0x0C, 0x04, 0x04, 0x04, 0x0E],
        't' => [0x08, 0x08, 0x1C, 0x08, 0x08, 0x09, 0x06],
        'g' => [0x00, 0x0F, 0x11, 0x11, 0x0F, 0x01, 0x0E],
        'f' => [0x06, 0x09, 0x08, 0x1C, 0x08, 0x08, 0x08],
        '\u{2014}' => [0x00, 0x00, 0x00, 0x1F, 0x00, 0x00, 0x00],
        _ => [0; 7],
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ramp(w: usize, h: usize) -> Frame {
        let mut f = Frame::new(w, h);
        for (i, b) in f.data.iter_mut().enumerate() {
            *b = (i * 7 % 251) as u8;
        }
        f
    }

    #[test]
    fn mirror_and_rotate_are_involutions() {
        let f = ramp(8, 4);
        let mut g = f.clone();
        g.mirror();
        assert_ne!(f, g);
        g.mirror();
        assert_eq!(f, g);
        g.rotate180();
        assert_ne!(f, g);
        g.rotate180();
        assert_eq!(f, g);
    }

    #[test]
    fn mirror_keeps_uv_pairs() {
        let mut f = Frame::new(4, 2);
        f.data[8..12].copy_from_slice(&[1, 2, 3, 4]); // (U,V)=(1,2),(3,4)
        f.mirror();
        assert_eq!(&f.data[8..12], &[3, 4, 1, 2]);
    }

    #[test]
    fn scale_sizes_and_identity() {
        let f = ramp(64, 36);
        assert_eq!(f.scaled(64, 36), f);
        let s = f.scaled(32, 18);
        assert_eq!(s.data.len(), 32 * 18 * 3 / 2);
        assert_eq!(s.data[0], f.data[0]);
        let up = f.scaled(1920, 1080);
        assert_eq!(up.data.len(), 1920 * 1080 * 3 / 2);
    }

    #[test]
    fn scale_crops_centre_when_aspect_differs() {
        let mut f = Frame::new(8, 4);
        for (i, px) in f.data[..32].iter_mut().enumerate() {
            *px = (i % 8) as u8; // luma = column
        }
        let p = f.scaled(2, 4); // landscape -> portrait keeps the middle columns
        assert_eq!(&p.data[..2], &[2, 3]);
        assert_eq!(p.data.len(), 2 * 4 * 3 / 2);
        let l = Frame::new(1080, 1920).scaled(1920, 1080);
        assert_eq!(l.data.len(), 1920 * 1080 * 3 / 2);
    }

    #[test]
    fn bgr24_is_top_down() {
        let mut f = Frame::new(4, 2);
        f.data[..4].fill(235); // white top row
        let mut bgr = Vec::new();
        f.to_bgr24(&mut bgr);
        assert_eq!(bgr[0], 255);
        assert_eq!(bgr[4 * 3], 0);
    }

    #[test]
    fn grade_and_soften() {
        let mut f = Frame::new(4, 4);
        f.data[..16].copy_from_slice(&[
            10, 200, 10, 200, 200, 10, 200, 10, 10, 200, 10, 200, 200, 10, 200, 10,
        ]);
        f.data[16..].copy_from_slice(&[100, 150, 100, 150, 100, 150, 100, 150]);
        let before = f.data.clone();
        let identity: [u8; 256] = std::array::from_fn(|i| i as u8);
        f.grade(&identity, 1.0, 0.0, 0.0);
        assert_eq!(f.data, before);
        f.grade(&identity, 0.0, 0.0, 0.0); // black and white
        assert!(f.data[16..].iter().all(|&c| c == 128));
        f.soften(); // a checkerboard (range 10..200) gets pulled towards its average
        let (lo, hi) = f.data[..16]
            .iter()
            .fold((255, 0), |(l, h), &y| (l.min(y), h.max(y)));
        assert!(hi - lo < 120, "range {lo}..{hi}");
        let mut flat = Frame::new(5, 5);
        flat.soften();
        assert!(flat.data[..25].iter().all(|&y| y == 16));
    }

    #[test]
    fn placeholder_has_text() {
        let v = Frame::placeholder(1080, 1920);
        assert!(v.data[..1080 * 1920].contains(&235));
        let p = Frame::placeholder(1280, 720);
        assert!(p.data[..1280 * 720].contains(&235));
        let mut rgba = Vec::new();
        p.to_rgba(&mut rgba);
        assert_eq!(rgba.len(), 1280 * 720 * 4);
    }
}
