//! Pure `#![no_std]` Win64 WASAPI (`mmdevapi.dll`) and `winmm!waveOut*` audio state machine,
//! ABI structures, COM GUIDs, PCM format conversion, downmixing, resampling, and ring accounting.
#![forbid(unsafe_code)]
#![allow(non_camel_case_types, non_snake_case, non_upper_case_globals)]

extern crate alloc;

use alloc::collections::{BTreeMap, VecDeque};
use alloc::vec;
use alloc::vec::Vec;

// ---------------------------------------------------------------------------
// Native AluminOS output contract (48 kHz stereo signed 16-bit PCM)
// ---------------------------------------------------------------------------

pub const NATIVE_SAMPLE_RATE: u32 = 48_000;
pub const NATIVE_CHANNELS: u16 = 2;
pub const NATIVE_BITS_PER_SAMPLE: u16 = 16;
/// 10 ms in 100-nanosecond REFERENCE_TIME units (480 frames @ 48 kHz).
pub const DEFAULT_DEVICE_PERIOD_HNS: i64 = 100_000;
/// 3 ms in 100-nanosecond REFERENCE_TIME units (144 frames @ 48 kHz).
pub const MIN_DEVICE_PERIOD_HNS: i64 = 30_000;
/// Default WASAPI buffer size (100 ms @ 48 kHz).
pub const DEFAULT_BUFFER_FRAMES: u32 = 4_800;
/// Maximum allowed ring buffer duration (2 seconds @ 48 kHz).
pub const MAX_BUFFER_FRAMES: u32 = 96_000;

pub const DEFAULT_DEVICE_ID: &str = "{0.0.0.00000000}.{a1000000-0000-4000-8000-a10000000001}";
pub const DEFAULT_DEVICE_NAME: &str = "AluminOS Audio Output";

// ---------------------------------------------------------------------------
// COM GUID construction & constants (Windows little-endian memory layout)
// ---------------------------------------------------------------------------

pub const fn guid(d1: u32, d2: u16, d3: u16, d4: [u8; 8]) -> [u8; 16] {
    let a = d1.to_le_bytes();
    let b = d2.to_le_bytes();
    let c = d3.to_le_bytes();
    [
        a[0], a[1], a[2], a[3], b[0], b[1], c[0], c[1], d4[0], d4[1], d4[2], d4[3], d4[4], d4[5],
        d4[6], d4[7],
    ]
}

/// `{00000000-0000-0000-C000-000000000046}`
pub const IID_IUnknown: [u8; 16] = guid(
    0x0000_0000,
    0x0000,
    0x0000,
    [0xC0, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x46],
);
/// `{BCDE0395-E52F-467C-8E3D-C4579291692E}`
pub const CLSID_MMDeviceEnumerator: [u8; 16] = guid(
    0xBCDE_0395,
    0xE52F,
    0x467C,
    [0x8E, 0x3D, 0xC4, 0x57, 0x92, 0x91, 0x69, 0x2E],
);
/// `{A95664D2-9614-4F35-A746-DE8DB63617E6}`
pub const IID_IMMDeviceEnumerator: [u8; 16] = guid(
    0xA956_64D2,
    0x9614,
    0x4F35,
    [0xA7, 0x46, 0xDE, 0x8D, 0xB6, 0x36, 0x17, 0xE6],
);
/// `{0BD7A1BE-7A1A-44DB-8397-CC5392387B5E}`
pub const IID_IMMDeviceCollection: [u8; 16] = guid(
    0x0BD7_A1BE,
    0x7A1A,
    0x44DB,
    [0x83, 0x97, 0xCC, 0x53, 0x92, 0x38, 0x7B, 0x5E],
);
/// `{D666063F-1587-4E43-81F1-B948E807363F}`
pub const IID_IMMDevice: [u8; 16] = guid(
    0xD666_063F,
    0x1587,
    0x4E43,
    [0x81, 0xF1, 0xB9, 0x48, 0xE8, 0x07, 0x36, 0x3F],
);
/// `{1BE09788-6894-4089-8586-9A2A6C265AC5}`
pub const IID_IMMEndpoint: [u8; 16] = guid(
    0x1BE0_9788,
    0x6894,
    0x4089,
    [0x85, 0x86, 0x9A, 0x2A, 0x6C, 0x26, 0x5A, 0xC5],
);
/// `{886D8EEB-8CF2-4446-8D02-CDDBA1DBDCF9}`
pub const IID_IPropertyStore: [u8; 16] = guid(
    0x886D_8EEB,
    0x8CF2,
    0x4446,
    [0x8D, 0x02, 0xCD, 0xDB, 0xA1, 0xDB, 0xDC, 0xF9],
);
/// `{1CB9AD4C-DBFA-4C32-B178-C2F568A703B2}`
pub const IID_IAudioClient: [u8; 16] = guid(
    0x1CB9_AD4C,
    0xDBFA,
    0x4C32,
    [0xB1, 0x78, 0xC2, 0xF5, 0x68, 0xA7, 0x03, 0xB2],
);
/// `{726778CD-F60A-4EDA-82DE-E47610CD78AA}`
pub const IID_IAudioClient2: [u8; 16] = guid(
    0x7267_78CD,
    0xF60A,
    0x4EDA,
    [0x82, 0xDE, 0xE4, 0x76, 0x10, 0xCD, 0x78, 0xAA],
);
/// `{7ED4EE07-8E67-4CD4-8C1A-2B7A5987AD42}`
pub const IID_IAudioClient3: [u8; 16] = guid(
    0x7ED4_EE07,
    0x8E67,
    0x4CD4,
    [0x8C, 0x1A, 0x2B, 0x7A, 0x59, 0x87, 0xAD, 0x42],
);
/// `{F294ACFC-3146-4483-A7BF-ADDCA7C260E2}`
pub const IID_IAudioRenderClient: [u8; 16] = guid(
    0xF294_ACFC,
    0x3146,
    0x4483,
    [0xA7, 0xBF, 0xAD, 0xDC, 0xA7, 0xC2, 0x60, 0xE2],
);
/// `{CD63314F-3FBA-4A1B-812C-EF96358728E7}`
pub const IID_IAudioClock: [u8; 16] = guid(
    0xCD63_314F,
    0x3FBA,
    0x4A1B,
    [0x81, 0x2C, 0xEF, 0x96, 0x35, 0x87, 0x28, 0xE7],
);
/// `{87CE5498-68D6-44E5-9215-6DA47EF883D8}`
pub const IID_ISimpleAudioVolume: [u8; 16] = guid(
    0x87CE_5498,
    0x68D6,
    0x44E5,
    [0x92, 0x15, 0x6D, 0xA4, 0x7E, 0xF8, 0x83, 0xD8],
);
/// `{93014887-242D-4068-8A15-CF5E93B90FE3}`
pub const IID_IAudioStreamVolume: [u8; 16] = guid(
    0x9301_4887,
    0x242D,
    0x4068,
    [0x8A, 0x15, 0xCF, 0x5E, 0x93, 0xB9, 0x0F, 0xE3],
);
/// `{F4B1A599-7266-4319-A8CA-E70ACB11E8CD}`
pub const IID_IAudioSessionControl: [u8; 16] = guid(
    0xF4B1_A599,
    0x7266,
    0x4319,
    [0xA8, 0xCA, 0xE7, 0x0A, 0xCB, 0x11, 0xE8, 0xCD],
);
/// `{BFB7FF88-7239-4FC9-8FA2-07C950BE9C6D}`
pub const IID_IAudioSessionControl2: [u8; 16] = guid(
    0xBFB7_FF88,
    0x7239,
    0x4FC9,
    [0x8F, 0xA2, 0x07, 0xC9, 0x50, 0xBE, 0x9C, 0x6D],
);

/// `{00000001-0000-0010-8000-00AA00389B71}`
pub const KSDATAFORMAT_SUBTYPE_PCM: [u8; 16] = guid(
    0x0000_0001,
    0x0000,
    0x0010,
    [0x80, 0x00, 0x00, 0xAA, 0x00, 0x38, 0x9B, 0x71],
);
/// `{00000003-0000-0010-8000-00AA00389B71}`
pub const KSDATAFORMAT_SUBTYPE_IEEE_FLOAT: [u8; 16] = guid(
    0x0000_0003,
    0x0000,
    0x0010,
    [0x80, 0x00, 0x00, 0xAA, 0x00, 0x38, 0x9B, 0x71],
);

// Property key fmtids
const PKEY_FMTID_DEVICE_PROPS: [u8; 16] = guid(
    0xA45C_254E,
    0xDF1C,
    0x4EFD,
    [0x80, 0x20, 0x67, 0xD1, 0x46, 0xA8, 0x50, 0xE0],
);
const PKEY_FMTID_INTERFACE_PROPS: [u8; 16] = guid(
    0x026E_516E,
    0xB814,
    0x414B,
    [0x83, 0xCD, 0x85, 0x6D, 0x6F, 0xEF, 0x48, 0x22],
);
const PKEY_FMTID_AUDIO_ENGINE: [u8; 16] = guid(
    0xF19F_064D,
    0x082C,
    0x4E27,
    [0xBC, 0x73, 0x68, 0x82, 0xA1, 0xBB, 0x8E, 0x4C],
);

pub const PKEY_DEVICE_DESC: PROPERTYKEY = PROPERTYKEY {
    fmtid: PKEY_FMTID_DEVICE_PROPS,
    pid: 2,
};
pub const PKEY_DEVICE_FRIENDLY_NAME: PROPERTYKEY = PROPERTYKEY {
    fmtid: PKEY_FMTID_DEVICE_PROPS,
    pid: 14,
};
pub const PKEY_DEVICE_INTERFACE_FRIENDLY_NAME: PROPERTYKEY = PROPERTYKEY {
    fmtid: PKEY_FMTID_INTERFACE_PROPS,
    pid: 2,
};
pub const PKEY_AUDIO_ENGINE_DEVICE_FORMAT: PROPERTYKEY = PROPERTYKEY {
    fmtid: PKEY_FMTID_AUDIO_ENGINE,
    pid: 0,
};

// ---------------------------------------------------------------------------
// HRESULT, WASAPI, and winmm constants
// ---------------------------------------------------------------------------

