//! Per-attempt FIFO and aggregate retention budget for shared Codex stdout.
use super::transport;
use serde_json::Value;
use std::{
    collections::VecDeque,
    mem::size_of,
    sync::{Arc, Mutex, Weak},
    time::Instant,
};
use tokio::sync::Notify;

pub(super) const ROUTE_FRAMES: usize = 8192;
const ROUTE_BYTES: usize = 16 * 1024 * 1024;
const PROCESS_FRAMES: usize = 32768;
const PROCESS_BYTES: usize = 64 * 1024 * 1024;
// Half the process budget is available in every thread's reserved share.
// The other half absorbs larger bursts without consuming a sibling's share.
const RESERVED_FRAMES: usize = PROCESS_FRAMES / (2 * crate::native::reuse::MAX_THREADS);
const RESERVED_BYTES: usize = PROCESS_BYTES / (2 * crate::native::reuse::MAX_THREADS);

#[derive(Default)]
pub(super) struct Usage {
    frames: usize,
    bytes: usize,
    shared_frames: usize,
    shared_bytes: usize,
}

impl Usage {
    fn release(&mut self, state: &State, frames: usize, bytes: usize) {
        self.frames -= frames;
        self.bytes -= bytes;
        self.shared_frames -= frames.min(state.frames.len().saturating_sub(RESERVED_FRAMES));
        self.shared_bytes -= bytes.min(state.bytes.saturating_sub(RESERVED_BYTES));
    }
}

struct Frame {
    value: Value,
    bytes: usize,
    received: Instant,
}

#[derive(Default)]
struct State {
    frames: VecDeque<Frame>,
    bytes: usize,
    terminal: Option<String>,
}

pub(super) struct Mailbox {
    state: Mutex<State>,
    changed: Notify,
    budget: Arc<Mutex<Usage>>,
    transport: Weak<transport::Transport>,
}

pub(in crate::native) struct Events(Arc<Mailbox>);

impl Mailbox {
    pub(super) fn pair(
        budget: Arc<Mutex<Usage>>,
        transport: &Arc<transport::Transport>,
    ) -> (Arc<Self>, Events) {
        let mailbox = Arc::new(Self {
            state: Mutex::new(State::default()),
            changed: Notify::new(),
            budget,
            transport: Arc::downgrade(transport),
        });
        let events = Events(mailbox.clone());
        (mailbox, events)
    }

    pub(super) fn failure(&self) -> Option<String> {
        self.state.lock().unwrap().terminal.clone()
    }

    pub(super) fn enqueue(&self, value: Value) -> bool {
        let mut state = self.state.lock().unwrap();
        if state.terminal.is_some() {
            return false;
        }
        let bytes = size_of::<Frame>() + retained_bytes(&value);
        let mut budget = self.budget.lock().unwrap();
        let shared_frame = usize::from(state.frames.len() >= RESERVED_FRAMES);
        let shared_bytes = bytes - bytes.min(RESERVED_BYTES.saturating_sub(state.bytes));
        let limit = if state.frames.len() >= ROUTE_FRAMES {
            "attempt frame limit"
        } else if bytes > ROUTE_BYTES - state.bytes {
            "attempt byte limit"
        } else if budget.frames >= PROCESS_FRAMES
            || budget.shared_frames + shared_frame > PROCESS_FRAMES / 2
        {
            "process frame budget"
        } else if bytes > PROCESS_BYTES - budget.bytes
            || budget.shared_bytes + shared_bytes > PROCESS_BYTES / 2
        {
            "process byte budget"
        } else {
            budget.frames += 1;
            budget.bytes += bytes;
            budget.shared_frames += shared_frame;
            budget.shared_bytes += shared_bytes;
            state.bytes += bytes;
            drop(budget);
            let notification = value.get("id").is_none();
            let closed = notification && value["method"] == "thread/closed";
            if notification && !closed && let Some(transport) = self.transport.upgrade() {
                // Publishing to MCP and to the receiver uses the same admission.
                transport.observe(&value);
            }
            state.frames.push_back(Frame {
                value,
                bytes,
                received: Instant::now(),
            });
            if closed {
                self.finish_locked(&mut state, "Native thread closed before attempt settlement");
            } else {
                self.changed.notify_one();
            }
            return true;
        };
        let oldest_ms = state
            .frames
            .front()
            .map_or(0, |frame| frame.received.elapsed().as_millis());
        let cause = format!(
            "Native attempt mailbox overloaded ({limit}); queued_frames={}, queued_bytes={}, oldest_ms={oldest_ms}, incoming_bytes={bytes}, process_frames={}, process_bytes={}; no input replayed",
            state.frames.len(),
            state.bytes,
            budget.frames,
            budget.bytes,
        );
        drop(budget);
        self.finish_locked(&mut state, &cause);
        false
    }

    pub(super) fn finish(&self, reason: &str) {
        let mut state = self.state.lock().unwrap();
        if state.terminal.is_none() {
            let oldest_ms = state
                .frames
                .front()
                .map_or(0, |frame| frame.received.elapsed().as_millis());
            let cause = format!(
                "{reason}; queued_frames={}, queued_bytes={}, oldest_ms={oldest_ms}",
                state.frames.len(),
                state.bytes,
            );
            self.finish_locked(&mut state, &cause);
        }
    }

    fn finish_locked(&self, state: &mut State, reason: &str) {
        if state.terminal.is_none() {
            state.terminal = Some(reason.to_owned());
            if let Some(transport) = self.transport.upgrade() {
                transport.deactivate();
            }
            self.changed.notify_one();
        }
    }
}

// Charge decoded payload allocations as well as the frame slot. Object entry
// charges include storage for the key and value plus room for tree bookkeeping.
fn retained_bytes(value: &Value) -> usize {
    match value {
        Value::String(text) => text.capacity(),
        Value::Array(values) => {
            values.capacity() * size_of::<Value>()
                + values.iter().map(retained_bytes).sum::<usize>()
        }
        Value::Object(values) => values
            .iter()
            .map(|(key, value)| {
                key.capacity()
                    + size_of::<(String, Value)>()
                    + 4 * size_of::<usize>()
                    + retained_bytes(value)
            })
            .sum(),
        _ => 0,
    }
}

impl Events {
    pub(in crate::native) async fn recv(&mut self) -> Result<Value, String> {
        loop {
            let changed = self.0.changed.notified();
            if let Some(value) = self.pop() {
                return value;
            }
            changed.await;
        }
    }

    pub(in crate::native) fn try_recv(&mut self) -> Result<Result<Value, String>, ()> {
        self.pop().ok_or(())
    }

    pub(in crate::native) fn finish(&self, cause: &str) {
        self.0.finish(cause);
    }

    fn pop(&self) -> Option<Result<Value, String>> {
        let mut state = self.0.state.lock().unwrap();
        if let Some(frame) = state.frames.front() {
            self.0
                .budget
                .lock()
                .unwrap()
                .release(&state, 1, frame.bytes);
            let frame = state.frames.pop_front().unwrap();
            state.bytes -= frame.bytes;
            return Some(Ok(frame.value));
        }
        state.terminal.clone().map(Err)
    }
}

impl Drop for Events {
    fn drop(&mut self) {
        let mut state = self.0.state.lock().unwrap();
        self.0
            .finish_locked(&mut state, "Native thread event receiver closed");
        let mut budget = self.0.budget.lock().unwrap();
        budget.release(&state, state.frames.len(), state.bytes);
        state.bytes = 0;
        let frames = std::mem::take(&mut state.frames);
        drop(budget);
        drop(state);
        drop(frames);
    }
}
