//! NVIDIA NVENC through `dlopen`: H.264, HEVC and AV1 into MP4, with nothing linked at build time and nothing bundled.
//!
//! `libcuda.so.1` makes a CUDA context, `libnvidia-encode.so.1` gives the encoder (both come with the NVIDIA driver). Frames go in as
//! NV12 (8 bit) or P010 (10 bit) system-memory input buffers, converted on the CPU; output is converted from Annex B to the MP4 sample
//! format here. Hardware encoders have no alpha: overlays with alpha go through ProRes 4444 or PNG.
//! No B-frames and no lookahead, so every `encode_picture` returns its packet at once and decode order equals presentation order.
#![allow(unsafe_code)]

#[rustfmt::skip]
#[allow(warnings, clippy::all, clippy::pedantic, clippy::nursery)]
mod sys;

mod bitstream;

use crate::color::Planes16;
use crate::error::{VideoError, VideoResult};
use crate::isobmff::Codec as MuxCodec;
use crate::{VideoFormat, VideoOptions};
use libloading::Library;
use std::collections::VecDeque;
use std::ffi::c_void;
use std::sync::OnceLock;
#[allow(clippy::wildcard_imports)]
use sys::*;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Codec {
    H264,
    Hevc,
    Av1,
}

impl Codec {
    pub fn of(f: VideoFormat) -> Codec {
        match f {
            VideoFormat::Mp4H264 => Codec::H264,
            VideoFormat::Mp4Hevc => Codec::Hevc,
            _ => Codec::Av1,
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Codec::H264 => "h264",
            Codec::Hevc => "hevc",
            Codec::Av1 => "av1",
        }
    }

    fn guid(self) -> GUID {
        match self {
            Codec::H264 => NV_ENC_CODEC_H264_GUID,
            Codec::Hevc => NV_ENC_CODEC_HEVC_GUID,
            Codec::Av1 => NV_ENC_CODEC_AV1_GUID,
        }
    }
}

#[derive(Clone, Debug)]
pub struct Settings {
    pub codec: Codec,
    pub width: u32,
    pub height: u32,
    pub fps_num: u32,
    pub fps_den: u32,
    /// 0 (best) ..= 63, mapped to NVENC's constant-quality value.
    pub crf: u8,
    /// 1 (fastest) ..= 7 (slowest, best): NVENC preset P1..P7.
    pub preset: u8,
    pub bit_depth: u8,
}

impl Settings {
    pub fn from_options(o: &VideoOptions, codec: Codec) -> Settings {
        // speed 0 (slowest) .. 10 (fastest) to P7 .. P1
        let preset = (7.0 - f64::from(o.speed.min(10)) * 0.6)
            .round()
            .clamp(1.0, 7.0) as u8;
        Settings {
            codec,
            width: o.width,
            height: o.height,
            fps_num: o.fps.num,
            fps_den: o.fps.den,
            crf: o.crf,
            preset,
            bit_depth: o.bit_depth,
        }
    }
}

pub struct Caps {
    pub h264: bool,
    pub hevc: bool,
    pub av1: bool,
    pub detail: String,
}

/// Probes once per process: loads the libraries and makes one real test encode per codec.
pub fn probe() -> &'static Caps {
    static CAPS: OnceLock<Caps> = OnceLock::new();
    CAPS.get_or_init(|| {
        let mut caps = Caps {
            h264: false,
            hevc: false,
            av1: false,
            detail: String::new(),
        };
        let mut notes = Vec::new();
        for codec in [Codec::H264, Codec::Hevc, Codec::Av1] {
            let s = Settings {
                codec,
                width: 256,
                height: 256,
                fps_num: 30,
                fps_den: 1,
                crf: 28,
                preset: 1,
                bit_depth: 8,
            };
            match Session::open(&s)
                .and_then(|mut sess| sess.test_encode().map_err(|e| e.to_string()))
            {
                Ok(()) => match codec {
                    Codec::H264 => caps.h264 = true,
                    Codec::Hevc => caps.hevc = true,
                    Codec::Av1 => caps.av1 = true,
                },
                Err(e) => notes.push(format!("{}: {e}", codec.name())),
            }
        }
        caps.detail = if caps.h264 || caps.hevc || caps.av1 {
            let mut ok = Vec::new();
            for (n, v) in [("H.264", caps.h264), ("HEVC", caps.hevc), ("AV1", caps.av1)] {
                if v {
                    ok.push(n);
                }
            }
            format!(
                "NVIDIA hardware encoder ({}) found through libnvidia-encode.so.1; no alpha",
                ok.join(", ")
            )
        } else {
            format!("not usable: {}", notes.join("; "))
        };
        caps
    })
}

