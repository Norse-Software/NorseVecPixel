//! ProRes 4444 with alpha, through the pure-Rust `oxideav-prores` encoder (SMPTE RDD 36).
//!
//! Each frame is independent (intra only), so frames are encoded in parallel and muxed in order.
//! The encoder is a vendored copy of `oxideav-prores` (MIT, written from the published SMPTE
//! RDD 36 description; `third_party/oxideav-prores/VENDORED.md`). Adapted from the video crate
//! of a sibling program by the same author (MIT).

use crate::color::{Planes16, rgba_to_yuva444};
use crate::error::{VideoError, VideoResult};
use oxideav_core::frame::VideoPlane;
use oxideav_core::{CodecId, CodecParameters, Frame, MediaType, PixelFormat, Rational, VideoFrame};
use oxideav_prores::alpha::AlphaChannelType;
use oxideav_prores::encoder::{EncoderConfig, make_encoder_with_config};
use oxideav_prores::frame::{FrameMeta, Profile, frame_rate_code_from_rational};

#[derive(Clone, Debug)]
pub struct ProResSettings {
    pub width: u32,
    pub height: u32,
    pub fps_num: u32,
    pub fps_den: u32,
    /// Keep the alpha plane (`ap4h` with 16-bit alpha). Without it the frames are over the background.
    pub alpha: bool,
    /// Alpha precision in the file, 8 or 16 bit (16 is lossless for our 8-bit renderer but costs more data).
    pub alpha_bits: u8,
    /// Quantisation index 1..=224 (lower = finer, bigger files). `None` = the codec's own default for 4444.
    pub quant_index: Option<u8>,
    /// 4444 XQ instead of 4444 (about 30 % more data, more headroom for grading).
    pub xq: bool,
}

pub fn fourcc(s: &ProResSettings) -> [u8; 4] {
    if s.xq { *b"ap4x" } else { *b"ap4h" }
}

fn plane16(v: &[u16]) -> VideoPlane {
    let mut data = Vec::with_capacity(v.len() * 2);
    for s in v {
        data.extend_from_slice(&s.to_le_bytes());
    }
    VideoPlane { stride: 0, data }
}

/// Encodes one straight sRGB RGBA8 frame to a ProRes frame (the bytes of one MOV sample).
/// `planes` is scratch space reused between frames.
pub fn encode_frame(
    s: &ProResSettings,
    rgba: &[u8],
    planes: &mut Planes16,
) -> VideoResult<Vec<u8>> {
    let (w, h) = (s.width as usize, s.height as usize);
    rgba_to_yuva444(rgba, w, h, 10, s.alpha, planes);
    let mut vp = vec![plane16(&planes.y), plane16(&planes.cb), plane16(&planes.cr)];
    for p in &mut vp {
        p.stride = w * 2;
    }
    if s.alpha {
        if s.alpha_bits == 8 {
            vp.push(VideoPlane {
                stride: w,
                data: planes.a.iter().map(|&v| (v >> 8) as u8).collect(),
            });
        } else {
            let mut a = plane16(&planes.a);
            a.stride = w * 2;
            vp.push(a);
        }
    }
    let _ = h;
    let frame = VideoFrame {
        pts: Some(0),
        planes: vp,
    };

    let mut params = CodecParameters::video(CodecId::new(oxideav_prores::CODEC_ID_STR));
    params.media_type = MediaType::Video;
    params.width = Some(s.width);
    params.height = Some(s.height);
    params.pixel_format = Some(PixelFormat::Yuv444P10Le);
    params.frame_rate = Some(Rational::new(i64::from(s.fps_num), i64::from(s.fps_den)));
    let mut cfg = EncoderConfig::default()
        .with_profile(if s.xq {
            Profile::Prores4444Xq
        } else {
            Profile::Prores4444
        })
        .with_meta(FrameMeta {
            aspect_ratio_information: 1,
            frame_rate_code: frame_rate_code_from_rational(Rational::new(
                i64::from(s.fps_num),
                i64::from(s.fps_den),
            )),
            color_primaries: 1,
            transfer_characteristic: 1,
            matrix_coefficients: 1,
        });
    if s.alpha {
        cfg = cfg.with_alpha_channel_type(if s.alpha_bits == 8 {
            AlphaChannelType::Eight
        } else {
            AlphaChannelType::Sixteen
        });
    }
    if let Some(q) = s.quant_index {
        cfg = cfg.with_quantization_index(q.clamp(1, 224));
    }
    let err = |e: oxideav_core::Error| VideoError::Encoder(format!("prores: {e}"));
    let mut enc = make_encoder_with_config(&params, cfg).map_err(err)?;
    enc.send_frame(&Frame::Video(frame)).map_err(err)?;
    let pkt = enc.receive_packet().map_err(err)?;
    Ok(pkt.data)
}
