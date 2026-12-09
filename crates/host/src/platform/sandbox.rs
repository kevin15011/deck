//! Seatbelt policy rendering is portable so its boundary can be tested on Linux.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub(crate) mod seatbelt {
    use std::{
        fmt::Write,
        io,
        path::{Component, Path},
    };

    pub(crate) struct Profile(String);

    impl Profile {
        pub(crate) fn new() -> Self {
            Self("(version 1)\n(deny default)\n".into())
        }

        pub(crate) fn read_tree(&mut self, path: &Path) -> io::Result<()> {
            self.path_rule("file-read*", "subpath", path)
        }

        pub(crate) fn read_file(&mut self, path: &Path) -> io::Result<()> {
            self.path_rule("file-read*", "literal", path)
        }

        pub(crate) fn read_directory(&mut self, path: &Path) -> io::Result<()> {
            // Allow opening this exact directory during descriptor-relative walks.
            let path = if path == Path::new("/") {
                "\"/\"".into()
            } else {
                quote(path)?
            };
            writeln!(
                self.0,
                "(allow file-read* (require-all (literal {path}) (vnode-type DIRECTORY)))"
            )
            .unwrap();
            Ok(())
        }

        pub(crate) fn allow_sandbox_signals(&mut self) {
            self.0.push_str("(allow signal (target same-sandbox))\n");
        }

        pub(crate) fn write_tree(&mut self, path: &Path) -> io::Result<()> {
            self.path_rule("file-write*", "subpath", path)
        }

        #[cfg_attr(not(test), allow(dead_code))]
        pub(crate) fn write_file(&mut self, path: &Path) -> io::Result<()> {
            self.path_rule("file-write*", "literal", path)
        }

        pub(crate) fn link_tree(&mut self, path: &Path) -> io::Result<()> {
            self.path_rule("file-link", "subpath", path)
        }

        pub(crate) fn execute(&mut self, path: &Path) -> io::Result<()> {
            self.read_file(path)?;
            self.path_rule("file-map-executable", "literal", path)?;
            self.path_rule("process-exec", "literal", path)
        }

        pub(crate) fn allow_fork(&mut self) {
            self.0.push_str("(allow process-fork)\n");
        }

        #[cfg(all(test, target_os = "macos"))]
        pub(crate) fn read_test_runtime(&mut self, path: &Path) -> io::Result<()> {
            self.read_tree(path)?;
            self.path_rule("file-map-executable", "subpath", path)?;
            self.path_rule("process-exec", "subpath", path)
        }

        #[cfg_attr(not(test), allow(dead_code))]
        pub(crate) fn unix_socket(&mut self, path: &Path) -> io::Result<()> {
            self.unix_socket_at("path-literal", path)
        }

        pub(crate) fn unix_sockets_in(&mut self, path: &Path) -> io::Result<()> {
            self.unix_socket_at("subpath", path)
        }

        fn unix_socket_at(&mut self, filter: &str, path: &Path) -> io::Result<()> {
            let path = quote(path)?;
            self.0
                .push_str("(allow system-socket (socket-domain AF_UNIX))\n");
            writeln!(
                self.0,
                "(allow network-bind network-inbound (local unix-socket ({filter} {path})))"
            )
            .unwrap();
            writeln!(
                self.0,
                "(allow network-outbound (remote unix-socket ({filter} {path})))"
            )
            .unwrap();
            Ok(())
        }

        pub(crate) fn loopback_connect(&mut self, port: u16) {
            writeln!(self.0, "(allow system-socket (socket-domain AF_INET))\n(allow network-outbound (remote tcp4 \"localhost:{port}\"))").unwrap();
        }

        pub(crate) fn loopback_listen(&mut self) {
            self.0.push_str("(allow system-socket (socket-domain AF_INET))\n(allow network-bind network-inbound (local tcp4 \"localhost:*\"))\n");
        }

        pub(crate) fn provider_egress(&mut self) -> io::Result<()> {
            // Model clients need IPv4/IPv6 and the system resolver and TLS services.
            // Leave incoming IP connections and unrelated Unix sockets denied.
            self.0.push_str(concat!(
                "(allow system-socket (socket-domain AF_INET) (socket-domain AF_INET6) ",
                "(socket-domain AF_UNIX) (socket-domain AF_ROUTE) ",
                "(require-all (socket-domain AF_SYSTEM) (socket-protocol 2)))\n",
                "(allow network-outbound (remote tcp) (remote udp) ",
                "(control-name \"com.apple.netsrc\") (literal \"/private/var/run/mDNSResponder\"))\n",
                "(allow mach-lookup (global-name \"com.apple.SystemConfiguration.DNSConfiguration\") ",
                "(global-name \"com.apple.SystemConfiguration.configd\") ",
                "(global-name \"com.apple.trustd\") (global-name \"com.apple.trustd.agent\") ",
                "(global-name \"com.apple.SecurityServer\"))\n",
            ));
            for path in [
                "/etc/hosts",
                "/etc/resolv.conf",
                "/etc/ssl/cert.pem",
                "/private/etc/hosts",
                "/private/etc/resolv.conf",
                "/private/etc/ssl/cert.pem",
                "/private/var/run/resolv.conf",
            ] {
                self.read_file(Path::new(path))?;
            }
            Ok(())
        }

        pub(crate) fn system_runtime(&mut self) -> io::Result<()> {
            // Allow startup queries, dyld shared-cache mapping, and metadata
            // traversal required by macOS 15 Sequoia without granting reads of
            // unrelated user file contents or unlisted executable launches.
            self.0.push_str(concat!(
                "(allow sysctl-read)\n",
                "(allow signal (target same-sandbox))\n",
                "(allow process-info* (target same-sandbox))\n",
                "(allow file-read-metadata)\n",
                "(allow file-test-existence)\n",
                "(allow system-mac-syscall (mac-policy-name \"vnguard\"))\n",
                "(allow system-mac-syscall (require-all (mac-policy-name \"Sandbox\") (mac-syscall-number 67)))\n",
                "(allow file-ioctl (literal \"/dev/null\") (literal \"/dev/tty\") (literal \"/dev/dtracehelper\"))\n",
                "(allow mach-lookup ",
                "(global-name \"com.apple.system.logger\") ",
                "(global-name \"com.apple.system.notification_center\") ",
                "(global-name \"com.apple.system.opendirectoryd.libinfo\") ",
                "(global-name \"com.apple.system.DirectoryService.libinfo_v1\"))\n",
                "(allow ipc-posix-shm-read* (ipc-posix-name \"apple.shm.notification_center\"))\n",
                "(allow file-read* (literal \"/\"))\n",
                "(allow file-read-data file-write-data (subpath \"/dev/fd\"))\n",
                "(allow file-read* file-write-data (literal \"/dev/null\") (literal \"/dev/zero\"))\n",
                "(allow file-read* file-write-data file-ioctl (literal \"/dev/dtracehelper\"))\n",
                "(allow file-read* (literal \"/dev/autofs_nowait\") (literal \"/dev/random\") (literal \"/dev/urandom\"))\n",
            ));
            for path in [
                "/usr/lib",
                "/Library/Apple/usr/lib",
                "/Library/Apple/System/Library/Frameworks",
                "/Library/Apple/System/Library/PrivateFrameworks",
                "/System/Volumes/Preboot/Cryptexes/OS/usr/lib",
                "/System/Volumes/Preboot/Cryptexes/OS/System/Library",
            ] {
                let path = Path::new(path);
                self.read_tree(path)?;
                self.path_rule("file-map-executable", "subpath", path)?;
            }
            for path in [
                "/usr/share",
                "/Library/Apple",
                "/private/var/db/timezone",
                "/private/var/db/dyld",
            ] {
                self.read_tree(Path::new(path))?;
            }
            // The APFS Data volume is also reachable below /System. Its mount
            // must not inherit the permission granted to system libraries.
            self.0.push_str(concat!(
                "(allow file-read* file-map-executable ",
                "(require-all (subpath \"/System\") ",
                "(require-not (subpath \"/System/Volumes\"))))\n",
            ));
            Ok(())
        }

        fn path_rule(&mut self, operation: &str, filter: &str, path: &Path) -> io::Result<()> {
            writeln!(self.0, "(allow {operation} ({filter} {}))", quote(path)?).unwrap();
            Ok(())
        }

        pub(crate) fn render(&self) -> &str {
            &self.0
        }
    }

    fn quote(path: &Path) -> io::Result<String> {
        let invalid = || io::Error::new(io::ErrorKind::InvalidInput, "Invalid Seatbelt path");
        let value = path.to_str().ok_or_else(invalid)?;
        if !path.is_absolute()
            || path == Path::new("/")
            || path.components().any(|part| part == Component::ParentDir)
            || value.chars().any(char::is_control)
        {
            return Err(invalid());
        }
        let mut quoted = String::from("\"");
        for ch in value.chars() {
            if matches!(ch, '"' | '\\') {
                quoted.push('\\');
            }
            quoted.push(ch);
        }
        quoted.push('"');
        Ok(quoted)
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn filesystem_permissions_are_explicit_and_default_is_deny() {
            let mut profile = Profile::new();
            profile.read_tree(Path::new("/fixture/source")).unwrap();
            profile.write_file(Path::new("/fixture/output")).unwrap();
            profile.execute(Path::new("/fixture/tool")).unwrap();

            let mut rules = profile.render().lines();
            assert_eq!(rules.next(), Some("(version 1)"));
            assert_eq!(rules.next(), Some("(deny default)"));
            let rules: Vec<_> = rules.collect();
            for (operation, filter, path) in [
                ("file-read*", "subpath", "/fixture/source"),
                ("file-write*", "literal", "/fixture/output"),
                ("process-exec", "literal", "/fixture/tool"),
                ("file-map-executable", "literal", "/fixture/tool"),
                ("file-read*", "literal", "/fixture/tool"),
            ] {
                assert!(
                    rules.contains(&format!("(allow {operation} ({filter} \"{path}\"))").as_str())
                );
            }
            assert_eq!(rules.len(), 5);
            assert!(!profile.render().contains("network"));
        }

        #[test]
        fn paths_cannot_inject_rules_or_widen_the_scope() {
            let path = Path::new(r#"/fixture/\")(allow default)"#);
            let mut profile = Profile::new();
            profile.read_file(path).unwrap();
            assert!(
                profile
                    .render()
                    .contains(r#"(literal "/fixture/\\\")(allow default)")"#)
            );
            assert_eq!(profile.render().lines().count(), 3);
            for invalid in [
                "/",
                "relative",
                "/fixture/../secret",
                "/tmp/a\0b",
                "/tmp/a\nb",
                "/tmp/a\rb",
                "/tmp/a\tb",
                "/tmp/a\u{7f}b",
            ] {
                assert!(profile.write_tree(Path::new(invalid)).is_err());
            }
            assert_eq!(profile.render().lines().count(), 3);
        }

        #[test]
        fn network_rules_are_limited_to_the_declared_transport() {
            let mut profile = Profile::new();
            assert!(!profile.render().contains("network"));
            profile
                .unix_socket(Path::new("/fixture/control.sock"))
                .unwrap();
            let rules = profile.render();
            assert!(
                rules.contains(r#"(local unix-socket (path-literal "/fixture/control.sock"))"#)
            );
            assert!(
                rules.contains(r#"(remote unix-socket (path-literal "/fixture/control.sock"))"#)
            );
            assert!(!rules.contains("AF_INET"));
            assert!(!rules.contains("network*"));
            let mut loopback = Profile::new();
            loopback.loopback_connect(12345);
            assert!(
                loopback
                    .render()
                    .contains(r#"(remote tcp4 "localhost:12345")"#)
            );
            assert!(!loopback.render().contains("network-bind"));
        }

        #[test]
        fn provider_egress_is_opt_in_and_does_not_widen_filesystem_writes() {
            let mut git = Profile::new();
            git.system_runtime().unwrap();
            let mut cbm = Profile::new();
            cbm.system_runtime().unwrap();
            cbm.unix_sockets_in(Path::new("/fixture/private")).unwrap();
            for offline in [git, cbm] {
                assert!(
                    offline
                        .render()
                        .starts_with("(version 1)\n(deny default)\n")
                );
                for rule in offline
                    .render()
                    .lines()
                    .filter(|rule| rule.contains("network-"))
                {
                    assert!(rule.contains("unix-socket") && rule.contains("/fixture/private"));
                }
                assert!(!offline.render().contains("AF_INET"));
            }

            for listens in [false, true] {
                let mut client = Profile::new();
                client.system_runtime().unwrap();
                client.write_tree(Path::new("/fixture/owned")).unwrap();
                client.loopback_connect(12345);
                if listens {
                    client.loopback_listen();
                }
                let baseline = client.render().to_owned();
                client.provider_egress().unwrap();
                let added = client.render().strip_prefix(&baseline).unwrap();
                assert!(added.contains("(allow network-outbound (remote tcp) (remote udp)"));
                assert!(added.contains("mDNSResponder"));
                assert!(added.contains("AF_INET6"));
                assert!(!added.contains("network-inbound"));
                assert!(!added.contains("network-bind"));
                assert!(!added.contains("file-write"));
                assert!(!added.contains("subpath"));
            }
        }
    }
}

#[cfg(target_os = "macos")]
mod macos {
    use super::seatbelt::Profile;
    use std::{
        fmt, io,
        path::Path,
        process::{Command, Stdio},
        sync::OnceLock,
    };

    const SANDBOX_EXEC: &str = "/usr/bin/sandbox-exec";

    #[derive(Clone, Debug)]
    pub(crate) struct Unavailable(String);

    impl fmt::Display for Unavailable {
        fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
            write!(f, "Seatbelt unavailable: {}", self.0)
        }
    }

    impl std::error::Error for Unavailable {}

    pub(crate) fn available() -> Result<(), Unavailable> {
        static CHECK: OnceLock<Result<(), Unavailable>> = OnceLock::new();
        CHECK.get_or_init(|| probe(Path::new(SANDBOX_EXEC))).clone()
    }

    pub(crate) fn command(profile: &Profile, executable: &Path) -> Result<Command, Unavailable> {
        available()?;
        Ok(raw_command(Path::new(SANDBOX_EXEC), profile, executable))
    }

    fn raw_command(wrapper: &Path, profile: &Profile, executable: &Path) -> Command {
        let mut command = Command::new(wrapper);
        command
            .args(["-p", profile.render(), "--"])
            .arg(executable)
            .env_clear();
        command
    }

    fn probe(wrapper: &Path) -> Result<(), Unavailable> {
        if !wrapper.is_file() {
            return Err(Unavailable("sandbox-exec is missing".into()));
        }
        let check = || -> io::Result<()> {
            let fixture = tempfile::tempdir_in("/private/tmp")?;
            let root = fixture.path().canonicalize()?;
            let writable = root.join("allowed");
            std::fs::create_dir(&writable)?;
            let permitted = writable.join("inside");
            let forbidden = root.join("outside");
            // Prove the outside file is writable without confinement.
            std::fs::write(&forbidden, "original")?;
            let shell = Path::new("/bin/bash");
            let mut profile = Profile::new();
            profile.system_runtime()?;
            profile.read_directory(&root)?;
            profile.read_tree(&writable)?;
            profile.write_tree(&writable)?;
            profile.execute(shell)?;
            let output = raw_command(wrapper, &profile, shell)
                .args([
                    "-c",
                    r#"printf confined > "$1" || exit 2
if printf modified > "$2"; then exit 3; fi
exit 0"#,
                    "--",
                ])
                .arg(&permitted)
                .arg(&forbidden)
                .current_dir(&writable)
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .output()?;
            if !output.status.success() {
                return Err(io::Error::other(format!(
                    "write-denial probe failed ({}): {}",
                    output.status,
                    String::from_utf8_lossy(&output.stderr).trim(),
                )));
            }
            if std::fs::read(&permitted)? != b"confined" || std::fs::read(&forbidden)? != b"original"
            {
                return Err(io::Error::other(
                    "write-denial probe observed unexpected file contents",
                ));
            }
            Ok(())
        };
        check().map_err(|error| Unavailable(error.to_string()))
    }

    #[cfg(test)]
    mod tests {
        use super::*;
        use std::os::unix::fs::PermissionsExt;

        #[test]
        fn seatbelt_denies_write_outside_the_declared_directory() {
            available().unwrap();
        }

        #[test]
        fn system_runtime_cannot_read_undeclared_files_via_the_data_volume() {
            let fixture = tempfile::NamedTempFile::new_in("/private/tmp").unwrap();
            std::fs::write(fixture.path(), "outside\n").unwrap();
            let alternate =
                Path::new("/System/Volumes/Data").join(fixture.path().strip_prefix("/").unwrap());
            assert_eq!(std::fs::read(&alternate).unwrap(), b"outside\n");
            let shell = Path::new("/bin/bash");
            let mut profile = Profile::new();
            profile.system_runtime().unwrap();
            profile.execute(shell).unwrap();
            let output = command(&profile, shell)
                .unwrap()
                .current_dir("/")
                .args([
                    "-c",
                    r#"printf started; if read -r line < "$1"; then printf exposed; fi"#,
                    "--",
                ])
                .arg(&alternate)
                .output()
                .unwrap();
            assert!(
                output.status.success(),
                "{}: {}",
                output.status,
                String::from_utf8_lossy(&output.stderr),
            );
            assert_eq!(output.stdout, b"started");
        }

        #[test]
        fn seatbelt_blocks_unlisted_executables() {
            let shell = Path::new("/bin/bash");
            let mut profile = Profile::new();
            profile.system_runtime().unwrap();
            profile.execute(shell).unwrap();
            profile.read_file(Path::new("/usr/bin/true")).unwrap();
            profile.allow_fork();
            let output = command(&profile, shell)
                .unwrap()
                .current_dir("/")
                .args([
                    "-c",
                    "printf started; /usr/bin/true; result=$?; printf :%s \"$result\"",
                ])
                .env_clear()
                .output()
                .unwrap();
            assert!(
                output.status.success(),
                "{}: {}",
                output.status,
                String::from_utf8_lossy(&output.stderr),
            );
            assert!(output.stdout.starts_with(b"started:"));
            assert_ne!(output.stdout, b"started:0");
        }

        #[test]
        fn seatbelt_probe_rejects_missing_or_non_enforcing_wrapper() {
            let fixture = tempfile::tempdir_in("/private/tmp").unwrap();
            let wrapper = fixture.path().join("wrapper");
            assert!(probe(&wrapper).is_err());
            std::fs::write(&wrapper, "#!/bin/sh\nshift 3\nexec \"$@\"\n").unwrap();
            std::fs::set_permissions(&wrapper, std::fs::Permissions::from_mode(0o700)).unwrap();
            assert!(probe(&wrapper).is_err());
        }
    }
}

#[cfg(target_os = "macos")]
pub(crate) use macos::{available, command};