struct Libs {
    // Kept alive for the function table and context.
    _encode: Library,
    cuda: Library,
}

type CuResult = i32;
type CuInit = unsafe extern "C" fn(u32) -> CuResult;
type CuDeviceGet = unsafe extern "C" fn(*mut i32, i32) -> CuResult;
type CuCtxCreate = unsafe extern "C" fn(*mut *mut c_void, u32, i32) -> CuResult;
type CuCtxDestroy = unsafe extern "C" fn(*mut c_void) -> CuResult;

pub struct Session {
    libs: Libs,
    api: NV_ENCODE_API_FUNCTION_LIST,
    ctx: *mut c_void,
    enc: *mut c_void,
    s: Settings,
    inputs: Vec<NV_ENC_INPUT_PTR>,
    outputs: Vec<NV_ENC_OUTPUT_PTR>,
    next: usize,
    pending: VecDeque<NV_ENC_OUTPUT_PTR>,
    format: NV_ENC_BUFFER_FORMAT,
    headers: Vec<u8>,
    frames: u64,
    codec_cfg: Option<bitstream::Config>,
}

const RING: usize = 4;

/// Receives each finished sample (MP4 format) and whether it is a sync sample.
pub type Sink<'a> = dyn FnMut(&[u8], bool) -> VideoResult<()> + 'a;

fn st(status: NVENCSTATUS, what: &str) -> Result<(), String> {
    if status == NV_ENC_SUCCESS {
        Ok(())
    } else {
        Err(format!("{what} failed: {status:?}"))
    }
}

impl Session {
    pub fn open(s: &Settings) -> Result<Session, String> {
        if s.bit_depth == 10 && s.codec == Codec::H264 {
            return Err("NVENC H.264 has no 10-bit mode; use hevc or av1 for 10 bit".into());
        }
        // SAFETY: loading the NVIDIA driver libraries runs their initialisers, which is what any NVENC user does.
        let (encode, cuda) = unsafe {
            let encode = Library::new("libnvidia-encode.so.1")
                .map_err(|e| format!("libnvidia-encode.so.1 not found ({e})"))?;
            let cuda = Library::new("libcuda.so.1")
                .map_err(|e| format!("libcuda.so.1 not found ({e})"))?;
            (encode, cuda)
        };
        let mut sess = Session {
            api: unsafe { std::mem::zeroed() },
            ctx: std::ptr::null_mut(),
            enc: std::ptr::null_mut(),
            s: s.clone(),
            inputs: Vec::new(),
            outputs: Vec::new(),
            next: 0,
            pending: VecDeque::new(),
            format: NV_ENC_BUFFER_FORMAT_NV12,
            headers: Vec::new(),
            frames: 0,
            codec_cfg: None,
            libs: Libs {
                _encode: encode,
                cuda,
            },
        };
        // If anything below fails, Drop releases what exists so far.
        unsafe { sess.init() }?;
        Ok(sess)
    }

