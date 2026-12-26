//! PulseAudio's asynchronous client also speaks to PipeWire-Pulse. The default *sink* names
//! a monitor. Never open a default input, and keep recording corked until its identity matches.
use super::{MAX_PACKET_BYTES, Monitor, Playback};
use crate::inputs::{AudioFrame, AudioSharedState, DEFAULT_SAMPLE_RATE, FFT_SIZE};
use anyhow::{Context, Result, ensure};
use libloading::Library;
use std::ffi::{CStr, CString, c_char, c_int, c_void};
use std::ptr::{null, null_mut};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

type Handle = *mut c_void;
type Name = *const c_char;
type ServerCallback = unsafe extern "C" fn(Handle, *const ServerInfo, Handle);
type SinkCallback = unsafe extern "C" fn(Handle, *const SinkInfo, c_int, Handle);
type StreamCallback = unsafe extern "C" fn(Handle, c_int, Handle);

const PA_CONTEXT_NOAUTOSPAWN: u32 = 1;
const PA_CONTEXT_READY: c_int = 4;
const PA_STREAM_READY: c_int = 2;
const PA_STREAM_START_CORKED: u32 = 0x0001;
const PA_STREAM_DONT_MOVE: u32 = 0x0200;
const PA_STREAM_ADJUST_LATENCY: u32 = 0x2000;
const PA_SAMPLE_FLOAT32LE: c_int = 5;
const PA_OPERATION_RUNNING: c_int = 0;
const PA_OPERATION_DONE: c_int = 1;

#[repr(C)]
struct SampleSpec {
    format: c_int,
    rate: u32,
    channels: u8,
}

#[repr(C)]
struct BufferAttr {
    maxlength: u32,
    tlength: u32,
    prebuf: u32,
    minreq: u32,
    fragsize: u32,
}

// Stable public prefixes from pulse/introspect.h. The client owns these structs. Read named
// fields during the callback only. pa_channel_map and pa_cvolume each have PA_CHANNELS_MAX=32.
#[repr(C)]
struct ServerInfo {
    user_name: Name,
    host_name: Name,
    server_version: Name,
    server_name: Name,
    sample_spec: SampleSpec,
    default_sink_name: Name,
}

#[repr(C)]
struct ChannelMap {
    channels: u8,
    map: [c_int; 32],
}

#[repr(C)]
struct Volume {
    channels: u8,
    values: [u32; 32],
}

#[repr(C)]
struct SinkInfo {
    name: Name,
    index: u32,
    description: Name,
    sample_spec: SampleSpec,
    channel_map: ChannelMap,
    owner_module: u32,
    volume: Volume,
    mute: c_int,
    monitor_source: u32,
    monitor_source_name: Name,
}

// Keep the library loaded until every copied function pointer and Pulse object is gone.
// Symbols and signatures follow the public libpulse.so.0 ABI. All calls and callbacks run on
// the same worker via a nonblocking pa_mainloop_iterate, including startup and hotplug queries.
macro_rules! pulse_api {
    ($($name:ident($($arg:ty),*) -> $result:ty;)*) => {
        struct Api {
            $($name: unsafe extern "C" fn($($arg),*) -> $result,)*
            _library: Library,
        }

        impl Api {
            fn load() -> Result<Self> {
                // SAFETY: Each symbol uses the matching C declaration listed below.
                unsafe {
                    let library = Library::new("libpulse.so.0").context("PulseAudio client unavailable")?;
                    Ok(Self {
                        $($name: *library.get(concat!(stringify!($name), "\0").as_bytes())?,)*
                        _library: library,
                    })
                }
            }
        }
    };
}

pulse_api! {
    pa_mainloop_new() -> Handle;
    pa_mainloop_get_api(Handle) -> Handle;
    pa_mainloop_iterate(Handle, c_int, *mut c_int) -> c_int;
    pa_mainloop_free(Handle) -> ();
    pa_context_new(Handle, Name) -> Handle;
    pa_context_connect(Handle, Name, u32, Handle) -> c_int;
    pa_context_get_state(Handle) -> c_int;
    pa_context_get_server_info(Handle, ServerCallback, Handle) -> Handle;
    pa_context_get_sink_info_by_name(Handle, Name, SinkCallback, Handle) -> Handle;
    pa_context_disconnect(Handle) -> ();
    pa_context_unref(Handle) -> ();
    pa_operation_get_state(Handle) -> c_int;
    pa_operation_cancel(Handle) -> ();
    pa_operation_unref(Handle) -> ();
    pa_stream_new(Handle, Name, *const SampleSpec, *const ChannelMap) -> Handle;
    pa_stream_connect_record(Handle, Name, *const BufferAttr, u32) -> c_int;
    pa_stream_get_state(Handle) -> c_int;
    pa_stream_get_device_index(Handle) -> u32;
    pa_stream_get_device_name(Handle) -> Name;
    pa_stream_cork(Handle, c_int, StreamCallback, Handle) -> Handle;
    pa_stream_peek(Handle, *mut *const c_void, *mut usize) -> c_int;
    pa_stream_drop(Handle) -> c_int;
    pa_stream_disconnect(Handle) -> c_int;
    pa_stream_unref(Handle) -> ();
}

