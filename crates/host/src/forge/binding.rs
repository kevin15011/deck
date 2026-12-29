//! Compare Git's view with both ends of the registered worktree link.
use super::creation::{Create, Reply};
use crate::native::ProbeGroup;
use std::{
    fs::File,
    io::Read,
    os::unix::fs::{MetadataExt, OpenOptionsExt},
    path::Path,
    process::Stdio,
};
use tokio::{io::AsyncReadExt, process::Command};

pub(super) async fn git(root: &Path, args: &[&str]) -> Reply<String> {
    let mut cmd = Command::new("/usr/bin/git");
    cmd.env_clear()
        .env("PATH", "/usr/bin:/bin")
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_OPTIONAL_LOCKS", "0")
        .env("GIT_NO_LAZY_FETCH", "1")
        .env("GIT_ALLOW_PROTOCOL", "")
        .env("GIT_NO_REPLACE_OBJECTS", "1")
        .current_dir(root)
        .args(["--no-pager", "-c", "core.fsmonitor=false"])
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    crate::platform::child::private_stdio(cmd.as_std_mut());
    let (mut child, group) = ProbeGroup::spawn(&mut cmd, false).map_err(|_| "UNSAFE")?;
    let mut text = String::new();
    child
        .stdout
        .take()
        .unwrap()
        .take(16385)
        .read_to_string(&mut text)
        .await
        .map_err(|_| "UNSAFE")?;
    if text.len() > 16384 || !child.wait().await.map_err(|_| "UNSAFE")?.success() {
        return Err("UNSAFE");
    }
    group.finish(child).await.map_err(|_| "UNSAFE")?;
    Ok(text)
}

fn line(path: &Path, expected: &str) -> Reply<()> {
    let f = File::options()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)
        .map_err(|_| "UNSAFE")?;
    let mut text = String::new();
    if !f.metadata().map_err(|_| "UNSAFE")?.is_file() {
        return Err("UNSAFE");
    }
    f.take(8193)
        .read_to_string(&mut text)
        .map_err(|_| "UNSAFE")?;
    if text.strip_suffix('\n') != Some(expected) {
        return Err("UNSAFE");
    }
    Ok(())
}

pub(super) fn directory(path: &Path, inode: &str) -> Reply<()> {
    let meta = path.symlink_metadata().map_err(|_| "UNSAFE")?;
    if !meta.is_dir()
        || meta.ino().to_string() != inode
        || path.canonicalize().map_err(|_| "UNSAFE")?.as_os_str() != path.as_os_str()
    {
        return Err("UNSAFE");
    }
    Ok(())
}

#[derive(PartialEq)]
pub(super) struct Worktree {
    pub work_id: String,
    pub worktree_path: String,
    pub root_identity: String,
    pub common_identity: String,
    pub branch: String,
    pub base_oid: String,
}

impl Create {
    pub fn worktree(&self) -> Worktree {
        Worktree {
            work_id: self.work_id.clone(),
            worktree_path: self.worktree_path.clone(),
            root_identity: self.root_identity.clone(),
            common_identity: self.common_identity.clone(),
            branch: self.branch.clone(),
            base_oid: self.base_oid.clone(),
        }
    }
}

impl Worktree {
    pub fn links(&self, state: &Path, common: &Path) -> Reply<()> {
        let root = Path::new(&self.worktree_path);
        let bucket = root.parent().ok_or("UNSAFE")?;
        if root.file_name().and_then(|n| n.to_str()) != Some(&self.work_id)
            || bucket.parent() != Some(&state.join("worktrees"))
            || !bucket.file_name().is_some_and(|s| {
                s.len() == 24 && s.as_encoded_bytes().iter().all(u8::is_ascii_hexdigit)
            })
        {
            return Err("UNSAFE");
        }
        directory(root, &self.root_identity)?;
        directory(common, &self.common_identity)?;
        let admin = common.join("worktrees").join(&self.work_id);
        if admin.canonicalize().map_err(|_| "UNSAFE")? != admin {
            return Err("UNSAFE");
        }
        line(&root.join(".git"), &format!("gitdir: {}", admin.display()))?;
        line(
            &admin.join("gitdir"),
            &format!("{}/.git", self.worktree_path),
        )?;
        line(&admin.join("commondir"), "../..")?;
        line(
            &admin.join("HEAD"),
            &format!("ref: refs/heads/{}", self.branch),
        )
    }

    pub async fn verify(
        &self,
        state: &Path,
        parent: &Path,
        common: &Path,
        initial: bool,
    ) -> Reply<()> {
        self.links(state, common)?;
        let root = Path::new(&self.worktree_path);
        let dirs = [
            "rev-parse",
            "--path-format=absolute",
            "--show-toplevel",
            "--git-common-dir",
        ];
        for path in [parent, root] {
            if git(path, &dirs).await? != format!("{}\n{}\n", path.display(), common.display()) {
                return Err("UNSAFE");
            }
        }
        if git(root, &["symbolic-ref", "HEAD"]).await? != format!("refs/heads/{}\n", self.branch)
            || if initial {
                git(root, &["rev-parse", "--verify", "HEAD^{commit}"]).await?
                    != format!("{}\n", self.base_oid)
            } else {
                git(
                    root,
                    &["merge-base", "--is-ancestor", &self.base_oid, "HEAD"],
                )
                .await?
                    != ""
            }
        {
            return Err("UNSAFE");
        }
        Ok(())
    }
}