    unsafe fn init(&mut self) -> Result<(), String> {
        let s = self.s.clone();
        unsafe {
            // --- CUDA context ---
            let cu_init: libloading::Symbol<CuInit> =
                self.libs.cuda.get(b"cuInit\0").map_err(|e| e.to_string())?;
            let cu_dev: libloading::Symbol<CuDeviceGet> = self
                .libs
                .cuda
                .get(b"cuDeviceGet\0")
                .map_err(|e| e.to_string())?;
            let cu_ctx: libloading::Symbol<CuCtxCreate> = self
                .libs
                .cuda
                .get(b"cuCtxCreate_v2\0")
                .map_err(|e| e.to_string())?;
            let r = cu_init(0);
            if r != 0 {
                return Err(format!("cuInit failed ({r}); is the NVIDIA driver loaded?"));
            }
            let mut dev = 0i32;
            let r = cu_dev(&mut dev, 0);
            if r != 0 {
                return Err(format!("cuDeviceGet failed ({r})"));
            }
            let r = cu_ctx(&mut self.ctx, 0, dev);
            if r != 0 {
                return Err(format!("cuCtxCreate failed ({r})"));
            }

            // --- NVENC function table ---
            type MaxVersion = unsafe extern "C" fn(*mut u32) -> NVENCSTATUS;
            type CreateInstance =
                unsafe extern "C" fn(*mut NV_ENCODE_API_FUNCTION_LIST) -> NVENCSTATUS;
            let max: libloading::Symbol<MaxVersion> = self
                .libs
                ._encode
                .get(b"NvEncodeAPIGetMaxSupportedVersion\0")
                .map_err(|e| e.to_string())?;
            let mut v = 0u32;
            st(max(&mut v), "NvEncodeAPIGetMaxSupportedVersion")?;
            let want = (NVENCAPI_MAJOR_VERSION << 4) | NVENCAPI_MINOR_VERSION;
            if v < want {
                return Err(format!(
                    "the driver's NVENC API ({}.{}) is older than 12.1",
                    v >> 4,
                    v & 15
                ));
            }
            let create: libloading::Symbol<CreateInstance> = self
                .libs
                ._encode
                .get(b"NvEncodeAPICreateInstance\0")
                .map_err(|e| e.to_string())?;
            self.api.version = NV_ENCODE_API_FUNCTION_LIST_VER;
            st(create(&mut self.api), "NvEncodeAPICreateInstance")?;

            // --- session ---
            let mut open: NV_ENC_OPEN_ENCODE_SESSION_EX_PARAMS = std::mem::zeroed();
            open.version = NV_ENC_OPEN_ENCODE_SESSION_EX_PARAMS_VER;
            open.deviceType = NV_ENC_DEVICE_TYPE_CUDA;
            open.device = self.ctx;
            open.apiVersion = NVENCAPI_VERSION;
            let f = self
                .api
                .nvEncOpenEncodeSessionEx
                .ok_or("no nvEncOpenEncodeSessionEx")?;
            st(f(&mut open, &mut self.enc), "nvEncOpenEncodeSessionEx")?;

            // --- is the codec there? ---
            let guid = s.codec.guid();
            let f = self
                .api
                .nvEncGetEncodeGUIDCount
                .ok_or("no nvEncGetEncodeGUIDCount")?;
            let mut n = 0u32;
            st(f(self.enc, &mut n), "nvEncGetEncodeGUIDCount")?;
            let mut guids = vec![std::mem::zeroed::<GUID>(); n as usize];
            let f = self
                .api
                .nvEncGetEncodeGUIDs
                .ok_or("no nvEncGetEncodeGUIDs")?;
            let mut got = 0u32;
            st(
                f(self.enc, guids.as_mut_ptr(), n, &mut got),
                "nvEncGetEncodeGUIDs",
            )?;
            if !guids.iter().take(got as usize).any(|g| guid_eq(g, &guid)) {
                return Err(format!("this GPU has no NVENC {} encoder", s.codec.name()));
            }
            // Size limits.
            let caps = |c: NV_ENC_CAPS| -> i32 {
                let mut p: NV_ENC_CAPS_PARAM = std::mem::zeroed();
                p.version = NV_ENC_CAPS_PARAM_VER;
                p.capsToQuery = c;
                let mut val = 0i32;
                if let Some(f) = self.api.nvEncGetEncodeCaps {
                    let _ = f(self.enc, guid, &mut p, &mut val);
                }
                val
            };
            let (wmax, hmax) = (caps(NV_ENC_CAPS_WIDTH_MAX), caps(NV_ENC_CAPS_HEIGHT_MAX));
            if wmax > 0 && (s.width as i32 > wmax || s.height as i32 > hmax) {
                return Err(format!(
                    "{}x{} is larger than this GPU's {} limit ({wmax}x{hmax})",
                    s.width,
                    s.height,
                    s.codec.name()
                ));
            }
            if s.bit_depth == 10 && caps(NV_ENC_CAPS_SUPPORT_10BIT_ENCODE) == 0 {
                return Err(format!(
                    "this GPU has no 10-bit {} encoding",
                    s.codec.name()
                ));
            }

            // --- configuration from the preset ---
            let preset = match s.preset {
                1 => NV_ENC_PRESET_P1_GUID,
                2 => NV_ENC_PRESET_P2_GUID,
                3 => NV_ENC_PRESET_P3_GUID,
                4 => NV_ENC_PRESET_P4_GUID,
                5 => NV_ENC_PRESET_P5_GUID,
                6 => NV_ENC_PRESET_P6_GUID,
                _ => NV_ENC_PRESET_P7_GUID,
            };
            let tuning = NV_ENC_TUNING_INFO_HIGH_QUALITY;
            let mut pc: NV_ENC_PRESET_CONFIG = std::mem::zeroed();
            pc.version = NV_ENC_PRESET_CONFIG_VER;
            pc.presetCfg.version = NV_ENC_CONFIG_VER;
            let f = self
                .api
                .nvEncGetEncodePresetConfigEx
                .ok_or("no nvEncGetEncodePresetConfigEx")?;
            st(
                f(self.enc, guid, preset, tuning, &mut pc),
                "nvEncGetEncodePresetConfigEx",
            )?;
            let mut cfg = pc.presetCfg;
            let fps = (f64::from(s.fps_num) / f64::from(s.fps_den.max(1)))
                .round()
                .max(1.0) as u32;
            let gop = fps * 2;
            cfg.gopLength = gop;
            cfg.frameIntervalP = 1;
            cfg.rcParams.rateControlMode = NV_ENC_PARAMS_RC_VBR;
            cfg.rcParams.averageBitRate = 0;
            cfg.rcParams.maxBitRate = 0;
            cfg.rcParams.set_enableLookahead(0);
            cfg.rcParams.lookaheadDepth = 0;
            cfg.rcParams.targetQuality = match s.codec {
                Codec::Av1 => (u32::from(s.crf.min(63)) * 4).min(255) as u8,
                _ => (u32::from(s.crf.min(63)) * 51 / 63) as u8,
            };
            cfg.rcParams.targetQualityLSB = 0;
            let ten = s.bit_depth == 10;
            let vui = |v: &mut NV_ENC_CONFIG_H264_VUI_PARAMETERS| {
                v.videoSignalTypePresentFlag = 1;
                v.videoFormat = NV_ENC_VUI_VIDEO_FORMAT_UNSPECIFIED;
                v.videoFullRangeFlag = 0;
                v.colourDescriptionPresentFlag = 1;
                v.colourPrimaries = NV_ENC_VUI_COLOR_PRIMARIES_BT709;
                v.transferCharacteristics = NV_ENC_VUI_TRANSFER_CHARACTERISTIC_BT709;
                v.colourMatrix = NV_ENC_VUI_MATRIX_COEFFS_BT709;
            };
            match s.codec {
                Codec::H264 => {
                    let c = &mut cfg.encodeCodecConfig.h264Config;
                    c.idrPeriod = gop;
                    c.chromaFormatIDC = 1;
                    c.set_repeatSPSPPS(0);
                    c.set_outputAUD(0);
                    vui(&mut c.h264VUIParameters);
                }
                Codec::Hevc => {
                    let c = &mut cfg.encodeCodecConfig.hevcConfig;
                    c.idrPeriod = gop;
                    c.set_chromaFormatIDC(1);
                    c.set_pixelBitDepthMinus8(if ten { 2 } else { 0 });
                    c.set_repeatSPSPPS(0);
                    c.set_outputAUD(0);
                    vui(&mut c.hevcVUIParameters);
                }
                Codec::Av1 => {
                    let c = &mut cfg.encodeCodecConfig.av1Config;
                    c.idrPeriod = gop;
                    c.set_chromaFormatIDC(1);
                    c.set_pixelBitDepthMinus8(if ten { 2 } else { 0 });
                    c.set_inputPixelBitDepthMinus8(if ten { 2 } else { 0 });
                    c.set_repeatSeqHdr(1);
                    c.set_outputAnnexBFormat(0);
                    c.set_enableTimingInfo(0);
                    c.colorPrimaries = NV_ENC_VUI_COLOR_PRIMARIES_BT709;
                    c.transferCharacteristics = NV_ENC_VUI_TRANSFER_CHARACTERISTIC_BT709;
                    c.matrixCoefficients = NV_ENC_VUI_MATRIX_COEFFS_BT709;
                    c.colorRange = 0;
                }
            }
            self.format = if ten {
                NV_ENC_BUFFER_FORMAT_YUV420_10BIT
            } else {
                NV_ENC_BUFFER_FORMAT_NV12
            };
            let mut init: NV_ENC_INITIALIZE_PARAMS = std::mem::zeroed();
            init.version = NV_ENC_INITIALIZE_PARAMS_VER;
            init.encodeGUID = guid;
            init.presetGUID = preset;
            init.encodeWidth = s.width;
            init.encodeHeight = s.height;
            init.darWidth = s.width;
            init.darHeight = s.height;
            init.frameRateNum = s.fps_num;
            init.frameRateDen = s.fps_den;
            init.enablePTD = 1;
            init.encodeConfig = &mut cfg;
            init.tuningInfo = tuning;
            init.bufferFormat = self.format;
            let f = self
                .api
                .nvEncInitializeEncoder
                .ok_or("no nvEncInitializeEncoder")?;
            let r = f(self.enc, &mut init);
            if r != NV_ENC_SUCCESS {
                return Err(format!(
                    "nvEncInitializeEncoder failed: {r:?}{}",
                    self.last_error()
                ));
            }

            // --- buffers ---
            for _ in 0..RING {
                let mut ib: NV_ENC_CREATE_INPUT_BUFFER = std::mem::zeroed();
                ib.version = NV_ENC_CREATE_INPUT_BUFFER_VER;
                ib.width = s.width;
                ib.height = s.height;
                ib.memoryHeap = NV_ENC_MEMORY_HEAP_SYSMEM_CACHED;
                ib.bufferFmt = self.format;
                let f = self
                    .api
                    .nvEncCreateInputBuffer
                    .ok_or("no nvEncCreateInputBuffer")?;
                let r = f(self.enc, &mut ib);
                if r != NV_ENC_SUCCESS {
                    return Err(format!(
                        "nvEncCreateInputBuffer failed: {r:?}{}",
                        self.last_error()
                    ));
                }
                self.inputs.push(ib.inputBuffer);
                let mut ob: NV_ENC_CREATE_BITSTREAM_BUFFER = std::mem::zeroed();
                ob.version = NV_ENC_CREATE_BITSTREAM_BUFFER_VER;
                let f = self
                    .api
                    .nvEncCreateBitstreamBuffer
                    .ok_or("no nvEncCreateBitstreamBuffer")?;
                let r = f(self.enc, &mut ob);
                if r != NV_ENC_SUCCESS {
                    return Err(format!(
                        "nvEncCreateBitstreamBuffer failed: {r:?}{}",
                        self.last_error()
                    ));
                }
                self.outputs.push(ob.bitstreamBuffer);
            }

            // --- parameter sets ---
            let mut buf = vec![0u8; NV_MAX_SEQ_HDR_LEN as usize];
            let mut size = 0u32;
            let mut sp: NV_ENC_SEQUENCE_PARAM_PAYLOAD = std::mem::zeroed();
            sp.version = NV_ENC_SEQUENCE_PARAM_PAYLOAD_VER;
            sp.inBufferSize = buf.len() as u32;
            sp.spsppsBuffer = buf.as_mut_ptr().cast();
            sp.outSPSPPSPayloadSize = &mut size;
            let f = self
                .api
                .nvEncGetSequenceParams
                .ok_or("no nvEncGetSequenceParams")?;
            let r = f(self.enc, &mut sp);
            if r != NV_ENC_SUCCESS {
                return Err(format!(
                    "nvEncGetSequenceParams failed: {r:?}{}",
                    self.last_error()
                ));
            }
            buf.truncate(size as usize);
            self.headers = buf;
        }
        Ok(())
    }

