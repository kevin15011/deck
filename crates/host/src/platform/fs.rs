//! Descriptor-relative filesystem operations.
use std::{
    ffi::{CString, OsStr},
    fs::{File, Metadata},
    io,
    os::unix::{ffi::OsStrExt, fs::MetadataExt},
    path::{Component, Path, PathBuf},
};

pub use super::imp::{
    ReadDir, current_path, exec_path, external_path, read_dir_fd, real_path, resolve_system_prefix,
    unix_socket_registered,
};
pub(crate) use super::imp::{pin_entry, read_pinned, read_pinned_link};

#[cfg(target_os = "macos")]
pub(crate) use super::imp::{has_empty_acl, open_trust_candidate};

pub(crate) fn name(value: &OsStr) -> io::Result<CString> {
    if !matches!(
        Path::new(value).components().next(),
        Some(Component::Normal(_))
    ) || value.as_bytes().contains(&b'/')
    {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    CString::new(value.as_bytes()).map_err(|_| io::ErrorKind::InvalidInput.into())
}

pub fn child_path(dir: &File, entry: impl AsRef<OsStr>) -> io::Result<PathBuf> {
    let entry = entry.as_ref();
    name(entry)?;
    Ok(current_path(dir)?.join(entry))
}

/// Atomically swap two existing siblings. Never degrade to a clobbering rename.
pub(crate) fn exchange(dir: &File, a: &std::ffi::CStr, b: &std::ffi::CStr) -> io::Result<()> {
    use std::os::fd::AsRawFd;
    let fd = dir.as_raw_fd();
    #[cfg(target_os = "linux")]
    let result = unsafe {
        libc::syscall(
            libc::SYS_renameat2,
            fd,
            a.as_ptr(),
            fd,
            b.as_ptr(),
            libc::RENAME_EXCHANGE,
        )
    };
    #[cfg(target_os = "macos")]
    let result = unsafe { libc::renameatx_np(fd, a.as_ptr(), fd, b.as_ptr(), libc::RENAME_SWAP) };
    if result == 0 {
        Ok(())
    } else {
        Err(io::Error::last_os_error())
    }
}

pub fn rename_noreplace(
    old_dir: &File,
    old_name: &std::ffi::CStr,
    new_dir: &File,
    new_name: &std::ffi::CStr,
) -> io::Result<()> {
    super::imp::rename_noreplace(old_dir, old_name, new_dir, new_name)
}

pub fn open_beneath(dir: &File, entry: &OsStr, flags: i32, same_mount: bool) -> io::Result<File> {
    super::imp::open_beneath(dir, &name(entry)?, flags, same_mount)
}

pub fn probe_entry(dir: &File, entry: &OsStr, same_mount: bool) -> io::Result<EntryMetadata> {
    super::imp::probe_entry(dir, &name(entry)?, same_mount)
}

pub(crate) fn probe_walk(
    dir: &File,
    entry: &OsStr,
    same_mount: bool,
) -> io::Result<(EntryMetadata, Option<File>)> {
    super::imp::probe_walk(dir, &name(entry)?, same_mount)
}

/// The metadata needed by inventory and deletion checks. On Darwin it comes
/// directly from an entry stat, including for nodes that cannot safely be opened.
#[derive(Clone, Copy)]
pub struct EntryMetadata {
    pub dev: u64,
    pub ino: u64,
    pub mode: u32,
    pub uid: u32,
    pub len: u64,
    pub modified: (i64, i64),
    pub changed: (i64, i64),
    pub links: u64,
    pub blocks: u64,
}

impl From<&Metadata> for EntryMetadata {
    fn from(meta: &Metadata) -> Self {
        Self {
            dev: meta.dev(),
            ino: meta.ino(),
            mode: meta.mode(),
            uid: meta.uid(),
            len: meta.len(),
            modified: (meta.mtime(), meta.mtime_nsec()),
            changed: (meta.ctime(), meta.ctime_nsec()),
            links: meta.nlink(),
            blocks: meta.blocks(),
        }
    }
}

impl EntryMetadata {
    pub fn is_dir(&self) -> bool {
        self.mode & libc::S_IFMT as u32 == libc::S_IFDIR as u32
    }

    pub fn is_file(&self) -> bool {
        self.mode & libc::S_IFMT as u32 == libc::S_IFREG as u32
    }

    pub fn is_symlink(&self) -> bool {
        self.mode & libc::S_IFMT as u32 == libc::S_IFLNK as u32
    }

    pub fn is_socket(&self) -> bool {
        self.mode & libc::S_IFMT as u32 == libc::S_IFSOCK as u32
    }
}

/// Only resolve links inside leading root-owned directories without group or other write access.
/// The platform lookup must reject access granted through extended ACLs.
/// Walk a trusted target again from the root before accepting another link.
#[cfg(any(target_os = "macos", test))]
pub(super) fn resolve_prefix_with(
    path: &Path,
    lookup: impl Fn(&Path) -> Option<PrefixEntry>,
) -> PathBuf {
    if !path.is_absolute()
        || path
            .components()
            .skip(1)
            .any(|part| !matches!(part, Component::Normal(_)))
    {
        return path.to_owned();
    }
    let mut resolved = path.to_owned();
    for _ in 0..32 {
        let mut prefix = PathBuf::from("/");
        if !matches!(lookup(&prefix), Some(PrefixEntry::Directory { uid: 0, mode }) if mode & 0o022 == 0)
        {
            break;
        }
        let mut parts = resolved.components();
        parts.next();
        let mut rewrite = None;
        while let Some(part) = parts.next() {
            let candidate = prefix.join(part);
            match lookup(&candidate) {
                Some(PrefixEntry::Directory { uid: 0, mode }) if mode & 0o022 == 0 => {
                    prefix = candidate;
                }
                Some(PrefixEntry::Symlink { uid: 0, target }) => {
                    let target = prefix.join(target);
                    // Darwin's system aliases use normal, relative or absolute targets.
                    if target
                        .components()
                        .skip(1)
                        .any(|p| !matches!(p, Component::Normal(_)))
                    {
                        return resolved;
                    }
                    rewrite = Some(target.join(parts.as_path()));
                    break;
                }
                _ => return resolved,
            }
        }
        match rewrite {
            Some(path) => resolved = path,
            None => return resolved,
        }
    }
    // Keep the caller's descriptor walk fail-closed on cycles or an untrusted root.
    path.to_owned()
}

#[cfg(any(target_os = "macos", test))]
pub(super) enum PrefixEntry {
    Directory { uid: u32, mode: u32 },
    Symlink { uid: u32, target: PathBuf },
}

#[cfg(test)]
mod tests {
    use super::{PrefixEntry::*, *};

    #[test]
    fn resolves_only_trusted_leading_system_links() {
        let lookup = |path: &Path| match path.to_str()? {
            "/" | "/private" | "/private/var" => Some(Directory {
                uid: 0,
                mode: 0o755,
            }),
            "/var" => Some(Symlink {
                uid: 0,
                target: "private/var".into(),
            }),
            "/private/var/tmp" => Some(Symlink {
                uid: 0,
                target: "/private/tmp".into(),
            }),
            "/private/tmp/user" => Some(Directory {
                uid: 501,
                mode: 0o700,
            }),
            "/private/tmp/user/link" | "/shared/link" => Some(Symlink {
                uid: 0,
                target: "/elsewhere".into(),
            }),
            "/shared" => Some(Directory {
                uid: 0,
                mode: 0o775,
            }),
            "/user-link" => Some(Symlink {
                uid: 501,
                target: "/elsewhere".into(),
            }),
            _ => None,
        };
        assert_eq!(
            resolve_prefix_with(Path::new("/var/tmp/user/link/file"), lookup),
            Path::new("/private/tmp/user/link/file")
        );
        for path in ["/user/var/tmp", "/shared/link/file", "/user-link/file"] {
            assert_eq!(
                resolve_prefix_with(Path::new(path), lookup),
                Path::new(path)
            );
        }
    }

    #[test]
    fn leaves_cycles_and_parent_components_for_the_no_follow_walk() {
        let lookup = |path: &Path| match path.to_str()? {
            "/" => Some(Directory {
                uid: 0,
                mode: 0o755,
            }),
            "/tmp" => Some(Symlink {
                uid: 0,
                target: "var".into(),
            }),
            "/var" => Some(Symlink {
                uid: 0,
                target: "tmp".into(),
            }),
            _ => None,
        };
        for path in ["/tmp/item", "/tmp/../var"] {
            assert_eq!(
                resolve_prefix_with(Path::new(path), lookup),
                Path::new(path)
            );
        }
    }

    #[test]
    fn entry_probes_handle_unopenable_nodes_and_publication_does_not_replace() {
        use std::os::unix::fs::{PermissionsExt, symlink};

        let temp = tempfile::tempdir().unwrap();
        let dir = File::open(temp.path()).unwrap();
        let entries = ["closed", "fifo", "link"];
        let closed = temp.path().join("closed");
        std::fs::write(&closed, b"closed").unwrap();
        std::fs::set_permissions(&closed, std::fs::Permissions::from_mode(0)).unwrap();
        assert_eq!(
            unsafe {
                libc::mkfifoat(
                    std::os::fd::AsRawFd::as_raw_fd(&dir),
                    c"fifo".as_ptr(),
                    0o600,
                )
            },
            0
        );
        symlink("missing", temp.path().join("link")).unwrap();

        assert!(
            probe_entry(&dir, OsStr::new("closed"), true)
                .unwrap()
                .is_file()
        );
        assert_eq!(
            probe_entry(&dir, OsStr::new("fifo"), true).unwrap().mode & libc::S_IFMT as u32,
            libc::S_IFIFO as u32
        );
        assert_eq!(
            probe_entry(&dir, OsStr::new("link"), true).unwrap().mode & libc::S_IFMT as u32,
            libc::S_IFLNK as u32
        );
        for _ in 0..2 {
            let mut names = read_dir_fd(&dir)
                .unwrap()
                .map(|entry| entry.unwrap().file_name())
                .collect::<Vec<_>>();
            names.sort_unstable();
            assert_eq!(names, entries);
        }

        let conflict = rename_noreplace(&dir, c"closed", &dir, c"fifo").unwrap_err();
        assert_eq!(conflict.kind(), io::ErrorKind::AlreadyExists);
        rename_noreplace(&dir, c"closed", &dir, c"published").unwrap();
        assert!(
            probe_entry(&dir, OsStr::new("published"), true)
                .unwrap()
                .is_file()
        );
    }

    #[test]
    fn platform_matches_socket_abi_and_distribution() {
        let address: libc::sockaddr_un = unsafe { std::mem::zeroed() };
        assert_eq!(super::super::SUN_PATH_MAX, address.sun_path.len());
        let distribution = match std::env::consts::OS {
            "linux" => ("linux", "linux-x64", "x86_64-unknown-linux-gnu"),
            "macos" => ("darwin", "darwin-arm64", "aarch64-apple-darwin"),
            other => panic!("unexpected platform {other}"),
        };
        assert_eq!(
            (
                super::super::PLATFORM,
                super::super::catalog_key(),
                super::super::release_target(),
            ),
            distribution
        );
    }
}
