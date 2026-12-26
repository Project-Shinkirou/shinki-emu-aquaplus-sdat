use crate::graphics::{H, W};
use crate::runtime::Game;
use shinki_emu_abi as abi;
use shinki_emu_sdk::{
    host_audio::HostAudioSink,
    native::{lease_cpu, pump::CommandPump, NativeFailure as Failure, ServiceContext},
    runtime::{AudioSink, PcmFormat, PcmFormatSpec},
};
use std::{
    cell::RefCell,
    ffi::c_void,
    io,
    panic::{catch_unwind, AssertUnwindSafe},
    path::Path,
    ptr,
    sync::{
        atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering},
        mpsc::{sync_channel, Receiver, SyncSender, TrySendError},
        Arc, Mutex,
    },
    thread::{self, JoinHandle},
    time::Duration,
};

const SIZE: abi::Extent = abi::Extent {
    width: W as u32,
    height: H as u32,
};
const SURFACE: abi::SurfaceInfo = abi::SurfaceInfo {
    kind: abi::SURFACE_CPU,
    pixel_format: abi::PIXEL_RGBA8,
    color: abi::COLOR_SRGB,
    alpha: abi::ALPHA_OPAQUE,
    rows: abi::ROWS_TOP_DOWN,
    logical: SIZE,
    raster: SIZE,
    stride: W as u64 * 4,
};
const FORMAT: abi::Bytes = abi::Bytes::from_static(b"aquaplus-sdat");
const NAME: abi::Bytes = abi::Bytes::from_static(b"shinki-emu-aquaplus-sdat");
const VERSION: &str = match option_env!("SHINKI_EMU_PRODUCT_VERSION") {
    Some(version) => version,
    None => env!("CARGO_PKG_VERSION"),
};
type Result<T, E = Failure> = std::result::Result<T, E>;

static API: abi::CoreApi = abi::CoreApi {
    header: abi::Header::of::<abi::CoreApi>(),
    layout: abi::CORE_LAYOUT,
    describe: Some(describe),
    open: Some(open),
    input: Some(input),
    state: Some(state),
    cancel: Some(cancel),
    close: Some(close),
    extension: Some(extension),
};

/// # Safety
/// The host provides writable storage for the returned table pointer.
#[no_mangle]
pub unsafe extern "C" fn shinki_emu_query(
    version: u32,
    output: *mut *const abi::CoreApi,
) -> abi::Status {
    if output.is_null() || !output.is_aligned() {
        return abi::INVALID_ARGUMENT;
    }
    if version != abi::ABI_VERSION {
        unsafe { output.write(ptr::null()) };
        return abi::UNSUPPORTED;
    }
    unsafe { output.write(&API) };
    abi::OK
}

fn invalid(status: abi::Status) -> Failure {
    Failure::new(status, "SDAT_REQUEST", "Invalid core request")
}

fn io_failure(error: io::Error) -> Failure {
    Failure::new(abi::CORE_ERROR, "SDAT_GAME", error.to_string())
}

fn panicked() -> Failure {
    Failure::new(
        abi::PANICKED,
        "SDAT_PANIC",
        "shinki-emu-aquaplus-sdat panicked",
    )
}

fn cancelled() -> Failure {
    Failure::new(abi::CANCELLED, "SDAT_CANCELLED", "Session cancelled")
}

fn boundary(error: *mut abi::Error, run: impl FnOnce() -> Result<()>) -> abi::Status {
    let (status, diagnostic) = match catch_unwind(AssertUnwindSafe(run)) {
        Ok(Ok(())) => (abi::OK, abi::Error::default()),
        Ok(Err(e)) if e.status == abi::NO_MATCH => (abi::NO_MATCH, abi::Error::default()),
        Ok(Err(e)) => (e.status, e.diagnostic()),
        Err(_) => (abi::PANICKED, panicked().diagnostic()),
    };
    if !error.is_null() {
        unsafe { error.write(diagnostic) };
    }
    status
}