pub const S_OK: u32 = 0x0000_0000;
pub const S_FALSE: u32 = 0x0000_0001;
pub const E_NOTIMPL: u32 = 0x8000_4001;
pub const E_NOINTERFACE: u32 = 0x8000_4002;
pub const E_POINTER: u32 = 0x8000_4003;
pub const E_FAIL: u32 = 0x8000_4005;
pub const E_ACCESSDENIED: u32 = 0x8007_0005;
pub const E_OUTOFMEMORY: u32 = 0x8007_000E;
pub const E_INVALIDARG: u32 = 0x8007_0057;
pub const E_NOTFOUND: u32 = 0x8007_0490;

pub const AUDCLNT_E_NOT_INITIALIZED: u32 = 0x8889_0001;
pub const AUDCLNT_E_ALREADY_INITIALIZED: u32 = 0x8889_0002;
pub const AUDCLNT_E_WRONG_ENDPOINT_TYPE: u32 = 0x8889_0003;
pub const AUDCLNT_E_DEVICE_INVALIDATED: u32 = 0x8889_0004;
pub const AUDCLNT_E_NOT_STOPPED: u32 = 0x8889_0005;
pub const AUDCLNT_E_BUFFER_TOO_LARGE: u32 = 0x8889_0006;
pub const AUDCLNT_E_OUT_OF_ORDER: u32 = 0x8889_0007;
pub const AUDCLNT_E_UNSUPPORTED_FORMAT: u32 = 0x8889_0008;
pub const AUDCLNT_E_INVALID_SIZE: u32 = 0x8889_0009;
pub const AUDCLNT_E_BUFFER_OPERATION_PENDING: u32 = 0x8889_000B;
pub const AUDCLNT_E_EVENTHANDLE_NOT_EXPECTED: u32 = 0x8889_0011;
pub const AUDCLNT_E_EVENTHANDLE_NOT_SET: u32 = 0x8889_0014;
pub const AUDCLNT_E_BUFFER_SIZE_ERROR: u32 = 0x8889_0016;
pub const AUDCLNT_E_INVALID_DEVICE_PERIOD: u32 = 0x8889_0020;

pub const E_RENDER: u32 = 0;
pub const E_CAPTURE: u32 = 1;
pub const E_ALL: u32 = 2;

pub const E_CONSOLE: u32 = 0;
pub const E_MULTIMEDIA: u32 = 1;
pub const E_COMMUNICATIONS: u32 = 2;

pub const DEVICE_STATE_ACTIVE: u32 = 0x0000_0001;

pub const AUDCLNT_SHAREMODE_SHARED: u32 = 0;
pub const AUDCLNT_SHAREMODE_EXCLUSIVE: u32 = 1;

pub const AUDCLNT_STREAMFLAGS_EVENTCALLBACK: u32 = 0x0004_0000;
pub const AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM: u32 = 0x8000_0000;
pub const AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY: u32 = 0x0800_0000;
pub const AUDCLNT_BUFFERFLAGS_SILENT: u32 = 0x0000_0002;
pub const AUDIOCLOCK_CHARACTERISTIC_FIXED_FREQ: u32 = 0x0000_0001;

pub const VT_EMPTY: u16 = 0;
pub const VT_UI4: u16 = 19;
pub const VT_LPWSTR: u16 = 31;
pub const VT_BLOB: u16 = 65;

pub const WAVE_FORMAT_PCM: u16 = 0x0001;
pub const WAVE_FORMAT_IEEE_FLOAT: u16 = 0x0003;
pub const WAVE_FORMAT_EXTENSIBLE: u16 = 0xFFFE;

pub const SPEAKER_FRONT_LEFT: u32 = 0x1;
pub const SPEAKER_FRONT_RIGHT: u32 = 0x2;
pub const SPEAKER_STEREO_MASK: u32 = SPEAKER_FRONT_LEFT | SPEAKER_FRONT_RIGHT;

// winmm MMRESULT codes & flags
pub const MMSYSERR_NOERROR: u32 = 0;
pub const MMSYSERR_ERROR: u32 = 1;
pub const MMSYSERR_BADDEVICEID: u32 = 2;
pub const MMSYSERR_INVALHANDLE: u32 = 5;
pub const MMSYSERR_NODRIVER: u32 = 6;
pub const MMSYSERR_NOMEM: u32 = 7;
pub const MMSYSERR_NOTSUPPORTED: u32 = 8;
pub const MMSYSERR_INVALFLAG: u32 = 10;
pub const MMSYSERR_INVALPARAM: u32 = 11;
pub const WAVERR_BADFORMAT: u32 = 32;
pub const WAVERR_STILLPLAYING: u32 = 33;
pub const WAVERR_UNPREPARED: u32 = 34;

pub const WAVE_MAPPER: u32 = 0xFFFF_FFFF;
pub const WAVE_FORMAT_QUERY: u32 = 0x0001;

pub const CALLBACK_TYPEMASK: u32 = 0x0007_0000;
pub const CALLBACK_NULL: u32 = 0x0000_0000;
pub const CALLBACK_WINDOW: u32 = 0x0001_0000;
pub const CALLBACK_TASK: u32 = 0x0002_0000;
pub const CALLBACK_FUNCTION: u32 = 0x0003_0000;
pub const CALLBACK_EVENT: u32 = 0x0005_0000;

pub const WOM_OPEN: u32 = 0x03BB;
pub const WOM_CLOSE: u32 = 0x03BC;
pub const WOM_DONE: u32 = 0x03BD;

pub const WHDR_DONE: u32 = 0x0000_0001;
pub const WHDR_PREPARED: u32 = 0x0000_0002;
pub const WHDR_BEGINLOOP: u32 = 0x0000_0004;
pub const WHDR_ENDLOOP: u32 = 0x0000_0008;
pub const WHDR_INQUEUE: u32 = 0x0000_0010;

pub const TIME_MS: u32 = 0x0001;
pub const TIME_SAMPLES: u32 = 0x0002;
pub const TIME_BYTES: u32 = 0x0004;

pub const WAVECAPS_VOLUME: u32 = 0x0004;
pub const WAVECAPS_LRVOLUME: u32 = 0x0008;
pub const WAVECAPS_SAMPLEACCURATE: u32 = 0x0020;

/// Supported standard `winmm` format bitmask (11/22/44.1/48/96 kHz mono+stereo 8+16 bit).
pub const WAVEOUT_SUPPORTED_FORMATS: u32 = 0x000F_FFFF;

// ---------------------------------------------------------------------------
// Win64 ABI structures
// ---------------------------------------------------------------------------

#[repr(C, packed)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct WAVEFORMATEX {
    pub wFormatTag: u16,
    pub nChannels: u16,
    pub nSamplesPerSec: u32,
    pub nAvgBytesPerSec: u32,
    pub nBlockAlign: u16,
    pub wBitsPerSample: u16,
    pub cbSize: u16,
}

#[repr(C, packed)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct WAVEFORMATEXTENSIBLE {
    pub Format: WAVEFORMATEX,
    pub wValidBitsPerSample: u16,
    pub dwChannelMask: u32,
    pub SubFormat: [u8; 16],
}

#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub struct WAVEHDR {
    pub lpData: u64,
    pub dwBufferLength: u32,
    pub dwBytesRecorded: u32,
    pub dwUser: u64,
    pub dwFlags: u32,
    pub dwLoops: u32,
    pub lpNext: u64,
    pub reserved: u64,
}

#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct WAVEOUTCAPSW {
    pub wMid: u16,
    pub wPid: u16,
    pub vDriverVersion: u32,
    pub szPname: [u16; 32],
    pub dwFormats: u32,
    pub wChannels: u16,
    pub wReserved1: u16,
    pub dwSupport: u32,
}

#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct WAVEOUTCAPSA {
    pub wMid: u16,
    pub wPid: u16,
    pub vDriverVersion: u32,
    pub szPname: [u8; 32],
    pub dwFormats: u32,
    pub wChannels: u16,
    pub wReserved1: u16,
    pub dwSupport: u32,
}

#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub struct MMTIME {
    pub wType: u32,
    pub u: [u8; 8],
}

#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PROPERTYKEY {
    pub fmtid: [u8; 16],
    pub pid: u32,
}

#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub struct PROPVARIANT {
    pub vt: u16,
    pub reserved1: u16,
    pub reserved2: u16,
    pub reserved3: u16,
    pub val1: u64,
    pub val2: u64,
}

const _: () = assert!(core::mem::size_of::<WAVEFORMATEX>() == 18);
const _: () = assert!(core::mem::size_of::<WAVEFORMATEXTENSIBLE>() == 40);
const _: () = assert!(core::mem::size_of::<WAVEHDR>() == 48);
const _: () = assert!(core::mem::size_of::<WAVEOUTCAPSW>() == 84);
const _: () = assert!(core::mem::size_of::<WAVEOUTCAPSA>() == 52);
const _: () = assert!(core::mem::size_of::<MMTIME>() == 12);
const _: () = assert!(core::mem::size_of::<PROPERTYKEY>() == 20);
const _: () = assert!(core::mem::size_of::<PROPVARIANT>() == 24);

impl WAVEFORMATEXTENSIBLE {
    /// Standard Windows WASAPI shared-mode mix format: 48 kHz, 2 channels, 32-bit IEEE float.
    pub const fn mix_format_f32_48k_stereo() -> Self {
        let channels = NATIVE_CHANNELS;
        let bits = 32u16;
        let block_align = channels * (bits / 8);
        let avg_bytes = NATIVE_SAMPLE_RATE * (block_align as u32);
        Self {
            Format: WAVEFORMATEX {
                wFormatTag: WAVE_FORMAT_EXTENSIBLE,
                nChannels: channels,
                nSamplesPerSec: NATIVE_SAMPLE_RATE,
                nAvgBytesPerSec: avg_bytes,
                nBlockAlign: block_align,
                wBitsPerSample: bits,
                cbSize: 22,
            },
            wValidBitsPerSample: bits,
            dwChannelMask: SPEAKER_STEREO_MASK,
            SubFormat: KSDATAFORMAT_SUBTYPE_IEEE_FLOAT,
        }
    }
}

