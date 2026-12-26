use shinki_emu_abi as abi;
use shinki_emu_sdk::{
    native::{
        async_text::{AsyncTextClient, PendingReplacement},
        ServiceContext,
    },
    runtime::{MAX_SYMBOL_BYTES, MAX_TEXT_BYTES},
};
use std::sync::{atomic::Ordering, Arc};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Slot {
    Dialogue,
    Speaker,
    Choice(usize),
}

impl Slot {
    fn kind(self) -> u32 {
        match self {
            Self::Dialogue => abi::TEXT_DIALOGUE,
            Self::Speaker => abi::TEXT_SPEAKER,
            Self::Choice(_) => abi::TEXT_CHOICE,
        }
    }

    fn limit(self) -> usize {
        if self == Self::Speaker {
            MAX_SYMBOL_BYTES
        } else {
            MAX_TEXT_BYTES
        }
    }
}

struct Source {
    slot: Slot,
    scene: String,
    offset: usize,
    value: String,
}

struct Batch {
    handle: PendingReplacement,
    // Keep cancelled positions until acknowledgement: SDK results are positional.
    sources: Vec<Option<Source>>,
}

pub(crate) struct Text {
    services: Arc<ServiceContext>,
    client: Option<AsyncTextClient>,
    sequence: u64,
    queued: Vec<Source>,
    pending: Option<Batch>,
    ready: Vec<(Slot, String)>,
    buffer: Vec<u8>,
}

impl Default for Text {
    fn default() -> Self {
        Self {
            services: Arc::new(ServiceContext {
                session: 0,
                epoch: 1.into(),
                cancelled: false.into(),
                waiting: false.into(),
                text: None,
                window: None,
                host_cancel: None,
            }),
            client: None,
            sequence: 0,
            queued: Vec::new(),
            pending: None,
            ready: Vec::new(),
            buffer: Vec::new(),
        }
    }
}

impl Text {
    // The native open boundary validates the request and joins the worker before
    // returning from close. Only copied service tables survive this call.
    pub(crate) fn open(req: &abi::OpenRequest) -> Result<Self, abi::Status> {
        let mut text = Self::default();
        let services = Arc::get_mut(&mut text.services).unwrap();
        services.session = req.session_epoch;
        services.host_cancel = Some(req.host.cancellation);
        let sync = req.host.text;
        if sync.request.is_some() {
            if sync.acknowledge.is_none() || sync.invalidate.is_none() {
                return Err(abi::INVALID_ARGUMENT);
            }
            services.text = Some(sync);
        }
        if let Some(sink) = unsafe { req.async_text()? } {
            // SAFETY: native host callbacks support worker use through close.
            text.client = unsafe { AsyncTextClient::new(text.services.clone(), sink) }
                .map(AsyncTextClient::acknowledge_invalid);
        }
        Ok(text)
    }

    pub(crate) fn services(&self) -> Arc<ServiceContext> {
        self.services.clone()
    }

    pub(crate) fn enabled(&self) -> bool {
        self.client.is_some() || self.services.text.is_some()
    }

    pub(crate) fn cancel(&mut self, slot: Slot) {
        self.queued.retain(|s| s.slot != slot);
        self.ready.retain(|(s, _)| *s != slot);
        if let Some(batch) = &mut self.pending {
            for source in &mut batch.sources {
                if source.as_ref().is_some_and(|s| s.slot == slot) {
                    *source = None;
                }
            }
            if batch.sources.iter().all(Option::is_none) {
                self.clear();
            }
        }
    }

    pub(crate) fn clear(&mut self) {
        self.queued.clear();
        self.ready.clear();
        if let (Some(client), Some(mut batch)) = (&self.client, self.pending.take()) {
            client.cancel(&mut batch.handle);
        }
    }

    pub(crate) fn request(
        &mut self,
        slot: Slot,
        scene: &str,
        offset: usize,
        source: &str,
    ) -> Option<String> {
        if self.client.is_none() && self.services.text.is_none() {
            return None;
        }
        // Script locations are local identities. Manager request IDs must be
        // strictly increasing, including on loops, loads and backwards jumps.
        let same = |s: &Source| {
            s.slot == slot && s.offset == offset && s.scene == scene && s.value == source
        };
        if self.queued.iter().any(same)
            || self
                .pending
                .as_ref()
                .is_some_and(|batch| batch.sources.iter().flatten().any(same))
        {
            return None;
        }
        self.cancel(slot);
        if source.len() > slot.limit() || source.trim().is_empty() || source.contains('\0') {
            return None;
        }
        if self.client.is_some() {
            self.queued.push(Source {
                slot,
                scene: scene.to_owned(),
                offset,
                value: source.to_owned(),
            });
            None
        } else {
            self.sync(slot, source)
        }
    }