unsafe extern "C" fn initialize(
    sink: *const abi::Diagnostics,
    error: *mut abi::Error,
) -> abi::Status {
    boundary(error, || {
        let sink = unsafe { sink.as_ref() }.ok_or_else(|| invalid(abi::INVALID_ARGUMENT))?;
        if !sink.header.accepts::<abi::Diagnostics>() || sink.emit.is_none() || sink.flush.is_none()
        {
            return Err(invalid(abi::INVALID_ARGUMENT));
        }
        Ok(())
    })
}

unsafe extern "C" fn describe(out: *mut abi::Descriptor, error: *mut abi::Error) -> abi::Status {
    boundary(error, || {
        if out.is_null() {
            return Err(invalid(abi::INVALID_ARGUMENT));
        }
        unsafe {
            out.write(abi::Descriptor {
                header: abi::Header::of::<abi::Descriptor>(),
                family_id: FORMAT,
                plugin_id: abi::Bytes::from_static(b"shinki.emu.aquaplus-sdat"),
                version: abi::Bytes::from_static(VERSION.as_bytes()),
                behavior: Some(abi::behaviors!(abi::CAP_CPU_SURFACE => 1)),
                formats: &FORMAT,
                format_count: 1,
                configuration: ptr::null(),
                configuration_count: 0,
                display_name: NAME,
                family_name: FORMAT,
                render: abi::RenderExtentSupport::default(),
            });
        }
        Ok(())
    })
}

unsafe fn game_path<'a>(bytes: abi::Bytes) -> Result<&'a Path> {
    let path = unsafe { bytes.text(32_768) }.map_err(invalid)?;
    if path.is_empty() {
        return Err(invalid(abi::INVALID_ARGUMENT));
    }
    Ok(Path::new(path))
}

thread_local! {
    static GAME_ID: RefCell<String> = const { RefCell::new(String::new()) };
}

unsafe extern "C" fn probe(
    path: abi::Bytes,
    out: *mut abi::ProbeResult,
    error: *mut abi::Error,
) -> abi::Status {
    boundary(error, || {
        if out.is_null() {
            return Err(invalid(abi::INVALID_ARGUMENT));
        }
        let id = Game::game_id(unsafe { game_path(path) }?).map_err(|e| match e.kind() {
            io::ErrorKind::NotFound
            | io::ErrorKind::NotADirectory
            | io::ErrorKind::InvalidData
            | io::ErrorKind::UnexpectedEof => invalid(abi::NO_MATCH),
            _ => io_failure(e),
        })?;
        // The caller copies this span before reentering the module.
        let game_id = GAME_ID.with(|slot| {
            let mut value = slot.borrow_mut();
            *value = id;
            abi::Bytes::new(value.as_bytes())
        });
        unsafe {
            out.write(abi::ProbeResult {
                game_id,
                format: FORMAT,
                confidence_permyriad: 10_000,
                reserved: 0,
            });
        }
        Ok(())
    })
}

struct InputBatch {
    events: Vec<abi::InputEvent>,
    keys: Vec<u8>,
}

// All key pointers in events point into this batch's immutable heap buffer or are empty.
unsafe impl Send for InputBatch {}