impl WAVEOUTCAPSW {
    pub fn default_aluminos() -> Self {
        let mut sz = [0u16; 32];
        for (slot, unit) in sz.iter_mut().take(31).zip(DEFAULT_DEVICE_NAME.encode_utf16()) {
            *slot = unit;
        }
        Self {
            wMid: 1,
            wPid: 1,
            vDriverVersion: 0x0001_0000,
            szPname: sz,
            dwFormats: WAVEOUT_SUPPORTED_FORMATS,
            wChannels: NATIVE_CHANNELS,
            wReserved1: 0,
            dwSupport: WAVECAPS_VOLUME | WAVECAPS_LRVOLUME | WAVECAPS_SAMPLEACCURATE,
        }
    }
}

impl WAVEOUTCAPSA {
    pub fn default_aluminos() -> Self {
        let mut sz = [0u8; 32];
        for (slot, &b) in sz.iter_mut().take(31).zip(DEFAULT_DEVICE_NAME.as_bytes()) {
            *slot = b;
        }
        Self {
            wMid: 1,
            wPid: 1,
            vDriverVersion: 0x0001_0000,
            szPname: sz,
            dwFormats: WAVEOUT_SUPPORTED_FORMATS,
            wChannels: NATIVE_CHANNELS,
            wReserved1: 0,
            dwSupport: WAVECAPS_VOLUME | WAVECAPS_LRVOLUME | WAVECAPS_SAMPLEACCURATE,
        }
    }
}

// ---------------------------------------------------------------------------
// PCM format validation, downmixing, conversion, and linear resampling
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SampleEncoding {
    U8,
    I16,
    I24,
    I32,
    F32,
}

impl SampleEncoding {
    pub const fn bytes_per_sample(self) -> usize {
        match self {
            Self::U8 => 1,
            Self::I16 => 2,
            Self::I24 => 3,
            Self::I32 | Self::F32 => 4,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PcmFormat {
    pub sample_rate: u32,
    pub channels: u16,
    pub encoding: SampleEncoding,
    pub block_align: u16,
}

impl PcmFormat {
    pub const fn native_stereo_i16() -> Self {
        Self {
            sample_rate: NATIVE_SAMPLE_RATE,
            channels: NATIVE_CHANNELS,
            encoding: SampleEncoding::I16,
            block_align: 4,
        }
    }

    pub const fn mix_f32_48k_stereo() -> Self {
        Self {
            sample_rate: NATIVE_SAMPLE_RATE,
            channels: NATIVE_CHANNELS,
            encoding: SampleEncoding::F32,
            block_align: 8,
        }
    }

    /// Parse and validate a `WAVEFORMATEX` (plus optional `WAVEFORMATEXTENSIBLE` tail).
    pub fn from_waveformatex(
        wfx: &WAVEFORMATEX,
        ext: Option<&WAVEFORMATEXTENSIBLE>,
    ) -> Result<Self, u32> {
        let tag = { wfx.wFormatTag };
        let channels = { wfx.nChannels };
        let sample_rate = { wfx.nSamplesPerSec };
        let bits = { wfx.wBitsPerSample };
        let block_align = { wfx.nBlockAlign };

        if !(1..=8).contains(&channels) || !(8_000..=192_000).contains(&sample_rate) {
            return Err(AUDCLNT_E_UNSUPPORTED_FORMAT);
        }

        let is_float = match tag {
            WAVE_FORMAT_PCM => false,
            WAVE_FORMAT_IEEE_FLOAT => true,
            WAVE_FORMAT_EXTENSIBLE => {
                let Some(ext) = ext else {
                    return Err(AUDCLNT_E_UNSUPPORTED_FORMAT);
                };
                let cb = { wfx.cbSize };
                if cb < 22 {
                    return Err(AUDCLNT_E_UNSUPPORTED_FORMAT);
                }
                let sub = { ext.SubFormat };
                if sub == KSDATAFORMAT_SUBTYPE_PCM {
                    false
                } else if sub == KSDATAFORMAT_SUBTYPE_IEEE_FLOAT {
                    true
                } else {
                    return Err(AUDCLNT_E_UNSUPPORTED_FORMAT);
                }
            }
            _ => return Err(AUDCLNT_E_UNSUPPORTED_FORMAT),
        };

        let encoding = match (is_float, bits) {
            (false, 8) => SampleEncoding::U8,
            (false, 16) => SampleEncoding::I16,
            (false, 24) => SampleEncoding::I24,
            (false, 32) => SampleEncoding::I32,
            (true, 32) => SampleEncoding::F32,
            _ => return Err(AUDCLNT_E_UNSUPPORTED_FORMAT),
        };

        let expected_align = channels.saturating_mul(encoding.bytes_per_sample() as u16);
        let align = if block_align == 0 {
            expected_align
        } else if block_align != expected_align {
            return Err(AUDCLNT_E_UNSUPPORTED_FORMAT);
        } else {
            block_align
        };

        Ok(Self {
            sample_rate,
            channels,
            encoding,
            block_align: align,
        })
    }

    pub const fn bytes_per_frame(self) -> usize {
        self.block_align as usize
    }

    pub const fn is_native_i16(self) -> bool {
        self.sample_rate == NATIVE_SAMPLE_RATE
            && self.channels == NATIVE_CHANNELS
            && matches!(self.encoding, SampleEncoding::I16)
    }
}

#[inline]
pub fn f32_to_i16(sample: f32) -> i16 {
    if !sample.is_finite() {
        return 0;
    }
    let clamped = sample.clamp(-1.0, 1.0);
    if clamped >= 1.0 {
        i16::MAX
    } else if clamped <= -1.0 {
        i16::MIN
    } else {
        let scaled = clamped * 32767.0;
        if scaled >= 0.0 {
            (scaled + 0.5) as i16
        } else {
            (scaled - 0.5) as i16
        }
    }
}

#[inline]
fn decode_sample(encoding: SampleEncoding, bytes: &[u8]) -> f32 {
    match encoding {
        SampleEncoding::U8 => (f32::from(bytes[0]) - 128.0) / 128.0,
        SampleEncoding::I16 => {
            let v = i16::from_le_bytes([bytes[0], bytes[1]]);
            f32::from(v) / 32768.0
        }
        SampleEncoding::I24 => {
            // Sign-extend 24-bit little-endian into i32.
            let raw = i32::from_le_bytes([0, bytes[0], bytes[1], bytes[2]]) >> 8;
            (raw as f32) / 8_388_608.0
        }
        SampleEncoding::I32 => {
            let v = i32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]);
            (v as f32) / 2_147_483_648.0
        }
        SampleEncoding::F32 => {
            let v = f32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]);
            if v.is_finite() { v } else { 0.0 }
        }
    }
}

/// Downmix 1..=8 channels (standard Windows WAVEFORMATEXTENSIBLE channel order) into stereo `[L, R]`.
#[inline]
pub fn downmix_to_stereo(channels: &[f32]) -> [f32; 2] {
    const SQRT_HALF: f32 = 0.707_106_77;
    const SURROUND_GAIN: f32 = 0.707_106_77;
    match channels.len() {
        0 => [0.0, 0.0],
        1 => [channels[0], channels[0]],
        2 => [channels[0], channels[1]],
        3 => {
            // FL, FR, FC (or FL, FR, LFE)
            let c = channels[2] * SQRT_HALF;
            [
                (channels[0] + c).clamp(-1.0, 1.0),
                (channels[1] + c).clamp(-1.0, 1.0),
            ]
        }
        4 => {
            // Quad: FL, FR, BL, BR
            [
                (channels[0] + channels[2] * SURROUND_GAIN).clamp(-1.0, 1.0),
                (channels[1] + channels[3] * SURROUND_GAIN).clamp(-1.0, 1.0),
            ]
        }
        5 => {
            // 5.0: FL, FR, FC, BL, BR
            let c = channels[2] * SQRT_HALF;
            [
                (channels[0] + c + channels[3] * SURROUND_GAIN).clamp(-1.0, 1.0),
                (channels[1] + c + channels[4] * SURROUND_GAIN).clamp(-1.0, 1.0),
            ]
        }
        6 => {
            // 5.1: FL, FR, FC, LFE, BL/SL, BR/SR
            let c = channels[2] * SQRT_HALF;
            let lfe = channels[3] * 0.5;
            [
                (channels[0] + c + lfe + channels[4] * SURROUND_GAIN).clamp(-1.0, 1.0),
                (channels[1] + c + lfe + channels[5] * SURROUND_GAIN).clamp(-1.0, 1.0),
            ]
        }
        7 => {
            // 6.1: FL, FR, FC, LFE, BC, SL, SR
            let c = channels[2] * SQRT_HALF;
            let lfe = channels[3] * 0.5;
            let bc = channels[4] * 0.5;
            [
                (channels[0] + c + lfe + bc + channels[5] * SURROUND_GAIN).clamp(-1.0, 1.0),
                (channels[1] + c + lfe + bc + channels[6] * SURROUND_GAIN).clamp(-1.0, 1.0),
            ]
        }
        _ => {
            // 7.1: FL, FR, FC, LFE, BL, BR, SL, SR
            let c = channels[2] * SQRT_HALF;
            let lfe = channels[3] * 0.5;
            [
                (channels[0] + c + lfe + (channels[4] + channels[6]) * SURROUND_GAIN)
                    .clamp(-1.0, 1.0),
                (channels[1] + c + lfe + (channels[5] + channels[7]) * SURROUND_GAIN)
                    .clamp(-1.0, 1.0),
            ]
        }
    }
}

#[inline]
fn decode_stereo_frame(fmt: PcmFormat, frame_bytes: &[u8]) -> [f32; 2] {
    let bps = fmt.encoding.bytes_per_sample();
    let ch = fmt.channels as usize;
    if ch == 1 {
        let s = decode_sample(fmt.encoding, &frame_bytes[..bps]);
        return [s, s];
    }
    if ch == 2 {
        let l = decode_sample(fmt.encoding, &frame_bytes[..bps]);
        let r = decode_sample(fmt.encoding, &frame_bytes[bps..bps * 2]);
        return [l, r];
    }
    let mut scratch = [0.0f32; 8];
    let n = ch.min(8);
    for (i, slot) in scratch.iter_mut().take(n).enumerate() {
        *slot = decode_sample(fmt.encoding, &frame_bytes[i * bps..(i + 1) * bps]);
    }
    downmix_to_stereo(&scratch[..n])
}

