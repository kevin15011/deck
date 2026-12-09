//! Process identity, topology and descriptor management.
pub use super::imp::{
    boot_id, cloexec_socketpair, close_all_except, current_exe_metadata, current_exe_pinned, errno,
    group_members, physical_cores, session_groups, stat, zombie_starttime,
};

pub(crate) use super::imp::{pty_slave_name, reading_terminal};

#[cfg(target_os = "macos")]
pub use super::imp::pin_startup_exe;

#[cfg(target_os = "linux")]
pub(crate) use super::imp::direct_child_pids;

#[cfg(all(test, target_os = "linux"))]
pub(crate) use super::imp::parse_physical_cores;

// Compute the descriptor bound before fork so the fork child only closes fds.
pub(crate) fn fd_bound() -> libc::c_int {
    unsafe { libc::sysconf(libc::_SC_OPEN_MAX) }.clamp(1024, i32::MAX.into()) as libc::c_int
}

#[derive(Clone, Copy, Debug)]
pub struct Stat {
    pub pid: libc::pid_t,
    pub starttime: u64,
    pub zombie: bool,
    pub group: libc::pid_t,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn kernel_reports_current_process_identity() {
        let pid = std::process::id() as libc::pid_t;
        let current = stat(pid).unwrap();
        assert_eq!(current.pid, pid);
        assert!(!current.zombie);
        assert!(current.starttime > 0);
        assert_eq!(current.group, unsafe { libc::getpgrp() });
        assert!(
            group_members(current.group)
                .unwrap()
                .iter()
                .any(|member| { member.pid == pid && member.starttime == current.starttime })
        );
        assert!(uuid::Uuid::parse_str(boot_id().unwrap().trim()).is_ok());
    }
}