    unsafe fn last_error(&self) -> String {
        unsafe {
            match self.api.nvEncGetLastErrorString {
                Some(f) if !self.enc.is_null() => {
                    let p = f(self.enc);
                    if p.is_null() {
                        String::new()
                    } else {
                        format!(" ({})", std::ffi::CStr::from_ptr(p).to_string_lossy())
                    }
                }
                _ => String::new(),
            }
        }
    }

    /// The MP4 configuration box payload for this stream (`avcC`, `hvcC` or `av1C`).
    pub fn codec_config(&mut self) -> VideoResult<MuxCodec> {
        let cfg = bitstream::config(self.s.codec, &self.headers, self.s.bit_depth)
            .map_err(VideoError::Encoder)?;
        let out = match &cfg {
            bitstream::Config::Avc(v) => MuxCodec::Avc { avcc: v.clone() },
            bitstream::Config::Hevc(v) => MuxCodec::Hevc { hvcc: v.clone() },
            bitstream::Config::Av1(v) => MuxCodec::Av1 { av1c: v.clone() },
        };
        self.codec_cfg = Some(cfg);
        Ok(out)
    }

    fn fill_input(&mut self, idx: usize, p: &Planes16) -> Result<u32, String> {
        let ten = self.s.bit_depth == 10;
        unsafe {
            let mut lock: NV_ENC_LOCK_INPUT_BUFFER = std::mem::zeroed();
            lock.version = NV_ENC_LOCK_INPUT_BUFFER_VER;
            lock.inputBuffer = self.inputs[idx];
            let f = self
                .api
                .nvEncLockInputBuffer
                .ok_or("no nvEncLockInputBuffer")?;
            let r = f(self.enc, &mut lock);
            if r != NV_ENC_SUCCESS {
                return Err(format!("nvEncLockInputBuffer failed: {r:?}"));
            }
            let pitch = lock.pitch as usize;
            let base = lock.bufferDataPtr.cast::<u8>();
            let (w, h, cw, ch) = (p.width, p.height, p.cw, p.ch);
            let bps = if ten { 2 } else { 1 };
            for y in 0..h {
                let row = std::slice::from_raw_parts_mut(base.add(y * pitch), w * bps);
                put_row(row, &p.y[y * w..(y + 1) * w], ten);
            }
            let uv = base.add(h * pitch);
            for y in 0..ch {
                let row = std::slice::from_raw_parts_mut(uv.add(y * pitch), cw * 2 * bps);
                for x in 0..cw {
                    let (cb, cr) = (p.cb[y * cw + x], p.cr[y * cw + x]);
                    if ten {
                        row[x * 4..x * 4 + 2].copy_from_slice(&(cb << 6).to_le_bytes());
                        row[x * 4 + 2..x * 4 + 4].copy_from_slice(&(cr << 6).to_le_bytes());
                    } else {
                        row[x * 2] = cb as u8;
                        row[x * 2 + 1] = cr as u8;
                    }
                }
            }
            let f = self
                .api
                .nvEncUnlockInputBuffer
                .ok_or("no nvEncUnlockInputBuffer")?;
            let _ = f(self.enc, self.inputs[idx]);
            Ok(lock.pitch)
        }
    }