/// Stateful streaming linear resampler converting arbitrary PCM formats to 48 kHz stereo `i16`.
#[derive(Clone, Debug, Default)]
pub struct StreamingResampler {
    /// Fractional input phase in 32.32 fixed-point relative to the next input frame.
    phase_fp: u64,
    prev_frame: [f32; 2],
    has_prev: bool,
}

impl StreamingResampler {
    pub const fn new() -> Self {
        Self {
            phase_fp: 0,
            prev_frame: [0.0, 0.0],
            has_prev: false,
        }
    }

    pub fn reset(&mut self) {
        self.phase_fp = 0;
        self.prev_frame = [0.0, 0.0];
        self.has_prev = false;
    }

    /// Convert and resample `input_bytes` in `fmt` to 48 kHz stereo `i16`, scaling by `[gain_l, gain_r]`.
    pub fn convert_and_resample(
        &mut self,
        fmt: PcmFormat,
        input_bytes: &[u8],
        gain: [f32; 2],
        out: &mut Vec<[i16; 2]>,
    ) {
        let bpf = fmt.bytes_per_frame();
        if bpf == 0 {
            return;
        }
        let in_frames = input_bytes.len() / bpf;
        if in_frames == 0 {
            return;
        }

        let unit_gain = (gain[0] - 1.0).abs() < 1e-6 && (gain[1] - 1.0).abs() < 1e-6;

        // Zero-overhead fast path: 48 kHz stereo i16.
        if fmt.is_native_i16() {
            out.reserve(in_frames);
            for i in 0..in_frames {
                let off = i * 4;
                let l = i16::from_le_bytes([input_bytes[off], input_bytes[off + 1]]);
                let r = i16::from_le_bytes([input_bytes[off + 2], input_bytes[off + 3]]);
                if unit_gain {
                    out.push([l, r]);
                } else {
                    out.push([
                        scale_i16(l, gain[0]),
                        scale_i16(r, gain[1]),
                    ]);
                }
            }
            return;
        }

        // Fast path: already 48 kHz (format conversion + channel downmix only).
        if fmt.sample_rate == NATIVE_SAMPLE_RATE {
            out.reserve(in_frames);
            for i in 0..in_frames {
                let frame = decode_stereo_frame(fmt, &input_bytes[i * bpf..(i + 1) * bpf]);
                out.push([
                    f32_to_i16(frame[0] * gain[0]),
                    f32_to_i16(frame[1] * gain[1]),
                ]);
            }
            return;
        }

        // General streaming linear resampler using 32.32 fixed-point step.
        // step = (src_rate << 32) / NATIVE_SAMPLE_RATE
        let step_fp = ((u64::from(fmt.sample_rate)) << 32) / u64::from(NATIVE_SAMPLE_RATE);
        if step_fp == 0 {
            return;
        }

        let est_out = ((in_frames as u64) * u64::from(NATIVE_SAMPLE_RATE)
            / u64::from(fmt.sample_rate)) as usize
            + 4;
        out.reserve(est_out);

        let mut prev = if self.has_prev {
            self.prev_frame
        } else {
            decode_stereo_frame(fmt, &input_bytes[..bpf])
        };

        // `phase_fp` is indexed into the virtual stream where index 0 is `prev` and index 1..=in_frames are `input_bytes`.
        // On the very first chunk (`!has_prev`), start at index 1.0 (the first real sample) so there's no duplicate frame.
        if !self.has_prev {
            self.phase_fp = 1u64 << 32;
            self.has_prev = true;
        }

        let limit_fp = (in_frames as u64) << 32;
        let mut cached_idx: usize = 0;
        let mut cached_sample = prev;

        while self.phase_fp <= limit_fp {
            let idx = (self.phase_fp >> 32) as usize;
            let frac = ((self.phase_fp & 0xFFFF_FFFF) as f32) * (1.0 / 4_294_967_296.0);

            let s0 = if idx == 0 {
                prev
            } else if idx == cached_idx {
                cached_sample
            } else {
                let f = decode_stereo_frame(fmt, &input_bytes[(idx - 1) * bpf..idx * bpf]);
                cached_idx = idx;
                cached_sample = f;
                f
            };
            let s1 = if idx >= in_frames {
                s0
            } else {
                decode_stereo_frame(fmt, &input_bytes[idx * bpf..(idx + 1) * bpf])
            };

            let l = s0[0] + (s1[0] - s0[0]) * frac;
            let r = s0[1] + (s1[1] - s0[1]) * frac;
            out.push([f32_to_i16(l * gain[0]), f32_to_i16(r * gain[1])]);

            self.phase_fp = self.phase_fp.saturating_add(step_fp);
        }

        prev = decode_stereo_frame(fmt, &input_bytes[(in_frames - 1) * bpf..in_frames * bpf]);
        self.prev_frame = prev;
        // Shift phase back by `in_frames` so `prev` becomes index 0 of the next chunk.
        self.phase_fp = self.phase_fp.saturating_sub(limit_fp);
    }
}

/// Convenience one-shot converter from arbitrary PCM bytes to 48 kHz stereo `i16`.
pub fn convert_pcm_to_native_i16(fmt: PcmFormat, input_bytes: &[u8]) -> Vec<[i16; 2]> {
    let mut resampler = StreamingResampler::new();
    let mut out = Vec::new();
    resampler.convert_and_resample(fmt, input_bytes, [1.0, 1.0], &mut out);
    out
}

#[inline]
pub fn scale_i16(sample: i16, gain: f32) -> i16 {
    if !gain.is_finite() || gain <= 0.0 {
        return 0;
    }
    let scaled = f32::from(sample) * gain.clamp(0.0, 1.0);
    scaled.clamp(f32::from(i16::MIN), f32::from(i16::MAX)) as i16
}

// ---------------------------------------------------------------------------
// Native 48 kHz stereo i16 ring buffer
// ---------------------------------------------------------------------------

#[derive(Clone, Debug)]
pub struct AudioRingBuffer {
    buf: Vec<[i16; 2]>,
    read_pos: usize,
    write_pos: usize,
    len: usize,
    total_written: u64,
    total_read: u64,
}

impl AudioRingBuffer {
    pub fn new(capacity_frames: usize) -> Self {
        let cap = capacity_frames.max(480);
        Self {
            buf: vec![[0, 0]; cap],
            read_pos: 0,
            write_pos: 0,
            len: 0,
            total_written: 0,
            total_read: 0,
        }
    }

    pub fn capacity(&self) -> usize {
        self.buf.len()
    }

    pub fn buffered_frames(&self) -> usize {
        self.len
    }

    pub fn free_frames(&self) -> usize {
        self.buf.len().saturating_sub(self.len)
    }

    pub fn total_written(&self) -> u64 {
        self.total_written
    }

    pub fn total_read(&self) -> u64 {
        self.total_read
    }

    pub fn clear(&mut self) {
        self.read_pos = 0;
        self.write_pos = 0;
        self.len = 0;
    }

    pub fn reset_counters(&mut self) {
        self.clear();
        self.total_written = 0;
        self.total_read = 0;
    }

    pub fn push_frames(&mut self, frames: &[[i16; 2]]) -> usize {
        let cap = self.buf.len();
        let count = frames.len().min(self.free_frames());
        for &frame in &frames[..count] {
            self.buf[self.write_pos] = frame;
            self.write_pos += 1;
            if self.write_pos == cap {
                self.write_pos = 0;
            }
        }
        self.len += count;
        self.total_written = self.total_written.saturating_add(count as u64);
        count
    }

    pub fn push_silence(&mut self, count: usize) -> usize {
        let cap = self.buf.len();
        let n = count.min(self.free_frames());
        for _ in 0..n {
            self.buf[self.write_pos] = [0, 0];
            self.write_pos += 1;
            if self.write_pos == cap {
                self.write_pos = 0;
            }
        }
        self.len += n;
        self.total_written = self.total_written.saturating_add(n as u64);
        n
    }

    /// Pop up to `dst.len()` frames into `dst`, returning the number of frames read.
    pub fn pop_frames(&mut self, dst: &mut [[i16; 2]]) -> usize {
        let cap = self.buf.len();
        let count = dst.len().min(self.len);
        for slot in &mut dst[..count] {
            *slot = self.buf[self.read_pos];
            self.read_pos += 1;
            if self.read_pos == cap {
                self.read_pos = 0;
            }
        }
        self.len -= count;
        self.total_read = self.total_read.saturating_add(count as u64);
        count
    }

    /// Mix up to `accum.len()` frames into `accum` (accumulating `i32` stereo samples),
    /// returning how many frames were consumed from this ring.
    pub fn mix_into(&mut self, accum: &mut [[i32; 2]]) -> usize {
        let cap = self.buf.len();
        let count = accum.len().min(self.len);
        for slot in &mut accum[..count] {
            let frame = self.buf[self.read_pos];
            slot[0] += i32::from(frame[0]);
            slot[1] += i32::from(frame[1]);
            self.read_pos += 1;
            if self.read_pos == cap {
                self.read_pos = 0;
            }
        }
        self.len -= count;
        self.total_read = self.total_read.saturating_add(count as u64);
        count
    }

    /// Advance read pointer (discarding frames) to simulate real-time drain when no hardware sink is attached.
    pub fn drain_frames(&mut self, count: usize) -> usize {
        let cap = self.buf.len();
        let n = count.min(self.len);
        self.read_pos = (self.read_pos + n) % cap;
        self.len -= n;
        self.total_read = self.total_read.saturating_add(n as u64);
        n
    }
}

/// Convert `REFERENCE_TIME` (100-ns units) to frame count at `sample_rate`.
pub fn hns_to_frames(hns: i64, sample_rate: u32) -> u32 {
    if hns <= 0 || sample_rate == 0 {
        return 0;
    }
    let frames = (hns as u128).saturating_mul(u128::from(sample_rate)) / 10_000_000u128;
    frames.min(u128::from(MAX_BUFFER_FRAMES)) as u32
}

/// Convert client-rate frames to native 48 kHz frames (rounded up).
pub fn client_to_native_frames(client_frames: u64, client_rate: u32) -> u64 {
    if client_rate == 0 || client_rate == NATIVE_SAMPLE_RATE {
        return client_frames;
    }
    ((u128::from(client_frames) * u128::from(NATIVE_SAMPLE_RATE))
        .div_ceil(u128::from(client_rate))) as u64
}

