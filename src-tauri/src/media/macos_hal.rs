//! CoreAudio HAL output and microphone input for live audio on macOS
//! (Virtual Mic, soundboard monitor and mic test).
//!
//! Both directions run Rust callbacks on CoreAudio's real-time threads, so those callbacks only
//! touch atomics and preallocated buffers: no allocation, no locks, no logging.
//! Swift only handles microphone permission, device choice and sample-rate conversion.

use std::cell::UnsafeCell;
use std::ffi::{c_char, c_void, CStr, CString};
use std::ptr;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::time::{Duration, Instant};

type OSStatus = i32;
type AudioObjectID = u32;
type AudioUnit = *mut c_void;
type CFStringRef = *const c_void;

const SAMPLE_RATE: f64 = 48_000.0;

const fn fourcc(s: &[u8; 4]) -> u32 {
    u32::from_be_bytes(*s)
}

const SYSTEM_OBJECT: AudioObjectID = 1;
const SCOPE_GLOBAL: u32 = fourcc(b"glob");
const SCOPE_INPUT: u32 = fourcc(b"inpt");
const SCOPE_OUTPUT: u32 = fourcc(b"outp");
const PROP_DEVICES: u32 = fourcc(b"dev#");
const PROP_DEFAULT_OUTPUT: u32 = fourcc(b"dOut");
const PROP_NAME: u32 = fourcc(b"lnam");
const PROP_NOMINAL_RATE: u32 = fourcc(b"nsrt");
const PROP_UID: u32 = fourcc(b"uid ");
const PROP_STREAM_CONFIG: u32 = fourcc(b"slay");
const PROP_IS_ALIVE: u32 = fourcc(b"livn");

const UNIT_SCOPE_GLOBAL: u32 = 0;
const UNIT_SCOPE_INPUT: u32 = 1;
const UNIT_PROP_STREAM_FORMAT: u32 = 8;
const UNIT_PROP_RENDER_CALLBACK: u32 = 23;
const UNIT_SCOPE_OUTPUT: u32 = 2;
const UNIT_PROP_CURRENT_DEVICE: u32 = 2000;
const UNIT_PROP_ENABLE_IO: u32 = 2003;
const UNIT_PROP_INPUT_CALLBACK: u32 = 2005;

#[repr(C)]
struct PropertyAddress {
    selector: u32,
    scope: u32,
    element: u32,
}

#[repr(C)]
struct ComponentDescription {
    kind: u32,
    sub_kind: u32,
    manufacturer: u32,
    flags: u32,
    flags_mask: u32,
}

#[repr(C)]
struct StreamDescription {
    sample_rate: f64,
    format_id: u32,
    format_flags: u32,
    bytes_per_packet: u32,
    frames_per_packet: u32,
    bytes_per_frame: u32,
    channels_per_frame: u32,
    bits_per_channel: u32,
    reserved: u32,
}

#[repr(C)]
struct AudioBuffer {
    channels: u32,
    byte_size: u32,
    data: *mut c_void,
}

#[repr(C)]
struct AudioBufferList {
    count: u32,
    buffers: [AudioBuffer; 1],
}

type RenderProc = extern "C" fn(
    ctx: *mut c_void,
    flags: *mut u32,
    timestamp: *const c_void,
    bus: u32,
    frames: u32,
    data: *mut AudioBufferList,
) -> OSStatus;

#[repr(C)]
struct RenderCallback {
    proc_: RenderProc,
    ctx: *mut c_void,
}

