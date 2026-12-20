//! AV1 with `rav1e` (pure Rust), 4:2:0, BT.709 limited range, 8 or 10 bit, multi-threaded.
//! Adapted from the video crate of a sibling program by the same author (MIT).

use crate::PacketSink;
use crate::color::Planes16;
use crate::error::{VideoError, VideoResult};
use rav1e::prelude::*;

#[derive(Clone, Debug)]
pub struct Av1Settings {
    pub width: u32,
    pub height: u32,
    pub fps_num: u32,
    pub fps_den: u32,
    /// 0 (best) ..= 63, same scale as libaom's CRF; maps to rav1e's base quantizer (about 4 per step).
    pub crf: u8,
    /// 0 (slowest, best) ..= 10 (fastest).
    pub speed: u8,
    pub bit_depth: u8,
    /// 0 = all cores.
    pub threads: usize,
    /// Full-range samples (the alpha stream of a video with alpha).
    pub full_range: bool,
}

enum Ctx {
    Eight(Context<u8>),
    Ten(Context<u16>),
}

pub struct Av1Stream {
    ctx: Ctx,
    av1c: Vec<u8>,
    sent: u64,
    /// Plane bytes handed to rav1e (reused between frames).
    scratch: Vec<u8>,
}

fn enc_err(e: impl std::fmt::Display) -> VideoError {
    VideoError::Encoder(format!("rav1e: {e}"))
}

impl Av1Stream {
    pub fn new(s: &Av1Settings) -> VideoResult<Av1Stream> {
        if s.bit_depth != 8 && s.bit_depth != 10 {
            return Err(VideoError::Invalid("AV1 bit depth must be 8 or 10".into()));
        }
        let threads = if s.threads == 0 {
            std::thread::available_parallelism().map_or(4, |n| n.get())
        } else {
            s.threads
        }
        .max(1);
        let mut enc = EncoderConfig::with_speed_preset(s.speed.min(10));
        enc.width = s.width as usize;
        enc.height = s.height as usize;
        enc.bit_depth = s.bit_depth as usize;
        enc.chroma_sampling = ChromaSampling::Cs420;
        enc.chroma_sample_position = ChromaSamplePosition::Vertical;
        enc.pixel_range = PixelRange::Limited;
        if s.full_range {
            enc.pixel_range = PixelRange::Full;
        }
        enc.color_description = Some(ColorDescription {
            color_primaries: ColorPrimaries::BT709,
            transfer_characteristics: TransferCharacteristics::BT709,
            matrix_coefficients: MatrixCoefficients::BT709,
        });
        enc.time_base = Rational::new(u64::from(s.fps_den), u64::from(s.fps_num));
        enc.quantizer = (usize::from(s.crf.min(63)) * 4).min(255);
        enc.min_quantizer = 0;
        enc.low_latency = true; // output order = input order, so the muxer needs no timestamps beyond the frame number
        enc.still_picture = false;
        enc.min_key_frame_interval = 0;
        enc.max_key_frame_interval = 300;
        // Tiles let the worker threads share one frame; 4K gets two columns by default, 1080p one, more when asked for many threads.
        enc.tiles = if s.width >= 3000 {
            threads.clamp(1, 8)
        } else {
            (threads / 2).clamp(1, 4)
        };
        let cfg = Config::new().with_encoder_config(enc).with_threads(threads);
        if s.bit_depth == 8 {
            let ctx: Context<u8> = cfg.new_context().map_err(enc_err)?;
            let av1c = ctx.container_sequence_header();
            Ok(Av1Stream {
                ctx: Ctx::Eight(ctx),
                av1c,
                sent: 0,
                scratch: Vec::new(),
            })
        } else {
            let ctx: Context<u16> = cfg.new_context().map_err(enc_err)?;
            let av1c = ctx.container_sequence_header();
            Ok(Av1Stream {
                ctx: Ctx::Ten(ctx),
                av1c,
                sent: 0,
                scratch: Vec::new(),
            })
        }
    }

    /// The `av1C` box payload (configuration record with the sequence header).
    pub fn av1c(&self) -> &[u8] {
        &self.av1c
    }

    /// Sends one frame; finished packets go straight to the muxer.
    pub fn send(&mut self, f: &Planes16, mux: &mut dyn PacketSink) -> VideoResult<()> {
        match &mut self.ctx {
            Ctx::Eight(ctx) => {
                let mut fr = ctx.new_frame();
                fill8(&mut fr, f, &mut self.scratch);
                ctx.send_frame(fr).map_err(enc_err)?;
                drain(ctx, mux)?;
            }
            Ctx::Ten(ctx) => {
                let mut fr = ctx.new_frame();
                fill16(&mut fr, f, &mut self.scratch);
                ctx.send_frame(fr).map_err(enc_err)?;
                drain(ctx, mux)?;
            }
        }
        self.sent += 1;
        Ok(())
    }

    pub fn finish(mut self, mux: &mut dyn PacketSink) -> VideoResult<()> {
        match &mut self.ctx {
            Ctx::Eight(ctx) => {
                ctx.flush();
                drain(ctx, mux)
            }
            Ctx::Ten(ctx) => {
                ctx.flush();
                drain(ctx, mux)
            }
        }
    }
}

fn fill8(fr: &mut Frame<u8>, f: &Planes16, bytes: &mut Vec<u8>) {
    let w = f.width;
    let planes = [(&f.y, w), (&f.cb, f.cw), (&f.cr, f.cw)];
    for (p, (src, stride)) in fr.planes.iter_mut().zip(planes) {
        bytes.clear();
        bytes.extend(src.iter().map(|&v| v as u8));
        p.copy_from_raw_u8(bytes, stride, 1);
    }
}

fn fill16(fr: &mut Frame<u16>, f: &Planes16, bytes: &mut Vec<u8>) {
    let w = f.width;
    let planes = [(&f.y, w), (&f.cb, f.cw), (&f.cr, f.cw)];
    for (p, (src, stride)) in fr.planes.iter_mut().zip(planes) {
        bytes.clear();
        for v in src.iter() {
            bytes.extend_from_slice(&v.to_le_bytes());
        }
        p.copy_from_raw_u8(bytes, stride * 2, 2);
    }
}

fn drain<T: Pixel>(ctx: &mut Context<T>, mux: &mut dyn PacketSink) -> VideoResult<()> {
    loop {
        match ctx.receive_packet() {
            Ok(p) => mux.packet(&p.data, p.frame_type == FrameType::KEY)?,
            Err(EncoderStatus::Encoded) => {}
            Err(EncoderStatus::NeedMoreData) => return Ok(()),
            Err(EncoderStatus::LimitReached) => return Ok(()),
            Err(e) => return Err(enc_err(e)),
        }
    }
}