/// Convert native 48 kHz frames to client-rate frames.
pub fn native_to_client_frames(native_frames: u64, client_rate: u32) -> u64 {
    if client_rate == 0 || client_rate == NATIVE_SAMPLE_RATE {
        return native_frames;
    }
    ((u128::from(native_frames) * u128::from(client_rate)) / u128::from(NATIVE_SAMPLE_RATE)) as u64
}

// ---------------------------------------------------------------------------
// WASAPI IAudioClient / IAudioRenderClient / IAudioClock state machine
// ---------------------------------------------------------------------------

#[derive(Clone, Debug)]
pub struct WasapiStreamState {
    pub initialized: bool,
    pub started: bool,
    pub share_mode: u32,
    pub stream_flags: u32,
    pub format: PcmFormat,
    pub buffer_frames: u32,
    pub period_frames: u32,
    pub event_handle: u64,
    pub guest_buf_ptr: u64,
    pub guest_buf_bytes: usize,
    pub pending_frames: Option<u32>,
    pub resampler: StreamingResampler,
    pub ring: AudioRingBuffer,
    pub frames_written_client: u64,
    pub frames_played_client: u64,
    pub master_volume: f32,
    pub muted: bool,
    pub channel_volumes: [f32; 8],
    start_ns: u64,
    last_wall_ns: u64,
    last_event_period: u64,
    fractional_ns_rem: u64,
}

impl WasapiStreamState {
    pub fn new() -> Self {
        Self {
            initialized: false,
            started: false,
            share_mode: AUDCLNT_SHAREMODE_SHARED,
            stream_flags: 0,
            format: PcmFormat::mix_f32_48k_stereo(),
            buffer_frames: DEFAULT_BUFFER_FRAMES,
            period_frames: 480,
            event_handle: 0,
            guest_buf_ptr: 0,
            guest_buf_bytes: 0,
            pending_frames: None,
            resampler: StreamingResampler::new(),
            ring: AudioRingBuffer::new(DEFAULT_BUFFER_FRAMES as usize),
            frames_written_client: 0,
            frames_played_client: 0,
            master_volume: 1.0,
            muted: false,
            channel_volumes: [1.0; 8],
            start_ns: 0,
            last_wall_ns: 0,
            last_event_period: 0,
            fractional_ns_rem: 0,
        }
    }

    pub fn initialize(
        &mut self,
        share_mode: u32,
        stream_flags: u32,
        hns_buffer_duration: i64,
        hns_periodicity: i64,
        format: PcmFormat,
    ) -> Result<usize, u32> {
        if self.initialized {
            return Err(AUDCLNT_E_ALREADY_INITIALIZED);
        }
        if share_mode != AUDCLNT_SHAREMODE_SHARED && share_mode != AUDCLNT_SHAREMODE_EXCLUSIVE {
            return Err(E_INVALIDARG);
        }

        let default_period = hns_to_frames(DEFAULT_DEVICE_PERIOD_HNS, format.sample_rate).max(64);
        let min_period = hns_to_frames(MIN_DEVICE_PERIOD_HNS, format.sample_rate).max(32);
        let req_period = if hns_periodicity > 0 {
            hns_to_frames(hns_periodicity, format.sample_rate).max(min_period)
        } else {
            default_period
        };

        let req_buf = if hns_buffer_duration > 0 {
            hns_to_frames(hns_buffer_duration, format.sample_rate)
        } else {
            default_period.saturating_mul(4)
        };
        // Ensure at least 2 periods of buffer so event-driven ping-pong double buffering always works.
        let min_buf = req_period.saturating_mul(2).max(default_period);
        if min_buf > MAX_BUFFER_FRAMES {
            return Err(AUDCLNT_E_INVALID_DEVICE_PERIOD);
        }
        let buffer_frames = req_buf.clamp(min_buf, MAX_BUFFER_FRAMES);

        let native_cap = (client_to_native_frames(u64::from(buffer_frames), format.sample_rate)
            as usize)
            .saturating_add(1024)
            .min(MAX_BUFFER_FRAMES as usize);

        self.initialized = true;
        self.started = false;
        self.share_mode = share_mode;
        self.stream_flags = stream_flags;
        self.format = format;
        self.buffer_frames = buffer_frames;
        self.period_frames = req_period;
        self.pending_frames = None;
        self.resampler.reset();
        self.ring = AudioRingBuffer::new(native_cap);
        self.frames_written_client = 0;
        self.frames_played_client = 0;
        self.last_event_period = 0;
        self.fractional_ns_rem = 0;

        let staging_bytes = (buffer_frames as usize).saturating_mul(format.bytes_per_frame());
        self.guest_buf_bytes = staging_bytes;
        Ok(staging_bytes)
    }

    pub fn set_event_handle(&mut self, handle: u64) -> Result<(), u32> {
        if !self.initialized {
            return Err(AUDCLNT_E_NOT_INITIALIZED);
        }
        if (self.stream_flags & AUDCLNT_STREAMFLAGS_EVENTCALLBACK) == 0 {
            return Err(AUDCLNT_E_EVENTHANDLE_NOT_EXPECTED);
        }
        if handle == 0 {
            return Err(E_INVALIDARG);
        }
        self.event_handle = handle;
        Ok(())
    }

    pub fn start(&mut self, now_ns: u64) -> Result<(), u32> {
        if !self.initialized {
            return Err(AUDCLNT_E_NOT_INITIALIZED);
        }
        if (self.stream_flags & AUDCLNT_STREAMFLAGS_EVENTCALLBACK) != 0 && self.event_handle == 0 {
            return Err(AUDCLNT_E_EVENTHANDLE_NOT_SET);
        }
        if !self.started {
            self.started = true;
            if self.start_ns == 0 {
                self.start_ns = now_ns;
            }
            self.last_wall_ns = now_ns;
        }
        Ok(())
    }

    pub fn stop(&mut self, now_ns: u64) -> Result<(), u32> {
        if !self.initialized {
            return Err(AUDCLNT_E_NOT_INITIALIZED);
        }
        if self.started {
            let _ = self.advance_wall_clock(now_ns);
            self.started = false;
        }
        Ok(())
    }

    pub fn reset(&mut self) -> Result<(), u32> {
        if !self.initialized {
            return Err(AUDCLNT_E_NOT_INITIALIZED);
        }
        if self.started {
            return Err(AUDCLNT_E_NOT_STOPPED);
        }
        if self.pending_frames.is_some() {
            return Err(AUDCLNT_E_BUFFER_OPERATION_PENDING);
        }
        self.ring.reset_counters();
        self.resampler.reset();
        self.frames_written_client = 0;
        self.frames_played_client = 0;
        self.start_ns = 0;
        self.last_wall_ns = 0;
        self.last_event_period = 0;
        self.fractional_ns_rem = 0;
        Ok(())
    }

    pub fn current_padding(&self) -> Result<u32, u32> {
        if !self.initialized {
            return Err(AUDCLNT_E_NOT_INITIALIZED);
        }
        let native_queued = self.ring.buffered_frames() as u64;
        let client_queued = native_to_client_frames(native_queued, self.format.sample_rate);
        Ok(client_queued.min(u64::from(self.buffer_frames)) as u32)
    }

    pub fn begin_get_buffer(&mut self, requested_frames: u32) -> Result<usize, u32> {
        if !self.initialized {
            return Err(AUDCLNT_E_NOT_INITIALIZED);
        }
        if self.pending_frames.is_some() {
            return Err(AUDCLNT_E_OUT_OF_ORDER);
        }
        let padding = self.current_padding()?;
        let available = self.buffer_frames.saturating_sub(padding);
        if requested_frames > available {
            return Err(AUDCLNT_E_BUFFER_TOO_LARGE);
        }
        self.pending_frames = Some(requested_frames);
        Ok((requested_frames as usize).saturating_mul(self.format.bytes_per_frame()))
    }

    pub fn effective_stereo_gain(&self) -> [f32; 2] {
        if self.muted {
            return [0.0, 0.0];
        }
        let m = self.master_volume.clamp(0.0, 1.0);
        let l = self.channel_volumes[0].clamp(0.0, 1.0) * m;
        let r = if self.format.channels == 1 {
            l
        } else {
            self.channel_volumes[1].clamp(0.0, 1.0) * m
        };
        [l, r]
    }

    pub fn release_buffer(
        &mut self,
        num_frames_written: u32,
        flags: u32,
        pcm_bytes: &[u8],
    ) -> Result<(), u32> {
        if !self.initialized {
            return Err(AUDCLNT_E_NOT_INITIALIZED);
        }
        let Some(requested) = self.pending_frames else {
            return Err(AUDCLNT_E_OUT_OF_ORDER);
        };
        if num_frames_written > requested {
            return Err(AUDCLNT_E_INVALID_SIZE);
        }
        self.pending_frames = None;

        if num_frames_written == 0 {
            return Ok(());
        }

        if (flags & AUDCLNT_BUFFERFLAGS_SILENT) != 0 || self.muted {
            let native_frames =
                client_to_native_frames(u64::from(num_frames_written), self.format.sample_rate)
                    as usize;
            self.ring.push_silence(native_frames);
        } else {
            let need_bytes =
                (num_frames_written as usize).saturating_mul(self.format.bytes_per_frame());
            let slice = &pcm_bytes[..need_bytes.min(pcm_bytes.len())];
            let mut converted = Vec::new();
            let gain = self.effective_stereo_gain();
            self.resampler
                .convert_and_resample(self.format, slice, gain, &mut converted);
            self.ring.push_frames(&converted);
        }

        self.frames_written_client = self
            .frames_written_client
            .saturating_add(u64::from(num_frames_written));
        Ok(())
    }

    /// Called by the hardware audio pump worker after mixing `consumed_native` frames from `self.ring`.
    /// Returns `true` if `event_handle` should be signaled.
    pub fn on_hardware_consumed(&mut self, consumed_native: usize, now_ns: u64) -> bool {
        if !self.started {
            return false;
        }
        self.last_wall_ns = now_ns;
        self.frames_played_client = native_to_client_frames(
            self.ring.total_read(),
            self.format.sample_rate,
        )
        .min(self.frames_written_client);
        let _ = consumed_native;
        self.should_signal_event(now_ns)
    }