    /// Encodes frame `n` (planes are 4:2:0, BT.709 limited range, at the session's bit depth).
    pub fn encode(&mut self, p: &Planes16, n: u64, sink: &mut Sink) -> VideoResult<()> {
        let e = |m: String| VideoError::Encoder(format!("NVENC: {m}"));
        if self.pending.len() >= RING - 1 {
            return Err(e(
                "the encoder buffered too many frames (unexpected lookahead)".into(),
            ));
        }
        let idx = self.next % RING;
        self.next += 1;
        let pitch = self.fill_input(idx, p).map_err(e)?;
        unsafe {
            let mut pic: NV_ENC_PIC_PARAMS = std::mem::zeroed();
            pic.version = NV_ENC_PIC_PARAMS_VER;
            pic.inputWidth = self.s.width;
            pic.inputHeight = self.s.height;
            pic.inputPitch = pitch;
            pic.inputBuffer = self.inputs[idx];
            pic.outputBitstream = self.outputs[idx];
            pic.bufferFmt = self.format;
            pic.pictureStruct = NV_ENC_PIC_STRUCT_FRAME;
            pic.inputTimeStamp = n;
            self.pending.push_back(self.outputs[idx]);
            let f = self
                .api
                .nvEncEncodePicture
                .ok_or_else(|| e("no nvEncEncodePicture".into()))?;
            let r = f(self.enc, &mut pic);
            match r {
                NV_ENC_SUCCESS => self.drain(sink)?,
                NV_ENC_ERR_NEED_MORE_INPUT => {}
                other => {
                    return Err(e(format!(
                        "nvEncEncodePicture failed: {other:?}{}",
                        self.last_error()
                    )));
                }
            }
        }
        self.frames += 1;
        Ok(())
    }

