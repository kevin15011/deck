//! Ownership of private process groups created by Deck.
use libc::pid_t;
use std::{io, os::unix::process::CommandExt, process::Command};

#[derive(Clone, Copy)]
pub(crate) enum SessionOrder {
    BeforeDeathSignal,
    AfterDeathSignal,
}

pub(crate) fn own(cmd: &mut Command, signal: libc::c_int) -> io::Result<()> {
    configure(cmd, signal, None)
}

// A process group leader cannot call setsid. Terminal launchers establish
// ownership through the new session instead, preserving their Linux ordering.
pub(crate) fn own_session(
    cmd: &mut Command,
    signal: libc::c_int,
    order: SessionOrder,
) -> io::Result<()> {
    configure(cmd, signal, Some(order))
}

fn configure(
    cmd: &mut Command,
    signal: libc::c_int,
    session: Option<SessionOrder>,
) -> io::Result<()> {
    #[cfg(target_os = "linux")]
    super::linux::enable_subreaper()?;
    let parent = std::process::id() as pid_t;
    #[cfg(target_os = "macos")]
    let _ = signal;

    // Only async-signal-safe operations may run in this hook.
    unsafe {
        cmd.pre_exec(move || {
            match session {
                None => checked(libc::setpgid(0, 0))?,
                Some(SessionOrder::BeforeDeathSignal) => checked(libc::setsid())?,
                Some(SessionOrder::AfterDeathSignal) => {}
            }
            #[cfg(target_os = "linux")]
            super::linux::parent_death_signal(signal)?;
            if libc::getppid() != parent {
                return Err(io::Error::from_raw_os_error(libc::ESRCH));
            }
            if matches!(session, Some(SessionOrder::AfterDeathSignal)) {
                checked(libc::setsid())?;
            }
            #[cfg(target_os = "macos")]
            lifeline::track(libc::getpid())?;
            Ok(())
        });
    }
    Ok(())
}

fn checked(result: libc::c_int) -> io::Result<()> {
    if result < 0 {
        Err(io::Error::last_os_error())
    } else {
        Ok(())
    }
}

// On macOS the lock covers each complete pre-exec request and acknowledgement.
// It is held by the parent, and the child uses the inherited socket directly.
pub(crate) fn spawn(cmd: &mut Command) -> io::Result<std::process::Child> {
    serialized(|| cmd.spawn())
}

pub(crate) fn spawn_async(cmd: &mut tokio::process::Command) -> io::Result<tokio::process::Child> {
    serialized(|| cmd.spawn())
}

fn serialized<T>(spawn: impl FnOnce() -> io::Result<T>) -> io::Result<T> {
    #[cfg(target_os = "macos")]
    let _guard = lifeline::SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    spawn()
}