extern "C" {
    fn AudioObjectGetPropertyDataSize(
        object: AudioObjectID,
        address: *const PropertyAddress,
        qualifier_size: u32,
        qualifier: *const c_void,
        size: *mut u32,
    ) -> OSStatus;
    fn AudioObjectGetPropertyData(
        object: AudioObjectID,
        address: *const PropertyAddress,
        qualifier_size: u32,
        qualifier: *const c_void,
        size: *mut u32,
        data: *mut c_void,
    ) -> OSStatus;
    fn AudioComponentFindNext(after: *mut c_void, desc: *const ComponentDescription) -> *mut c_void;
    fn AudioComponentInstanceNew(component: *mut c_void, out: *mut AudioUnit) -> OSStatus;
    fn AudioComponentInstanceDispose(unit: AudioUnit) -> OSStatus;
    fn AudioUnitSetProperty(
        unit: AudioUnit,
        prop: u32,
        scope: u32,
        element: u32,
        data: *const c_void,
        size: u32,
    ) -> OSStatus;
    fn AudioUnitInitialize(unit: AudioUnit) -> OSStatus;
    fn AudioUnitUninitialize(unit: AudioUnit) -> OSStatus;
    fn AudioUnitRender(
        unit: AudioUnit,
        flags: *mut u32,
        timestamp: *const c_void,
        bus: u32,
        frames: u32,
        data: *mut AudioBufferList,
    ) -> OSStatus;
    fn AudioOutputUnitStart(unit: AudioUnit) -> OSStatus;
    fn AudioOutputUnitStop(unit: AudioUnit) -> OSStatus;
    fn CFStringGetCString(s: CFStringRef, buf: *mut c_char, size: isize, encoding: u32) -> u8;
    fn CFRelease(obj: *const c_void);

    fn kage_mac_mic_open(
        device_utf8: *const c_char,
        blocked_uid_utf8: *const c_char,
        out_device: *mut u32,
        out_err: *mut *mut c_char,
    ) -> *mut c_void;
    fn kage_mac_mic_resample(
        handle: *mut c_void,
        in_rate: f64,
        samples: *const f32,
        count: usize,
        out: *mut f32,
        capacity: usize,
    ) -> usize;
    fn kage_mac_mic_close(handle: *mut c_void);
    fn kage_mac_free_cstring(ptr: *mut c_char);
}

// ---------------------------------------------------------------- Devices

fn property<T: Copy>(object: AudioObjectID, selector: u32, init: T) -> Option<T> {
    let addr = PropertyAddress {
        selector,
        scope: SCOPE_GLOBAL,
        element: 0,
    };
    let mut value = init;
    let mut size = std::mem::size_of::<T>() as u32;
    let status = unsafe {
        AudioObjectGetPropertyData(
            object,
            &addr,
            0,
            ptr::null(),
            &mut size,
            &mut value as *mut T as *mut c_void,
        )
    };
    (status == 0).then_some(value)
}

fn string_property(object: AudioObjectID, selector: u32) -> Option<String> {
    let cf: CFStringRef = property(object, selector, ptr::null())?;
    if cf.is_null() {
        return None;
    }
    let mut buf = [0 as c_char; 512];
    const UTF8: u32 = 0x0800_0100;
    unsafe {
        let ok = CFStringGetCString(cf, buf.as_mut_ptr(), buf.len() as isize, UTF8) != 0;
        CFRelease(cf);
        ok.then(|| CStr::from_ptr(buf.as_ptr()).to_string_lossy().into_owned())
    }
}

fn channel_count(object: AudioObjectID, scope: u32) -> u32 {
    let addr = PropertyAddress {
        selector: PROP_STREAM_CONFIG,
        scope,
        element: 0,
    };
    unsafe {
        let mut size = 0u32;
        if AudioObjectGetPropertyDataSize(object, &addr, 0, ptr::null(), &mut size) != 0
            || (size as usize) < std::mem::size_of::<AudioBufferList>()
        {
            return 0;
        }
        // u64 storage keeps the AudioBufferList 8-byte aligned.
        let mut storage = vec![0u64; (size as usize).div_ceil(8)];
        if AudioObjectGetPropertyData(
            object,
            &addr,
            0,
            ptr::null(),
            &mut size,
            storage.as_mut_ptr() as *mut c_void,
        ) != 0
        {
            return 0;
        }
        let list = storage.as_ptr() as *const AudioBufferList;
        let buffers = ptr::addr_of!((*list).buffers) as *const AudioBuffer;
        (0..(*list).count as usize)
            .map(|i| (*buffers.add(i)).channels)
            .sum()
    }
}

