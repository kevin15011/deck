use std::{
    path::{Path, PathBuf},
    process::Command,
    sync::OnceLock,
};

pub(crate) struct Python {
    pub(crate) executable: PathBuf,
    #[cfg(target_os = "macos")]
    pub(crate) prefix: PathBuf,
}

pub(crate) fn runtime() -> &'static Python {
    static PYTHON: OnceLock<Python> = OnceLock::new();
    PYTHON.get_or_init(|| {
        let output = Command::new("python3")
            .args([
                "-c",
                "import sys, tomllib; print(sys.executable); print(sys.base_prefix)",
            ])
            .output()
            .expect("Python fixtures require python3 on PATH");
        assert!(
            output.status.success(),
            "Python fixtures require Python 3.11+: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        let stdout = String::from_utf8(output.stdout).unwrap();
        let mut lines = stdout.lines();
        Python {
            executable: PathBuf::from(lines.next().unwrap()),
            #[cfg(target_os = "macos")]
            prefix: PathBuf::from(lines.next().unwrap()).canonicalize().unwrap(),
        }
    })
}

pub(crate) fn write_script(path: &Path, source: &str) {
    use std::os::unix::fs::PermissionsExt;
    let interpreter = runtime().executable.to_str().unwrap();
    let body = match source.split_once('\n') {
        Some((line, body)) if line.starts_with("#!") => body,
        _ => source,
    };
    std::fs::write(path, format!("#!{interpreter}\n{body}")).unwrap();
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o700)).unwrap();
}