impl InputBatch {
    unsafe fn copy(source: &[abi::InputEvent], epoch: u64) -> Result<Self> {
        let mut batch = Self {
            events: source.to_vec(),
            keys: Vec::new(),
        };
        for event in &batch.events {
            if !event.key_flags_valid() {
                return Err(invalid(abi::INVALID_ARGUMENT));
            }
            match event.kind {
                abi::INPUT_POINTER_MOVE | abi::INPUT_POINTER_BUTTON => {
                    if event.displayed.session_epoch != epoch
                        || event.displayed.output_epoch != 1
                        || event.displayed.generation == 0
                    {
                        return Err(invalid(abi::STALE_CONTEXT));
                    }
                    if !event.x.is_finite() || !event.y.is_finite() {
                        return Err(invalid(abi::INVALID_ARGUMENT));
                    }
                }
                abi::INPUT_WINDOW if !event.window.flags_valid() => {
                    return Err(invalid(abi::INVALID_ARGUMENT));
                }
                abi::INPUT_KEY
                | abi::INPUT_WINDOW
                | abi::INPUT_WHEEL
                | abi::INPUT_POINTER_CANCEL => {}
                _ => return Err(invalid(abi::UNSUPPORTED)),
            }
            let physical = unsafe { event.physical_key.text(128) }.map_err(invalid)?;
            let logical = unsafe {
                event
                    .logical_key
                    .text(shinki_emu_sdk::runtime::MAX_TEXT_BYTES)
            }
            .map_err(invalid)?;
            batch.keys.extend_from_slice(physical.as_bytes());
            batch.keys.extend_from_slice(logical.as_bytes());
        }
        // Rebase only once the backing allocation has reached its final size.
        let mut bytes = batch.keys.as_slice();
        for event in &mut batch.events {
            for key in [&mut event.physical_key, &mut event.logical_key] {
                let (span, rest) = bytes.split_at(key.len);
                *key = if span.is_empty() {
                    abi::Bytes::EMPTY
                } else {
                    abi::Bytes::new(span)
                };
                bytes = rest;
            }
        }
        Ok(batch)
    }
}

enum Command {
    Input(InputBatch),
    Pause(bool),
}

struct Published {
    pixels: Arc<Vec<u8>>,
    generation: u64,
    timestamp_ns: u64,
    state: u32,
    failure: Option<Failure>,
}

struct Shared {
    services: ServiceContext,
    sink: HostAudioSink,
    published: Mutex<Published>,
    leases: Arc<AtomicUsize>,
}

impl Shared {
    fn check(&self) -> Result<()> {
        if self.services.is_cancelled() {
            return Err(cancelled());
        }
        Ok(())
    }

    fn run(&self, mut game: Game, rx: Receiver<Command>) -> Result<()> {
        let mut pump = CommandPump::new(rx, Duration::from_millis(10));
        let mut paused = false;
        let mut elapsed_ns = 0u64;
        let mut generation = game.generation();
        const QUEUE_FRAMES: u64 = 1920;
        let mut pcm = Vec::with_capacity(QUEUE_FRAMES as usize * 2);
        while let Some(tick) = pump.next_tick(|| self.services.is_cancelled()) {
            let input = match &tick.command {
                Some(Command::Pause(value)) => {
                    if paused != *value {
                        paused = *value;
                        if paused {
                            self.sink.flush()?;
                        }
                        self.published.lock().unwrap().state = if paused {
                            abi::SESSION_PAUSED
                        } else {
                            abi::SESSION_RUNNING
                        };
                        pump.reset_clock();
                    }
                    continue;
                }
                _ if paused => continue,
                Some(Command::Input(batch)) => batch.events.as_slice(),
                None => &[],
            };
            game.tick(Duration::from_nanos(tick.elapsed_ns), input)
                .map_err(io_failure)?;
            if game.finished() {
                self.published.lock().unwrap().state = abi::SESSION_FINISHED;
                return Ok(());
            }
            elapsed_ns += tick.elapsed_ns;
            if generation != game.generation() {
                generation = game.generation();
                let mut frame = self.published.lock().unwrap();
                if let Some(buffer) = Arc::get_mut(&mut frame.pixels) {
                    buffer.copy_from_slice(game.pixels());
                } else {
                    frame.pixels = Arc::new(game.pixels().to_vec());
                }
                frame.generation = generation;
                frame.timestamp_ns = elapsed_ns;
            }
            // Refill from the device clock. Replaying elapsed wall time after
            // a slow asset load adds an unbounded debt of blocking writes.
            let progress = self.sink.progress()?;
            let queued = progress
                .accepted_frames
                .saturating_sub(progress.played_frames);
            let frames = QUEUE_FRAMES.saturating_sub(queued);
            if frames >= 480 {
                pcm.resize(frames as usize * 2, 0.0);
                game.audio(&mut pcm);
                let Some(recycled) = self.sink.write(pcm)? else {
                    return Ok(());
                };
                pcm = recycled;
            }
        }
        Ok(())
    }
}