    fn drain(&mut self, sink: &mut Sink) -> VideoResult<()> {
        let e = |m: String| VideoError::Encoder(format!("NVENC: {m}"));
        while let Some(out) = self.pending.pop_front() {
            unsafe {
                let mut lock: NV_ENC_LOCK_BITSTREAM = std::mem::zeroed();
                lock.version = NV_ENC_LOCK_BITSTREAM_VER;
                lock.outputBitstream = out;
                let f = self
                    .api
                    .nvEncLockBitstream
                    .ok_or_else(|| e("no nvEncLockBitstream".into()))?;
                let r = f(self.enc, &mut lock);
                if r != NV_ENC_SUCCESS {
                    return Err(e(format!(
                        "nvEncLockBitstream failed: {r:?}{}",
                        self.last_error()
                    )));
                }
                let data = std::slice::from_raw_parts(
                    lock.bitstreamBufferPtr.cast::<u8>(),
                    lock.bitstreamSizeInBytes as usize,
                )
                .to_vec();
                let key = lock.pictureType == NV_ENC_PIC_TYPE_IDR
                    || lock.pictureType == NV_ENC_PIC_TYPE_I;
                let f = self
                    .api
                    .nvEncUnlockBitstream
                    .ok_or_else(|| e("no nvEncUnlockBitstream".into()))?;
                let _ = f(self.enc, out);
                let sample = bitstream::to_sample(self.s.codec, &data);
                sink(&sample, key)?;
            }
        }
        Ok(())
    }

