//! Streaming writers for animated pictures: GIF, APNG and animated WebP, one frame at a time.
//!
//! The layer-frame export of `animation.rs` (`encode_gif`, `encode_apng`) and the timeline export
//! of the render queue (`nvp-video`) both write through these, so the two make the same files.
//! Frames are straight-alpha sRGB RGBA8 of the full canvas.
//!
//! * GIF: each frame gets its own palette (NeuQuant through the `gif` crate, the quantiser the
//!   `image` crate's GIF encoder uses). The expensive part, [`GifStream::prepare`], is a free
//!   function so callers can quantise several frames on worker threads and write them in order.
//! * APNG: full colour with alpha, the `png` crate; the frame count must be known up front.
//! * WebP: lossless VP8L frames from `image-webp` wrapped in our own RIFF (VP8X + ANIM + ANMF).
//!   Only the changed rectangle of a frame is stored (even offsets, "do not blend", "do not
//!   dispose", so transparent pixels stay right) and identical frames are merged into a longer
//!   delay. No lossy WebP encoder exists in pure Rust.
//!
//! Delays: GIF counts hundredths of a second, APNG a fraction, WebP milliseconds. Each writer
//! keeps the exact running time and rounds the END of every frame, so a long animation at 29.97
//! frames per second does not drift.

use std::io::{Seek, SeekFrom, Write};

use crate::IoError;

fn bad(msg: impl Into<String>) -> IoError {
    IoError::Corrupt(msg.into())
}

