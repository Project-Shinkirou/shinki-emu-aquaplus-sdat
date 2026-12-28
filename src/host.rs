use crate::runtime::Game;
use crate::{
    config,
    presentation::{Presentation, Renderer, Requests, RENDER},
    text::Text,
};
#[cfg(not(target_arch = "wasm32"))]
use crate::{gpu::Gpu, presentation::SIZE};
use shinki_emu_abi as abi;
#[cfg(not(target_arch = "wasm32"))]
use shinki_emu_sdk::gpu_scene::GpuSceneHost;
use shinki_emu_sdk::{
    host_audio::HostAudioSink,
    native::{lease_cpu, NativeFailure as Failure, ServiceContext},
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
        atomic::{AtomicUsize, Ordering},
        mpsc::{sync_channel, Receiver, RecvTimeoutError, SyncSender, TrySendError},
        Arc, Mutex,
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant},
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
    extension: Some(shinki_emu_sdk::vfs_extension!(
        crate::archive::vfs::mount,
        extension,
        crate::archive::vfs::mount_tree
    )),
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
                behavior: Some(abi::behaviors!(abi::CAP_CPU_SURFACE => 1,abi::CAP_RENDER_EXTENT=>1,abi::CAP_TEXT_HOOK=>1,abi::CAP_ASYNC_TEXT=>1,abi::CAP_CONFIGURED_FONT_PRIORITY=>1)),
                formats: &FORMAT,
                format_count: 1,
                configuration: config::FIELDS.0.as_ptr(),
                configuration_count: config::FIELDS.0.len(),
                display_name: NAME,
                family_name: FORMAT,
                render: RENDER,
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
                    if event.displayed.session_epoch != epoch || event.displayed.generation == 0 {
                        return Err(invalid(abi::STALE_CONTEXT));
                    }
                    if !event.x.is_finite() || !event.y.is_finite() {
                        return Err(invalid(abi::INVALID_ARGUMENT));
                    }
                }
                abi::INPUT_POINTER_CANCEL if event.pressed != 0 || event.repeat != 0 => {
                    return Err(invalid(abi::INVALID_ARGUMENT))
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
    Menu(&'static str),
}

struct Published {
    view: Presentation,
    menu: (bool, bool),
    state: u32,
    failure: Option<Failure>,
}

struct Shared {
    wake: SyncSender<()>,
    services: Arc<ServiceContext>,
    requests: Requests,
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

    fn run(
        self: &Arc<Self>,
        mut game: Game,
        rx: Receiver<Command>,
        wake: Receiver<()>,
        #[cfg(not(target_arch = "wasm32"))] host: Option<GpuSceneHost>,
        ready: SyncSender<()>,
    ) -> Result<()> {
        #[cfg(not(target_arch = "wasm32"))]
        let raster = self.published.lock().unwrap().view.surface.raster;
        #[cfg(not(target_arch = "wasm32"))]
        let mut gpu = Gpu::open(host, SIZE, raster)?;
        #[cfg(not(target_arch = "wasm32"))]
        if let Some(output) = gpu.as_mut() {
            output.present(1, game.pixels(), game.background(), raster)?;
        } else if self.published.lock().unwrap().view.pixels.is_empty() {
            let view = Presentation::new(
                self.services.session,
                raster,
                game.generation(),
                game.pixels(),
                false,
            )
            .map_err(invalid)?;
            self.published.lock().unwrap().view = view;
        }
        let mut renderer = Renderer::new(&self.published.lock().unwrap().view, game.generation());
        ready.send(()).map_err(|_| cancelled())?;
        drop(ready);
        let mut previous = Instant::now();
        let mut paused = false;
        let mut elapsed_ns = 0u64;
        let mut menu = game.menu();
        let mut sound = SoundWorker::default();
        let mut inline_queue = AudioQueue::default();
        while !self.services.is_cancelled() {
            // Charge decoding, drawing and blocking audio writes to this tick.
            // If it overran, check input immediately without replaying missed ticks.
            let wait = Duration::from_millis(8).saturating_sub(previous.elapsed());
            // Device progress also wakes the loop. Coalescing these signals
            // keeps them out of the input queue and lets a blocked writer
            // wake a freshly drawn frame without another timer quantum.
            let command = match rx.try_recv() {
                Ok(command) => Some(command),
                Err(std::sync::mpsc::TryRecvError::Disconnected) => break,
                Err(std::sync::mpsc::TryRecvError::Empty) => {
                    let _ = wake.recv_timeout(wait);
                    rx.try_recv().ok()
                }
            };
            if self.services.is_cancelled() {
                break;
            }
            let now = Instant::now();
            let elapsed = now.saturating_duration_since(previous);
            previous = now;
            let input = match &command {
                Some(Command::Pause(value)) => {
                    if paused != *value {
                        paused = *value;
                        if paused {
                            game.clear_buttons();
                            sound.stop()?;
                            self.sink.flush()?;
                        }
                        self.published.lock().unwrap().state = if paused {
                            abi::SESSION_PAUSED
                        } else {
                            abi::SESSION_RUNNING
                        };
                        previous = Instant::now();
                    }
                    continue;
                }
                Some(Command::Menu(key)) => {
                    game.shortcut(key).map_err(io_failure)?;
                    &[][..]
                }
                _ if paused => &[][..],
                Some(Command::Input(batch)) => batch.events.as_slice(),
                None => &[],
            };
            if !paused {
                game.tick(elapsed, input).map_err(io_failure)?;
                elapsed_ns = elapsed_ns.saturating_add(elapsed.as_nanos() as u64);
            }
            if game.discard_audio() {
                sound.stop()?;
                self.sink.discard_pending()?;
                inline_queue = AudioQueue::default();
            }
            if !paused {
                // A movie owns its decoder on this thread. Join the music
                // writer before switching sources so writes cannot overlap.
                let independent = match game.playback() {
                    Some(playback) => sound.ensure_running(self, playback)?,
                    None => {
                        sound.stop()?;
                        false
                    }
                };
                if !independent
                    && !inline_queue.fill(&self.sink, elapsed_ns, false, |pcm| game.audio(pcm))?
                {
                    return Ok(());
                }
            }
            if menu != game.menu() {
                menu = game.menu();
                self.published.lock().unwrap().menu = menu;
            }
            if game.finished() {
                self.published.lock().unwrap().state = abi::SESSION_FINISHED;
                return Ok(());
            }
            if let Some(view) =
                renderer.render(&self.requests, game.generation(), game.pixels(), elapsed_ns)
            {
                #[cfg(not(target_arch = "wasm32"))]
                if let Some(output) = gpu.as_mut() {
                    output.present(
                        view.identity.generation,
                        game.pixels(),
                        game.background(),
                        view.surface.raster,
                    )?;
                }
                let old = std::mem::replace(&mut self.published.lock().unwrap().view, view);
                renderer.recycle(old);
            }
        }
        sound.stop()
    }
}

#[derive(Default)]
struct AudioQueue {
    wrote: bool,
    refill: Refill,
    pcm: Vec<f32>,
}

impl AudioQueue {
    fn fill(
        &mut self,
        sink: &HostAudioSink,
        now: u64,
        independent: bool,
        mix: impl FnOnce(&mut [f32]),
    ) -> Result<bool> {
        let queued = if let Some(p) = sink.progress_v2()? {
            pending_frames(p.accepted_frames, p.played_frames, p.discarded_frames)
        } else {
            let p = sink.progress()?;
            pending_frames(p.accepted_frames, p.played_frames, 0)
        };
        // Independent audio can block on device backpressure. Keep one
        // additional block in flight without increasing movie latency.
        let target = if independent { 2560 } else { 2048 };
        let frames = self.refill.frames(queued, target, now);
        self.wrote = frames >= 480;
        if frames >= 480 {
            self.pcm.resize(frames as usize * 2, 0.0);
            mix(&mut self.pcm);
            let Some(recycled) = sink.write(std::mem::take(&mut self.pcm))? else {
                return Ok(false);
            };
            self.pcm = recycled;
        }
        Ok(true)
    }
}

#[derive(Default)]
struct SoundWorker {
    active: Option<(SyncSender<()>, JoinHandle<Result<()>>)>,
    inline: bool,
}

impl SoundWorker {
    fn ensure_running(
        &mut self,
        owner: &Arc<Shared>,
        playback: Arc<Mutex<crate::audio::Playback>>,
    ) -> Result<bool> {
        if self.inline {
            return Ok(false);
        }
        if let Some((_, worker)) = &self.active {
            if worker.is_finished() {
                self.stop()?;
                return Err(cancelled());
            }
            return Ok(true);
        }
        let owner = owner.clone();
        let (tx, rx) = sync_channel(1);
        let worker = thread::Builder::new()
            .name("sdat-audio".into())
            .spawn(move || {
                let mut queue = AudioQueue::default();
                let clock = Instant::now();
                while !owner.services.is_cancelled() {
                    if !queue.fill(
                        &owner.sink,
                        clock.elapsed().as_nanos() as u64,
                        true,
                        |pcm| playback.lock().unwrap().render(pcm),
                    )? {
                        break;
                    }
                    if queue.wrote {
                        let _ = owner.wake.try_send(());
                    }
                    if !matches!(
                        rx.recv_timeout(if queue.wrote {
                            Duration::ZERO
                        } else {
                            Duration::from_millis(3)
                        }),
                        Err(RecvTimeoutError::Timeout)
                    ) {
                        break;
                    }
                }
                Ok(())
            });
        let Ok(worker) = worker else {
            // A host may have a fixed thread budget. Continue mixing on
            // the game thread with the same sink and playback watermark.
            self.inline = true;
            return Ok(false);
        };
        self.active = Some((tx, worker));
        Ok(true)
    }

    fn stop(&mut self) -> Result<()> {
        if let Some((tx, worker)) = self.active.take() {
            drop(tx);
            worker.join().map_err(|_| panicked())??;
        }
        Ok(())
    }
}

impl Drop for SoundWorker {
    fn drop(&mut self) {
        let _ = self.stop();
    }
}

struct Session {
    shared: Arc<Shared>,
    tx: SyncSender<Command>,
    worker: JoinHandle<()>,
}

impl Session {
    fn start(
        shared: Arc<Shared>,
        wake: Receiver<()>,
        game: Game,
        #[cfg(not(target_arch = "wasm32"))] host: Option<GpuSceneHost>,
    ) -> Result<Self> {
        let (ready, opened) = sync_channel(1);
        let (tx, rx) = sync_channel(32);
        let owner = shared.clone();
        let worker = thread::Builder::new()
            .name("sdat".into())
            .spawn(move || {
                let result = catch_unwind(AssertUnwindSafe(|| {
                    owner.run(
                        game,
                        rx,
                        wake,
                        #[cfg(not(target_arch = "wasm32"))]
                        host,
                        ready,
                    )
                }))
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
        if opened.recv().is_err() {
            session.worker.join().map_err(|_| panicked())?;
            let failure = session
                .shared
                .published
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .failure
                .take();
            return Err(failure.unwrap_or_else(cancelled));
        }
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
        })?;
        let _ = self.shared.wake.try_send(());
        Ok(())
    }

    fn cancel(&self) {
        self.shared.services.cancel();
        let _ = self.shared.wake.try_send(());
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
        {
            return Err(invalid(abi::INVALID_ARGUMENT));
        }
        let settings = unsafe { config::Settings::read(req) }.map_err(invalid)?;
        let text = Text::open(req).map_err(invalid)?;
        let services = text.services();
        #[cfg(not(target_arch = "wasm32"))]
        let host = unsafe { GpuSceneHost::from_request(request) }.map_err(invalid)?;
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
        let game = Game::open(unsafe { game_path(req.game_path) }?, data, settings, text)
            .map_err(io_failure)?;
        let view = Presentation::new(
            req.session_epoch,
            req.render_extent,
            game.generation(),
            game.pixels(),
            #[cfg(target_arch = "wasm32")]
            false,
            #[cfg(not(target_arch = "wasm32"))]
            host.is_some(),
        )
        .map_err(invalid)?;
        let surface = view.surface;
        if services.is_cancelled() {
            return Err(cancelled());
        }
        let (wake, notifications) = sync_channel(1);
        let shared = Arc::new(Shared {
            wake,
            requests: Requests::default(),
            services,
            sink,
            published: Mutex::new(Published {
                view,
                menu: game.menu(),
                state: abi::SESSION_RUNNING,
                failure: None,
            }),
            leases: Arc::new(AtomicUsize::new(0)),
        });
        let session = Session::start(
            shared,
            notifications,
            game,
            #[cfg(not(target_arch = "wasm32"))]
            host,
        )?;
        unsafe {
            out.write(abi::OpenResult {
                session: Box::into_raw(Box::new(session)).cast(),
                context_epoch: 1,
                output_epoch: 1,
                surface,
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
            abi::INPUT_POINTER_BUTTON | abi::INPUT_POINTER_MOVE | abi::INPUT_POINTER_CANCEL => {
                false
            }
            _ => true,
        }) {
            return Ok(());
        }
        let mut batch = unsafe { InputBatch::copy(source, session.shared.services.session) }?;
        {
            let frame = session.shared.published.lock().unwrap();
            for event in &mut batch.events {
                frame.view.map_input(event).map_err(invalid)?;
            }
        }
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
                state: if frame.state == abi::SESSION_RUNNING
                    && shared.services.waiting.load(Ordering::Acquire)
                {
                    abi::SESSION_WAITING
                } else {
                    frame.state
                },
                flags: 0,
                context_epoch: shared.services.epoch.load(Ordering::Acquire),
                output_epoch: frame.view.identity.output_epoch,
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
        let view = &frame.view;
        let mut identity = view.identity;
        if view.pixels.is_empty() {
            identity.generation = 0;
        }
        let snapshot = abi::FrameSurface::snapshot(
            previous,
            identity,
            view.surface,
            view.timestamp_ns,
            || lease_cpu(&view.pixels, &shared.leases, |pixels| pixels.as_slice()),
        );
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
        op if config::shortcut(op).is_some() => boundary(error, || {
            let session = unsafe { session(handle) }?;
            let key = config::shortcut(op).unwrap();
            let (enabled, quick) = session.shared.published.lock().unwrap().menu;
            if !enabled || key == "F9" && !quick {
                return Err(invalid(abi::INVALID_STATE));
            }
            session.enqueue(Command::Menu(key))
        }),
        _ => abi::UNSUPPORTED,
    }
}

unsafe extern "C" fn pace(handle: abi::Session, hint: abi::FramePacingHint) -> abi::Status {
    match unsafe { session(handle) } {
        Ok(s) => s.shared.requests.update_pacing(hint),
        Err(e) => e.status,
    }
}
unsafe extern "C" fn resize(handle: abi::Session, extent: abi::Extent) -> abi::Status {
    match unsafe { session(handle) } {
        Ok(s) => s.shared.requests.request_extent(extent),
        Err(e) => e.status,
    }
}
static PACING: abi::FramePacingV1 = abi::FramePacingV1 {
    header: abi::FramePacingV1::HEADER,
    update: Some(pace),
};
static RESIZE: abi::DynamicRenderExtentV1 = abi::DynamicRenderExtentV1 {
    header: abi::DynamicRenderExtentV1::HEADER,
    request: Some(resize),
};
static CANCEL: abi::Header = abi::Header::of::<abi::Header>();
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
        abi::SESSION_MENU_EXTENSION => ptr::from_ref(&config::MENU).cast(),
        abi::CONFIG_PATHS_EXTENSION => ptr::from_ref(&config::PICKERS).cast(),
        abi::PATCH_TRANSFORM_EXTENSION => ptr::from_ref(&crate::patch::PATCH).cast(),
        abi::INPUT_POINTER_CANCEL_EXTENSION => ptr::from_ref(&CANCEL).cast(),
        abi::DYNAMIC_RENDER_EXTENT_EXTENSION => ptr::from_ref(&RESIZE).cast(),
        abi::FRAME_PACING_EXTENSION => ptr::from_ref(&PACING).cast(),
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

fn pending_frames(accepted: u64, played: u64, discarded: u64) -> u64 {
    accepted.saturating_sub(played).saturating_sub(discarded)
}

#[test]
fn repeated_discards_do_not_block_refill() {
    assert_eq!(pending_frames(9600, 1200, 8400), 0);
    assert_eq!(pending_frames(10400, 1200, 8400), 800);
    assert_eq!(pending_frames(1920, 480, 0), 1440);
}

#[derive(Default)]
struct Refill {
    extra: u64,
    stalled: Option<(u64, u64)>,
}

impl Refill {
    fn frames(&mut self, queued: u64, target: u64, now_ns: u64) -> u64 {
        let mut due = (target + self.extra).saturating_sub(queued);
        // The played watermark excludes hardware latency. If a full queue
        // fails to advance, prime one more device block at a time.
        if due < 480 {
            match self.stalled {
                Some((previous, since)) if previous == queued => {
                    if now_ns.saturating_sub(since) >= 25_000_000 && self.extra < 8192 {
                        self.extra += 512;
                        due += 512;
                        self.stalled = None;
                    }
                }
                _ => self.stalled = Some((queued, now_ns)),
            }
        } else {
            self.stalled = None;
        }
        due.min(target)
    }
}

#[test]
fn refill_limits_bursts_and_primes_delayed_devices() {
    let mut refill = Refill::default();
    assert_eq!(refill.frames(0, 2048, 0), 2048);
    assert_eq!(refill.frames(2048, 2048, 10_000_000), 0);
    assert_eq!(refill.frames(2048, 2048, 26_000_000), 0);
    assert_eq!(refill.frames(2048, 2048, 35_000_000), 512);
    assert_eq!(refill.frames(2560, 2048, 39_000_000), 0);
    assert_eq!(refill.frames(0, 2048, 40_000_000), 2048);
}
