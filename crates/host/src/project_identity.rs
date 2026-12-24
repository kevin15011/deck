//! Durable identity of a project directory.
//!
//! macOS assigns `st_dev` when a volume is mounted, so it can change on every
//! boot. New identities there use the volume UUID. Bindings recorded earlier as
//! `st_dev:st_ino` stay byte for byte: native continuations and permission
//! grants hash them, so rewriting a stored binding would discard that context.
use std::{fs::File, fs::Metadata, io, os::unix::fs::MetadataExt, path::Path};

/// Inode 2 is the root of every APFS and HFS+ volume and proves nothing alone.
const VOLUME_ROOT_INODE: u64 = 2;

#[derive(Debug, Default)]
struct Volume {
    uuid: Option<String>,
    /// The internal system or data volume the Mac booted from. No other volume
    /// can take its place at the same path while Deck is running.
    startup: bool,
}

struct Current {
    device: u64,
    inode: u64,
    volume: Volume,
}

enum Recorded<'a> {
    Device(u64, u64),
    Volume(&'a str, u64),
}

fn parse(text: &str) -> Option<Recorded<'_>> {
    if let Some(rest) = text.strip_prefix("volume:") {
        let (uuid, inode) = rest.split_once(':')?;
        return Some(Recorded::Volume(uuid, inode.parse().ok()?));
    }
    let (device, inode) = text.split_once(':')?;
    Some(Recorded::Device(device.parse().ok()?, inode.parse().ok()?))
}

impl Current {
    fn new(meta: &Metadata, volume: Volume) -> Self {
        Self { device: meta.dev(), inode: meta.ino(), volume }
    }
    fn path(path: &Path) -> io::Result<Self> {
        Ok(Self::new(&std::fs::symlink_metadata(path)?, volume::of_path(path)))
    }
    fn file(file: &File) -> io::Result<Self> {
        Ok(Self::new(&file.metadata()?, volume::of_file(file)))
    }
    fn identity(&self) -> String {
        match &self.volume.uuid {
            Some(uuid) => format!("volume:{uuid}:{}", self.inode),
            None => format!("{}:{}", self.device, self.inode),
        }
    }
    fn matches(&self, recorded: &str) -> bool {
        match parse(recorded) {
            Some(Recorded::Volume(uuid, inode)) => {
                inode == self.inode && self.volume.uuid.as_deref() == Some(uuid)
            }
            Some(Recorded::Device(device, inode)) => {
                inode == self.inode
                    && device == self.device
                    && recorded == format!("{device}:{inode}")
            }
            None => false,
        }
    }
}

pub(crate) fn of_path(path: &Path) -> io::Result<String> {
    Current::path(path).map(|current| current.identity())
}
pub(crate) fn matches_path(recorded: Option<&str>, path: &Path) -> bool {
    recorded.is_some_and(|id| Current::path(path).is_ok_and(|current| current.matches(id)))
}
/// Compare with a directory that is already open, so the check cannot race a rename.
pub(crate) fn matches_file(recorded: Option<&str>, file: &File) -> bool {
    recorded.is_some_and(|id| Current::file(file).is_ok_and(|current| current.matches(id)))
}
pub(crate) fn of_file(file: &File) -> io::Result<String> {
    Current::file(file).map(|c| c.identity())
}

pub(crate) fn legacy(id: Option<&str>) -> bool {
    matches!(id.and_then(parse), Some(Recorded::Device(_, _)))
}

/// Eligibility only. Neither the inode nor the device number proves continuity.
pub(crate) fn eligible(old: &str, live: &str) -> bool {
    matches!((parse(old), parse(live)),
        (Some(Recorded::Device(device, inode)), Some(Recorded::Volume(uuid, current)))
        if inode > VOLUME_ROOT_INODE && inode == current
            && old == format!("{device}:{inode}") && live == format!("volume:{uuid}:{inode}")
            && uuid.len() == 32 && uuid.bytes().all(|b| b.is_ascii_hexdigit())
            && uuid.bytes().any(|b| b != b'0'))
}
/// Whether two bindings recorded for the same path name the same folder. Re-adding
/// a project after a restart used to record a second device number for it.
/// Callers must still compare the binding with the folder on disk before use.
pub(crate) fn same_recorded(a: Option<&str>, b: Option<&str>) -> bool {
    if a == b {
        return true;
    }
    cfg!(target_os = "macos")
        && matches!(
            (a.and_then(parse), b.and_then(parse)),
            (Some(Recorded::Device(_, a)), Some(Recorded::Device(_, b)))
                if a == b && a > VOLUME_ROOT_INODE
        )
}

/// Name the volume that holds `path`, stable across restarts where possible.
pub(crate) fn volume_of(path: &Path) -> io::Result<String> {
    let current = Current::path(path)?;
    Ok(match current.volume.uuid {
        Some(uuid) => format!("volume:{uuid}"),
        None => current.device.to_string(),
    })
}
/// Device numbers under which an earlier boot may have recorded this volume.
/// Digests hide the recorded number, so callers test each candidate. macOS
/// numbers mounted volumes from a small range below one major number.
pub(crate) fn recorded_devices(path: &Path) -> io::Result<Vec<u64>> {
    let current = Current::path(path)?;
    if !current.volume.startup {
        return Ok(vec![current.device]);
    }
    let first = current.device & !0xff;
    Ok((first..=first | 0xff).collect())
}

#[cfg(not(target_os = "macos"))]
mod volume {
    use super::Volume;
    pub(super) fn of_path(_: &std::path::Path) -> Volume {
        Volume::default()
    }
    pub(super) fn of_file(_: &std::fs::File) -> Volume {
        Volume::default()
    }
}