/// A GIF frame quantised to its own palette, ready to be written (see [`GifStream::prepare`]).
pub struct GifFrame(gif::Frame<'static>);

/// Writes an animated GIF frame by frame.
pub struct GifStream<W: Write> {
    enc: gif::Encoder<W>,
    w: u16,
    h: u16,
    /// Running time in seconds and hundredths already written.
    elapsed: f64,
    written_cs: u64,
    pub frames_written: u64,
}

impl<W: Write> GifStream<W> {
    /// `loops`: 0 = again and again.
    pub fn new(out: W, w: u32, h: u32, loops: u16) -> Result<Self, IoError> {
        let (Ok(w16), Ok(h16)) = (u16::try_from(w), u16::try_from(h)) else {
            return Err(bad("a GIF can be at most 65535 pixels on a side"));
        };
        if w == 0 || h == 0 {
            return Err(bad("a GIF needs pixels"));
        }
        let mut enc = gif::Encoder::new(out, w16, h16, &[])
            .map_err(|e| bad(format!("cannot write the GIF: {e}")))?;
        enc.set_repeat(if loops == 0 {
            gif::Repeat::Infinite
        } else {
            gif::Repeat::Finite(loops)
        })
        .map_err(|e| bad(format!("cannot write the GIF: {e}")))?;
        Ok(Self {
            enc,
            w: w16,
            h: h16,
            elapsed: 0.0,
            written_cs: 0,
            frames_written: 0,
        })
    }

    /// Quantises one straight RGBA frame (`speed` 1 = best .. 30 = fastest; 10 is the usual).
    /// Pure and thread-safe: run it on several threads, then [`GifStream::push`] in order.
    /// `rgba` is used as scratch space.
    pub fn prepare(w: u32, h: u32, rgba: &mut [u8], speed: i32) -> Result<GifFrame, IoError> {
        let (Ok(w16), Ok(h16)) = (u16::try_from(w), u16::try_from(h)) else {
            return Err(bad("a GIF can be at most 65535 pixels on a side"));
        };
        if rgba.len() != w as usize * h as usize * 4 {
            return Err(IoError::BadSize);
        }
        let mut f = gif::Frame::from_rgba_speed(w16, h16, rgba, speed.clamp(1, 30));
        f.dispose = gif::DisposalMethod::Background;
        Ok(GifFrame(f))
    }

    /// Writes a prepared frame shown for `seconds`.
    pub fn push(&mut self, frame: GifFrame, seconds: f64) -> Result<(), IoError> {
        let mut f = frame.0;
        if f.width != self.w || f.height != self.h {
            return Err(IoError::BadSize);
        }
        self.elapsed += seconds.max(0.0);
        let end = (self.elapsed * 100.0).round() as u64;
        // At least one hundredth: a 0 delay makes viewers fall back to their own (slow) delay.
        let cs = end.saturating_sub(self.written_cs).max(1);
        self.written_cs += cs;
        f.delay = cs.min(u64::from(u16::MAX)) as u16;
        self.enc
            .write_frame(&f)
            .map_err(|e| bad(format!("cannot write the GIF: {e}")))?;
        self.frames_written += 1;
        Ok(())
    }

    /// Ends the file and gives the writer back.
    pub fn finish(self) -> Result<W, IoError> {
        self.enc
            .into_inner()
            .map_err(|e| bad(format!("cannot finish the GIF: {e}")))
    }
}

/// Writes an APNG (8 bits per channel with alpha) frame by frame.
pub struct ApngStream<W: Write> {
    writer: png::Writer<W>,
    frames: u32,
    pub frames_written: u32,
    elapsed: f64,
    written_ms: u64,
}

impl<W: Write> ApngStream<W> {
    /// `frames` = how many frames will be pushed (APNG stores the count up front).
    pub fn new(out: W, w: u32, h: u32, frames: u32, loops: u32) -> Result<Self, IoError> {
        let png_err = |e: png::EncodingError| bad(format!("cannot write the APNG: {e}"));
        if frames == 0 || w == 0 || h == 0 {
            return Err(bad("an animation needs at least one frame and some pixels"));
        }
        let mut enc = png::Encoder::new(out, w, h);
        enc.set_color(png::ColorType::Rgba);
        enc.set_depth(png::BitDepth::Eight);
        enc.set_animated(frames, loops).map_err(png_err)?;
        enc.set_blend_op(png::BlendOp::Source).map_err(png_err)?;
        enc.set_dispose_op(png::DisposeOp::None).map_err(png_err)?;
        let writer = enc.write_header().map_err(png_err)?;
        Ok(Self {
            writer,
            frames,
            frames_written: 0,
            elapsed: 0.0,
            written_ms: 0,
        })
    }

    /// Writes one frame shown for `seconds`.
    pub fn push(&mut self, rgba: &[u8], seconds: f64) -> Result<(), IoError> {
        let png_err = |e: png::EncodingError| bad(format!("cannot write the APNG: {e}"));
        if self.frames_written >= self.frames {
            return Err(bad("more APNG frames than announced"));
        }
        self.elapsed += seconds.max(0.0);
        let end = (self.elapsed * 1000.0).round() as u64;
        let ms = end.saturating_sub(self.written_ms).clamp(1, 60_000);
        self.written_ms += ms;
        self.writer
            .set_frame_delay(ms as u16, 1000)
            .map_err(png_err)?;
        self.writer.write_image_data(rgba).map_err(png_err)?;
        self.frames_written += 1;
        Ok(())
    }

    pub fn finish(self) -> Result<(), IoError> {
        self.writer
            .finish()
            .map_err(|e| bad(format!("cannot finish the APNG: {e}")))
    }
}

/// The `VP8L` chunk (header, payload, padding) of a lossless frame.
fn vp8l_chunk(rgba: &[u8], w: u32, h: u32) -> Result<Vec<u8>, IoError> {
    let mut file = Vec::new();
    image_webp::WebPEncoder::new(&mut file)
        .encode(rgba, w, h, image_webp::ColorType::Rgba8)
        .map_err(|e| bad(format!("cannot write the WebP: {e}")))?;
    if file.len() < 20 || &file[12..16] != b"VP8L" {
        return Err(bad("unexpected WebP encoder output"));
    }
    file.drain(..12);
    Ok(file)
}

fn u24(v: u32) -> [u8; 3] {
    let b = v.to_le_bytes();
    [b[0], b[1], b[2]]
}

/// The smallest rectangle where `a` and `b` (RGBA rows of width `w`) differ.
pub fn changed_rect(
    a: &[u8],
    b: &[u8],
    w: usize,
    h: usize,
) -> Option<(usize, usize, usize, usize)> {
    let (mut x0, mut y0, mut x1, mut y1) = (w, h, 0, 0);
    let row = w * 4;
    for y in 0..h {
        let (ra, rb) = (&a[y * row..(y + 1) * row], &b[y * row..(y + 1) * row]);
        if ra == rb {
            continue;
        }
        let first = ra
            .as_chunks::<4>()
            .0
            .iter()
            .zip(rb.as_chunks::<4>().0.iter())
            .position(|(p, q)| p != q)
            .unwrap_or(0);
        let last = ra
            .as_chunks::<4>()
            .0
            .iter()
            .zip(rb.as_chunks::<4>().0.iter())
            .rposition(|(p, q)| p != q)
            .unwrap_or(w - 1);
        x0 = x0.min(first);
        x1 = x1.max(last + 1);
        y0 = y0.min(y);
        y1 = y1.max(y + 1);
    }
    (x1 > x0 && y1 > y0).then(|| (x0, y0, x1 - x0, y1 - y0))
}

struct PendingFrame {
    x: u32,
    y: u32,
    w: u32,
    h: u32,
    chunk: Vec<u8>,
    ms: u32,
}

/// Writes an animated WebP frame by frame (lossless). The RIFF size is patched in `finish`.
pub struct WebpStream<W: Write + Seek> {
    out: W,
    w: usize,
    h: usize,
    prev: Vec<u8>,
    part: Vec<u8>,
    pending: Option<PendingFrame>,
    elapsed: f64,
    written_ms: u64,
    bytes: u64,
    pub frames_written: u64,
}

impl<W: Write + Seek> WebpStream<W> {
    /// `loops`: 0 = forever. `background` is RGBA (viewers may use it around the frames).
    pub fn new(
        mut out: W,
        w: u32,
        h: u32,
        loops: u16,
        background: [u8; 4],
    ) -> Result<Self, IoError> {
        if w == 0 || h == 0 || w > 16383 || h > 16383 {
            return Err(bad(format!(
                "WebP size {w}x{h} is out of range (1..=16383)"
            )));
        }
        let mut head = Vec::new();
        head.extend_from_slice(b"RIFF\0\0\0\0WEBP");
        head.extend_from_slice(b"VP8X");
        head.extend_from_slice(&10u32.to_le_bytes());
        head.push(0x10 | 0x02); // alpha + animation
        head.extend_from_slice(&[0, 0, 0]);
        head.extend_from_slice(&u24(w - 1));
        head.extend_from_slice(&u24(h - 1));
        head.extend_from_slice(b"ANIM");
        head.extend_from_slice(&6u32.to_le_bytes());
        // The background colour is stored as BGRA.
        head.extend_from_slice(&[background[2], background[1], background[0], background[3]]);
        head.extend_from_slice(&loops.to_le_bytes());
        out.write_all(&head)?;
        Ok(Self {
            out,
            w: w as usize,
            h: h as usize,
            prev: Vec::new(),
            part: Vec::new(),
            pending: None,
            elapsed: 0.0,
            written_ms: 0,
            bytes: head.len() as u64,
            frames_written: 0,
        })
    }

    /// Writes one frame shown for `seconds`.
    pub fn push(&mut self, rgba: &[u8], seconds: f64) -> Result<(), IoError> {
        let (w, h) = (self.w, self.h);
        if rgba.len() != w * h * 4 {
            return Err(IoError::BadSize);
        }
        self.elapsed += seconds.max(0.0);
        let end = (self.elapsed * 1000.0).round() as u64;
        let ms = end.saturating_sub(self.written_ms) as u32;
        self.written_ms = end;
        let rect = if self.prev.is_empty() {
            Some((0, 0, w, h))
        } else {
            changed_rect(&self.prev, rgba, w, h).map(|(x, y, cw, ch)| {
                // Offsets must be even.
                let (ex, ey) = (x & !1, y & !1);
                (ex, ey, cw + (x - ex), ch + (y - ey))
            })
        };
        match rect {
            None => {
                if let Some(p) = self.pending.as_mut() {
                    p.ms += ms;
                }
            }
            Some((x, y, cw, ch)) => {
                self.part.clear();
                for row in y..y + ch {
                    self.part
                        .extend_from_slice(&rgba[(row * w + x) * 4..(row * w + x + cw) * 4]);
                }
                let chunk = vp8l_chunk(&self.part, cw as u32, ch as u32)?;
                self.flush()?;
                self.pending = Some(PendingFrame {
                    x: x as u32,
                    y: y as u32,
                    w: cw as u32,
                    h: ch as u32,
                    chunk,
                    ms,
                });
            }
        }
        self.prev.clear();
        self.prev.extend_from_slice(rgba);
        Ok(())
    }

    fn flush(&mut self) -> Result<(), IoError> {
        let Some(p) = self.pending.take() else {
            return Ok(());
        };
        let mut f = Vec::with_capacity(p.chunk.len() + 24);
        f.extend_from_slice(b"ANMF");
        f.extend_from_slice(&((16 + p.chunk.len()) as u32).to_le_bytes());
        f.extend_from_slice(&u24(p.x / 2));
        f.extend_from_slice(&u24(p.y / 2));
        f.extend_from_slice(&u24(p.w - 1));
        f.extend_from_slice(&u24(p.h - 1));
        f.extend_from_slice(&u24(p.ms.clamp(1, 0xFF_FFFF)));
        f.push(0x02); // bit 1: do not blend; bit 0 = 0: do not dispose
        f.extend_from_slice(&p.chunk);
        self.out.write_all(&f)?;
        self.bytes += f.len() as u64;
        self.frames_written += 1;
        Ok(())
    }

    /// Writes the last frame and patches the RIFF size. Returns the writer and the file size.
    pub fn finish(mut self) -> Result<(W, u64), IoError> {
        self.flush()?;
        let riff = u32::try_from(self.bytes - 8)
            .map_err(|_| bad("an animated WebP can be at most 4 GB"))?;
        self.out.seek(SeekFrom::Start(4))?;
        self.out.write_all(&riff.to_le_bytes())?;
        self.out.seek(SeekFrom::End(0))?;
        self.out.flush()?;
        Ok((self.out, self.bytes))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn frames(w: usize, h: usize) -> Vec<Vec<u8>> {
        (0..4)
            .map(|i| {
                let mut v = vec![0u8; w * h * 4];
                for y in 0..h {
                    for x in 0..(3 + i * 5).min(w) {
                        v[(y * w + x) * 4..(y * w + x) * 4 + 4]
                            .copy_from_slice(&[200, 50, 50, 255]);
                    }
                }
                v
            })
            .collect()
    }

    #[test]
    fn animated_webp_decodes_with_merged_frames_and_exact_delays() {
        let (w, h) = (24u32, 12u32);
        let f = frames(24, 12);
        let mut a = WebpStream::new(std::io::Cursor::new(Vec::new()), w, h, 0, [0; 4]).unwrap();
        for x in &f {
            a.push(x, 0.04).unwrap();
        }
        a.push(&f[3], 0.04).unwrap();
        let (cur, n) = a.finish().unwrap();
        let bytes = cur.into_inner();
        assert_eq!(bytes.len() as u64, n);
        let mut d = image_webp::WebPDecoder::new(std::io::Cursor::new(&bytes)).unwrap();
        assert!(d.is_animated());
        assert_eq!(d.num_frames(), 4);
        let mut buf = vec![0u8; (w * h * 4) as usize];
        let mut total = 0;
        for _ in 0..4 {
            total += d.read_frame(&mut buf).unwrap();
        }
        assert_eq!(total, 200, "the repeated last frame is merged into 80 ms");
        assert_eq!(&buf[..4], &[200, 50, 50, 255]);
        assert_eq!(
            buf[(w as usize - 1) * 4 + 3],
            0,
            "right edge stays transparent"
        );
    }

    #[test]
    fn gif_and_apng_streams_round_trip_through_the_decoders() {
        let (w, h) = (24u32, 12u32);
        let f = frames(24, 12);
        let mut g = GifStream::new(Vec::new(), w, h, 0).unwrap();
        for x in &f {
            let mut px = x.clone();
            g.push(
                GifStream::<Vec<u8>>::prepare(w, h, &mut px, 10).unwrap(),
                1.0 / 30.0,
            )
            .unwrap();
        }
        let gif = g.finish().unwrap();
        let a = crate::animation::import_bytes(&gif).unwrap();
        assert_eq!(a.doc.roots().len(), 4);
        let mut out = Vec::new();
        let mut p = ApngStream::new(&mut out, w, h, 4, 0).unwrap();
        for x in &f {
            p.push(x, 1001.0 / 30000.0).unwrap();
        }
        p.finish().unwrap();
        let a = crate::animation::import_bytes(&out).unwrap();
        assert_eq!(a.doc.roots().len(), 4);
    }

    #[test]
    fn gif_delays_do_not_drift_at_29_97() {
        let (w, h) = (4u32, 4u32);
        let mut g = GifStream::new(Vec::new(), w, h, 0).unwrap();
        for _ in 0..300 {
            let mut px = vec![9u8; 64];
            g.push(
                GifStream::<Vec<u8>>::prepare(w, h, &mut px, 10).unwrap(),
                1001.0 / 30000.0,
            )
            .unwrap();
        }
        // 300 frames at 29.97 fps last 10.01 s = 1001 hundredths.
        assert_eq!(g.written_cs, 1001);
    }
}