struct Session {
    shared: Arc<Shared>,
    tx: SyncSender<Command>,
    worker: JoinHandle<()>,
}

impl Session {
    fn start(shared: Arc<Shared>, game: Game) -> Result<Self> {
        let (tx, rx) = sync_channel(32);
        let owner = shared.clone();
        let worker = thread::Builder::new()
            .name("sdat".into())
            .spawn(move || {
                let result = catch_unwind(AssertUnwindSafe(|| owner.run(game, rx)))
                    .unwrap_or_else(|_| Err(panicked()));
                let mut frame = owner.published.lock().unwrap_or_else(|e| e.into_inner());
                match result {
                    Err(e) if !owner.services.cancelled.load(Ordering::Acquire) => {
                        frame.state = abi::SESSION_FAILED;
                        frame.failure = Some(e);
                    }
                    _ => frame.state = abi::SESSION_FINISHED,
                }
            })
            .map_err(io_failure)?;
        let session = Self { shared, tx, worker };
        if let Err(e) = session.shared.check() {
            session.stop()?;
            return Err(e);
        }
        Ok(session)
    }

    fn enqueue(&self, command: Command) -> Result<()> {
        self.shared.check()?;
        self.tx.try_send(command).map_err(|e| match e {
            TrySendError::Full(_) => Failure::new(abi::CAPACITY, "SDAT_INPUT", "Input queue full"),
            TrySendError::Disconnected(_) => self
                .shared
                .published
                .lock()
                .unwrap()
                .failure
                .clone()
                .unwrap_or_else(cancelled),
        })
    }

    fn cancel(&self) {
        self.shared.services.cancel();
        let _ = self.shared.sink.cancel();
    }

    fn stop(self) -> Result<()> {
        self.cancel();
        drop(self.tx);
        self.worker.join().map_err(|_| panicked())
    }
}

unsafe extern "C" fn open(
    request: *const abi::OpenRequest,
    out: *mut abi::OpenResult,
    error: *mut abi::Error,
) -> abi::Status {
    boundary(error, || {
        if out.is_null() {
            return Err(invalid(abi::INVALID_ARGUMENT));
        }
        unsafe { ptr::addr_of_mut!((*out).session).write(ptr::null_mut()) };
        let req = unsafe { request.as_ref() }.ok_or_else(|| invalid(abi::INVALID_ARGUMENT))?;
        if !req.header.accepts::<abi::OpenRequest>()
            || !req.host.header.accepts::<abi::HostServices>()
            || req.host.cancellation.is_cancelled.is_none()
            || req.session_epoch == 0
            || !req.window.flags_valid()
            || req.configuration_count != 0
            || req.render_extent != abi::Extent::default()
        {
            return Err(invalid(abi::INVALID_ARGUMENT));
        }
        let services = ServiceContext {
            session: req.session_epoch,
            epoch: AtomicU64::new(1),
            cancelled: AtomicBool::new(false),
            waiting: AtomicBool::new(false),
            text: None,
            window: None,
            host_cancel: Some(req.host.cancellation),
        };
        if services.is_cancelled() {
            return Err(cancelled());
        }
        let sink = unsafe { HostAudioSink::from_request(request) }
            .map_err(invalid)?
            .ok_or_else(|| {
                Failure::new(abi::UNSUPPORTED, "SDAT_AUDIO", "Host audio output required")
            })?;
        sink.configure(PcmFormatSpec {
            sample_rate: 48_000,
            channels: 2,
            format: PcmFormat::F32,
        })?;
        let dirs = unsafe { req.service::<abi::HostDirectoriesV1>(abi::DIRECTORIES_SERVICE, 1) }
            .map_err(invalid)?;
        let data = if let Some(dirs) = dirs {
            let path = unsafe { (*dirs).data_directory.text(abi::MAX_HOST_DIRECTORY_BYTES) }
                .map_err(invalid)?;
            if path.is_empty() {
                None
            } else if Path::new(path).is_absolute() {
                Some(Path::new(path))
            } else {
                return Err(invalid(abi::INVALID_ARGUMENT));
            }
        } else {
            None
        };
        let game = Game::open(unsafe { game_path(req.game_path) }?, data).map_err(io_failure)?;
        if services.is_cancelled() {
            return Err(cancelled());
        }
        let shared = Arc::new(Shared {
            services,
            sink,
            published: Mutex::new(Published {
                pixels: Arc::new(game.pixels().to_vec()),
                generation: game.generation(),
                timestamp_ns: 0,
                state: abi::SESSION_RUNNING,
                failure: None,
            }),
            leases: Arc::new(AtomicUsize::new(0)),
        });
        let session = Session::start(shared, game)?;
        unsafe {
            out.write(abi::OpenResult {
                session: Box::into_raw(Box::new(session)).cast(),
                context_epoch: 1,
                output_epoch: 1,
                surface: SURFACE,
            });
        }
        Ok(())
    })
}

