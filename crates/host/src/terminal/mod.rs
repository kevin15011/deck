//! The host owns interactive PTYs. Only the authenticated browser transport
//! can attach a writer. Terminal bytes never enter the session or event store.
mod actions;
pub(crate) mod http;
pub(crate) mod pty;

use axum::body::Bytes;
use pty::{Exit, Size};
use serde::{Deserialize, Serialize};
use std::{
    collections::{HashMap, VecDeque},
    fs::File,
    io::{self, Read},
    os::fd::{AsRawFd, OwnedFd},
    path::{Path, PathBuf},
    sync::{Arc, Mutex, Weak},
    time::{Duration, Instant},
};
use tokio::{
    io::unix::AsyncFd,
    process::Child,
    sync::{Notify, Semaphore, mpsc, watch},
};
use uuid::Uuid;

const MAX_LIVE: usize = 16;
const MAX_EXITED: usize = 16;
const QUIET_TIME: Duration = Duration::from_millis(900);
const SCROLLBACK: usize = 256 * 1024;
const CHUNK: usize = 8192;
const CONFIG_FILE: &str = "terminal-config.json";

#[derive(Clone, Copy, Default, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Config {
    enabled: bool,
}

impl Config {
    fn load(dir: &Path) -> io::Result<Self> {
        const LIMIT: usize = 4096;
        let path = dir.join(CONFIG_FILE);
        // A dangling link is a broken preference, not an unset one.
        match path.symlink_metadata() {
            Err(e) if e.kind() == io::ErrorKind::NotFound && dir.is_dir() => {
                return Ok(Self { enabled: true });
            }
            Err(e) => return Err(e),
            Ok(_) => {}
        }
        if !path.metadata()?.is_file() {
            return Err(io::ErrorKind::InvalidData.into());
        }
        let mut bytes = Vec::new();
        File::open(path)?
            .take(LIMIT as u64 + 1)
            .read_to_end(&mut bytes)?;
        // Serde also accepts positional arrays for structs. Require the saved object format.
        if bytes.len() > LIMIT || !bytes.trim_ascii_start().starts_with(b"{") {
            return Err(io::ErrorKind::InvalidData.into());
        }
        serde_json::from_slice(&bytes).map_err(io::Error::other)
    }

    fn save(self, dir: &Path) -> io::Result<()> {
        let file = tempfile::NamedTempFile::new_in(dir)?;
        serde_json::to_writer(file.as_file(), &self)?;
        file.as_file().sync_all()?;
        file.persist(dir.join(CONFIG_FILE))?;
        Ok(())
    }
}

#[derive(Debug)]
enum ConfigureError {
    Busy(usize),
    Save,
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct Metadata {
    #[serde(serialize_with = "serialize_id")]
    id: Uuid,
    cwd: String,
    project_id: Option<String>,
    busy: bool,
    waiting: bool,
    exit: Option<Exit>,
    action_name: Option<String>,
}

fn serialize_id<S: serde::Serializer>(id: &Uuid, serializer: S) -> Result<S::Ok, S::Error> {
    serializer.collect_str(id)
}

struct Exited {
    metadata: Metadata,
    creator: Option<String>,
    output: Bytes,
}

#[derive(Default)]
struct State {
    config: Config,
    config_error: bool,
    stopping: bool,
    terminals: HashMap<Uuid, Arc<Terminal>>,
    exited: VecDeque<Exited>,
    notices: VecDeque<TerminalNotice>,
    actions: Vec<actions::Action>,
    actions_error: bool,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum NoticeKind {
    Waiting,
    Exited,
}

pub(crate) struct TerminalNotice {
    pub id: Uuid,
    pub device: String,
    pub project: Option<String>,
    pub kind: NoticeKind,
    pub occurrence: Uuid,
}

pub(crate) struct Inner {
    state: Mutex<State>,
    drained: Notify,
    disabled: watch::Sender<()>,
    connections: Arc<Semaphore>,
}

#[derive(Clone)]
pub(crate) struct Manager(Arc<Inner>);

impl Default for Manager {
    fn default() -> Self {
        Self(Arc::new(Inner {
            state: Mutex::new(State::default()),
            drained: Notify::new(),
            disabled: watch::channel(()).0,
            connections: Arc::new(Semaphore::new(MAX_LIVE * 2)),
        }))
    }
}

impl Manager {
    pub(crate) fn weak(&self) -> Weak<Inner> {
        Arc::downgrade(&self.0)
    }