#[derive(Debug, Clone)]
pub struct HalDevice {
    pub id: u32,
    pub uid: String,
    pub name: String,
}

fn device_ids() -> Vec<AudioObjectID> {
    let addr = PropertyAddress {
        selector: PROP_DEVICES,
        scope: SCOPE_GLOBAL,
        element: 0,
    };
    let mut size = 0u32;
    let mut ids: Vec<AudioObjectID>;
    unsafe {
        if AudioObjectGetPropertyDataSize(SYSTEM_OBJECT, &addr, 0, ptr::null(), &mut size) != 0 {
            return Vec::new();
        }
        ids = vec![0; size as usize / 4];
        if AudioObjectGetPropertyData(
            SYSTEM_OBJECT,
            &addr,
            0,
            ptr::null(),
            &mut size,
            ids.as_mut_ptr() as *mut c_void,
        ) != 0
        {
            return Vec::new();
        }
    }
    ids.truncate(size as usize / 4);
    ids
}

/// Every device that has both an input and an output side, which is what a virtual cable is.
pub fn duplex_devices() -> Vec<HalDevice> {
    device_ids()
        .into_iter()
        .filter(|&id| channel_count(id, SCOPE_INPUT) > 0 && channel_count(id, SCOPE_OUTPUT) > 0)
        .filter_map(|id| {
            Some(HalDevice {
                id,
                uid: string_property(id, PROP_UID)?,
                name: string_property(id, PROP_NAME)?,
            })
        })
        .collect()
}

pub fn default_output_id() -> Option<u32> {
    property(SYSTEM_OBJECT, PROP_DEFAULT_OUTPUT, 0u32).filter(|&id| id != 0)
}

fn device_is_alive(id: u32) -> bool {
    property(id, PROP_IS_ALIVE, 0u32).is_some_and(|v| v != 0)
}

// ------------------------------------------------------------- Sample ring

/// Single-producer single-consumer ring of interleaved stereo samples.
struct Ring {
    buf: Box<[UnsafeCell<f32>]>,
    /// Total samples ever written (owned by the producer).
    head: AtomicUsize,
    /// Total samples ever read (owned by the consumer).
    tail: AtomicUsize,
}

// SAFETY: `head`/`tail` hand each cell to exactly one side at a time.
unsafe impl Sync for Ring {}
unsafe impl Send for Ring {}

impl Ring {
    fn new(samples: usize) -> Self {
        Self {
            buf: (0..samples.next_power_of_two())
                .map(|_| UnsafeCell::new(0.0))
                .collect(),
            head: AtomicUsize::new(0),
            tail: AtomicUsize::new(0),
        }
    }

    fn len(&self) -> usize {
        self.head
            .load(Ordering::Acquire)
            .wrapping_sub(self.tail.load(Ordering::Acquire))
    }

    /// Producer side. Returns how many samples fit.
    fn push(&self, samples: &[f32]) -> usize {
        let head = self.head.load(Ordering::Relaxed);
        let used = head.wrapping_sub(self.tail.load(Ordering::Acquire));
        let n = samples.len().min(self.buf.len() - used) & !1;
        let mask = self.buf.len() - 1;
        for (i, &s) in samples[..n].iter().enumerate() {
            unsafe { *self.buf[head.wrapping_add(i) & mask].get() = s };
        }
        self.head.store(head.wrapping_add(n), Ordering::Release);
        n
    }

    /// Consumer side. Returns how many samples were copied.
    fn pop(&self, out: &mut [f32]) -> usize {
        let tail = self.tail.load(Ordering::Relaxed);
        let avail = self.head.load(Ordering::Acquire).wrapping_sub(tail);
        let n = out.len().min(avail) & !1;
        let mask = self.buf.len() - 1;
        for (i, o) in out[..n].iter_mut().enumerate() {
            *o = unsafe { *self.buf[tail.wrapping_add(i) & mask].get() };
        }
        self.tail.store(tail.wrapping_add(n), Ordering::Release);
        n
    }