    fn sync(&mut self, slot: Slot, source: &str) -> Option<String> {
        let service = self.services.text?;
        let epoch = self.services.epoch.load(Ordering::Acquire);
        if self.services.is_cancelled() {
            return None;
        }
        self.sequence = self.sequence.checked_add(1)?;
        let item = abi::TextItem {
            id: 1,
            kind: slot.kind(),
            reserved: 0,
            text: abi::Bytes::new(source.as_bytes()),
        };
        let request = abi::TextRequest {
            session_epoch: self.services.session,
            context_epoch: epoch,
            request_id: self.sequence,
            items: &item,
            item_count: 1,
        };
        // Supply the full legal capacity so an oversized result can be retired
        // without retrying the provider or trusting a host-provided allocation.
        self.buffer.resize(slot.limit(), 0);
        let mut range = abi::TextRange {
            id: 0,
            offset: 0,
            len: 0,
        };
        let mut result = abi::TextResult {
            bytes: self.buffer.as_mut_ptr(),
            byte_capacity: self.buffer.len(),
            byte_count: 0,
            items: &mut range,
            item_capacity: 1,
            item_count: 0,
        };
        let status = unsafe {
            service.request?(
                service.context,
                &request,
                &mut result,
                &mut abi::Error::default(),
            )
        };
        if !matches!(status, abi::OK | abi::CAPACITY) {
            return None;
        }
        let ack = unsafe {
            service.acknowledge?(service.context, request.session_epoch, epoch, self.sequence)
        };
        if ack != abi::OK
            || status != abi::OK
            || self.services.is_cancelled()
            || self.services.epoch.load(Ordering::Acquire) != epoch
            || result.item_count != 1
            || range.id != item.id
        {
            return None;
        }
        let bytes = self.buffer.get(..result.byte_count)?;
        let value =
            std::str::from_utf8(bytes.get(range.offset..range.offset.checked_add(range.len)?)?)
                .ok()?;
        (value != source && !value.contains('\0')).then(|| value.to_owned())
    }

    pub(crate) fn poll(&mut self) -> Option<(Slot, String)> {
        let client = self.client.as_ref()?;
        if self.services.is_cancelled() {
            self.clear();
            return None;
        }
        if let Some(value) = self.ready.pop() {
            return Some(value);
        }
        // Manager retains one request at a time. Submit related speaker and
        // dialogue items together so providers can use the speaker as context.
        if self.pending.is_none() {
            if self.queued.is_empty() {
                return None;
            }
            let mut total = 0;
            let items: Vec<_> = self
                .queued
                .iter()
                .take(128)
                .take_while(|s| {
                    total += s.value.len();
                    total <= 1024 * 1024
                })
                .map(|s| (s.slot.kind(), s.value.as_str()))
                .collect();
            self.sequence = self.sequence.checked_add(1)?;
            let handle = client.submit(self.sequence, &items);
            let sources = self.queued.drain(..items.len());
            self.pending = Some(Batch {
                handle: handle.ok()?,
                sources: sources.map(Some).collect(),
            });
        }
        let batch = self.pending.as_mut()?;
        let values = match client.poll(&mut batch.handle) {
            Ok(None) => return None,
            Ok(Some(values)) => values,
            Err(_) => {
                client.cancel(&mut batch.handle);
                self.pending = None;
                return None;
            }
        };
        let sources = self.pending.take()?.sources;
        for (source, value) in sources.into_iter().zip(values).rev() {
            if let Some(source) = source {
                if source.value != value {
                    self.ready.push((source.slot, value));
                }
            }
        }
        self.ready.pop()
    }
}