    pub(crate) fn revoke_remote(inner: &Weak<Inner>, id: &str) {
        if let Some(inner) = inner.upgrade() {
            Self(inner).revoke_device(id);
        }
    }

    pub(crate) fn load(&self, dir: Option<&Path>) {
        let loaded = dir.map_or(Ok(Config::default()), Config::load);
        let actions = dir.map_or(Ok(Vec::new()), actions::Action::load);
        let mut state = self.0.state.lock().unwrap();
        state.actions_error = actions.is_err();
        state.actions = actions.unwrap_or_default();
        state.config_error = loaded.is_err();
        state.config = loaded.unwrap_or_default();
    }

    fn configure(
        &self,
        dir: &Path,
        config: Config,
        force: bool,
    ) -> Result<Vec<Arc<Terminal>>, ConfigureError> {
        let mut state = self.0.state.lock().unwrap();
        if !config.enabled && !force {
            let busy = state.busy_count();
            if busy > 0 {
                return Err(ConfigureError::Busy(busy));
            }
        }
        config.save(dir).map_err(|_| ConfigureError::Save)?;
        state.config = config;
        state.config_error = false;
        if config.enabled {
            return Ok(Vec::new());
        }

        state.exited.clear();
        state.notices.clear();
        self.0.disabled.send_replace(());
        let closing: Vec<_> = state.terminals.values().cloned().collect();
        for terminal in &closing {
            terminal.close(Disconnect::Silent);
        }
        Ok(closing)
    }

    fn available(state: &State) -> Result<(), Error> {
        if state.stopping {
            Err(Error::Stopping)
        } else if !state.config.enabled {
            Err(Error::Disabled)
        } else {
            Ok(())
        }
    }

    fn create(
        &self,
        cwd: PathBuf,
        project_id: Option<String>,
        size: Size,
        device: Option<String>,
        authorize: impl FnOnce() -> bool,
    ) -> Result<Metadata, Error> {
        self.spawn(cwd, project_id, size, device, None, authorize)
    }

    fn spawn(
        &self,
        cwd: PathBuf,
        project_id: Option<String>,
        size: Size,
        device: Option<String>,
        action_id: Option<Uuid>,
        authorize: impl FnOnce() -> bool,
    ) -> Result<Metadata, Error> {
        let mut state = self.0.state.lock().unwrap();
        Self::available(&state)?;
        if !authorize() {
            return Err(Error::Denied);
        }
        if state.terminals.len() >= MAX_LIVE {
            return Err(Error::Capacity);
        }
        let action = action_id
            .map(|id| {
                state
                    .actions
                    .iter()
                    .find(|action| {
                        action.id == id
                            && (action.project_id.is_none() || action.project_id == project_id)
                    })
                    .ok_or(Error::Missing)
            })
            .transpose()?;
        let started = Instant::now();
        let (master, child) = pty::spawn(&cwd, size, action.map(|action| action.command.as_str()))
            .map_err(|_| Error::Spawn)?;
        let id = Uuid::new_v4();
        let terminal = Arc::new(Terminal {
            metadata: Metadata {
                id,
                cwd: cwd.to_string_lossy().into_owned(),
                project_id,
                busy: action.is_some(),
                waiting: false,
                exit: None,
                action_name: action.map(|action| action.name.clone()),
            },
            creator: device,
            pid: child.id().expect("spawned child must have a pid") as libc::pid_t,
            master,
            state: Mutex::new(TerminalState::default()),
            changed: Notify::new(),
            done: watch::channel(None).0,
        });
        let metadata = terminal.metadata.clone();
        state.terminals.insert(id, terminal.clone());
        tokio::spawn(run(self.clone(), terminal, child, started));
        Ok(metadata)
    }