#[cfg(target_os = "macos")]
mod volume {
    use super::Volume;
    use std::{
        ffi::{CStr, CString},
        fs::File,
        mem::{size_of, zeroed},
        os::{fd::AsRawFd, unix::ffi::OsStrExt},
        path::Path,
    };

    #[repr(C, packed(4))]
    struct Reply {
        length: u32,
        returned: libc::attribute_set_t,
        uuid: [u8; 16],
    }

    pub(super) fn of_path(path: &Path) -> Volume {
        let Ok(path) = CString::new(path.as_os_str().as_bytes()) else {
            return Volume::default();
        };
        read(
            |attributes, reply, size| unsafe {
                libc::getattrlist(path.as_ptr(), attributes, reply, size, 0)
            },
            |stat| unsafe { libc::statfs(path.as_ptr(), stat) },
        )
    }
    pub(super) fn of_file(file: &File) -> Volume {
        let fd = file.as_raw_fd();
        read(
            |attributes, reply, size| unsafe { libc::fgetattrlist(fd, attributes, reply, size, 0) },
            |stat| unsafe { libc::fstatfs(fd, stat) },
        )
    }

    fn read(
        attributes: impl Fn(*mut libc::c_void, *mut libc::c_void, usize) -> libc::c_int,
        filesystem: impl Fn(*mut libc::statfs) -> libc::c_int,
    ) -> Volume {
        // Both structures are plain C data, for which all-zero bytes are valid.
        let mut request: libc::attrlist = unsafe { zeroed() };
        request.bitmapcount = libc::ATTR_BIT_MAP_COUNT;
        request.commonattr = libc::ATTR_CMN_RETURNED_ATTRS;
        request.volattr = libc::ATTR_VOL_INFO | libc::ATTR_VOL_UUID;
        let mut reply: Reply = unsafe { zeroed() };
        let status =
            attributes((&raw mut request).cast(), (&raw mut reply).cast(), size_of::<Reply>());
        // File systems without a UUID omit the attribute instead of failing.
        let returned = reply.returned.volattr;
        let uuid = (status == 0
            && returned & libc::ATTR_VOL_UUID != 0
            && reply.uuid != [0; 16])
            .then(|| reply.uuid.iter().map(|byte| format!("{byte:02x}")).collect());
        let mut stat: libc::statfs = unsafe { zeroed() };
        let startup = filesystem(&raw mut stat) == 0 && {
            let mount = unsafe { CStr::from_ptr(stat.f_mntonname.as_ptr()) };
            matches!(mount.to_bytes(), b"/" | b"/System/Volumes/Data")
        };
        Volume { uuid, startup }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn current(device: u64, inode: u64, uuid: Option<&str>, startup: bool) -> Current {
        Current { device, inode, volume: Volume { uuid: uuid.map(Into::into), startup } }
    }

    // Protects: startup volume inode equality alone cannot authorize a changed device.
    #[test]
    fn device_renumbering_requires_confirmation_on_the_startup_volume() {
        // Device numbers and inodes reported in issue #45.
        let now = current(16777229, 32806971, Some("aa"), true);
        assert!(!now.matches("16777230:32806971"));
        assert!(!now.matches("16777231:32806971"));
        assert!(now.matches("volume:aa:32806971"));
        assert!(!now.matches("16777229:13627563"));
        assert!(!now.matches("volume:bb:32806971"));
        assert!(!now.matches("volume:aa:13627563"));
        for invalid in ["", "1", "volume:", "volume:aa", "x:32806971", "1:32806971:3"] {
            assert!(!now.matches(invalid), "{invalid}");
        }
    }

    #[test]
    fn other_volumes_and_volume_roots_still_need_the_recorded_device() {
        let external = current(7, 40, Some("aa"), false);
        assert!(external.matches("7:40"));
        assert!(!external.matches("8:40"));
        assert!(external.matches("volume:aa:40"));
        assert!(!current(7, 2, Some("aa"), true).matches("8:2"));
        // Without a volume UUID, including on Linux, the device remains part of it.
        let plain = current(7, 40, None, false);
        assert_eq!(plain.identity(), "7:40");
        assert!(!plain.matches("8:40"));
        assert!(!plain.matches("volume:aa:40"));
    }

    // Protects: a replacement disk cannot inherit sessions by reusing a device number.
    #[test]
    fn issue45_external_device_reuse_cannot_link_bindings() {
        let legacy = "7:2";
        let replacement = current(8, 2, Some("bb"), false).identity();
        let remounted = current(7, 2, Some("bb"), false);
        assert!(remounted.matches(legacy));
        assert!(remounted.matches(&replacement));
        let uuid = "bb".repeat(16);
        assert!(!eligible(legacy, &format!("volume:{uuid}:2")));
        let live = current(8, 40, Some(&uuid), false).identity();
        assert!(eligible("7:40", &live));
        for old in ["7:41", "invalid", "07:40", "volume:aa:40"] {
            assert!(!eligible(old, &live));
        }
        assert!(!eligible("7:40", "8:40"));
        assert!(!eligible("7:40", "volume::40"));
    }

    // Protects: path checks and open-directory checks agree on live identity.
    #[test]
    fn path_and_descriptor_report_the_same_identity() {
        let dir = tempfile::tempdir().unwrap();
        let file = File::open(dir.path()).unwrap();
        let id = of_path(dir.path()).unwrap();
        assert_eq!(id, Current::file(&file).unwrap().identity());
        assert!(matches_path(Some(&id), dir.path()));
        assert!(matches_file(Some(&id), &file));
        assert!(!matches_file(None, &file));
        #[cfg(target_os = "macos")]
        {
            assert!(id.starts_with("volume:"), "{id}");
            let inode = file.metadata().unwrap().ino();
            assert!(!matches_file(Some(&format!("1:{inode}")), &file));
        }
    }
}