    /// Consumer side: forget the oldest `samples`.
    fn skip(&self, samples: usize) {
        let tail = self.tail.load(Ordering::Relaxed);
        self.tail
            .store(tail.wrapping_add(samples.min(self.len()) & !1), Ordering::Release);
    }
}

// ----------------------------------------------------------------- Output

struct RenderState {
    ring: Ring,
    /// Samples that must be queued before playback starts (or restarts after running dry).
    prime: usize,
    /// Above this the oldest audio is dropped so latency cannot build up.
    max: usize,
    primed: AtomicBool,
    callbacks: AtomicU64,
    underruns: AtomicU64,
}

extern "C" fn render_proc(
    ctx: *mut c_void,
    _flags: *mut u32,
    _timestamp: *const c_void,
    _bus: u32,
    frames: u32,
    data: *mut AudioBufferList,
) -> OSStatus {
    // SAFETY: `ctx` is the RenderState kept alive by HalRender until the unit is disposed, and
    // `data` holds one interleaved stereo buffer because that is the format set on the unit.
    let (state, out) = unsafe {
        let state = &*(ctx as *const RenderState);
        let buffer = &mut (*data).buffers[0];
        if buffer.data.is_null() {
            return 0;
        }
        let samples = (frames as usize * 2).min(buffer.byte_size as usize / 4);
        (
            state,
            std::slice::from_raw_parts_mut(buffer.data as *mut f32, samples),
        )
    };
    state.callbacks.fetch_add(1, Ordering::Relaxed);

    let mut queued = state.ring.len();
    let limit = state.max.max(out.len() * 2);
    if queued > limit {
        state.ring.skip(queued - limit);
        queued = limit;
    }
    if !state.primed.load(Ordering::Relaxed) {
        if queued < state.prime.max(out.len()) {
            out.fill(0.0);
            return 0;
        }
        state.primed.store(true, Ordering::Relaxed);
    }
    let n = state.ring.pop(out);
    if n < out.len() {
        out[n..].fill(0.0);
        state.primed.store(false, Ordering::Relaxed);
        state.underruns.fetch_add(1, Ordering::Relaxed);
    }
    0
}

/// A running 48 kHz stereo output. CoreAudio converts to the device's own sample rate.
pub struct HalRender {
    unit: AudioUnit,
    state: Box<RenderState>,
    device: Option<u32>,
    health: Health,
}

// SAFETY: the unit is only touched through `&mut self` or in `Drop`.
unsafe impl Send for HalRender {}

impl HalRender {
    /// `device: None` follows the user's default output, including when they change it.
    pub fn open(device: Option<u32>, prime_frames: usize, max_frames: usize) -> Result<Self, String> {
        let state = Box::new(RenderState {
            ring: Ring::new(max_frames * 4),
            prime: prime_frames * 2,
            max: max_frames * 2,
            primed: AtomicBool::new(false),
            callbacks: AtomicU64::new(0),
            underruns: AtomicU64::new(0),
        });

        let unit = new_unit(if device.is_some() { b"ahal" } else { b"def " })?;
        // From here `Drop` disposes the unit on every error path.
        let render = Self {
            unit,
            state,
            device,
            health: Health::new(),
        };
        let format = float_format(SAMPLE_RATE, 2);
        let callback = RenderCallback {
            proc_: render_proc,
            ctx: &*render.state as *const RenderState as *mut c_void,
        };
        if let Some(id) = device {
            set(unit, "select", UNIT_PROP_CURRENT_DEVICE, UNIT_SCOPE_GLOBAL, 0, &id)?;
        }
        set(unit, "set the format of", UNIT_PROP_STREAM_FORMAT, UNIT_SCOPE_INPUT, 0, &format)?;
        set(unit, "connect", UNIT_PROP_RENDER_CALLBACK, UNIT_SCOPE_INPUT, 0, &callback)?;
        unsafe {
            check("initialize", AudioUnitInitialize(unit))?;
            check("start", AudioOutputUnitStart(unit))?;
        }
        Ok(render)
    }