    fn list(&self) -> Result<Vec<Metadata>, Error> {
        let state = self.0.state.lock().unwrap();
        Self::available(&state)?;
        let mut items: Vec<_> = state
            .terminals
            .values()
            .filter_map(|term| term.metadata())
            .chain(state.exited.iter().map(|item| item.metadata.clone()))
            .collect();
        items.sort_unstable_by_key(|term| term.id);
        Ok(items)
    }

    pub(crate) fn take_notices(&self) -> Vec<TerminalNotice> {
        self.0.state.lock().unwrap().notices.drain(..).collect()
    }

    pub(crate) fn notice_current(&self, id: Uuid, kind: NoticeKind, occurrence: Uuid) -> bool {
        let state = self.0.state.lock().unwrap();
        if Self::available(&state).is_err() {
            return false;
        }
        match kind {
            NoticeKind::Waiting => state.terminals.get(&id).is_some_and(|term| {
                let runtime = term.state.lock().unwrap();
                runtime.closing.is_none() && runtime.waiting == Some(occurrence)
            }),
            NoticeKind::Exited => state.exited.iter().any(|item| item.metadata.id == id),
        }
    }

    fn dismiss(
        &self,
        id: Uuid,
        authorize: impl FnOnce() -> bool,
    ) -> Result<Option<Arc<Terminal>>, Error> {
        let mut state = self.0.state.lock().unwrap();
        Self::available(&state)?;
        if !authorize() {
            return Err(Error::Denied);
        }
        if let Some(index) = state.exited.iter().position(|item| item.metadata.id == id) {
            state.exited.remove(index);
            return Ok(None);
        }
        let terminal = state.terminals.get(&id).cloned().ok_or(Error::Missing)?;
        terminal.close(Disconnect::Closed);
        Ok(Some(terminal))
    }

    fn replay(&self, id: Uuid, authorize: impl FnOnce() -> bool) -> Result<(Bytes, Exit), Error> {
        let state = self.0.state.lock().unwrap();
        Self::available(&state)?;
        if !authorize() {
            return Err(Error::Denied);
        }
        state
            .exited
            .iter()
            .find(|item| item.metadata.id == id)
            .and_then(|item| Some((item.output.clone(), item.metadata.exit?)))
            .ok_or(Error::Missing)
    }

    fn clear(&self, id: Uuid, authorize: impl FnOnce() -> bool) -> Result<(), Error> {
        let mut state = self.0.state.lock().unwrap();
        Self::available(&state)?;
        if !authorize() {
            return Err(Error::Denied);
        }
        if let Some(item) = state.exited.iter_mut().find(|item| item.metadata.id == id) {
            item.output = Bytes::new();
            return Ok(());
        }
        state.terminals.get(&id).ok_or(Error::Missing)?.clear();
        Ok(())
    }

    fn get(&self, id: Uuid, authorize: impl FnOnce() -> bool) -> Result<Arc<Terminal>, Error> {
        let state = self.0.state.lock().unwrap();
        Self::available(&state)?;
        if !authorize() {
            return Err(Error::Denied);
        }
        state.terminals.get(&id).cloned().ok_or(Error::Missing)
    }

    fn attach(
        &self,
        id: Uuid,
        device: Option<String>,
        takeover: bool,
        authorize: impl FnOnce() -> bool,
    ) -> Result<(Arc<Terminal>, Attachment), Error> {
        let state = self.0.state.lock().unwrap();
        Self::available(&state)?;
        if !authorize() {
            return Err(Error::Denied);
        }
        let terminal = state.terminals.get(&id).ok_or(Error::Missing)?;
        let attachment = terminal.attach(device, takeover)?;
        Ok((terminal.clone(), attachment))
    }

    pub(crate) fn revoke_device(&self, id: &str) {
        let mut state = self.0.state.lock().unwrap();
        state
            .exited
            .retain(|item| item.creator.as_deref() != Some(id));
        state.notices.retain(|notice| notice.device != id);
        for terminal in state.terminals.values() {
            if terminal.creator.as_deref() == Some(id) {
                terminal.close(Disconnect::Silent);
            } else {
                terminal.detach_device(id);
            }
        }
    }