impl Drop for Text {
    fn drop(&mut self) {
        self.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::ffi::c_void;

    #[derive(Default)]
    struct Host {
        submissions: Vec<(u64, Vec<u32>)>,
        cancelled: Vec<u64>,
        acknowledged: Vec<u64>,
        ready: bool,
        malformed: bool,
    }

    unsafe extern "C" fn submit(
        ctx: *mut c_void,
        request: *const abi::TextRequest,
        _: *mut abi::Error,
    ) -> abi::Status {
        let host = unsafe { &mut *ctx.cast::<Host>() };
        let req = unsafe { &*request };
        let items = unsafe { std::slice::from_raw_parts(req.items, req.item_count) };
        host.submissions
            .push((req.request_id, items.iter().map(|i| i.kind).collect()));
        abi::OK
    }

    unsafe extern "C" fn poll(
        ctx: *mut c_void,
        _: u64,
        _: u64,
        _: u64,
        result: *mut abi::TextResult,
        _: *mut abi::Error,
    ) -> abi::Status {
        let host = unsafe { &*ctx.cast::<Host>() };
        if !host.ready {
            return abi::PENDING;
        }
        let out = unsafe { &mut *result };
        out.byte_count = out.item_capacity;
        out.item_count = out.item_capacity;
        for i in 0..out.item_count {
            unsafe {
                out.bytes.add(i).write(b'A' + i as u8);
                out.items.add(i).write(abi::TextRange {
                    id: i as u64 + 1,
                    offset: if host.malformed { usize::MAX } else { i },
                    len: 1,
                });
            }
        }
        abi::OK
    }

    unsafe extern "C" fn request(
        ctx: *mut c_void,
        req: *const abi::TextRequest,
        out: *mut abi::TextResult,
        err: *mut abi::Error,
    ) -> abi::Status {
        unsafe {
            submit(ctx, req, err);
            poll(ctx, 0, 0, (*req).request_id, out, err)
        }
    }

    unsafe extern "C" fn acknowledge(ctx: *mut c_void, _: u64, _: u64, id: u64) -> abi::Status {
        unsafe { &mut *ctx.cast::<Host>() }.acknowledged.push(id);
        abi::OK
    }

    unsafe extern "C" fn cancel(ctx: *mut c_void, _: u64, _: u64, id: u64) -> abi::Status {
        unsafe { &mut *ctx.cast::<Host>() }.cancelled.push(id);
        abi::OK
    }

    unsafe extern "C" fn invalidate(ctx: *mut c_void, _: u64, _: u64) {
        unsafe { &mut *ctx.cast::<Host>() }.ready = false;
    }

    #[test]
    fn async_preserves_batch_positions_and_cancels_stale_work() {
        let mut host = Host::default();
        let mut text = Text::default();
        let sink = abi::AsyncTextServiceV1 {
            version: 1,
            size: std::mem::size_of::<abi::AsyncTextServiceV1>() as u32,
            context: std::ptr::from_mut(&mut host).cast(),
            submit: Some(submit),
            poll: Some(poll),
            acknowledge: Some(acknowledge),
            cancel: Some(cancel),
            invalidate: Some(invalidate),
        };
        text.client = unsafe { AsyncTextClient::new(text.services(), sink) };
        text.request(Slot::Speaker, "A", 10, "名前");
        text.request(Slot::Dialogue, "A", 10, "本文");
        text.request(Slot::Choice(0), "A", 11, "はい");
        assert_eq!(text.poll(), None);
        text.cancel(Slot::Speaker);
        host.ready = true;
        assert_eq!(text.poll(), Some((Slot::Dialogue, "B".into())));
        text.cancel(Slot::Choice(0));
        assert_eq!(text.poll(), None);
        assert_eq!(host.acknowledged, [1]);
        assert_eq!(
            host.submissions[0].1,
            [abi::TEXT_SPEAKER, abi::TEXT_DIALOGUE, abi::TEXT_CHOICE]
        );

        host.ready = false;
        text.request(Slot::Dialogue, "A", 10, "本文");
        assert_eq!(text.poll(), None);
        text.request(Slot::Dialogue, "B", 10, "本文");
        assert_eq!(text.poll(), None);
        drop(text);
        assert_eq!(host.cancelled, [2, 3]);
    }

    #[test]
    fn sync_retires_malformed_results_without_poisoning_next_request() {
        let mut host = Host {
            malformed: true,
            ready: true,
            ..Host::default()
        };
        let mut text = Text::default();
        Arc::get_mut(&mut text.services).unwrap().text = Some(abi::TextService {
            context: std::ptr::from_mut(&mut host).cast(),
            request: Some(request),
            acknowledge: Some(acknowledge),
            invalidate: Some(invalidate),
        });
        assert_eq!(text.request(Slot::Choice(1), "A", 1, "はい"), None);
        host.malformed = false;
        assert_eq!(
            text.request(Slot::Speaker, "B", 2, "名前"),
            Some("A".into())
        );
        assert_eq!(host.acknowledged, [1, 2]);
        text.services.cancel();
        assert_eq!(text.request(Slot::Dialogue, "B", 3, "本文"), None);
        assert_eq!(host.submissions.len(), 2);
    }
}