    /// Queues interleaved stereo samples. Samples that do not fit are dropped.
    pub fn write(&self, samples: &[f32]) {
        self.state.ring.push(samples);
    }

    pub fn queued_frames(&self) -> usize {
        self.state.ring.len() / 2
    }

    #[cfg(test)]
    pub fn underruns(&self) -> u64 {
        self.state.underruns.load(Ordering::Relaxed)
    }

    /// False once the device is gone or CoreAudio stopped calling back.
    pub fn is_alive(&mut self) -> bool {
        let device = self.device;
        self.health
            .check(self.state.callbacks.load(Ordering::Relaxed), || {
                device.map_or(true, device_is_alive)
            })
    }
}

impl Drop for HalRender {
    fn drop(&mut self) {
        dispose_unit(self.unit);
    }
}

fn check(what: &str, status: OSStatus) -> Result<(), String> {
    if status == 0 {
        Ok(())
    } else {
        Err(format!("CoreAudio could not {what} the device (OSStatus {status})"))
    }
}

fn float_format(sample_rate: f64, channels: u32) -> StreamDescription {
    StreamDescription {
        sample_rate,
        format_id: fourcc(b"lpcm"),
        format_flags: 1 | 8, // float, packed
        bytes_per_packet: channels * 4,
        frames_per_packet: 1,
        bytes_per_frame: channels * 4,
        channels_per_frame: channels,
        bits_per_channel: 32,
        reserved: 0,
    }
}

fn new_unit(sub_kind: &[u8; 4]) -> Result<AudioUnit, String> {
    let desc = ComponentDescription {
        kind: fourcc(b"auou"),
        sub_kind: fourcc(sub_kind),
        manufacturer: fourcc(b"appl"),
        flags: 0,
        flags_mask: 0,
    };
    let mut unit: AudioUnit = ptr::null_mut();
    unsafe {
        let component = AudioComponentFindNext(ptr::null_mut(), &desc);
        if component.is_null() {
            return Err("CoreAudio device unit is not available".into());
        }
        check("open", AudioComponentInstanceNew(component, &mut unit))?;
    }
    Ok(unit)
}

/// Set when a device was lost, until macOS has finished removing it.
static DEVICE_LOST: AtomicBool = AtomicBool::new(false);

/// Closing a unit while macOS removes its device deadlocks inside CoreAudio, and the app's main
/// thread soon waits on the same lock. So wait until the device list has stopped changing.
fn wait_for_device_removal() {
    const POLL: Duration = Duration::from_millis(50);
    if !DEVICE_LOST.load(Ordering::Acquire) {
        return;
    }
    let started = Instant::now();
    let mut quiet = QuietList::new(started);
    while !quiet.settled(device_ids(), Instant::now()) && started.elapsed() < QuietList::GIVE_UP {
        std::thread::sleep(POLL);
    }
    DEVICE_LOST.store(false, Ordering::Release);
}

/// Tells when a list of devices has stayed the same for a while.
struct QuietList {
    ids: Vec<AudioObjectID>,
    since: Instant,
}

impl QuietList {
    const QUIET: Duration = Duration::from_millis(1500);
    const GIVE_UP: Duration = Duration::from_secs(8);

    fn new(now: Instant) -> Self {
        Self {
            ids: Vec::new(),
            since: now,
        }
    }

    /// An empty list means the audio service itself is restarting.
    fn settled(&mut self, ids: Vec<AudioObjectID>, now: Instant) -> bool {
        if ids != self.ids || ids.is_empty() {
            self.ids = ids;
            self.since = now;
        }
        now - self.since >= Self::QUIET
    }
}

/// Stop returns only after the last callback, so callback state may be freed afterwards.
fn dispose_unit(unit: AudioUnit) {
    wait_for_device_removal();
    unsafe {
        AudioOutputUnitStop(unit);
        AudioUnitUninitialize(unit);
        AudioComponentInstanceDispose(unit);
    }
}