    pub(crate) fn busy_count(&self) -> usize {
        self.0.state.lock().unwrap().busy_count()
    }

    pub(crate) fn owned_pids(&self) -> Vec<i32> {
        self.0
            .state
            .lock()
            .unwrap()
            .terminals
            .values()
            .map(|term| term.pid)
            .collect()
    }

    pub(crate) fn shutdown(&self) {
        let mut state = self.0.state.lock().unwrap();
        state.stopping = true;
        for terminal in state.terminals.values() {
            terminal.close(Disconnect::Silent);
        }
    }

    pub(crate) async fn drain(&self) {
        loop {
            let drained = self.0.drained.notified();
            tokio::pin!(drained);
            drained.as_mut().enable();
            if self.0.state.lock().unwrap().terminals.is_empty() {
                return;
            }
            drained.await;
        }
    }
}

impl State {
    fn busy_count(&self) -> usize {
        self.terminals
            .values()
            .filter(|term| term.metadata().is_some_and(|meta| meta.busy))
            .count()
    }
}

#[derive(Clone, Copy)]
enum Error {
    Disabled,
    Stopping,
    Denied,
    Missing,
    Occupied,
    Capacity,
    Spawn,
}

struct TerminalState {
    closing: Option<Disconnect>,
    scrollback: VecDeque<u8>,
    writer: Option<Writer>,
    activity: Instant,
    waiting: Option<Uuid>,
}

impl Default for TerminalState {
    fn default() -> Self {
        Self {
            closing: None,
            scrollback: VecDeque::new(),
            writer: None,
            activity: Instant::now(),
            waiting: None,
        }
    }
}

impl State {
    fn notice(&mut self, terminal: &Terminal, kind: NoticeKind, occurrence: Uuid) {
        if let Some(device) = &terminal.creator {
            if self.notices.len() >= MAX_LIVE * 4 {
                self.notices.pop_front();
            }
            self.notices.push_back(TerminalNotice {
                id: terminal.metadata.id,
                device: device.clone(),
                project: terminal.metadata.project_id.clone(),
                kind,
                occurrence,
            });
        }
    }
}

impl TerminalState {
    fn activity(&mut self) {
        self.activity = Instant::now();
        self.waiting = None;
    }
}

struct Terminal {
    metadata: Metadata,
    creator: Option<String>,
    pid: libc::pid_t,
    master: AsyncFd<OwnedFd>,
    state: Mutex<TerminalState>,
    changed: Notify,
    done: watch::Sender<Option<Exit>>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Disconnect {
    TakenOver,
    Closed,
    Silent,
}

#[derive(Clone)]
struct Writer {
    id: Uuid,
    device: Option<String>,
    cancel: watch::Sender<Option<Disconnect>>,
    output: mpsc::Sender<Bytes>,
}

struct Attachment {
    id: Uuid,
    cancelled: watch::Receiver<Option<Disconnect>>,
    snapshot: Bytes,
    output: mpsc::Receiver<Bytes>,
}

impl Terminal {
    fn metadata(&self) -> Option<Metadata> {
        let state = self.state.lock().unwrap();
        if state.closing.is_some() {
            return None;
        }
        let foreground = pty::foreground(self.master.as_raw_fd());
        Some(Metadata {
            busy: (self.metadata.action_name.is_some() || foreground > 0 && foreground != self.pid)
                && !pty::exited(self.pid),
            waiting: state.waiting.is_some(),
            ..self.metadata.clone()
        })
    }

