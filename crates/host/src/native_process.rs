//! One reader and RPC namespace per retained Codex process. Thread routes are
//! explicit; the UI's selected session is never a routing or authority input.
use super::*;
use std::{
    collections::{HashMap, HashSet},
    sync::{
        Arc, Mutex, OnceLock,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
};
use tokio::sync::{mpsc, oneshot};

#[path = "native_event_mailbox.rs"]
mod mailbox;
pub(super) use mailbox::Events;
use mailbox::{Mailbox, Usage};

const WRITE_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(30);
const MAX_ROUTE_REQUESTS: usize = 256;
use super::reuse::MAX_THREADS;

#[derive(Default)]
struct Route {
    events: Option<Arc<Mailbox>>,
    closed: bool,
    bound: bool,
    loading: bool,
    steering: Option<String>,
    turn: Option<String>,
    interrupted: bool,
    denying: bool,
    requests: HashSet<Value>,
    // The reader can see requests before the turn/start response. These
    // have no reply authority until that response identifies their owner.
    provisional: Vec<(String, Value)>,
}
struct Pending {
    reply: oneshot::Sender<Result<Value, String>>,
    load_route: Option<String>,
    turn_route: Option<String>,
}

fn denial(id: Value) -> Value {
    json!({"id":id,"error":{"code":-32600,"message":"No matching live Deck thread attempt"}})
}

pub(super) struct Process {
    pub pid: u32,
    writer: tokio::sync::Mutex<ChildStdin>,
    child: tokio::sync::Mutex<Child>,
    next: AtomicU64,
    failure: OnceLock<String>,
    closing: AtomicBool,
    routes: Mutex<HashMap<String, Route>>,
    pending: Mutex<HashMap<String, Pending>>,
    // The native auth exclusion belongs to the process, including retirement.
    owner: Mutex<Option<Arc<dyn Send + Sync>>>,
    budget: Arc<Mutex<Usage>>,
    rejects: mpsc::Sender<Value>,
    reader: Mutex<Option<tokio::task::JoinHandle<()>>>,
    reject_writer: Mutex<Option<tokio::task::JoinHandle<()>>>,
}
impl Process {
    pub fn start(
        child: Child,
        input: ChildStdin,
        mut lines: BufReader<ChildStdout>,
        mut partial: Vec<u8>,
        owner: Option<Arc<dyn Send + Sync>>,
    ) -> Arc<Self> {
        let (rejects, mut rejected) = mpsc::channel(MAX_THREADS * MAX_ROUTE_REQUESTS);
        let process = Arc::new(Self {
            pid: child.id().expect("spawned native PID"),
            writer: tokio::sync::Mutex::new(input),
            child: tokio::sync::Mutex::new(child),
            next: AtomicU64::new(0),
            failure: OnceLock::new(),
            closing: AtomicBool::new(false),
            routes: Mutex::new(HashMap::new()),
            pending: Mutex::new(HashMap::new()),
            owner: Mutex::new(owner),
            budget: Arc::new(Mutex::new(Usage::default())),
            rejects,
            reader: Mutex::new(None),
            reject_writer: Mutex::new(None),
        });
        let weak = Arc::downgrade(&process);
        let task = tokio::spawn(async move {
            loop {
                let value = transport::read_value(&mut lines, &mut partial).await;
                let Some(p) = weak.upgrade() else { break };
                if let Err(mut cause) = value.and_then(|v| p.route(v)) {
                    if cause == "Native exited before settlement"
                        && let Ok(mut child) = p.child.try_lock()
                        && let Ok(Some(status)) = child.try_wait()
                    {
                        cause.push_str(&format!(" ({status})"));
                    }
                    p.fail_with(cause);
                    break;
                }
                if !p.alive() {
                    break;
                }
            }
        });
        *process.reader.lock().unwrap() = Some(task);

        // Rejections cannot wait for stdin in the stdout reader. This single
        // bounded worker shares framing with ordinary RPC and turn replies.
        let weak = Arc::downgrade(&process);
        let task = tokio::spawn(async move {
            while let Some(id) = rejected.recv().await {
                let Some(p) = weak.upgrade() else { break };
                if p.write_for(denial(id), None).await.is_err() {
                    break;
                }
            }
        });
        *process.reject_writer.lock().unwrap() = Some(task);
        process
    }
    pub fn reservation(&self) -> Option<Arc<dyn Send + Sync>> {
        self.owner.lock().unwrap().clone()
    }
    pub fn alive(&self) -> bool {
        self.failure.get().is_none() && !self.closing.load(Ordering::SeqCst)
    }

    fn process_failure(&self) -> String {
        self.failure
            .get()
            .cloned()
            .unwrap_or_else(|| "Shared native process is retiring".into())
    }

    pub fn fail(&self) {
        self.fail_with("Shared native process retired; no input replayed".into());
    }

    pub(super) fn fail_with(&self, cause: String) {
        if self.failure.set(cause).is_err() {
            return;
        }
        let cause = self.failure.get().unwrap();
        unsafe {
            libc::kill(-(self.pid as i32), libc::SIGKILL);
        }
        for route in self.routes.lock().unwrap().values_mut() {
            if let Some(events) = &route.events {
                events.finish(cause);
            }
        }
        for (_, pending) in self.pending.lock().unwrap().drain() {
            let _ = pending.reply.send(Err(cause.clone()));
        }
    }
    pub async fn terminate(&self) -> Result<(), String> {
        self.fail();
        self.child
            .lock()
            .await
            .wait()
            .await
            .map_err(|_| "Cannot observe shared native termination")?;
        reap_group(self.pid).await?;
        self.owner.lock().unwrap().take();
        Ok(())
    }
    pub fn reserve(&self, route: &str) -> Result<(), String> {
        let mut routes = self.routes.lock().unwrap();
        if !self.alive() || routes.len() >= MAX_THREADS || routes.contains_key(route) {
            return Err("Native thread reservation unavailable".into());
        }
        routes.insert(route.into(), Route::default());
        Ok(())
    }
    #[cfg(test)]
    pub fn route_count(&self) -> usize {
        self.routes.lock().unwrap().len()
    }
    pub fn empty(&self) -> bool {
        self.routes.lock().unwrap().is_empty()
    }
    pub fn attach(
        &self,
        route: &str,
        transport: &Arc<transport::Transport>,
    ) -> Result<Events, String> {
        let mut routes = self.routes.lock().unwrap();
        if !self.alive() {
            return Err(self.process_failure());
        }
        if routes.len() >= MAX_THREADS && !routes.contains_key(route) {
            return Err("Native thread capacity exhausted".into());
        }
        let r = routes.entry(route.into()).or_default();
        if r.closed || r.events.is_some() {
            return Err("Native thread closed or already leased".into());
        }
        let (mailbox, events) = Mailbox::pair(self.budget.clone(), transport);
        r.events = Some(mailbox);
        Ok(events)
    }
    pub fn park(&self, route: &str) {
        if let Some(r) = self.routes.lock().unwrap().get_mut(route) {
            r.steering = None;
            if r.events
                .as_ref()
                .is_some_and(|mailbox| mailbox.failure().is_none())
                && let Some(mailbox) = r.events.take()
            {
                r.turn = None;
                r.interrupted = false;
                r.requests.clear();
                r.provisional.clear();
                mailbox.finish("Native attempt mailbox detached");
            }
        }
    }
    pub fn loaded(&self, route: &str) -> bool {
        self.alive()
            && self.routes.lock().unwrap().get(route).is_some_and(|r| {
                !r.closed
                    && r.events
                        .as_ref()
                        .is_none_or(|events| events.failure().is_none())
            })
    }
    pub fn bound(&self, route: &str) -> Result<bool, String> {
        let routes = self.routes.lock().unwrap();
        let r = routes
            .get(route)
            .ok_or("Native route ownership unavailable")?;
        if r.loading {
            return Err("Native thread creation did not settle".into());
        }
        Ok(r.bound)
    }
    pub fn closed(&self, route: &str) -> bool {
        self.routes
            .lock()
            .unwrap()
            .get(route)
            .is_some_and(|r| r.closed)
    }
    pub fn forget(&self, route: &str) {
        let mut routes = self.routes.lock().unwrap();
        if let Some(route) = routes.remove(route)
            && let Some(mailbox) = route.events
        {
            mailbox.finish("Native thread retired");
        }
        // Serialize the final route removal with reserve/attach. There is no
        // window in which an empty process can accept a route before it exits.
        if routes.is_empty() {
            self.closing.store(true, Ordering::SeqCst);
        }
    }
    pub(super) fn route_failure(&self, route: &str) -> Option<String> {
        self.routes
            .lock()
            .unwrap()
            .get(route)?
            .events
            .as_ref()?
            .failure()
    }

    fn check_write(&self, route: Option<&str>) -> Result<(), String> {
        if let Some(route) = route {
            let routes = self.routes.lock().unwrap();
            if let Some(route) = routes.get(route) {
                if let Some(cause) = route.events.as_ref().and_then(|events| events.failure()) {
                    return Err(cause);
                }
                if route.closed {
                    return Err("Native thread closed".into());
                }
            } else if self.alive() {
                return Err("Native thread route unavailable".into());
            }
        }
        if !self.alive() {
            return Err(self.process_failure());
        }
        Ok(())
    }

    pub(super) async fn write_for(&self, v: Value, route: Option<&str>) -> Result<(), String> {
        let mut bytes = serde_json::to_vec(&v).map_err(|_| "Protocol encoding failed")?;
        bytes.push(b'\n');
        let mut writer = self.writer.lock().await;
        self.check_write(route)?;
        if let Some(thread) = route {
            let mut routes = self.routes.lock().unwrap();
            let r = routes
                .get_mut(thread)
                .ok_or("Native thread route unavailable")?;
            if let Some(cause) = r.events.as_ref().and_then(|events| events.failure()) {
                return Err(cause);
            }
            if v["method"] == "turn/interrupt" {
                if v["params"]["threadId"] != thread
                    || r.turn.as_deref() != v["params"]["turnId"].as_str()
                    || r.turn.is_none()
                {
                    return Err("Native interrupt identity mismatch".into());
                }
                if std::mem::replace(&mut r.interrupted, true) {
                    return Ok(());
                }
            } else if v.get("method").is_none()
                && let Some(id) = v.get("id")
                && !r.requests.remove(id)
            {
                return Err("Native request is no longer pending on this route".into());
            }
        }
        self.write_frames(&mut writer, &bytes).await
    }

    async fn write_frames(&self, writer: &mut ChildStdin, bytes: &[u8]) -> Result<(), String> {
        let cause = match tokio::time::timeout(WRITE_TIMEOUT, writer.write_all(bytes)).await {
            Ok(Ok(())) => return Ok(()),
            Ok(Err(_)) => "Native pipe write failed; delivery may be uncertain",
            Err(_) => "Native pipe write timed out; delivery may be uncertain",
        };
        self.fail_with(cause.into());
        Err(self.process_failure())
    }

    fn leased_route<'a>(
        routes: &'a mut HashMap<String, Route>,
        thread: &str,
    ) -> Result<&'a mut Route, String> {
        routes
            .get_mut(thread)
            .filter(|r| r.bound && !r.loading && r.events.is_some())
            .ok_or_else(|| "Exact native thread lease unavailable for recovery".into())
    }

    async fn recovery_writer(&self) -> Result<tokio::sync::MutexGuard<'_, ChildStdin>, String> {
        tokio::time::timeout(WRITE_TIMEOUT, self.writer.lock())
            .await
            .map_err(|_| "Native recovery could not acquire the process writer".into())
    }

    pub(super) async fn interrupt_faulted_turn(
        &self,
        thread: &str,
        turn: &str,
        cause: &str,
    ) -> Result<(), String> {
        {
            let mut routes = self.routes.lock().unwrap();
            let r = Self::leased_route(&mut routes, thread)?;
            if r.turn.as_deref() != Some(turn) {
                return Err("Faulted native turn identity mismatch".into());
            }
            r.events.as_ref().unwrap().finish(cause);
            if r.closed || r.interrupted {
                return Ok(());
            }
        }
        let mut writer = self.recovery_writer().await?;
        self.check_write(None)?;
        {
            let mut routes = self.routes.lock().unwrap();
            let r = Self::leased_route(&mut routes, thread)?;
            if r.turn.as_deref() != Some(turn) || r.events.as_ref().unwrap().failure().is_none() {
                return Err("Faulted native turn lease changed during recovery".into());
            }
            if r.closed || std::mem::replace(&mut r.interrupted, true) {
                return Ok(());
            }
        }
        // Use the process ID namespace and await only the write. Codex can
        // defer its interrupt reply until the outstanding requests settle.
        let id = self.rpc_id();
        let frame =
            json!({"id":id,"method":"turn/interrupt","params":{"threadId":thread,"turnId":turn}});
        let mut bytes = serde_json::to_vec(&frame).map_err(|_| "Protocol encoding failed")?;
        bytes.push(b'\n');
        self.write_frames(&mut writer, &bytes).await
    }

    pub(super) async fn deny_faulted_requests(
        &self,
        thread: &str,
        request: Option<&Value>,
    ) -> Result<(), String> {
        let mut writer = self.recovery_writer().await?;
        self.check_write(None)?;
        let ids = {
            let mut routes = self.routes.lock().unwrap();
            let r = Self::leased_route(&mut routes, thread)?;
            if r.events.as_ref().unwrap().failure().is_none() {
                return Err("Live native route cannot use recovery denials".into());
            }
            if r.closed {
                return Ok(());
            }
            match request {
                Some(id) => vec![id.clone()],
                None => {
                    r.denying = true;
                    r.requests.iter().cloned().collect()
                }
            }
        };
        for id in ids {
            self.check_write(None)?;
            let still_pending = {
                // Codex can resolve a request itself while we are writing
                // earlier denials. Recheck ownership before each response.
                let mut routes = self.routes.lock().unwrap();
                let r = Self::leased_route(&mut routes, thread)?;
                !r.closed && r.requests.remove(&id)
            };
            if still_pending {
                let mut bytes =
                    serde_json::to_vec(&denial(id)).map_err(|_| "Protocol encoding failed")?;
                bytes.push(b'\n');
                self.write_frames(&mut writer, &bytes).await?;
            }
        }
        Ok(())
    }

    pub(super) async fn prepare_faulted_retirement(&self, thread: &str) -> Result<(), String> {
        if !self.bound(thread)? || self.closed(thread) {
            return Ok(());
        }
        let (turn, cause) = {
            let mut routes = self.routes.lock().unwrap();
            let r = Self::leased_route(&mut routes, thread)?;
            (r.turn.clone(), r.events.as_ref().unwrap().failure())
        };
        if let Some(turn) = turn {
            let cause = cause.ok_or("Faulted native recovery cause unavailable")?;
            self.interrupt_faulted_turn(thread, &turn, &cause).await?;
        }
        self.deny_faulted_requests(thread, None).await
    }

    fn rpc_id(&self) -> String {
        format!("deck-rpc-{}", self.next.fetch_add(1, Ordering::SeqCst))
    }
    pub(super) fn register_steering(&self, route: &str, id: &str) -> Result<(), String> {
        let mut routes = self.routes.lock().unwrap();
        if !self.alive() {
            return Err(self.process_failure());
        }
        let route = routes
            .get_mut(route)
            .ok_or("Native steering route unavailable")?;
        if let Some(cause) = route.events.as_ref().and_then(|events| events.failure()) {
            return Err(cause);
        }
        if route.closed || route.events.is_none() || route.steering.is_some() {
            return Err("Native steering route is not available for a new request".into());
        }
        route.steering = Some(id.into());
        Ok(())
    }
    pub(super) fn forget_steering(&self, route: &str, id: &str) {
        if let Some(route) = self.routes.lock().unwrap().get_mut(route)
            && route.steering.as_deref() == Some(id)
        {
            route.steering = None;
        }
    }
    pub async fn request(
        &self,
        method: &str,
        params: Value,
        route: Option<&str>,
    ) -> Result<Value, String> {
        self.check_write(route)?;
        let load = matches!(method, "thread/start" | "thread/resume");
        if load {
            let mut routes = self.routes.lock().unwrap();
            let r = routes
                .get_mut(route.ok_or("Native load route missing")?)
                .ok_or("Native load route unavailable")?;
            if r.bound && (method == "thread/start" || params["threadId"].as_str() != route) {
                return Err("Loaded native route must retire before thread replacement".into());
            }
            r.loading = true;
        }
        let id = self.rpc_id();
        let (tx, rx) = oneshot::channel();
        self.pending.lock().unwrap().insert(
            id.clone(),
            Pending {
                reply: tx,
                load_route: route.filter(|_| load).map(str::to_owned),
                turn_route: route.filter(|_| method == "turn/start").map(str::to_owned),
            },
        );
        if let Err(e) = self
            .write_for(json!({"id":id,"method":method,"params":params}), route)
            .await
        {
            self.pending.lock().unwrap().remove(&id);
            if load
                && self.alive()
                && let Some(r) = self.routes.lock().unwrap().get_mut(route.unwrap())
            {
                r.loading = false;
            }
            return Err(format!("Native {method} could not send request: {e}"));
        }
        let deadline = crate::native::rpc_timeout(method);
        let result = tokio::time::timeout(deadline, rx).await;
        self.pending.lock().unwrap().remove(&id);
        match result {
            Ok(Ok(Ok(v))) => Ok(v),
            Ok(Ok(Err(cause))) => Err(format!(
                "Native {method} reply failed before acknowledgement: {cause}"
            )),
            Ok(Err(_)) => {
                self.fail_with(
                    "Native RPC reply channel closed before acknowledgement; no input replayed"
                        .into(),
                );
                Err(format!(
                    "Native {method} reply failed before acknowledgement: {}",
                    self.process_failure()
                ))
            }
            Err(_) => {
                self.fail_with(format!("Native {method} timed out after {} seconds awaiting acknowledgement; no input replayed", deadline.as_secs()));
                Err(self.process_failure())
            }
        }
    }

    fn route(&self, v: Value) -> Result<(), String> {
        if !self.alive() {
            return Ok(());
        }
        if v.get("method").is_none() {
            let id = v["id"].as_str().unwrap_or("");
            if id.starts_with("deck-steer-") {
                let mut routes = self.routes.lock().unwrap();
                if !self.alive() {
                    return Ok(());
                }
                if let Some(route) = routes
                    .values_mut()
                    .find(|r| r.steering.as_deref() == Some(id))
                {
                    route.steering = None;
                    if let Some(events) = &route.events {
                        events.enqueue(v);
                    }
                }
                return Ok(());
            }
            let pending = self.pending.lock().unwrap().remove(id);
            if let Some(pending) = pending {
                if let Some(route) = &pending.load_route {
                    // Bind the native identity before releasing the start reply.
                    if let Some(thread) = v["result"]["thread"]["id"].as_str() {
                        let mut routes = self.routes.lock().unwrap();
                        if let Some(r) = routes.get_mut(route) {
                            r.bound = true;
                            r.loading = false;
                        }
                        if thread != route {
                            if routes.contains_key(thread) {
                                let cause = "Duplicate native thread identity".to_owned();
                                drop(routes);
                                self.fail_with(cause);
                                let _ = pending.reply.send(Err(self.process_failure()));
                                return Ok(());
                            }
                            if let Some(r) = routes.remove(route) {
                                routes.insert(thread.into(), r);
                            }
                        }
                    } else if v.get("error").is_some()
                        && let Some(r) = self.routes.lock().unwrap().get_mut(route)
                    {
                        r.loading = false;
                    }
                }
                if let Some(route) = &pending.turn_route
                    && let Some(turn) = v["result"]["turn"]["id"]
                        .as_str()
                        .filter(|id| !id.is_empty())
                {
                    let mut routes = self.routes.lock().unwrap();
                    if let Some(r) = routes.get_mut(route) {
                        r.turn = Some(turn.into());
                        r.interrupted = false;
                        for (owner, id) in std::mem::take(&mut r.provisional) {
                            if owner != turn {
                                continue;
                            }
                            if routes.values().any(|route| route.requests.contains(&id)) {
                                let cause = "Duplicate acknowledged native request identity";
                                drop(routes);
                                self.fail_with(cause.into());
                                let _ = pending.reply.send(Err(self.process_failure()));
                                return Ok(());
                            }
                            routes.get_mut(route).unwrap().requests.insert(id);
                        }
                    }
                }
                let reply = if self.alive() {
                    Ok(v)
                } else {
                    Err(self.process_failure())
                };
                let _ = pending.reply.send(reply);
            }
            return Ok(()); // Late/duplicate/interrupt replies cannot become events.
        }
        let thread = v["params"]["threadId"]
            .as_str()
            .or_else(|| v["params"]["thread"]["id"].as_str());
        let request = v.get("id").cloned();
        if request.as_ref().is_some_and(|id| {
            !(id.is_i64()
                || id.is_u64()
                || id.as_str().is_some_and(|s| !s.is_empty() && s.len() <= 256))
        }) {
            return Err("Invalid native request identity; no response released".into());
        }
        {
            let mut routes = self.routes.lock().unwrap();
            if !self.alive() {
                return Ok(());
            }
            // The thread was unloaded. A reply on a recycled ID could
            // resolve a different thread's live approval.
            if request.is_some() && thread.is_some_and(|key| !routes.contains_key(key)) {
                return Ok(());
            }
            if let Some(id) = &request
                && let Some(route) = thread.and_then(|key| routes.get_mut(key))
                && route.bound
            {
                // Parked threads have no turn or authority to hold requests.
                let Some(events) = &route.events else {
                    return Ok(());
                };
                if route.turn.is_none() {
                    if let Some(turn) = v["params"]["turnId"]
                        .as_str()
                        .filter(|turn| !turn.is_empty() && turn.len() <= 256)
                    {
                        if route.provisional.len() >= MAX_ROUTE_REQUESTS {
                            events.finish("Native pre-acknowledgement request limit exceeded");
                            return Ok(());
                        }
                        route.provisional.push((turn.to_owned(), id.clone()));
                    }
                    events.enqueue(v);
                    return Ok(());
                }
            }
            // A delayed approval can reuse a currently valid RPC ID. Send
            // it to the consumer for durable stale-turn classification, but
            // never let it own a live reply or a retirement denial.
            if request.is_some()
                && let Some(route) = thread.and_then(|id| routes.get(id))
                && let Some(turn) = route.turn.as_deref()
                && v["params"]["turnId"] != turn
                && let Some(events) = &route.events
            {
                events.enqueue(v);
                return Ok(());
            }
            if let Some(id) = &request
                && routes.values().any(|route| route.requests.contains(id))
            {
                return Err(
                    "Duplicate pending native request identity; no response released".into(),
                );
            }
            if let Some(route) = thread.and_then(|id| routes.get_mut(id)) {
                if request.is_none() && v["method"] == "thread/closed" {
                    route.closed = true;
                }
                if request.is_none()
                    && v["method"] == "serverRequest/resolved"
                    && let Some(id) = v["params"].get("requestId")
                {
                    route.requests.remove(id);
                    route.provisional.retain(|(_, held)| held != id);
                }
                if let Some(events) = &route.events {
                    if request.is_some() && route.requests.len() >= MAX_ROUTE_REQUESTS {
                        events.finish(
                            "Native route pending request limit exceeded; no input replayed",
                        );
                    } else {
                        let accepted = events.enqueue(v);
                        if let Some(id) = &request
                            && (accepted || (route.bound && !route.closed && !route.denying))
                        {
                            // Even the frame which caused overload can own a
                            // pending server request. Deny it before unload.
                            route.requests.insert(id.clone());
                            return Ok(());
                        }
                        if accepted {
                            return Ok(());
                        }
                    }
                }
            }
        }
        if let Some(id) = request {
            self.rejects.try_send(id).map_err(|error| match error {
                mpsc::error::TrySendError::Full(_) => {
                    "Native rejection writer backlog exhausted; request settlement is uncertain"
                }
                mpsc::error::TrySendError::Closed(_) => {
                    "Native rejection writer closed before request settlement"
                }
            })?;
        }
        Ok(())
    }
}
impl Drop for Process {
    fn drop(&mut self) {
        self.fail();
        if let Some(reader) = self.reader.lock().unwrap().take() {
            reader.abort();
        }
        if let Some(writer) = self.reject_writer.lock().unwrap().take() {
            writer.abort();
        }
        // Retain auth exclusion if no runtime can prove process settlement.
        let owner = self.owner.lock().unwrap().take();
        if owner.is_some() {
            std::mem::forget(owner);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;
    async fn fixture_native() -> (tempfile::TempDir, Native) {
        let dir = tempfile::tempdir().unwrap();
        let binary = dir.path().join("native");
        std::fs::write(&binary, r#"#!/usr/bin/env python3
import sys,json
interrupted=set()
denied=set()
for line in sys.stdin:
 v=json.loads(line)
 if 'method' not in v:
  if 'error' in v:denied.add(v['id'])
  continue
 p=v.get('params',{})
 if v['method']=='thread/resume':
  if p['threadId']=='close':sys.exit(0)
  if p['threadId']=='stuck':continue
  p={'thread':{'id':p['threadId']}}
 if v['method']=='turn/start':
  p={'turn':{'id':'active-turn'}}
 if v['method']=='turn/interrupt':
  key=(p['threadId'],p['turnId'])
  if key in interrupted:sys.exit(23)
  interrupted.add(key)
  # The interrupt reply can depend on the client releasing an approval.
  continue
 if v['method']=='thread/unsubscribe':
  if p['threadId']=='refuse-retirement' or (
   p['threadId']=='needs-interrupt' and (
    ('needs-interrupt','active-turn') not in interrupted or
    not {'in-flight','queued','overflow'}.issubset(denied)
   )
  ):
   print(json.dumps({'id':v['id'],'error':{'code':-32600,'message':'unsettled'}}),flush=True)
   continue
  print(json.dumps({'method':'thread/closed','params':{'threadId':p['threadId']}}),flush=True)
 if v['method']=='thread/loaded/list':
  p={'data':[]}
 if v['method']=='reject':
  print(json.dumps({'id':v['id'],'error':{'code':-32600,'message':'test rejection'}}),flush=True)
  continue
 if v['method'] in ('flood','malformed'):
  for i in range(p['count']):print(json.dumps({'method':'item/started','params':{'threadId':p['threadId'],'sequence':i}}),flush=True)
 if 'request' in p:
  print(json.dumps({'id':p['request'],'method':'item/commandExecution/requestApproval','params':{'threadId':p['threadId'],'turnId':'active-turn'}}),flush=True)
 if v['method']=='denials':
  p={'denied':sorted(denied)}
 if v['method']=='malformed':
  print('{malformed',flush=True)
  continue
 if 'sibling' in p:
  print(json.dumps({'method':'item/started','params':{'threadId':p['sibling']}}),flush=True)
 if 'steering' in p:
  print(json.dumps({'id':p['steering'],'result':{'turnId':'turn'}}),flush=True)
 print(json.dumps({'id':v['id'],'result':p}),flush=True)
"#).unwrap();
        std::fs::set_permissions(&binary, std::fs::Permissions::from_mode(0o700)).unwrap();
        let native = Native::start(&binary).await.unwrap();
        (dir, native)
    }
    async fn fixture() -> (tempfile::TempDir, Arc<Process>) {
        let (dir, mut native) = fixture_native().await;
        let p = Process::start(
            native.child.take().unwrap(),
            native.input.take().unwrap(),
            native.lines.take().unwrap(),
            vec![],
            None,
        );
        native.group = None;
        (dir, p)
    }
    // Both transports must distinguish process closure from a stuck reply,
    // and the stuck path must settle within the startup budget.
    #[tokio::test]
    async fn thread_resume_reply_is_bounded_and_reports_closure_separately() {
        use std::time::Duration;
        use tokio::time::{Instant, pause, resume, timeout};

        for shared in [false, true] {
            for thread in ["close", "stuck"] {
                let (_dir, mut native) = fixture_native().await;
                if shared {
                    native.transport = Some(Arc::new(transport::Transport::start().await.unwrap()));
                    native.retain_reader().unwrap();
                }
                let params = json!({"threadId": thread});
                if thread == "stuck" {
                    pause();
                }
                let started = Instant::now();
                let error = timeout(
                    Duration::from_secs(if thread == "stuck" { 95 } else { 5 }),
                    native.request("thread/resume", params),
                )
                .await
                .expect("native request must enforce its own reply deadline")
                .unwrap_err();
                let elapsed = started.elapsed();
                if thread == "stuck" {
                    resume();
                    assert!(elapsed > Duration::from_secs(32));
                    assert!(error.contains("timed out"), "{error}");
                } else {
                    assert!(
                        error.contains("closed") || error.contains("exited"),
                        "{error}"
                    );
                }
                assert!(error.contains("thread/resume"), "{error}");
                if let Some(process) = &native.shared {
                    assert!(!process.alive());
                }
                native.terminate().await.unwrap();
            }
        }
    }
    // Protects last-route retirement against a racing new thread reservation.
    #[tokio::test]
    async fn last_route_retirement_closes_process_admission_atomically() {
        let (_dir, p) = fixture().await;
        p.reserve("last").unwrap();
        p.forget("last");
        let rejected = p.reserve("racing-load").is_err();
        p.terminate().await.unwrap();
        assert!(
            rejected,
            "new load entered a process whose last route was already retired"
        );
    }
    // Oracle: process-wide RPC IDs and explicit native thread identity route
    // events independently, even with identical per-thread tool/call identities.
    #[tokio::test]
    async fn rpc_and_event_routes_never_use_current_selection() {
        let (_dir, p) = fixture().await;
        let a = Arc::new(transport::Transport::start().await.unwrap());
        let b = Arc::new(transport::Transport::start().await.unwrap());
        let mut ar = p.attach("a", &a).unwrap();
        let mut br = p.attach("b", &b).unwrap();
        let (x, y) = tokio::join!(
            p.request("probe", json!({"marker":"a"}), None),
            p.request("probe", json!({"marker":"b"}), None)
        );
        assert_eq!(x.unwrap()["result"]["marker"], "a");
        assert_eq!(y.unwrap()["result"]["marker"], "b");
        let event = |thread: &str| json!({"method":"item/started","params":{"threadId":thread,"turnId":"same-turn","item":{"id":"same-call","type":"mcpToolCall","server":"deck-session","tool":"deck_task_list","arguments":{}}}});
        p.route(event("b")).unwrap();
        p.route(event("a")).unwrap();
        assert_eq!(ar.recv().await.unwrap()["params"]["threadId"], "a");
        assert_eq!(br.recv().await.unwrap()["params"]["threadId"], "b");
        // Steering replies carry only a request ID and turn ID. Keep them on
        // their owning route even when two threads use the same turn ID.
        let steer = |id: &str| json!({"id":id,"result":{"turnId":"same-turn"}});
        p.register_steering("a", "deck-steer-a").unwrap();
        p.register_steering("b", "deck-steer-b").unwrap();
        // Internal queue wake-up hint replies never disturb explicit steering
        // or enter either thread's mailbox.
        p.route(json!({"id":"deck-queue-hint-1","error":{"code":-32600,"message":"busy"}}))
            .unwrap();
        p.route(json!({"id":"deck-queue-hint-1","result":{"turnId":"old-turn"}}))
            .unwrap();
        assert!(ar.try_recv().is_err());
        assert!(br.try_recv().is_err());
        assert!(p.alive());
        p.route(steer("deck-steer-b")).unwrap();
        p.route(steer("deck-steer-a")).unwrap();
        assert_eq!(ar.try_recv().unwrap().unwrap()["id"], "deck-steer-a");
        assert_eq!(br.try_recv().unwrap().unwrap()["id"], "deck-steer-b");
        p.register_steering("a", "deck-steer-retired").unwrap();
        p.park("a");
        p.route(event("a")).unwrap();
        p.route(json!({"id":"late","method":"item/tool/call","params":{"threadId":"a","turnId":"same-turn"}})).unwrap();
        p.route(json!({"id":"missing","method":"item/tool/call","params":{}}))
            .unwrap();
        p.route(json!({"id":"deck-rpc-0","result":{"marker":"duplicate"}}))
            .unwrap();
        assert!(
            br.try_recv().is_err(),
            "late/unmatched/duplicate input crossed routes"
        );
        let mut resumed = p.attach("a", &a).unwrap();
        p.route(steer("deck-steer-retired")).unwrap();
        assert!(
            resumed.try_recv().is_err(),
            "idle events were accumulated for the next attempt"
        );
        p.terminate().await.unwrap();
    }
    // The RPC reply is a reader barrier while A's receiver is deliberately stalled.
    #[tokio::test]
    async fn reader_delivers_bursts_in_order_without_blocking_sibling_or_rpc() {
        let (_dir, p) = fixture().await;
        let a = Arc::new(transport::Transport::start().await.unwrap());
        let b = Arc::new(transport::Transport::start().await.unwrap());
        let mut ar = p.attach("a", &a).unwrap();
        let mut br = p.attach("b", &b).unwrap();
        for count in [255, 256, 257, 4096] {
            let steering = format!("deck-steer-{count}");
            p.register_steering("a", &steering).unwrap();
            let result = p
                .request(
                    "flood",
                    json!({"threadId":"a","count":count,"sibling":"b","steering":steering}),
                    None,
                )
                .await;
            assert!(
                result.is_ok(),
                "{count} queued frames blocked a process RPC: {result:?}"
            );
            assert_eq!(br.try_recv().unwrap().unwrap()["params"]["threadId"], "b");
            for sequence in 0..count {
                assert_eq!(
                    ar.try_recv().unwrap().unwrap()["params"]["sequence"],
                    sequence
                );
            }
            assert_eq!(ar.try_recv().unwrap().unwrap()["id"], steering);
            assert!(ar.try_recv().is_err());
        }
        p.terminate().await.unwrap();
    }

    // An actual parse failure invalidates this group, even with queued events,
    // and does not change the state of an independently owned process.
    #[tokio::test]
    async fn malformed_input_preserves_accepted_frames_first_cause_and_other_group() {
        let (_dir, p) = fixture().await;
        let (_other_dir, other) = fixture().await;
        let t = Arc::new(transport::Transport::start().await.unwrap());
        let mut ar = p.attach("a", &t).unwrap();
        let mut br = p.attach("b", &t).unwrap();
        let error = p
            .request("malformed", json!({"threadId":"a","count":256}), None)
            .await
            .unwrap_err();
        assert!(error.contains("Malformed native event"), "{error}");
        assert!(!p.loaded("a") && !p.loaded("b"));
        p.fail();
        for sequence in 0..256 {
            assert_eq!(
                ar.try_recv().unwrap().unwrap()["params"]["sequence"],
                sequence
            );
        }
        for events in [&mut ar, &mut br] {
            let error = events.try_recv().unwrap().unwrap_err();
            assert!(error.contains("Malformed native event"), "{error}");
        }
        assert_eq!(
            other
                .request("probe", json!({"marker":"still-live"}), None)
                .await
                .unwrap()["result"]["marker"],
            "still-live"
        );
        p.terminate().await.unwrap();
        other.terminate().await.unwrap();
    }

    #[tokio::test]
    async fn hard_attempt_overrun_drains_and_retires_the_loaded_thread_only() {
        let (_dir, mut native) = fixture_native().await;
        native.transport = Some(Arc::new(transport::Transport::start().await.unwrap()));
        native.retain_reader().unwrap();
        native
            .request("thread/resume", json!({"threadId":"a"}))
            .await
            .unwrap();
        let p = native.shared.clone().unwrap();
        let sibling = Arc::new(transport::Transport::start().await.unwrap());
        let mut br = p.attach("b", &sibling).unwrap();
        let count = mailbox::ROUTE_FRAMES;
        p.request("flood", json!({"threadId":"a","count":count+1}), None)
            .await
            .unwrap();
        assert!(p.alive() && !p.loaded("a") && p.loaded("b"));
        assert!(
            p.register_steering("a", "deck-steer-overrun")
                .unwrap_err()
                .contains("overloaded")
        );

        assert_eq!(
            p.request("probe", json!({"marker":"sibling"}), Some("b"))
                .await
                .unwrap()["result"]["marker"],
            "sibling"
        );
        p.route(json!({"method":"item/started","params":{"threadId":"b"}}))
            .unwrap();
        assert_eq!(br.try_recv().unwrap().unwrap()["params"]["threadId"], "b");
        for sequence in 0..count {
            assert_eq!(native.read().await.unwrap()["params"]["sequence"], sequence);
        }
        let cause = native.read().await.unwrap_err();
        assert!(cause.contains("attempt frame limit"), "{cause}");
        assert!(cause.contains("oldest_ms="), "{cause}");
        assert_eq!(native.read().await.unwrap_err(), cause);

        native.terminate().await.unwrap();
        assert!(p.alive() && p.loaded("b"));
        assert!(
            p.attach("a", &sibling).is_ok(),
            "settled route must be released"
        );
        p.terminate().await.unwrap();
    }

    #[tokio::test]
    async fn health2_parked_and_provisional_request_ids_cannot_steal_a_reply() {
        let (_dir, mut native) = fixture_native().await;
        native.transport = Some(Arc::new(transport::Transport::start().await.unwrap()));
        native.retain_reader().unwrap();
        native
            .request("thread/resume", json!({"threadId":"a"}))
            .await
            .unwrap();
        let p = native.shared.clone().unwrap();
        let sibling = Arc::new(transport::Transport::start().await.unwrap());
        let _events = p.attach("b", &sibling).unwrap();
        let approval = |thread, turn, id| {
            json!({"id":id,"method":"item/commandExecution/requestApproval",
            "params":{"threadId":thread,"turnId":turn}})
        };
        p.route(approval("b", "sibling-turn", 7)).unwrap();
        p.park("a");
        p.route(approval("a", "old", 7)).unwrap();
        native.events = None;
        native.retain_reader().unwrap();
        p.route(approval("a", "old", 7)).unwrap();
        p.route(approval("a", "old", 8)).unwrap();
        p.route(approval("a", "old", 9)).unwrap();
        p.route(approval("a", "active-turn", 8)).unwrap();
        native
            .request("turn/start", json!({"threadId":"a"}))
            .await
            .unwrap();
        p.interrupt_faulted_turn("a", "active-turn", "test failure")
            .await
            .unwrap();
        native.retire_thread().await.unwrap();
        p.route(approval("a", "old", 7)).unwrap();
        assert!(p.alive() && p.loaded("b"));
        assert_eq!(
            p.request("denials", json!({}), Some("b")).await.unwrap()["result"]["denied"],
            json!([8])
        );
        p.write_for(json!({"id":7,"result":{}}), Some("b"))
            .await
            .unwrap();
        p.terminate().await.unwrap();
    }

    #[tokio::test]
    async fn faulted_turn_interrupts_once_and_denies_its_requests_before_unload() {
        let (_dir, mut native) = fixture_native().await;
        native.transport = Some(Arc::new(transport::Transport::start().await.unwrap()));
        native.retain_reader().unwrap();
        let thread = "needs-interrupt";
        native
            .request("thread/resume", json!({"threadId":thread}))
            .await
            .unwrap();
        native
            .request("turn/start", json!({"threadId":thread}))
            .await
            .unwrap();
        let p = native.shared.clone().unwrap();
        let sibling = Arc::new(transport::Transport::start().await.unwrap());
        let mut sibling_events = p.attach("sibling", &sibling).unwrap();
        let request = |route, id| json!({"threadId":route,"request":id});
        p.request("probe", request(thread, "in-flight"), None)
            .await
            .unwrap();
        assert_eq!(native.read().await.unwrap()["id"], "in-flight");
        for id in ["in-flight", "old-only"] {
            p.route(
                json!({"id":id,"method":"item/commandExecution/requestApproval",
                "params":{"threadId":thread,"turnId":"settled-turn"}}),
            )
            .unwrap();
            assert_eq!(
                native.read().await.unwrap()["params"]["turnId"],
                "settled-turn"
            );
        }
        p.request("probe", request(thread, "queued"), None)
            .await
            .unwrap();
        p.request("probe", request("sibling", "other"), None)
            .await
            .unwrap();
        assert_eq!(sibling_events.try_recv().unwrap().unwrap()["id"], "other");
        p.request(
            "flood",
            json!({"threadId":thread,"count":mailbox::ROUTE_FRAMES-1,"request":"overflow"}),
            None,
        )
        .await
        .unwrap();
        let cause = p.route_failure(thread).unwrap();
        assert!(cause.contains("overloaded"));
        for (wrong_thread, wrong_turn) in [("sibling", "active-turn"), (thread, "other-turn")] {
            assert!(
                native
                    .interrupt_faulted_turn(wrong_thread, wrong_turn, "wrong")
                    .await
                    .is_err()
            );
        }
        tokio::time::timeout(std::time::Duration::from_secs(5), async {
            native
                .interrupt_faulted_turn(thread, "active-turn", "later error")
                .await
                .unwrap();
            native
                .interrupt_faulted_turn(thread, "active-turn", "duplicate")
                .await
                .unwrap();
            assert_eq!(p.route_failure(thread).unwrap(), cause);
            let event = native.read().await.unwrap();
            native.deny_faulted_request(&event["id"]).await.unwrap();
            native.deny_faulted_request(&json!("other")).await.unwrap();
            native.retire_thread().await.unwrap();
        })
        .await
        .expect("fault recovery must proceed without an interrupt reply");
        let result = p
            .request("denials", json!({}), Some("sibling"))
            .await
            .unwrap();
        assert_eq!(
            result["result"]["denied"],
            json!(["in-flight", "overflow", "queued"])
        );
        p.terminate().await.unwrap();
    }

    #[tokio::test]
    async fn unproven_thread_retirement_escalates_with_the_settlement_cause() {
        let (_dir, mut native) = fixture_native().await;
        native.transport = Some(Arc::new(transport::Transport::start().await.unwrap()));
        native.retain_reader().unwrap();
        native
            .request("thread/resume", json!({"threadId":"refuse-retirement"}))
            .await
            .unwrap();
        let p = native.shared.clone().unwrap();
        let sibling = Arc::new(transport::Transport::start().await.unwrap());
        let mut br = p.attach("b", &sibling).unwrap();
        drop(native.events.take());

        native.terminate().await.unwrap();
        assert!(!p.alive());
        let cause = br.try_recv().unwrap().unwrap_err();
        assert!(cause.contains("unsubscribe rejected"), "{cause}");
    }

    #[tokio::test]
    async fn saturated_mailboxes_leave_capacity_for_a_fifth_route() {
        let (_dir, p) = fixture().await;
        let a = Arc::new(transport::Transport::start().await.unwrap());
        let b = Arc::new(transport::Transport::start().await.unwrap());
        let mut busy = Vec::new();
        for index in 0..4 {
            let route = format!("busy-{index}");
            busy.push(p.attach(&route, &a).unwrap());
            let event = json!({"method":"item/started","params":{"threadId":route}});
            for _ in 0..=mailbox::ROUTE_FRAMES {
                p.route(event.clone()).unwrap();
            }
            assert!(p.route_failure(&route).unwrap().contains("overloaded"));
        }
        let mut healthy = p.attach("healthy", &b).unwrap();
        p.route(json!({"method":"item/started","params":{"threadId":"healthy"}}))
            .unwrap();
        assert_eq!(
            healthy.try_recv().unwrap().unwrap()["params"]["threadId"],
            "healthy"
        );
        assert!(p.alive());
        p.terminate().await.unwrap();
    }

    #[tokio::test]
    async fn detached_receiver_releases_process_budget_without_poisoning_sibling() {
        let (_dir, p) = fixture().await;
        let t = Arc::new(transport::Transport::start().await.unwrap());
        let busy = p.attach("busy", &t).unwrap();
        let event = json!({"method":"item/started","params":{"threadId":"busy"}});
        for _ in 0..mailbox::ROUTE_FRAMES {
            p.route(event.clone()).unwrap();
        }
        drop(busy);
        assert!(p.route_failure("busy").unwrap().contains("receiver closed"));
        p.route(event).unwrap();

        let mut healthy = p.attach("healthy", &t).unwrap();
        p.route(json!({"method":"item/started","params":{"threadId":"healthy"}}))
            .unwrap();
        assert_eq!(
            healthy.try_recv().unwrap().unwrap()["params"]["threadId"],
            "healthy"
        );
        assert!(p.alive());
        p.terminate().await.unwrap();
    }

    #[tokio::test]
    async fn byte_limit_rejects_a_large_backlog_before_the_frame_limit() {
        let (_dir, p) = fixture().await;
        let transport = Arc::new(transport::Transport::start().await.unwrap());
        let mut events = p.attach("a", &transport).unwrap();
        for sequence in 0..2 {
            p.route(json!({"method":"item/started","params":{
                "threadId":"a","sequence":sequence,"text":"x".repeat(8 * 1024 * 1024)
            }}))
            .unwrap();
        }
        assert_eq!(events.try_recv().unwrap().unwrap()["params"]["sequence"], 0);
        let cause = events.try_recv().unwrap().unwrap_err();
        assert!(cause.contains("attempt byte limit"), "{cause}");
        assert!(p.alive());
        p.terminate().await.unwrap();
    }

    #[tokio::test]
    async fn rpc_rejection_keeps_the_shared_reader_available() {
        let (_dir, mut native) = fixture_native().await;
        native.transport = Some(Arc::new(transport::Transport::start().await.unwrap()));
        native.retain_reader().unwrap();
        let cause = native.request("reject", json!({})).await.unwrap_err();
        assert!(cause.contains("reject rejected"), "{cause}");
        assert_eq!(
            native
                .request("probe", json!({"marker":"ok"}))
                .await
                .unwrap()["marker"],
            "ok"
        );
        native.terminate().await.unwrap();
    }

    #[tokio::test]
    async fn thread_close_is_ordered_and_leaves_its_sibling_active() {
        let (_dir, p) = fixture().await;
        let transport = Arc::new(transport::Transport::start().await.unwrap());
        let mut ar = p.attach("a", &transport).unwrap();
        let _br = p.attach("b", &transport).unwrap();
        p.request("thread/unsubscribe", json!({"threadId":"a"}), None)
            .await
            .unwrap();
        assert_eq!(ar.try_recv().unwrap().unwrap()["method"], "thread/closed");
        assert!(
            ar.try_recv()
                .unwrap()
                .unwrap_err()
                .contains("thread closed")
        );
        assert!(!p.loaded("a") && p.loaded("b"));
        p.terminate().await.unwrap();
    }

    // Default process reader -> retained endpoint -> fake external effect.
    // Identical calls from A and B must require each thread's trusted event;
    // parking A cannot lend B authority to A's delayed direct/managed calls.
    #[tokio::test]
    async fn thread_events_authorize_only_their_own_direct_and_managed_endpoints() {
        use axum::{
            Json, Router,
            extract::State,
            http::{HeaderMap, StatusCode},
            routing::post,
        };
        let (_dir, p) = fixture().await;
        let effects = Arc::new(Mutex::new(Vec::<String>::new()));
        let target = Router::new()
            .route(
                "/mcp",
                post(
                    |State(e): State<Arc<Mutex<Vec<String>>>>, h: HeaderMap| async move {
                        e.lock()
                            .unwrap()
                            .push(h["authorization"].to_str().unwrap().to_owned());
                        Json(json!({"result":{}}))
                    },
                ),
            )
            .route(
                "/codebase",
                post(
                    |State(e): State<Arc<Mutex<Vec<String>>>>, h: HeaderMap| async move {
                        e.lock()
                            .unwrap()
                            .push(h["authorization"].to_str().unwrap().to_owned());
                        Json(json!({"result":{}}))
                    },
                ),
            )
            .with_state(effects.clone());
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}/mcp", listener.local_addr().unwrap());
        let server = tokio::spawn(async move { axum::serve(listener, target).await.unwrap() });
        let a = Arc::new(transport::Transport::start().await.unwrap());
        let b = Arc::new(transport::Transport::start().await.unwrap());
        let _ar = p.attach("a", &a).unwrap();
        let _br = p.attach("b", &b).unwrap();
        let event = |thread: &str, server: &str| json!({"method":"item/started","params":{"threadId":thread,"turnId":"same-turn","item":{"id":"same-call","type":"mcpToolCall","server":server,"tool":"read","arguments":{}}}});
        let params = |thread: &str| json!({"name":"read","arguments":{},"_meta":{"callId":"same-call","threadId":thread,"sessionId":thread,"x-codex-turn-metadata":{"turn_id":"same-turn","thread_id":thread,"session_id":thread}}});
        async fn call(t: &transport::Transport, endpoint: &str, params: Value) -> StatusCode {
            reqwest::Client::new()
                .post(t.config["url"].as_str().unwrap().replace("/mcp", endpoint))
                .header(
                    "authorization",
                    t.config["http_headers"]["Authorization"].as_str().unwrap(),
                )
                .json(&json!({"id":1,"method":"tools/call","params":params}))
                .send()
                .await
                .unwrap()
                .status()
        }
        a.bind(&json!({"url":url,"http_headers":{"Authorization":"Bearer A"}}));
        a.arm("a");
        p.route(
            json!({"method":"turn/started","params":{"threadId":"a","turn":{"id":"same-turn"}}}),
        )
        .unwrap();
        a.confirm("a", "same-turn");
        p.route(event("a", "deck-session")).unwrap();
        assert_eq!(call(&a, "/mcp", params("a")).await, StatusCode::OK);
        a.deactivate();
        p.park("a");
        b.bind(&json!({"url":url,"http_headers":{"Authorization":"Bearer B"}}));
        b.arm("b");
        p.route(
            json!({"method":"turn/started","params":{"threadId":"b","turn":{"id":"same-turn"}}}),
        )
        .unwrap();
        b.confirm("b", "same-turn");
        p.route(event("a", "codebase-memory")).unwrap();
        assert_eq!(
            call(&a, "/codebase", params("a")).await,
            StatusCode::FORBIDDEN
        );
        assert_eq!(
            call(&b, "/codebase", params("a")).await,
            StatusCode::FORBIDDEN
        );
        p.route(event("b", "codebase-memory")).unwrap();
        assert_eq!(call(&b, "/codebase", params("b")).await, StatusCode::OK);
        assert_eq!(
            call(&b, "/codebase", params("b")).await,
            StatusCode::FORBIDDEN
        );
        let mut queued = event("b", "codebase-memory");
        queued["params"]["item"]["id"] = json!("queued");
        p.route(queued).unwrap();
        let mut rejected = event("b", "codebase-memory");
        rejected["params"]["item"]["id"] = json!("rejected");
        let filler = json!({"method":"item/started","params":{"threadId":"b"}});
        for _ in 0..mailbox::ROUTE_FRAMES - 3 {
            p.route(filler.clone()).unwrap();
        }
        p.route(rejected).unwrap();
        assert!(p.route_failure("b").unwrap().contains("overloaded"));
        for id in ["queued", "rejected"] {
            let mut denied = params("b");
            denied["_meta"]["callId"] = json!(id);
            assert_eq!(call(&b, "/codebase", denied).await, StatusCode::FORBIDDEN);
        }
        assert_eq!(*effects.lock().unwrap(), vec!["Bearer A", "Bearer B"]);
        p.terminate().await.unwrap();
        server.abort();
    }
}