fn set<T>(
    unit: AudioUnit,
    what: &str,
    prop: u32,
    scope: u32,
    element: u32,
    value: &T,
) -> Result<(), String> {
    check(what, unsafe {
        AudioUnitSetProperty(
            unit,
            prop,
            scope,
            element,
            value as *const T as *const c_void,
            std::mem::size_of::<T>() as u32,
        )
    })
}

// ----------------------------------------------------------------- Health

/// Turns "is the callback counter still moving" into a device-lost signal.
struct Health {
    last_count: u64,
    last_change: Instant,
    last_probe: Instant,
}

impl Health {
    /// Bluetooth devices can take a few seconds to deliver their first buffer.
    const START_GRACE: Duration = Duration::from_secs(4);
    const STALL: Duration = Duration::from_millis(1500);
    const PROBE_EVERY: Duration = Duration::from_millis(500);

    fn new() -> Self {
        let now = Instant::now();
        Self {
            last_count: 0,
            last_change: now,
            last_probe: now,
        }
    }

    fn check(&mut self, count: u64, probe: impl FnOnce() -> bool) -> bool {
        let alive = self.is_healthy(count, probe);
        if !alive {
            DEVICE_LOST.store(true, Ordering::Release);
        }
        alive
    }

    fn is_healthy(&mut self, count: u64, probe: impl FnOnce() -> bool) -> bool {
        let now = Instant::now();
        if count != self.last_count {
            self.last_count = count;
            self.last_change = now;
        }
        let allowed = if count == 0 {
            Self::START_GRACE
        } else {
            Self::STALL
        };
        if now - self.last_change > allowed {
            return false;
        }
        if now - self.last_probe >= Self::PROBE_EVERY {
            self.last_probe = now;
            return probe();
        }
        true
    }
}

// -------------------------------------------------------------- Microphone

/// Largest device buffer the input callback accepts, in frames.
const MIC_MAX_FRAMES: usize = 8192;
/// 340 ms of 96 kHz stereo: far more than a healthy reader ever leaves behind.
const MIC_RING_SAMPLES: usize = 65_536;

struct MicState {
    unit: AudioUnit,
    /// 1 or 2: what the unit hands over per frame.
    channels: usize,
    /// Stereo at the device's own sample rate.
    ring: Ring,
    /// Only touched by the input callback.
    scratch: UnsafeCell<Box<[f32]>>,
    buffers: AtomicU64,
}

extern "C" fn input_proc(
    ctx: *mut c_void,
    flags: *mut u32,
    timestamp: *const c_void,
    bus: u32,
    frames: u32,
    _data: *mut AudioBufferList,
) -> OSStatus {
    // SAFETY: `ctx` is the MicState kept alive by HalMic until the unit is disposed, and
    // CoreAudio never runs this callback concurrently with itself, so `scratch` is exclusive.
    unsafe {
        let state = &*(ctx as *const MicState);
        let frames = frames as usize;
        if frames > MIC_MAX_FRAMES {
            return 0;
        }
        let scratch = &mut **state.scratch.get();
        let mut list = AudioBufferList {
            count: 1,
            buffers: [AudioBuffer {
                channels: state.channels as u32,
                byte_size: (frames * state.channels * 4) as u32,
                data: scratch.as_mut_ptr() as *mut c_void,
            }],
        };
        let status = AudioUnitRender(state.unit, flags, timestamp, bus, frames as u32, &mut list);
        if status != 0 {
            return status;
        }
        if state.channels == 1 {
            for i in (0..frames).rev() {
                scratch[i * 2] = scratch[i];
                scratch[i * 2 + 1] = scratch[i];
            }
        }
        state.ring.push(&scratch[..frames * 2]);
        state.buffers.fetch_add(1, Ordering::Relaxed);
    }
    0
}

/// A live microphone delivering 48 kHz stereo.
pub struct HalMic {
    /// Swift side: resampler and the assertion that keeps App Nap away.
    handle: *mut c_void,
    state: Box<MicState>,
    device: u32,
    rate: f64,
    native: Vec<f32>,
    health: Health,
}