    /// Wall-clock fallback pacing when no hardware audio backend is active (e.g. headless VM).
    /// Drains the ring at real-time 48 kHz and returns `true` if `event_handle` should be signaled.
    pub fn advance_wall_clock(&mut self, now_ns: u64) -> bool {
        if !self.started {
            return false;
        }
        if self.last_wall_ns == 0 || now_ns <= self.last_wall_ns {
            self.last_wall_ns = now_ns;
            return false;
        }
        let delta_ns = now_ns - self.last_wall_ns;
        self.last_wall_ns = now_ns;

        // frames = (delta_ns * 48000 + rem) / 1_000_000_000
        let total = u128::from(delta_ns) * u128::from(NATIVE_SAMPLE_RATE)
            + u128::from(self.fractional_ns_rem);
        let frames = (total / 1_000_000_000u128) as usize;
        self.fractional_ns_rem = (total % 1_000_000_000u128) as u64;

        if frames > 0 {
            let drained = self.ring.drain_frames(frames);
            if drained > 0 {
                self.frames_played_client = native_to_client_frames(
                    self.ring.total_read(),
                    self.format.sample_rate,
                )
                .min(self.frames_written_client);
            }
        }
        self.should_signal_event(now_ns)
    }

    fn should_signal_event(&mut self, now_ns: u64) -> bool {
        if self.event_handle == 0 || (self.stream_flags & AUDCLNT_STREAMFLAGS_EVENTCALLBACK) == 0 {
            return false;
        }
        let period_ns = (u64::from(self.period_frames.max(64)) * 1_000_000_000)
            / u64::from(self.format.sample_rate.max(1));
        if period_ns == 0 {
            return false;
        }
        let elapsed = now_ns.saturating_sub(self.start_ns);
        let period_idx = elapsed / period_ns;
        let has_room = self.current_padding().unwrap_or(self.buffer_frames)
            < self.buffer_frames.saturating_sub(self.period_frames / 2);
        if period_idx > self.last_event_period && has_room {
            self.last_event_period = period_idx;
            true
        } else {
            false
        }
    }

    /// Returns `(frequency_hz, position_frames, qpc_100ns)`.
    pub fn clock_position(&self, now_ns: u64) -> (u64, u64, u64) {
        (
            u64::from(self.format.sample_rate),
            self.frames_played_client,
            now_ns / 100,
        )
    }

    pub fn set_master_volume(&mut self, level: f32) -> Result<(), u32> {
        if !level.is_finite() || !(0.0..=1.0).contains(&level) {
            return Err(E_INVALIDARG);
        }
        self.master_volume = level;
        Ok(())
    }

    pub fn set_channel_volume(&mut self, index: u32, level: f32) -> Result<(), u32> {
        if index >= u32::from(self.format.channels)
            || !level.is_finite()
            || !(0.0..=1.0).contains(&level)
        {
            return Err(E_INVALIDARG);
        }
        self.channel_volumes[index as usize] = level;
        Ok(())
    }
}

impl Default for WasapiStreamState {
    fn default() -> Self {
        Self::new()
    }
}

// ---------------------------------------------------------------------------
// winmm!waveOut* stream state machine
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct QueuedWaveHdr {
    pub hdr_ptr: u64,
    pub end_native_frame: u64,
    pub client_frames: u64,
}

#[derive(Clone, Debug)]
pub struct WaveOutStreamState {
    pub format: PcmFormat,
    pub callback: u64,
    pub instance: u64,
    pub callback_flags: u32,
    pub paused: bool,
    /// Win32 stereo volume: low 16 bits = left, high 16 bits = right (`0x0000`..=`0xFFFF`).
    pub volume: u32,
    pub resampler: StreamingResampler,
    pub ring: AudioRingBuffer,
    pub frames_submitted_client: u64,
    pub frames_played_client: u64,
    pub prepared_headers: BTreeMap<u64, u32>,
    pub queued_headers: VecDeque<QueuedWaveHdr>,
    last_wall_ns: u64,
    fractional_ns_rem: u64,
}

impl WaveOutStreamState {
    pub fn new(format: PcmFormat, callback: u64, instance: u64, callback_flags: u32) -> Self {
        Self {
            format,
            callback,
            instance,
            callback_flags,
            paused: false,
            volume: 0xFFFF_FFFF,
            resampler: StreamingResampler::new(),
            ring: AudioRingBuffer::new(NATIVE_SAMPLE_RATE as usize), // 1 second ring
            frames_submitted_client: 0,
            frames_played_client: 0,
            prepared_headers: BTreeMap::new(),
            queued_headers: VecDeque::new(),
            last_wall_ns: 0,
            fractional_ns_rem: 0,
        }
    }

    pub fn stereo_gain(&self) -> [f32; 2] {
        let l = f32::from((self.volume & 0xFFFF) as u16) / 65535.0;
        let r = f32::from(((self.volume >> 16) & 0xFFFF) as u16) / 65535.0;
        [l, r]
    }

    pub fn prepare_header(&mut self, hdr_ptr: u64, hdr: &mut WAVEHDR) -> u32 {
        if hdr_ptr == 0 || hdr.lpData == 0 {
            return MMSYSERR_INVALPARAM;
        }
        hdr.dwFlags = (hdr.dwFlags | WHDR_PREPARED) & !(WHDR_DONE | WHDR_INQUEUE);
        self.prepared_headers.insert(hdr_ptr, hdr.dwBufferLength);
        MMSYSERR_NOERROR
    }

    pub fn unprepare_header(&mut self, hdr_ptr: u64, hdr: &mut WAVEHDR) -> u32 {
        if hdr_ptr == 0 {
            return MMSYSERR_INVALPARAM;
        }
        if self.queued_headers.iter().any(|q| q.hdr_ptr == hdr_ptr)
            || (hdr.dwFlags & WHDR_INQUEUE) != 0
        {
            return WAVERR_STILLPLAYING;
        }
        self.prepared_headers.remove(&hdr_ptr);
        hdr.dwFlags &= !WHDR_PREPARED;
        MMSYSERR_NOERROR
    }

    pub fn write_header(
        &mut self,
        hdr_ptr: u64,
        hdr: &mut WAVEHDR,
        pcm_bytes: &[u8],
        now_ns: u64,
    ) -> Result<(), u32> {
        if hdr_ptr == 0 {
            return Err(MMSYSERR_INVALPARAM);
        }
        if (hdr.dwFlags & WHDR_PREPARED) == 0 && !self.prepared_headers.contains_key(&hdr_ptr) {
            return Err(WAVERR_UNPREPARED);
        }
        if self.last_wall_ns == 0 {
            self.last_wall_ns = now_ns;
        }

        let bpf = self.format.bytes_per_frame();
        let client_frames = if bpf > 0 {
            (pcm_bytes.len() / bpf) as u64
        } else {
            0
        };
        let gain = self.stereo_gain();
        let mut converted = Vec::new();
        self.resampler
            .convert_and_resample(self.format, pcm_bytes, gain, &mut converted);
        self.ring.push_frames(&converted);

        let end_native_frame = self.ring.total_written();
        self.frames_submitted_client = self.frames_submitted_client.saturating_add(client_frames);

        hdr.dwFlags = (hdr.dwFlags & !WHDR_DONE) | WHDR_INQUEUE;
        self.queued_headers.push_back(QueuedWaveHdr {
            hdr_ptr,
            end_native_frame,
            client_frames,
        });
        Ok(())
    }

    /// Collect any queued headers whose native frames have now been consumed.
    pub fn collect_completed_headers(&mut self) -> Vec<u64> {
        let played_native = self.ring.total_read();
        let mut completed = Vec::new();
        while let Some(front) = self.queued_headers.front().copied() {
            if played_native >= front.end_native_frame {
                self.queued_headers.pop_front();
                completed.push(front.hdr_ptr);
            } else {
                break;
            }
        }
        self.frames_played_client =
            native_to_client_frames(played_native, self.format.sample_rate)
                .min(self.frames_submitted_client);
        completed
    }

    /// Wall-clock fallback pacing when no hardware audio backend is active.
    pub fn advance_wall_clock(&mut self, now_ns: u64) -> Vec<u64> {
        if self.paused {
            self.last_wall_ns = now_ns;
            return Vec::new();
        }
        if self.last_wall_ns == 0 || now_ns <= self.last_wall_ns {
            self.last_wall_ns = now_ns;
            return self.collect_completed_headers();
        }
        let delta_ns = now_ns - self.last_wall_ns;
        self.last_wall_ns = now_ns;

        let total = u128::from(delta_ns) * u128::from(NATIVE_SAMPLE_RATE)
            + u128::from(self.fractional_ns_rem);
        let frames = (total / 1_000_000_000u128) as usize;
        self.fractional_ns_rem = (total % 1_000_000_000u128) as u64;
        if frames > 0 {
            self.ring.drain_frames(frames);
        }
        self.collect_completed_headers()
    }

    pub fn pause(&mut self, now_ns: u64) -> Vec<u64> {
        let done = self.advance_wall_clock(now_ns);
        self.paused = true;
        done
    }

    pub fn restart(&mut self, now_ns: u64) {
        self.paused = false;
        self.last_wall_ns = now_ns;
    }

    /// Reset playback, discarding buffered audio and returning every queued header to complete.
    pub fn reset(&mut self) -> Vec<u64> {
        self.ring.reset_counters();
        self.resampler.reset();
        self.paused = false;
        self.frames_submitted_client = 0;
        self.frames_played_client = 0;
        self.fractional_ns_rem = 0;
        let mut completed = Vec::with_capacity(self.queued_headers.len());
        while let Some(hdr) = self.queued_headers.pop_front() {
            completed.push(hdr.hdr_ptr);
        }
        completed
    }

    pub fn can_close(&self) -> bool {
        self.queued_headers.is_empty()
    }

    pub fn get_position(&self, requested_type: u32) -> MMTIME {
        let mut out = MMTIME::default();
        match requested_type {
            TIME_SAMPLES => {
                out.wType = TIME_SAMPLES;
                let samples = self.frames_played_client.min(u64::from(u32::MAX)) as u32;
                out.u[..4].copy_from_slice(&samples.to_le_bytes());
            }
            TIME_MS => {
                out.wType = TIME_MS;
                let ms = (self.frames_played_client.saturating_mul(1000)
                    / u64::from(self.format.sample_rate.max(1)))
                .min(u64::from(u32::MAX)) as u32;
                out.u[..4].copy_from_slice(&ms.to_le_bytes());
            }
            _ => {
                out.wType = TIME_BYTES;
                let bytes = self
                    .frames_played_client
                    .saturating_mul(u64::from(self.format.block_align))
                    .min(u64::from(u32::MAX)) as u32;
                out.u[..4].copy_from_slice(&bytes.to_le_bytes());
            }
        }
        out
    }
}