    fn attach(&self, device: Option<String>, takeover: bool) -> Result<Attachment, Error> {
        let mut state = self.state.lock().unwrap();
        if state.closing.is_some() {
            return Err(Error::Missing);
        }
        if state.writer.is_some() && !takeover {
            return Err(Error::Occupied);
        }
        if let Some(old) = state.writer.take() {
            old.cancel.send_replace(Some(Disconnect::TakenOver));
        }
        let (cancel, cancelled) = watch::channel(None);
        let (send, output) = mpsc::channel(8);
        let id = Uuid::new_v4();
        let snapshot = state.scrollback.iter().copied().collect::<Vec<_>>().into();
        state.writer = Some(Writer {
            id,
            device,
            cancel,
            output: send,
        });
        self.changed.notify_one();
        Ok(Attachment {
            id,
            cancelled,
            snapshot,
            output,
        })
    }

    fn detach_device(&self, device: &str) {
        self.remove_writer(|writer| writer.device.as_deref() == Some(device));
    }

    fn detach_lease(&self, id: Uuid) {
        self.remove_writer(|writer| writer.id == id);
    }

    fn remove_writer(&self, remove: impl FnOnce(&Writer) -> bool) {
        let mut state = self.state.lock().unwrap();
        if state.writer.as_ref().is_some_and(remove) {
            state
                .writer
                .take()
                .unwrap()
                .cancel
                .send_replace(Some(Disconnect::Silent));
            self.changed.notify_one();
        }
    }

    fn close(&self, reason: Disconnect) {
        let mut state = self.state.lock().unwrap();
        state.closing.get_or_insert(reason);
        if let Some(writer) = state.writer.take() {
            writer.cancel.send_replace(Some(reason));
        }
        self.changed.notify_one();
    }

    async fn wait(&self) -> Exit {
        let mut done = self.done.subscribe();
        done.wait_for(Option::is_some).await.unwrap().unwrap()
    }

    fn clear(&self) {
        self.state.lock().unwrap().scrollback.clear();
    }

    fn resize(&self, lease: Uuid, size: Size) -> io::Result<()> {
        let state = self.state.lock().unwrap();
        if size.valid()
            && state
                .writer
                .as_ref()
                .is_some_and(|writer| writer.id == lease)
        {
            pty::resize(self.master.as_raw_fd(), size)?;
        }
        Ok(())
    }