unsafe fn session<'a>(handle: abi::Session) -> Result<&'a Session> {
    unsafe { handle.cast::<Session>().as_ref() }.ok_or_else(|| invalid(abi::INVALID_ARGUMENT))
}

unsafe extern "C" fn input(
    handle: abi::Session,
    events: *const abi::InputEvent,
    count: usize,
    error: *mut abi::Error,
) -> abi::Status {
    boundary(error, || {
        let session = unsafe { session(handle) }?;
        let source = unsafe { abi::borrowed_array(events, count, 256) }.map_err(invalid)?;
        if source.iter().all(|e| match e.kind {
            abi::INPUT_KEY => e.pressed == 0 || e.repeat != 0,
            abi::INPUT_POINTER_BUTTON => e.pressed == 0,
            abi::INPUT_POINTER_MOVE => false,
            _ => true,
        }) {
            return Ok(());
        }
        let batch = unsafe { InputBatch::copy(source, session.shared.services.session) }?;
        session.enqueue(Command::Input(batch))
    })
}

unsafe extern "C" fn state(
    handle: abi::Session,
    out: *mut abi::SessionState,
    error: *mut abi::Error,
) -> abi::Status {
    boundary(error, || {
        if out.is_null() {
            return Err(invalid(abi::INVALID_ARGUMENT));
        }
        let shared = &unsafe { session(handle) }?.shared;
        let frame = shared.published.lock().unwrap();
        unsafe {
            out.write(abi::SessionState {
                state: frame.state,
                flags: 0,
                context_epoch: shared.services.epoch.load(Ordering::Acquire),
                output_epoch: 1,
                error: frame
                    .failure
                    .as_ref()
                    .map(Failure::diagnostic)
                    .unwrap_or_default(),
            });
        }
        Ok(())
    })
}

unsafe extern "C" fn frame(
    handle: abi::Session,
    previous: abi::FrameIdentity,
    out: *mut abi::FrameSurface,
    error: *mut abi::Error,
) -> abi::Status {
    boundary(error, || {
        if out.is_null() {
            return Err(invalid(abi::INVALID_ARGUMENT));
        }
        let shared = &unsafe { session(handle) }?.shared;
        shared.check()?;
        let frame = shared.published.lock().unwrap();
        if let Some(e) = &frame.failure {
            return Err(e.clone());
        }
        let identity = abi::FrameIdentity {
            session_epoch: shared.services.session,
            output_epoch: 1,
            generation: frame.generation,
        };
        let snapshot =
            abi::FrameSurface::snapshot(previous, identity, SURFACE, frame.timestamp_ns, || {
                lease_cpu(&frame.pixels, &shared.leases, |pixels| pixels.as_slice())
            });
        unsafe { out.write(snapshot) };
        Ok(())
    })
}