// SAFETY: Session::operation runs or cancels the callback before its output slot leaves scope.
// The mainloop dispatches synchronously and never accesses a slot from another thread.
unsafe extern "C" fn read_server(_: Handle, info: *const ServerInfo, slot: Handle) {
    if let Some(info) = unsafe { info.as_ref() }
        && !info.default_sink_name.is_null()
    {
        let name = unsafe { CStr::from_ptr(info.default_sink_name) };
        if !name.is_empty() {
            unsafe { *slot.cast::<Option<CString>>() = Some(name.into()) };
        }
    }
}

unsafe extern "C" fn read_sink(_: Handle, info: *const SinkInfo, end: c_int, slot: Handle) {
    if end == 0
        && let Some(info) = unsafe { info.as_ref() }
        && !info.monitor_source_name.is_null()
    {
        let name = unsafe { CStr::from_ptr(info.monitor_source_name) };
        unsafe { *slot.cast::<Option<Monitor>>() = Monitor::from_sink(info.monitor_source, name) };
    }
}

unsafe extern "C" fn resumed(_: Handle, success: c_int, slot: Handle) {
    unsafe { *slot.cast::<bool>() = success != 0 };
}

struct Session<'a> {
    api: &'a Api,
    stop: &'a AtomicBool,
    mainloop: Handle,
    context: Handle,
    stream: Handle,
}

impl Drop for Session<'_> {
    fn drop(&mut self) {
        // SAFETY: All non-null handles have a single owned reference, including on early errors.
        unsafe {
            if !self.stream.is_null() {
                (self.api.pa_stream_disconnect)(self.stream);
                (self.api.pa_stream_unref)(self.stream);
            }
            if !self.context.is_null() {
                (self.api.pa_context_disconnect)(self.context);
                (self.api.pa_context_unref)(self.context);
            }
            if !self.mainloop.is_null() {
                (self.api.pa_mainloop_free)(self.mainloop);
            }
        }
    }
}

impl<'a> Session<'a> {
    fn connect(api: &'a Api, stop: &'a AtomicBool) -> Result<Self> {
        let mut session = Self {
            api,
            stop,
            mainloop: unsafe { (api.pa_mainloop_new)() },
            context: null_mut(),
            stream: null_mut(),
        };
        // SAFETY: Validate each parent handle before constructing the next Pulse object.
        unsafe {
            ensure!(
                !session.mainloop.is_null(),
                "Could not initialize PulseAudio"
            );
            let mainloop_api = (api.pa_mainloop_get_api)(session.mainloop);
            ensure!(!mainloop_api.is_null(), "Missing PulseAudio event loop");
            session.context = (api.pa_context_new)(mainloop_api, c"Airglow".as_ptr());
            ensure!(!session.context.is_null(), "Could not initialize playback");
            ensure!(
                (api.pa_context_connect)(
                    session.context,
                    null(),
                    PA_CONTEXT_NOAUTOSPAWN,
                    null_mut()
                ) >= 0,
                "No PulseAudio or PipeWire-Pulse server"
            );
        }
        session
            .wait(|| unsafe { (api.pa_context_get_state)(session.context) == PA_CONTEXT_READY })?;
        Ok(session)
    }

    fn pump(&self) -> Result<()> {
        ensure!(
            !self.stop.load(Ordering::Acquire),
            "Playback capture stopped"
        );
        // SAFETY: The worker owns these objects and dispatches callbacks only here.
        unsafe {
            let mut status = 0;
            ensure!(
                (self.api.pa_mainloop_iterate)(self.mainloop, 0, &mut status) >= 0
                    && (self.api.pa_context_get_state)(self.context) <= PA_CONTEXT_READY,
                "No PulseAudio or PipeWire-Pulse connection"
            );
            ensure!(
                self.stream.is_null()
                    || (self.api.pa_stream_get_state)(self.stream) <= PA_STREAM_READY,
                "Playback monitor disconnected"
            );
        }
        Ok(())
    }