    async fn input(&self, lease: Uuid, mut bytes: &[u8]) -> io::Result<()> {
        while !bytes.is_empty() {
            let mut ready = self.master.writable().await?;
            let mut state = self.state.lock().unwrap();
            if state
                .writer
                .as_ref()
                .is_none_or(|writer| writer.id != lease)
            {
                return Ok(());
            }
            match ready.try_io(|fd| pty::write(fd.as_raw_fd(), bytes)) {
                Ok(Ok(n)) if n > 0 => {
                    state.activity();
                    bytes = &bytes[n..];
                }
                Ok(Err(e)) if e.kind() == io::ErrorKind::Interrupted => continue,
                Ok(Err(e)) => return Err(e),
                Ok(Ok(_)) => return Err(io::ErrorKind::WriteZero.into()),
                Err(_) => (),
            }
        }
        Ok(())
    }
}

fn retain(scrollback: &mut VecDeque<u8>, bytes: &[u8]) {
    let bytes = &bytes[bytes.len().saturating_sub(SCROLLBACK)..];
    let discard = (scrollback.len() + bytes.len()).saturating_sub(SCROLLBACK);
    scrollback.drain(..discard);
    scrollback.extend(bytes);
}

async fn read_output(terminal: &Terminal, writer: Option<Writer>) -> io::Result<bool> {
    let (lease, permit) = match writer {
        Some(writer) => match writer.output.reserve_owned().await {
            Ok(permit) => (Some(writer.id), Some(permit)),
            // The socket drop guard will remove the disconnected lease.
            Err(_) => return std::future::pending().await,
        },
        None => (None, None),
    };
    // Reserve channel capacity before reading. If the socket stalls, leave
    // output in the kernel so the producing process sees real backpressure.
    let mut ready = terminal.master.readable().await?;
    let mut state = terminal.state.lock().unwrap();
    if state.closing.is_some() || state.writer.as_ref().map(|writer| writer.id) != lease {
        return Ok(true);
    }
    let mut buffer = [0; CHUNK];
    let result = ready.try_io(|fd| pty::read(fd.as_raw_fd(), &mut buffer));
    match result {
        Ok(Ok(0)) => Ok(false),
        Ok(Ok(n)) => {
            let bytes = &buffer[..n];
            state.activity();
            retain(&mut state.scrollback, bytes);
            if let Some(permit) = permit {
                permit.send(Bytes::copy_from_slice(bytes));
            }
            Ok(true)
        }
        Ok(Err(error)) if error.kind() != io::ErrorKind::Interrupted => Err(error),
        _ => Ok(true),
    }
}

async fn run(manager: Manager, terminal: Arc<Terminal>, mut child: Child, started: Instant) {
    let mut tick = tokio::time::interval(Duration::from_millis(200));
    tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    let mut killed_groups = None;
    loop {
        let writer = {
            let state = terminal.state.lock().unwrap();
            if state.closing.is_some() {
                break;
            }
            state.writer.clone()
        };
        tokio::select! {
            _ = terminal.changed.notified() => (),
            _ = tick.tick(), if killed_groups.is_none() => {
                if pty::exited(terminal.pid) {
                    killed_groups = Some(pty::kill_session(terminal.master.as_raw_fd(), terminal.pid));
                } else {
                    manager.sample_waiting(&terminal);
                }
            }
            result = read_output(&terminal, writer) => {
                if !matches!(result, Ok(true)) { break; }
            }
        }
    }
    let groups = killed_groups
        .unwrap_or_else(|| pty::kill_session(terminal.master.as_raw_fd(), terminal.pid));
    let status = pty::reap_shell(terminal.master.as_raw_fd(), &mut child).await.ok();
    let exit = Exit::new(status, started.elapsed());
    // Bound settlement time across all the groups in the PTY. Settle the
    // tracked shell first so time spent on other jobs cannot delay untracking.
    let _ = tokio::time::timeout(Duration::from_secs(1), async {
        let _ = crate::native::reap_group(terminal.pid as u32).await;
        for group in groups.into_iter().filter(|group| *group != terminal.pid) {
            let _ = crate::native::reap_group(group as u32).await;
        }
    })
    .await;
    {
        let mut host = manager.0.state.lock().unwrap();
        let mut state = terminal.state.lock().unwrap();
        if state.closing.is_none() && Manager::available(&host).is_ok() {
            let metadata = Metadata {
                busy: false,
                waiting: false,
                exit: Some(exit),
                ..terminal.metadata.clone()
            };
            if host.exited.len() >= MAX_EXITED {
                host.exited.pop_front();
            }
            host.exited.push_back(Exited {
                metadata,
                creator: terminal.creator.clone(),
                output: std::mem::take(&mut state.scrollback)
                    .into_iter()
                    .collect::<Vec<_>>()
                    .into(),
            });
            host.notice(&terminal, NoticeKind::Exited, Uuid::new_v4());
        }
        state.closing.get_or_insert(Disconnect::Silent);
        terminal.done.send_replace(Some(exit));
        // Dropping the last sender preserves the ordering of output and exit.
        state.writer.take();
        host.terminals.remove(&terminal.metadata.id);
    }
    manager.0.drained.notify_waiters();
}

impl Manager {
    fn sample_waiting(&self, terminal: &Terminal) {
        // Keep lock order consistent with close, revoke, and exit. Sample the
        // foreground process only once the terminal has been quiet.
        let mut host = self.0.state.lock().unwrap();
        let mut state = terminal.state.lock().unwrap();
        if state.closing.is_some() || state.activity.elapsed() < QUIET_TIME {
            return;
        }
        let master = terminal.master.as_raw_fd();
        let foreground = pty::foreground(master);
        let waiting = foreground > 0
            && (foreground != terminal.pid || terminal.metadata.action_name.is_some())
            && pty::reading_terminal(master, foreground);
        if waiting && state.waiting.is_none() {
            let occurrence = Uuid::new_v4();
            state.waiting = Some(occurrence);
            host.notice(terminal, NoticeKind::Waiting, occurrence);
        } else if !waiting {
            state.waiting = None;
        }
    }
}

#[cfg(test)]
mod tests;