// SAFETY: the unit and the Swift handle are only touched through `&mut self` or in `Drop`.
unsafe impl Send for HalMic {}

impl HalMic {
    /// `blocked_uid` is the virtual cable: reading it back would feed KAGE its own output.
    pub fn open(device_uid: Option<&str>, blocked_uid: Option<&str>) -> Result<Self, String> {
        let requested = device_uid.and_then(|s| CString::new(s).ok());
        let blocked = blocked_uid.and_then(|s| CString::new(s).ok());
        let as_ptr = |s: &Option<CString>| s.as_ref().map_or(ptr::null(), |c| c.as_ptr());
        let mut device = 0u32;
        let mut err: *mut c_char = ptr::null_mut();
        let handle = unsafe {
            kage_mac_mic_open(as_ptr(&requested), as_ptr(&blocked), &mut device, &mut err)
        };
        if handle.is_null() {
            let msg = if err.is_null() {
                "Microphone could not be opened.".to_string()
            } else {
                unsafe {
                    let msg = CStr::from_ptr(err).to_string_lossy().into_owned();
                    kage_mac_free_cstring(err);
                    msg
                }
            };
            return Err(msg);
        }
        let unit = match new_unit(b"ahal") {
            Ok(unit) => unit,
            Err(e) => {
                unsafe { kage_mac_mic_close(handle) };
                return Err(e);
            }
        };
        let channels = channel_count(device, SCOPE_INPUT).clamp(1, 2);
        let rate = property(device, PROP_NOMINAL_RATE, 0.0f64)
            .filter(|r| *r >= 8_000.0)
            .unwrap_or(SAMPLE_RATE);
        // From here `Drop` releases the unit and the Swift handle on every error path.
        let mic = Self {
            handle,
            state: Box::new(MicState {
                unit,
                channels: channels as usize,
                ring: Ring::new(MIC_RING_SAMPLES),
                scratch: UnsafeCell::new(vec![0.0; MIC_MAX_FRAMES * 2].into_boxed_slice()),
                buffers: AtomicU64::new(0),
            }),
            device,
            rate,
            native: Vec::with_capacity(MIC_RING_SAMPLES),
            health: Health::new(),
        };
        let callback = RenderCallback {
            proc_: input_proc,
            ctx: &*mic.state as *const MicState as *mut c_void,
        };
        let format = float_format(rate, channels);
        // An output unit records when its input bus (1) is on and its output bus (0) is off.
        set(unit, "enable", UNIT_PROP_ENABLE_IO, UNIT_SCOPE_INPUT, 1, &1u32)?;
        set(unit, "enable", UNIT_PROP_ENABLE_IO, UNIT_SCOPE_OUTPUT, 0, &0u32)?;
        set(unit, "select", UNIT_PROP_CURRENT_DEVICE, UNIT_SCOPE_GLOBAL, 0, &device)?;
        set(unit, "set the format of", UNIT_PROP_STREAM_FORMAT, UNIT_SCOPE_OUTPUT, 1, &format)?;
        set(unit, "connect", UNIT_PROP_INPUT_CALLBACK, UNIT_SCOPE_GLOBAL, 0, &callback)?;
        unsafe {
            check("initialize", AudioUnitInitialize(unit))?;
            check("start", AudioOutputUnitStart(unit))?;
        }
        Ok(mic)
    }