    fn wait(&self, ready: impl Fn() -> bool) -> Result<()> {
        let deadline = Instant::now() + Duration::from_secs(2);
        loop {
            self.pump()?;
            if ready() {
                return Ok(());
            }
            ensure!(Instant::now() < deadline, "Playback monitor timed out");
            thread::sleep(Duration::from_millis(3));
        }
    }

    fn operation(&self, operation: Handle) -> Result<()> {
        ensure!(!operation.is_null(), "Could not query the playback monitor");
        // SAFETY: Each operation owns one reference. On timeout, failure, or stop, cancel before
        // releasing it so no callback can outlive the stack variable supplied by the caller.
        unsafe {
            let state = || (self.api.pa_operation_get_state)(operation);
            let waited = self.wait(|| state() != PA_OPERATION_RUNNING);
            let done = state() == PA_OPERATION_DONE;
            if !done {
                (self.api.pa_operation_cancel)(operation);
            }
            (self.api.pa_operation_unref)(operation);
            waited?;
            ensure!(done, "Playback monitor request was cancelled");
        }
        Ok(())
    }

    fn monitor(&self) -> Result<Monitor> {
        let mut sink: Option<CString> = None;
        let mut monitor: Option<Monitor> = None;
        // SAFETY: operation waits for completion or cancels. Each slot is live and exclusively
        // used by its callback until then. Null and empty sink names never reach connect_record.
        unsafe {
            self.operation((self.api.pa_context_get_server_info)(
                self.context,
                read_server,
                (&raw mut sink).cast(),
            ))?;
            let sink = sink.context("No default playback device")?;
            self.operation((self.api.pa_context_get_sink_info_by_name)(
                self.context,
                sink.as_ptr(),
                read_sink,
                (&raw mut monitor).cast(),
            ))?;
        }
        monitor.context("The playback device has no monitor")
    }

    fn verify(&self, monitor: &Monitor) -> Result<()> {
        // SAFETY: Called only on a ready stream. Pulse owns this name until the next dispatch.
        unsafe {
            let name = (self.api.pa_stream_get_device_name)(self.stream);
            let index = (self.api.pa_stream_get_device_index)(self.stream);
            ensure!(
                !name.is_null() && monitor.matches(index, CStr::from_ptr(name)),
                "The playback monitor changed"
            );
        }
        Ok(())
    }

    fn start(&mut self, monitor: &Monitor) -> Result<()> {
        let spec = SampleSpec {
            format: PA_SAMPLE_FLOAT32LE,
            rate: DEFAULT_SAMPLE_RATE,
            channels: 1,
        };
        let attrs = BufferAttr {
            maxlength: MAX_PACKET_BYTES as u32,
            tlength: u32::MAX,
            prebuf: u32::MAX,
            minreq: u32::MAX,
            fragsize: (FFT_SIZE * size_of::<f32>()) as u32,
        };
        let flags = PA_STREAM_START_CORKED | PA_STREAM_DONT_MOVE | PA_STREAM_ADJUST_LATENCY;
        // SAFETY: libpulse copies the spec and attributes when called. A recording stream is
        // always pinned to the monitor's explicit name and cannot start until verified.
        unsafe {
            self.stream =
                (self.api.pa_stream_new)(self.context, c"Airglow playback".as_ptr(), &spec, null());
            ensure!(!self.stream.is_null(), "Could not create playback monitor");
            ensure!(
                (self.api.pa_stream_connect_record)(
                    self.stream,
                    monitor.name.as_ptr(),
                    &attrs,
                    flags
                ) >= 0,
                "Cannot open the playback monitor"
            );
            self.wait(|| (self.api.pa_stream_get_state)(self.stream) == PA_STREAM_READY)?;
            self.verify(monitor)?;
            let mut success = false;
            self.operation((self.api.pa_stream_cork)(
                self.stream,
                0,
                resumed,
                (&raw mut success).cast(),
            ))?;
            ensure!(success, "Cannot start the playback monitor");
        }
        self.verify(monitor)
    }