// ---------------------------------------------------------------------------
// Unit tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn abi_struct_sizes_match_win64() {
        assert_eq!(core::mem::size_of::<WAVEFORMATEX>(), 18);
        assert_eq!(core::mem::size_of::<WAVEFORMATEXTENSIBLE>(), 40);
        assert_eq!(core::mem::size_of::<WAVEHDR>(), 48);
        assert_eq!(core::mem::size_of::<WAVEOUTCAPSW>(), 84);
        assert_eq!(core::mem::size_of::<WAVEOUTCAPSA>(), 52);
        assert_eq!(core::mem::size_of::<MMTIME>(), 12);
        assert_eq!(core::mem::size_of::<PROPERTYKEY>(), 20);
        assert_eq!(core::mem::size_of::<PROPVARIANT>(), 24);
    }

    #[test]
    fn com_guids_have_exact_little_endian_bytes() {
        // CLSID_MMDeviceEnumerator {BCDE0395-E52F-467C-8E3D-C4579291692E}
        assert_eq!(
            CLSID_MMDeviceEnumerator,
            [
                0x95, 0x03, 0xDE, 0xBC, 0x2F, 0xE5, 0x7C, 0x46, 0x8E, 0x3D, 0xC4, 0x57, 0x92, 0x91,
                0x69, 0x2E,
            ]
        );
        // IID_IAudioClient {1CB9AD4C-DBFA-4C32-B178-C2F568A703B2}
        assert_eq!(
            IID_IAudioClient,
            [
                0x4C, 0xAD, 0xB9, 0x1C, 0xFA, 0xDB, 0x32, 0x4C, 0xB1, 0x78, 0xC2, 0xF5, 0x68, 0xA7,
                0x03, 0xB2,
            ]
        );
        // IID_IAudioRenderClient {F294ACFC-3146-4483-A7BF-ADDCA7C260E2}
        assert_eq!(
            IID_IAudioRenderClient,
            [
                0xFC, 0xAC, 0x94, 0xF2, 0x46, 0x31, 0x83, 0x44, 0xA7, 0xBF, 0xAD, 0xDC, 0xA7, 0xC2,
                0x60, 0xE2,
            ]
        );
        // IID_IAudioClock {CD63314F-3FBA-4A1B-812C-EF96358728E7}
        assert_eq!(
            IID_IAudioClock,
            [
                0x4F, 0x31, 0x63, 0xCD, 0xBA, 0x3F, 0x1B, 0x4A, 0x81, 0x2C, 0xEF, 0x96, 0x35, 0x87,
                0x28, 0xE7,
            ]
        );
    }

    #[test]
    fn parse_waveformatex_and_extensible_formats() {
        let mix = WAVEFORMATEXTENSIBLE::mix_format_f32_48k_stereo();
        let parsed = PcmFormat::from_waveformatex(&mix.Format, Some(&mix)).unwrap();
        assert_eq!(parsed.sample_rate, 48_000);
        assert_eq!(parsed.channels, 2);
        assert_eq!(parsed.encoding, SampleEncoding::F32);
        assert_eq!(parsed.block_align, 8);

        let pcm16 = WAVEFORMATEX {
            wFormatTag: WAVE_FORMAT_PCM,
            nChannels: 1,
            nSamplesPerSec: 44_100,
            nAvgBytesPerSec: 88_200,
            nBlockAlign: 2,
            wBitsPerSample: 16,
            cbSize: 0,
        };
        let p = PcmFormat::from_waveformatex(&pcm16, None).unwrap();
        assert_eq!(p.encoding, SampleEncoding::I16);
        assert_eq!(p.channels, 1);

        let bad_rate = WAVEFORMATEX {
            nSamplesPerSec: 1_000,
            ..pcm16
        };
        assert_eq!(
            PcmFormat::from_waveformatex(&bad_rate, None),
            Err(AUDCLNT_E_UNSUPPORTED_FORMAT)
        );

        let bad_tag = WAVEFORMATEX {
            wFormatTag: 0x0055, // MP3
            ..pcm16
        };
        assert_eq!(
            PcmFormat::from_waveformatex(&bad_tag, None),
            Err(AUDCLNT_E_UNSUPPORTED_FORMAT)
        );
    }

    #[test]
    fn convert_f32_i16_i24_i32_and_u8_to_native_stereo_i16() {
        // f32 stereo @ 48 kHz including clamping & NaN
        let mut f32_bytes = Vec::new();
        for s in [0.5f32, -0.5, 1.5, -1.5, f32::NAN, 0.0] {
            f32_bytes.extend_from_slice(&s.to_le_bytes());
        }
        let out = convert_pcm_to_native_i16(PcmFormat::mix_f32_48k_stereo(), &f32_bytes);
        assert_eq!(out.len(), 3);
        assert!((out[0][0] - 16384).abs() <= 1);
        assert!((out[0][1] + 16384).abs() <= 1);
        assert_eq!(out[1], [i16::MAX, i16::MIN]);
        assert_eq!(out[2], [0, 0]);

        // i16 mono @ 48 kHz -> stereo duplicate
        let mono_fmt = PcmFormat {
            sample_rate: 48_000,
            channels: 1,
            encoding: SampleEncoding::I16,
            block_align: 2,
        };
        let mut mono_bytes = Vec::new();
        mono_bytes.extend_from_slice(&12345i16.to_le_bytes());
        mono_bytes.extend_from_slice(&(-20000i16).to_le_bytes());
        let out_mono = convert_pcm_to_native_i16(mono_fmt, &mono_bytes);
        assert_eq!(out_mono.len(), 2);
        assert!((out_mono[0][0] - 12345).abs() <= 1);
        assert_eq!(out_mono[0][0], out_mono[0][1]);
        assert!((out_mono[1][0] + 20000).abs() <= 1);
        assert_eq!(out_mono[1][0], out_mono[1][1]);

        // i24 stereo @ 48 kHz: +0.5 = 0x400000, -0.5 = 0xC00000
        let i24_fmt = PcmFormat {
            sample_rate: 48_000,
            channels: 2,
            encoding: SampleEncoding::I24,
            block_align: 6,
        };
        let i24_bytes = [0x00u8, 0x00, 0x40, 0x00, 0x00, 0xC0];
        let out_i24 = convert_pcm_to_native_i16(i24_fmt, &i24_bytes);
        assert_eq!(out_i24.len(), 1);
        assert!((out_i24[0][0] - 16384).abs() <= 1);
        assert!((out_i24[0][1] + 16384).abs() <= 1);

        // i32 stereo @ 48 kHz
        let i32_fmt = PcmFormat {
            sample_rate: 48_000,
            channels: 2,
            encoding: SampleEncoding::I32,
            block_align: 8,
        };
        let mut i32_bytes = Vec::new();
        i32_bytes.extend_from_slice(&(i32::MAX / 2).to_le_bytes());
        i32_bytes.extend_from_slice(&(i32::MIN / 2).to_le_bytes());
        let out_i32 = convert_pcm_to_native_i16(i32_fmt, &i32_bytes);
        assert_eq!(out_i32.len(), 1);
        assert!((out_i32[0][0] - 16384).abs() <= 1);
        assert!((out_i32[0][1] + 16384).abs() <= 1);

        // u8 stereo @ 48 kHz (128 = silence, 255 = ~+1.0, 0 = -1.0)
        let u8_fmt = PcmFormat {
            sample_rate: 48_000,
            channels: 2,
            encoding: SampleEncoding::U8,
            block_align: 2,
        };
        let out_u8 = convert_pcm_to_native_i16(u8_fmt, &[128, 0, 255, 128]);
        assert_eq!(out_u8.len(), 2);
        assert_eq!(out_u8[0][0], 0);
        assert_eq!(out_u8[0][1], i16::MIN);
        assert!(out_u8[1][0] > 32000);
        assert_eq!(out_u8[1][1], 0);
    }

    #[test]
    fn downmix_5_1_folds_center_and_surrounds_cleanly() {
        // 5.1: FL=0.2, FR=0.0, FC=0.5, LFE=0.0, BL=0.0, BR=0.4
        let fmt = PcmFormat {
            sample_rate: 48_000,
            channels: 6,
            encoding: SampleEncoding::F32,
            block_align: 24,
        };
        let samples = [0.2f32, 0.0, 0.5, 0.0, 0.0, 0.4];
        let mut bytes = Vec::new();
        for s in samples {
            bytes.extend_from_slice(&s.to_le_bytes());
        }
        let out = convert_pcm_to_native_i16(fmt, &bytes);
        assert_eq!(out.len(), 1);
        // L ~= 0.2 + 0.5 * 0.7071 = 0.5535 -> ~18139
        // R ~= 0.0 + 0.5 * 0.7071 + 0.4 * 0.7071 = 0.6364 -> ~20853
        assert!((out[0][0] - 18139).abs() <= 5);
        assert!((out[0][1] - 20853).abs() <= 5);
    }

    #[test]
    fn streaming_resampler_44100_and_96000_to_48000() {
        // 44.1 kHz -> 48 kHz across two chunks (441 frames each = 20 ms total -> ~960 frames @ 48 kHz)
        let fmt44 = PcmFormat {
            sample_rate: 44_100,
            channels: 2,
            encoding: SampleEncoding::F32,
            block_align: 8,
        };
        let mut chunk = Vec::with_capacity(441 * 8);
        for _ in 0..441 {
            chunk.extend_from_slice(&0.25f32.to_le_bytes());
            chunk.extend_from_slice(&(-0.25f32).to_le_bytes());
        }
        let mut resampler = StreamingResampler::new();
        let mut out = Vec::new();
        resampler.convert_and_resample(fmt44, &chunk, [1.0, 1.0], &mut out);
        resampler.convert_and_resample(fmt44, &chunk, [1.0, 1.0], &mut out);
        // 882 frames @ 44.1 kHz == 960 frames @ 48 kHz (+/- 1 frame boundary)
        assert!((out.len() as i32 - 960).abs() <= 2, "got {} frames", out.len());
        for &[l, r] in &out {
            assert!((l - 8192).abs() <= 2);
            assert!((r + 8192).abs() <= 2);
        }

        // 96 kHz -> 48 kHz (960 frames -> ~480 frames)
        let fmt96 = PcmFormat {
            sample_rate: 96_000,
            channels: 2,
            encoding: SampleEncoding::I16,
            block_align: 4,
        };
        let mut buf96 = Vec::with_capacity(960 * 4);
        for _ in 0..960 {
            buf96.extend_from_slice(&10000i16.to_le_bytes());
            buf96.extend_from_slice(&(-10000i16).to_le_bytes());
        }
        let out96 = convert_pcm_to_native_i16(fmt96, &buf96);
        assert!((out96.len() as i32 - 480).abs() <= 1, "got {} frames", out96.len());
    }

    #[test]
    fn ring_buffer_wraparound_mix_and_drain() {
        let mut ring = AudioRingBuffer::new(480);
        assert_eq!(ring.capacity(), 480);
        let block = [[1000i16, -1000i16]; 300];
        assert_eq!(ring.push_frames(&block), 300);
        assert_eq!(ring.buffered_frames(), 300);

        let mut dst = [[0i16; 2]; 200];
        assert_eq!(ring.pop_frames(&mut dst), 200);
        assert_eq!(dst[0], [1000, -1000]);
        assert_eq!(ring.buffered_frames(), 100);

        // Push 380 more to force wraparound to capacity 480
        let block2 = [[500i16, -500i16]; 400];
        assert_eq!(ring.push_frames(&block2), 380);
        assert_eq!(ring.buffered_frames(), 480);
        assert_eq!(ring.free_frames(), 0);

        let mut accum = [[0i32; 2]; 480];
        assert_eq!(ring.mix_into(&mut accum), 480);
        assert_eq!(accum[0], [1000, -1000]);
        assert_eq!(accum[100], [500, -500]);
        assert_eq!(ring.buffered_frames(), 0);
        assert_eq!(ring.total_written(), 680);
        assert_eq!(ring.total_read(), 680);
    }

    #[test]
    fn wasapi_stream_lifecycle_padding_clock_and_events() {
        let mut st = WasapiStreamState::new();
        assert_eq!(st.current_padding(), Err(AUDCLNT_E_NOT_INITIALIZED));

        let fmt = PcmFormat::mix_f32_48k_stereo();
        let bytes = st
            .initialize(
                AUDCLNT_SHAREMODE_SHARED,
                AUDCLNT_STREAMFLAGS_EVENTCALLBACK,
                1_000_000, // 100 ms = 4800 frames
                100_000,   // 10 ms = 480 frames
                fmt,
            )
            .unwrap();
        assert_eq!(st.buffer_frames, 4800);
        assert_eq!(bytes, 4800 * 8);

        // Double initialize fails
        assert_eq!(
            st.initialize(AUDCLNT_SHAREMODE_SHARED, 0, 1_000_000, 0, fmt),
            Err(AUDCLNT_E_ALREADY_INITIALIZED)
        );
        // Event-driven stream requires event handle before Start
        assert_eq!(st.start(0), Err(AUDCLNT_E_EVENTHANDLE_NOT_SET));
        st.set_event_handle(0x1234).unwrap();
        st.start(1_000_000_000).unwrap();

        // Render 480 frames
        let req_bytes = st.begin_get_buffer(480).unwrap();
        assert_eq!(req_bytes, 480 * 8);
        assert_eq!(st.begin_get_buffer(480), Err(AUDCLNT_E_OUT_OF_ORDER));
        assert_eq!(st.release_buffer(481, 0, &[]), Err(AUDCLNT_E_INVALID_SIZE));

        let mut pcm = Vec::with_capacity(req_bytes);
        for _ in 0..480 {
            pcm.extend_from_slice(&0.5f32.to_le_bytes());
            pcm.extend_from_slice(&(-0.5f32).to_le_bytes());
        }
        st.release_buffer(480, 0, &pcm).unwrap();
        assert_eq!(st.current_padding().unwrap(), 480);

        // Advance wall clock by 10 ms -> drains 480 frames and fires event
        let fire = st.advance_wall_clock(1_010_000_000);
        assert!(fire);
        assert_eq!(st.current_padding().unwrap(), 0);
        let (freq, pos, _) = st.clock_position(1_010_000_000);
        assert_eq!(freq, 48_000);
        assert_eq!(pos, 480);

        // Reset while running fails; Stop then Reset succeeds
        assert_eq!(st.reset(), Err(AUDCLNT_E_NOT_STOPPED));
        st.stop(1_010_000_000).unwrap();
        st.reset().unwrap();
        assert_eq!(st.clock_position(1_020_000_000).1, 0);
    }

    #[test]
    fn waveout_stream_lifecycle_headers_pause_volume_and_position() {
        let fmt = PcmFormat::native_stereo_i16();
        let mut st = WaveOutStreamState::new(fmt, 0xCAFE, 0xBEEF, CALLBACK_FUNCTION);
        let mut hdr = WAVEHDR {
            lpData: 0x1000,
            dwBufferLength: 480 * 4,
            ..Default::default()
        };

        // Unprepared write fails
        assert_eq!(
            st.write_header(0x2000, &mut hdr, &[0u8; 480 * 4], 1_000_000_000),
            Err(WAVERR_UNPREPARED)
        );
        assert_eq!(st.prepare_header(0x2000, &mut hdr), MMSYSERR_NOERROR);
        assert_ne!(hdr.dwFlags & WHDR_PREPARED, 0);

        // Half volume on left, full on right
        st.volume = 0xFFFF_8000;
        let mut pcm = Vec::with_capacity(480 * 4);
        for _ in 0..480 {
            pcm.extend_from_slice(&20000i16.to_le_bytes());
            pcm.extend_from_slice(&20000i16.to_le_bytes());
        }
        st.write_header(0x2000, &mut hdr, &pcm, 1_000_000_000).unwrap();
        assert_ne!(hdr.dwFlags & WHDR_INQUEUE, 0);
        assert!(!st.can_close());

        // Pause prevents drain
        assert!(st.pause(1_005_000_000).is_empty());
        assert!(st.advance_wall_clock(1_050_000_000).is_empty());
        assert!(!st.can_close());

        // Restart and advance 10 ms -> completes header
        st.restart(1_050_000_000);
        let completed = st.advance_wall_clock(1_060_000_000);
        assert_eq!(completed, vec![0x2000]);
        assert!(st.can_close());

        let pos_samples = st.get_position(TIME_SAMPLES);
        assert_eq!(pos_samples.wType, TIME_SAMPLES);
        assert_eq!(u32::from_le_bytes(pos_samples.u[..4].try_into().unwrap()), 480);

        let pos_ms = st.get_position(TIME_MS);
        assert_eq!(u32::from_le_bytes(pos_ms.u[..4].try_into().unwrap()), 10);

        let pos_bytes = st.get_position(TIME_BYTES);
        assert_eq!(u32::from_le_bytes(pos_bytes.u[..4].try_into().unwrap()), 480 * 4);

        hdr.dwFlags = (hdr.dwFlags & !WHDR_INQUEUE) | WHDR_DONE;
        assert_eq!(st.unprepare_header(0x2000, &mut hdr), MMSYSERR_NOERROR);
        assert_eq!(hdr.dwFlags & WHDR_PREPARED, 0);
    }

    #[test]
    fn waveout_reset_drains_all_queued_headers_and_caps_match_name() {
        let caps_w = WAVEOUTCAPSW::default_aluminos();
        assert_eq!(caps_w.wChannels, 2);
        assert_eq!(caps_w.szPname[0], b'A' as u16);
        assert_eq!(caps_w.szPname[DEFAULT_DEVICE_NAME.len()], 0);

        let caps_a = WAVEOUTCAPSA::default_aluminos();
        assert_eq!(caps_a.wChannels, 2);
        assert_eq!(&caps_a.szPname[..DEFAULT_DEVICE_NAME.len()], DEFAULT_DEVICE_NAME.as_bytes());
        assert_eq!(caps_a.szPname[DEFAULT_DEVICE_NAME.len()], 0);

        let mut st = WaveOutStreamState::new(PcmFormat::native_stereo_i16(), 0, 0, CALLBACK_NULL);
        let mut h1 = WAVEHDR { lpData: 0x1000, dwBufferLength: 16, ..Default::default() };
        let mut h2 = WAVEHDR { lpData: 0x2000, dwBufferLength: 16, ..Default::default() };
        assert_eq!(st.prepare_header(0xA000, &mut h1), MMSYSERR_NOERROR);
        assert_eq!(st.prepare_header(0xB000, &mut h2), MMSYSERR_NOERROR);
        st.write_header(0xA000, &mut h1, &[0u8; 16], 100).unwrap();
        st.write_header(0xB000, &mut h2, &[0u8; 16], 100).unwrap();
        assert!(!st.can_close());

        let reset_done = st.reset();
        assert_eq!(reset_done, vec![0xA000, 0xB000]);
        assert!(st.can_close());
        assert_eq!(st.ring.buffered_frames(), 0);
    }

    #[test]
    fn wasapi_silent_flag_and_mute_emit_zero_frames() {
        let mut st = WasapiStreamState::new();
        st.initialize(AUDCLNT_SHAREMODE_SHARED, 0, 1_000_000, 100_000, PcmFormat::native_stereo_i16())
            .unwrap();
        st.begin_get_buffer(4).unwrap();
        let nonzero = [0xFFu8; 16];
        st.release_buffer(4, AUDCLNT_BUFFERFLAGS_SILENT, &nonzero).unwrap();
        let mut out = [[99i16; 2]; 4];
        assert_eq!(st.ring.pop_frames(&mut out), 4);
        assert_eq!(out, [[0, 0]; 4]);

        st.set_master_volume(0.5).unwrap();
        assert_eq!(st.set_master_volume(1.5), Err(E_INVALIDARG));
        st.muted = true;
        st.begin_get_buffer(2).unwrap();
        st.release_buffer(2, 0, &[0x7F; 8]).unwrap();
        let mut out2 = [[99i16; 2]; 2];
        assert_eq!(st.ring.pop_frames(&mut out2), 2);
        assert_eq!(out2, [[0, 0]; 2]);
    }
}