pub(crate) fn group_absent(pgid: pid_t) -> io::Result<bool> {
    if pgid <= 1 {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    match unsafe { libc::kill(-pgid, 0) } {
        0 => Ok(false),
        _ => match io::Error::last_os_error() {
            error if error.raw_os_error() == Some(libc::ESRCH) => Ok(true),
            error if error.raw_os_error() == Some(libc::EPERM) => Ok(false),
            error => Err(error),
        },
    }
}

pub(crate) fn untrack(pgid: pid_t) {
    #[cfg(target_os = "macos")]
    lifeline::untrack(pgid);
    #[cfg(target_os = "linux")]
    let _ = pgid;
}

/// Called by the binary before starting any runtime threads.
pub fn init() -> io::Result<()> {
    #[cfg(target_os = "macos")]
    lifeline::init()?;
    Ok(())
}

#[cfg(any(target_os = "macos", test))]
mod protocol {
    use libc::pid_t;

    pub(super) const FRAME_SIZE: usize = 12;

    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub(super) enum Message {
        Track { pgid: pid_t, start: u64 },
        Untrack(pid_t),
    }

    impl Message {
        pub(super) fn encode(self) -> [u8; FRAME_SIZE] {
            let (pgid, start) = match self {
                Self::Track { pgid, start } => (pgid, start),
                Self::Untrack(pgid) => (-pgid, 0),
            };
            let mut frame = [0; FRAME_SIZE];
            frame[..4].copy_from_slice(&pgid.to_ne_bytes());
            frame[4..].copy_from_slice(&start.to_ne_bytes());
            frame
        }

        pub(super) fn decode(frame: [u8; FRAME_SIZE]) -> Option<Self> {
            let pgid = pid_t::from_ne_bytes(frame[..4].try_into().ok()?);
            let start = u64::from_ne_bytes(frame[4..].try_into().ok()?);
            match (pgid, start) {
                (2.., 1..) => Some(Self::Track { pgid, start }),
                (i32::MIN..=-2, 0) => Some(Self::Untrack(pgid.checked_neg()?)),
                _ => None,
            }
        }
    }

    /// Accumulate one frame across short reads, keeping every partial read
    /// separate from the table of identities eligible for cleanup.
    #[derive(Default)]
    pub(super) struct Frame {
        bytes: [u8; FRAME_SIZE],
        used: usize,
    }

    impl Frame {
        pub(super) fn remaining(&mut self) -> &mut [u8] {
            &mut self.bytes[self.used..]
        }

        pub(super) fn advance(&mut self, count: usize) -> Option<Option<Message>> {
            self.used += count;
            if self.used != FRAME_SIZE {
                return None;
            }
            self.used = 0;
            Some(Message::decode(self.bytes))
        }
    }

    #[cfg(test)]
    #[test]
    fn fragmented_frames_only_dispatch_complete_valid_messages() {
        let track = Message::Track {
            pgid: 124,
            start: u64::MAX,
        };
        let remove = Message::Untrack(124);
        let mut frame = Frame::default();
        for message in [track, remove] {
            let bytes = message.encode();
            for (index, byte) in bytes.into_iter().enumerate() {
                frame.remaining()[0] = byte;
                let result = frame.advance(1);
                assert_eq!(result, (index == FRAME_SIZE - 1).then_some(Some(message)));
            }
        }
        frame.remaining().fill(0);
        assert_eq!(frame.advance(FRAME_SIZE), Some(None));
        let mut invalid = remove.encode();
        invalid[..4].copy_from_slice(&i32::MIN.to_ne_bytes());
        assert_eq!(Message::decode(invalid), None);
    }
}

#[cfg(target_os = "macos")]
mod lifeline {
    use super::{
        checked, group_absent,
        protocol::{Frame, Message},
    };
    use crate::platform::{
        macos::{group_has_live_members_since, stat_noalloc},
        process::{cloexec_socketpair, close_all_except, errno, fd_bound},
    };
    use std::{
        io,
        os::fd::{AsRawFd, FromRawFd, OwnedFd, RawFd},
        sync::{Mutex, OnceLock},
    };

    const CAPACITY: usize = 8192;
    static HOST: OnceLock<OwnedFd> = OnceLock::new();
    pub(super) static SERIAL: Mutex<()> = Mutex::new(());

    pub(super) fn init() -> io::Result<()> {
        if HOST.get().is_none() {
            let (host, _) = start()?;
            HOST.set(host)
                .map_err(|_| io::Error::from_raw_os_error(libc::EALREADY))?;
        }
        Ok(())
    }

    fn start() -> io::Result<(OwnedFd, libc::pid_t)> {
        let [receive, send] = cloexec_socketpair()?;
        let receive = unsafe { OwnedFd::from_raw_fd(receive) };
        let send = unsafe { OwnedFd::from_raw_fd(send) };
        let fd = receive.as_raw_fd();
        let bound = fd_bound();
        let enabled = 1i32;
        unsafe {
            for socket in [fd, send.as_raw_fd()] {
                checked(libc::setsockopt(
                    socket,
                    libc::SOL_SOCKET,
                    libc::SO_NOSIGPIPE,
                    (&enabled as *const i32).cast(),
                    size_of::<i32>() as libc::socklen_t,
                ))?;
            }
            let pid = libc::fork();
            checked(pid)?;
            if pid == 0 {
                // Leave the host's foreground group and close inherited handles
                // before entering the syscall-only keeper loop.
                if libc::setpgid(0, 0) != 0 {
                    libc::_exit(1);
                }
                close_all_except(&[fd], bound);
                keep(fd);
            }
            Ok((send, pid))
        }
    }

    pub(super) fn track(pgid: libc::pid_t) -> io::Result<()> {
        // Rust unit tests embed the library without entering the binary's main.
        let Some(host) = HOST.get() else {
            return Ok(());
        };
        let stat = stat_noalloc(pgid)?;
        exchange(
            host.as_raw_fd(),
            Message::Track {
                pgid,
                start: stat.starttime,
            },
        )
    }

    pub(super) fn untrack(pgid: libc::pid_t) {
        let Some(host) = HOST.get() else { return };
        let _guard = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
        // A late cleanup must not remove an identity installed by a newer spawn.
        if matches!(group_absent(pgid), Ok(true)) {
            let _ = exchange(host.as_raw_fd(), Message::Untrack(pgid));
        }
    }

    fn exchange(fd: RawFd, message: Message) -> io::Result<()> {
        let frame = message.encode();
        let mut sent = 0;
        while sent < frame.len() {
            let n = unsafe { libc::write(fd, frame[sent..].as_ptr().cast(), frame.len() - sent) };
            if n > 0 {
                sent += n as usize;
            } else if n == 0 || errno() != libc::EINTR {
                return Err(io::Error::from_raw_os_error(libc::EIO));
            }
        }
        let mut ack = 0u8;
        loop {
            let n = unsafe { libc::read(fd, (&mut ack as *mut u8).cast(), 1) };
            match (n, ack) {
                (1, 1) => return Ok(()),
                (1, _) => return Err(io::Error::from_raw_os_error(libc::ENOSPC)),
                (-1, _) if errno() == libc::EINTR => continue,
                _ => return Err(io::Error::from_raw_os_error(libc::EIO)),
            }
        }
    }

    fn leader_is_live(pgid: libc::pid_t, start: u64) -> io::Result<bool> {
        match stat_noalloc(pgid) {
            Ok(stat) if stat.group == pgid && stat.starttime == start => Ok(!stat.zombie),
            Err(error)
                if error.kind() == io::ErrorKind::NotFound
                    || error.raw_os_error() == Some(libc::ESRCH) =>
            {
                Ok(false)
            }
            _ => Err(io::Error::from_raw_os_error(libc::ESTALE)),
        }
    }

    fn matches_group(pgid: libc::pid_t, start: u64) -> bool {
        match leader_is_live(pgid, start) {
            Ok(true) => true,
            Ok(false) => {
                group_has_live_members_since(pgid, start).unwrap_or(false)
                    && leader_is_live(pgid, start).is_ok()
            }
            Err(_) => false,
        }
    }

    // After fork, only fixed stack storage and direct syscall wrappers are
    // permitted. A partial frame cannot alter registrations.
    unsafe fn keep(fd: RawFd) -> ! {
        let mut groups = [(0, 0); CAPACITY];
        let mut count = 0;
        let mut frame = Frame::default();
        loop {
            let buffer = frame.remaining();
            let n = unsafe { libc::read(fd, buffer.as_mut_ptr().cast(), buffer.len()) };
            if n < 0 && errno() == libc::EINTR {
                continue;
            }
            if n <= 0 {
                break;
            }
            let Some(message) = frame.advance(n as usize) else {
                continue;
            };
            let ack = match message {
                Some(Message::Track { pgid, start }) => {
                    let slot = groups[..count].iter().position(|&(group, _)| group == pgid);
                    let slot = slot.or_else(|| {
                        if count == groups.len() {
                            // An exec failure can leave a registration behind.
                            // Reclaim stale entries when capacity is reached.
                            groups
                                .iter()
                                .position(|&(group, _)| matches!(group_absent(group), Ok(true)))
                        } else {
                            count += 1;
                            Some(count - 1)
                        }
                    });
                    if let Some(slot) = slot {
                        groups[slot] = (pgid, start);
                        1u8
                    } else {
                        0
                    }
                }
                Some(Message::Untrack(pgid)) => {
                    if let Some(slot) = groups[..count].iter().position(|&(group, _)| group == pgid)
                    {
                        count -= 1;
                        groups[slot] = groups[count];
                    }
                    1
                }
                None => 0,
            };
            loop {
                let written = unsafe { libc::write(fd, (&ack as *const u8).cast(), 1) };
                if written == 1 || errno() != libc::EINTR {
                    break;
                }
            }
        }
        for &(pgid, start) in &groups[..count] {
            if matches_group(pgid, start) {
                unsafe {
                    libc::kill(-pgid, libc::SIGKILL);
                }
            }
        }
        unsafe { libc::_exit(0) }
    }

    #[cfg(test)]
    mod tests {
        use super::*;
        use std::os::unix::process::{CommandExt, ExitStatusExt};

        #[test]
        fn eof_kills_descendants_after_the_leader_becomes_a_zombie_or_is_reaped() {
            for reap_leader in [false, true] {
                let (host, keeper) = start().unwrap();
                let spawn = |pgid| {
                    std::process::Command::new("/bin/sleep")
                        .arg("30")
                        .process_group(pgid)
                        .spawn()
                        .unwrap()
                };
                let mut leader = spawn(0);
                let pgid = leader.id() as libc::pid_t;
                let start = stat_noalloc(pgid).unwrap().starttime;
                let mut member = spawn(pgid);
                exchange(host.as_raw_fd(), Message::Track { pgid, start }).unwrap();
                leader.kill().unwrap();
                if reap_leader {
                    leader.wait().unwrap();
                } else {
                    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
                    while !stat_noalloc(pgid).unwrap().zombie {
                        assert!(std::time::Instant::now() < deadline);
                        std::thread::yield_now();
                    }
                }

                let member_start = stat_noalloc(member.id() as libc::pid_t).unwrap().starttime;
                assert!(!group_has_live_members_since(pgid, member_start + 1).unwrap());
                drop(host);
                assert_eq!(
                    unsafe { libc::waitpid(keeper, std::ptr::null_mut(), 0) },
                    keeper
                );
                let deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
                let status = loop {
                    let status = member.try_wait().unwrap();
                    if status.is_some() || std::time::Instant::now() >= deadline {
                        break status;
                    }
                    std::thread::yield_now();
                };
                let _ = member.kill();
                member.wait().unwrap();
                leader.wait().unwrap();
                assert_eq!(
                    status.and_then(|status| status.signal()),
                    Some(libc::SIGKILL)
                );
            }
        }

        #[test]
        fn eof_kills_matching_group_and_skips_reused_or_removed_groups() {
            let (host, keeper) = start().unwrap();
            let mut children = Vec::new();
            for index in 0..3 {
                let child = std::process::Command::new("/bin/sleep")
                    .arg("30")
                    .process_group(0)
                    .spawn()
                    .unwrap();
                let pgid = child.id() as libc::pid_t;
                children.push(child);
                let start = stat_noalloc(pgid).unwrap().starttime;
                exchange(
                    host.as_raw_fd(),
                    Message::Track {
                        pgid,
                        start: if index == 1 { start - 1 } else { start },
                    },
                )
                .unwrap();
                if index == 2 {
                    exchange(host.as_raw_fd(), Message::Untrack(pgid)).unwrap();
                }
            }
            drop(host);
            assert_eq!(
                unsafe { libc::waitpid(keeper, std::ptr::null_mut(), 0) },
                keeper
            );
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
            let tracked_status = loop {
                let status = children[0].try_wait().unwrap();
                if status.is_some() || std::time::Instant::now() >= deadline {
                    break status;
                }
                std::thread::yield_now();
            };
            let reused_status = children[1].try_wait().unwrap();
            let removed_status = children[2].try_wait().unwrap();
            for child in &mut children {
                let _ = child.kill();
                let _ = child.wait();
            }
            assert_eq!(
                tracked_status.and_then(|status| status.signal()),
                Some(libc::SIGKILL)
            );
            assert!(reused_status.is_none());
            assert!(removed_status.is_none());
        }
    }
}

/// Keep only stdin, stdout and stderr across exec, including when Deck
/// itself inherited descriptors without FD_CLOEXEC.
pub(crate) fn private_stdio(cmd: &mut Command) {
    let bound = super::process::fd_bound();
    // SAFETY: only async-signal-safe descriptor operations run after fork.
    unsafe { cmd.pre_exec(move || super::imp::private_stdio(bound)); }
}

/// Runs between fork and exec, so it may only make async-signal-safe calls.
pub(super) fn mark_private(bound: libc::c_int) -> std::io::Result<()> {
    for fd in 3..bound {
        if unsafe { libc::fcntl(fd, libc::F_SETFD, libc::FD_CLOEXEC) } < 0 {
            let error = std::io::Error::last_os_error();
            if error.raw_os_error() != Some(libc::EBADF) {
                return Err(error);
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod private_stdio_tests {
    use super::*;

    #[test]
    fn descriptor_walk_keeps_only_stdio() {
        let bound = super::super::process::fd_bound();
        let inherited = |walk: bool| {
            let mut cmd = Command::new("/bin/sh");
            cmd.args(["-c", "test -e /dev/fd/2 && test -e /dev/fd/200"]);
            // SAFETY: only async-signal-safe descriptor operations run after fork.
            unsafe {
                cmd.pre_exec(move || {
                    if libc::dup2(2, 200) < 0 {
                        return Err(std::io::Error::last_os_error());
                    }
                    if walk { mark_private(bound) } else { Ok(()) }
                });
            }
            cmd.status().unwrap().success()
        };
        assert!(inherited(false));
        assert!(!inherited(true));
    }
}