unsafe extern "C" fn cancel(handle: abi::Session) {
    if let Ok(session) = unsafe { session(handle) } {
        session.cancel();
    }
}

unsafe extern "C" fn close(handle: abi::Session, error: *mut abi::Error) -> abi::Status {
    boundary(error, || {
        if handle.is_null() {
            return Err(invalid(abi::INVALID_ARGUMENT));
        }
        unsafe { Box::from_raw(handle.cast::<Session>()) }.stop()
    })
}

unsafe extern "C" fn set_paused(
    handle: abi::Session,
    paused: u32,
    error: *mut abi::Error,
) -> abi::Status {
    boundary(error, || {
        if paused > 1 {
            return Err(invalid(abi::INVALID_ARGUMENT));
        }
        unsafe { session(handle) }?.enqueue(Command::Pause(paused != 0))
    })
}

unsafe extern "C" fn control(handle: abi::Session, op: u32, error: *mut abi::Error) -> abi::Status {
    match op {
        abi::CONTROL_PAUSE => unsafe { set_paused(handle, 1, error) },
        abi::CONTROL_RESUME => unsafe { set_paused(handle, 0, error) },
        _ => abi::UNSUPPORTED,
    }
}

static PAUSE: abi::SessionPauseV1 = abi::SessionPauseV1 {
    header: abi::SessionPauseV1::HEADER,
    set_paused: Some(set_paused),
};

unsafe extern "C" fn extension(
    name: abi::Bytes,
    version: u32,
    out: *mut *const c_void,
) -> abi::Status {
    unsafe { abi::extensions_v1(resolve, name, version, out) }
}

unsafe extern "C" fn resolve(
    name: abi::Bytes,
    version: u32,
    out: *mut *const c_void,
) -> abi::Status {
    const STANDARD: abi::StandardExtensions =
        abi::standard_extensions!(Some(initialize), Some(probe), Some(control), Some(frame));
    let key = unsafe { name.as_slice(128) }.unwrap_or_default();
    let table = match key {
        abi::SESSION_PAUSE_EXTENSION => ptr::from_ref(&PAUSE).cast(),
        abi::AUDIO_OUTPUT_EXTENSION => ptr::from_ref(&abi::AUDIO_OUTPUT_MARKER).cast(),
        _ => match STANDARD.resolve(key, version) {
            Some(table) => table,
            None => return abi::UNSUPPORTED,
        },
    };
    unsafe { out.write(table) };
    abi::OK
}

#[test]
fn queued_input_retains_key_spans_after_host_reuses_storage() {
    let mut storage = *b"Enterreturn";
    let event = abi::InputEvent {
        kind: abi::INPUT_KEY,
        pressed: 1,
        repeat: 0,
        button: 0,
        physical_key: abi::Bytes::new(&storage[..5]),
        logical_key: abi::Bytes::new(&storage[5..]),
        x: 0.0,
        y: 0.0,
        displayed: abi::FrameIdentity::default(),
        window: abi::WindowState {
            drawable_width: SIZE.width,
            drawable_height: SIZE.height,
            scale_factor: 1.0,
            focused: 1,
            suspended: 0,
        },
    };
    let batch = unsafe { InputBatch::copy(&[event; 16], 1) }.unwrap();
    storage.fill(b'x');
    for queued in &batch.events {
        assert_eq!(unsafe { queued.physical_key.text(128) }, Ok("Enter"));
        assert_eq!(unsafe { queued.logical_key.text(128) }, Ok("return"));
    }
}