    fn read(
        &self,
        monitor: &Monitor,
        playback: &mut Playback,
        started: Instant,
    ) -> Result<Option<AudioFrame>> {
        self.pump()?;
        self.verify(monitor)?;
        let mut newest: Option<AudioFrame> = None;
        // Cap work per iteration. No mainloop dispatch occurs between verification and peek.
        for _ in 0..4 {
            let mut data = null();
            let mut length = 0usize;
            // SAFETY: The buffer is borrowed only from a successful peek until its matching drop.
            // A nonempty hole has no memory, but must also be dropped to advance the read cursor.
            unsafe {
                ensure!(
                    (self.api.pa_stream_peek)(self.stream, &mut data, &mut length) >= 0,
                    "Playback monitor read failed"
                );
                if length == 0 {
                    break;
                }
                ensure!(
                    length <= MAX_PACKET_BYTES,
                    "Oversized playback monitor packet"
                );
                if data.is_null() {
                    playback.count = 0;
                } else {
                    let bytes = std::slice::from_raw_parts(data.cast::<u8>(), length);
                    if let Some(mut frame) = playback
                        .push(bytes, started.elapsed().as_secs_f32())
                        .map_err(anyhow::Error::msg)?
                    {
                        frame.beat |= newest.is_some_and(|earlier| earlier.beat);
                        newest = Some(frame);
                    }
                }
                ensure!(
                    (self.api.pa_stream_drop)(self.stream) >= 0,
                    "Playback monitor disconnected"
                );
            }
        }
        Ok(newest)
    }
}

pub(in crate::inputs) fn run_audio_worker(
    stop: Arc<AtomicBool>,
    generation: u64,
    worker_gen: Arc<AtomicU64>,
    shared: Arc<Mutex<AudioSharedState>>,
    started: Instant,
) {
    let running =
        || !stop.load(Ordering::Acquire) && worker_gen.load(Ordering::Acquire) == generation;
    let publish = |update: &dyn Fn(&mut AudioSharedState)| {
        if let Ok(mut state) = shared.lock()
            && running()
        {
            update(&mut state);
        }
    };
    let stream = || -> Result<()> {
        let api = Api::load()?;
        let mut session = Session::connect(&api, &stop)?;
        let monitor = session.monitor()?;
        session.start(&monitor)?;
        publish(&|state| {
            state.capturing = true;
            state.error = None;
        });
        let mut playback = Playback::new();
        let mut checked = Instant::now();
        while running() {
            if checked.elapsed() >= Duration::from_secs(2) {
                ensure!(session.monitor()? == monitor, "The default output changed");
                checked = Instant::now();
            }
            if let Some(frame) = session.read(&monitor, &mut playback, started)? {
                publish(&|state| {
                    state.frame = frame;
                    state.last_packet = Some(Instant::now());
                });
            }
            thread::sleep(Duration::from_millis(8));
        }
        Ok(())
    };
    while running() {
        if let Err(error) = stream() {
            publish(&|state| {
                *state = AudioSharedState {
                    error: Some(format!("Playback unavailable. {error}")),
                    ..Default::default()
                };
            });
            let retry = Instant::now() + Duration::from_secs(2);
            while running() && Instant::now() < retry {
                thread::sleep(Duration::from_millis(15));
            }
        }
    }
}

#[cfg(test)]
#[test]
#[ignore = "requires a dedicated PulseAudio server with a virtual sink and test tone"]
fn isolated_playback_monitor() {
    let expected = std::env::var("AIRGLOW_TEST_PULSE_MONITOR").expect("set the synthetic monitor");
    assert!(std::env::var("PULSE_SERVER").is_ok_and(|s| s.starts_with("unix:/")));
    let stop = AtomicBool::new(false);
    let api = Api::load().unwrap();
    let mut session = Session::connect(&api, &stop).unwrap();
    let monitor = session.monitor().unwrap();
    assert_eq!(monitor.name.to_bytes(), expected.as_bytes());
    session.start(&monitor).unwrap();
    let mut playback = Playback::new();
    let start = Instant::now();
    loop {
        if let Some(frame) = session.read(&monitor, &mut playback, start).unwrap()
            && frame.level > 0.001
        {
            break;
        }
        assert!(
            start.elapsed() < Duration::from_secs(4),
            "No tone on the virtual sink"
        );
        thread::sleep(Duration::from_millis(8));
    }
    stop.store(true, Ordering::Release);
    assert!(session.read(&monitor, &mut playback, start).is_err());
}
