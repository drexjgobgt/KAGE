//! Media subsystem: capture, encode, buffer, mux, trim.

pub mod audio;
pub mod denoise;
pub mod library;
#[cfg(all(target_os = "macos", not(feature = "headless-sim")))]
pub mod macos_ffi;
#[cfg(all(target_os = "macos", not(feature = "headless-sim")))]
pub mod macos_hal;
pub mod recorder;
pub mod soundboard;

pub use denoise::{MicDenoiseConfig, MicDenoiseShared, MicMeterSnapshot};
pub use library::{ClipMetadata, TrimResult};
pub use recorder::{
    CaptureEngine, ClipWriteResult, Codec, EncoderInfo, EncoderVendor, EngineState, EngineStats,
    MonitorInfo, RecorderConfig, RecorderError,
};