    /// Appends everything captured since the last call. Returns false once the mic is lost.
    pub fn drain(&mut self, out: &mut Vec<f32>) -> bool {
        self.native.resize(self.state.ring.len(), 0.0);
        let n = self.state.ring.pop(&mut self.native);
        if self.rate == SAMPLE_RATE {
            out.extend_from_slice(&self.native[..n]);
        } else if n > 0 {
            let start = out.len();
            let room = (n as f64 * SAMPLE_RATE / self.rate) as usize + 4096;
            out.resize(start + room, 0.0);
            let written = unsafe {
                kage_mac_mic_resample(
                    self.handle,
                    self.rate,
                    self.native.as_ptr(),
                    n,
                    out[start..].as_mut_ptr(),
                    room,
                )
            };
            out.truncate(start + written);
        }
        let (device, rate) = (self.device, self.rate);
        // A Bluetooth headset changes its sample rate when a call starts: reopen at the new one.
        self.health
            .check(self.state.buffers.load(Ordering::Relaxed), || {
                device_is_alive(device)
                    && property(device, PROP_NOMINAL_RATE, rate).map_or(true, |r| r == rate)
            })
    }
}

impl Drop for HalMic {
    fn drop(&mut self) {
        dispose_unit(self.state.unit);
        unsafe { kage_mac_mic_close(self.handle) };
    }
}

/// Live audio loops wake every few milliseconds. High QoS alone still loses the CPU for up to
/// 100 ms on a busy Mac, so ask for real-time scheduling, like CoreAudio's own threads.
pub fn use_audio_thread_qos() {
    #[repr(C)]
    struct TimeConstraint {
        period: u32,
        computation: u32,
        constraint: u32,
        preemptible: i32,
    }
    const THREAD_TIME_CONSTRAINT_POLICY: u32 = 2;
    extern "C" {
        fn mach_timebase_info(info: *mut [u32; 2]) -> i32;
        fn thread_policy_set(thread: u32, flavor: u32, policy: *const TimeConstraint, count: u32) -> i32;
        fn pthread_mach_thread_np(thread: libc::pthread_t) -> u32;
    }
    unsafe {
        let _ = libc::pthread_set_qos_class_self_np(libc::qos_class_t::QOS_CLASS_USER_INTERACTIVE, 0);
        let mut base = [0u32; 2];
        if mach_timebase_info(&mut base) != 0 || base[0] == 0 {
            return;
        }
        let ticks = |us: u64| (us * 1000 * base[1] as u64 / base[0] as u64) as u32;
        let policy = TimeConstraint {
            period: ticks(5_000),
            computation: ticks(1_000),
            constraint: ticks(5_000),
            preemptible: 1,
        };
        let status = thread_policy_set(
            pthread_mach_thread_np(libc::pthread_self()),
            THREAD_TIME_CONSTRAINT_POLICY,
            &policy,
            4,
        );
        if status != 0 {
            log::warn!("[kage::audio] real-time scheduling refused ({status})");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ring_keeps_order_across_wraparound() {
        let ring = Ring::new(8);
        let mut next = 0.0f32;
        let mut expected = 0.0f32;
        for _ in 0..50 {
            let chunk: Vec<f32> = (0..6)
                .map(|_| {
                    next += 1.0;
                    next
                })
                .collect();
            assert_eq!(ring.push(&chunk), 6);
            let mut out = [0.0; 6];
            assert_eq!(ring.pop(&mut out), 6);
            for v in out {
                expected += 1.0;
                assert_eq!(v, expected);
            }
        }
    }

    #[test]
    fn device_list_settles_only_after_it_stops_changing() {
        let t0 = Instant::now();
        let at = |ms| t0 + Duration::from_millis(ms);
        let mut quiet = QuietList::new(t0);
        assert!(!quiet.settled(vec![1, 2], at(0)));
        assert!(!quiet.settled(vec![1, 2], at(1400)));
        assert!(!quiet.settled(vec![], at(1450)), "the audio service went away");
        assert!(!quiet.settled(vec![], at(4000)));
        assert!(!quiet.settled(vec![3, 4], at(4100)));
        assert!(quiet.settled(vec![3, 4], at(5600)));
    }

    #[test]
    fn ring_refuses_overflow_and_skips_oldest() {
        let ring = Ring::new(8);
        assert_eq!(ring.push(&[1.0; 20]), 8);
        assert_eq!(ring.push(&[1.0; 2]), 0);
        ring.skip(6);
        assert_eq!(ring.len(), 2);
    }
}