    /// Flushes the encoder (end of stream) and writes the last packets.
    pub fn finish(mut self, sink: &mut Sink) -> VideoResult<()> {
        self.flush(sink)
    }

    fn flush(&mut self, sink: &mut Sink) -> VideoResult<()> {
        let e = |m: String| VideoError::Encoder(format!("NVENC: {m}"));
        unsafe {
            let mut pic: NV_ENC_PIC_PARAMS = std::mem::zeroed();
            pic.version = NV_ENC_PIC_PARAMS_VER;
            pic.encodePicFlags = NV_ENC_PIC_FLAG_EOS;
            pic.pictureStruct = NV_ENC_PIC_STRUCT_FRAME;
            let f = self
                .api
                .nvEncEncodePicture
                .ok_or_else(|| e("no nvEncEncodePicture".into()))?;
            let r = f(self.enc, &mut pic);
            if r != NV_ENC_SUCCESS {
                return Err(e(format!("flush failed: {r:?}{}", self.last_error())));
            }
        }
        self.drain(sink)
    }

    /// One 256x256 grey frame in and out: proves that the driver really encodes.
    fn test_encode(&mut self) -> VideoResult<()> {
        let (w, h) = (self.s.width as usize, self.s.height as usize);
        let planes = Planes16 {
            width: w,
            height: h,
            y: vec![if self.s.bit_depth == 10 { 512 } else { 128 }; w * h],
            cb: vec![if self.s.bit_depth == 10 { 512 } else { 128 }; w * h / 4],
            cr: vec![if self.s.bit_depth == 10 { 512 } else { 128 }; w * h / 4],
            a: Vec::new(),
            cw: w / 2,
            ch: h / 2,
            rgb: Vec::new(),
        };
        self.codec_config()?;
        let mut bytes = 0usize;
        let mut sink = |d: &[u8], _key: bool| -> VideoResult<()> {
            bytes += d.len();
            Ok(())
        };
        self.encode(&planes, 0, &mut sink)?;
        self.flush(&mut sink)?;
        if bytes == 0 {
            return Err(VideoError::Encoder(
                "the test frame produced no data".into(),
            ));
        }
        Ok(())
    }
}

fn guid_eq(a: &GUID, b: &GUID) -> bool {
    a.Data1 == b.Data1 && a.Data2 == b.Data2 && a.Data3 == b.Data3 && a.Data4 == b.Data4
}

fn put_row(dst: &mut [u8], src: &[u16], ten: bool) {
    if ten {
        for (d, s) in dst.chunks_exact_mut(2).zip(src) {
            d.copy_from_slice(&(s << 6).to_le_bytes());
        }
    } else {
        for (d, s) in dst.iter_mut().zip(src) {
            *d = *s as u8;
        }
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        unsafe {
            if !self.enc.is_null() {
                if let Some(f) = self.api.nvEncDestroyInputBuffer {
                    for b in &self.inputs {
                        let _ = f(self.enc, *b);
                    }
                }
                if let Some(f) = self.api.nvEncDestroyBitstreamBuffer {
                    for b in &self.outputs {
                        let _ = f(self.enc, *b);
                    }
                }
                if let Some(f) = self.api.nvEncDestroyEncoder {
                    let _ = f(self.enc);
                }
            }
            if let (false, Ok(d)) = (
                self.ctx.is_null(),
                self.libs.cuda.get::<CuCtxDestroy>(b"cuCtxDestroy_v2\0"),
            ) {
                let _ = d(self.ctx);
            }
        }
    }
}
