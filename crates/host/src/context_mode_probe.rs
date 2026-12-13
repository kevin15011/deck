//! Observe a qualified package in isolation. Only the runner can attest to its own inventory.
use super::Probe;
use serde_json::{Value, json};
use std::{path::Path, process::Stdio, time::Duration};
use tokio::{
    io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader, Take},
    process::{ChildStdin, ChildStdout, Command},
};

struct Transport {
    input: ChildStdin,
    output: BufReader<Take<ChildStdout>>,
}

impl Transport {
    async fn send(&mut self, request: Value) -> Result<(), String> {
        let mut bytes = request.to_string().into_bytes();
        bytes.push(b'\n');
        self.input
            .write_all(&bytes)
            .await
            .map_err(|_| "MCP input closed".to_string())
    }

    async fn request(&mut self, id: u32, method: &str, params: Value) -> Result<Value, String> {
        self.send(json!({"jsonrpc":"2.0","id":id,"method":method,"params":params}))
            .await?;
        loop {
            let mut line = String::new();
            self.output
                .read_line(&mut line)
                .await
                .map_err(|_| "Invalid MCP output")?;
            if !line.ends_with('\n') {
                return Err(format!(
                    "MCP output closed or exceeded the probe limit during {method}"
                ));
            }
            let mut msg: Value =
                serde_json::from_str(&line).map_err(|_| "Malformed MCP message")?;
            if msg["jsonrpc"] != "2.0" {
                return Err("Invalid MCP envelope".into());
            }
            if msg.get("id").is_none()
                && msg["method"]
                    .as_str()
                    .is_some_and(|m| m.starts_with("notifications/"))
            {
                continue;
            }
            if msg["id"] != id
                || msg.get("error").is_some()
                || !msg["result"].is_object()
                || msg.get("method").is_some()
            {
                return Err(format!(
                    "MCP rejected {method} or returned an unrelated response"
                ));
            }
            return Ok(msg["result"].take());
        }
    }

    async fn inspect(&mut self) -> Result<Probe, String> {
        let init = self
            .request(
                1,
                "initialize",
                json!({
                    "protocolVersion":"2025-11-25","capabilities":{},
                    "clientInfo":{"name":"deck-context-probe","version":"1"}
                }),
            )
            .await?;
        let info = &init["serverInfo"];
        if info["name"] != "context-mode"
            || !init["capabilities"]["tools"].is_object()
            || !matches!(
                init["protocolVersion"].as_str(),
                Some("2025-11-25" | "2025-06-18" | "2025-03-26" | "2024-11-05")
            )
        {
            return Err("Unexpected Context Mode server identity, protocol or capabilities".into());
        }
        let version = info["version"]
            .as_str()
            .and_then(|v| semver::Version::parse(v).ok())
            .map(|v| v.to_string());
        self.send(json!({"jsonrpc":"2.0","method":"notifications/initialized"}))
            .await?;
        let mut tools = std::collections::BTreeSet::new();
        let mut params = json!({});
        for id in 2..=17 {
            let list = self.request(id, "tools/list", params).await?;
            for tool in list["tools"].as_array().ok_or("Missing MCP tools")? {
                let name = tool["name"].as_str().ok_or("Missing MCP tool name")?;
                if name.is_empty()
                    || name.len() > 128
                    || tool["inputSchema"]["type"] != "object"
                    || !tools.insert(name.to_owned())
                {
                    return Err("Malformed or duplicate MCP tool".into());
                }
            }
            if list["nextCursor"].is_null() {
                if !["ctx_execute", "ctx_search", "ctx_index"]
                    .iter()
                    .all(|name| tools.contains(*name))
                {
                    return Err(
                        "Context Mode did not expose execution, search and indexing tools".into(),
                    );
                }
                return Ok(Probe {
                    version,
                    tools: tools.into_iter().collect(),
                });
            }
            params = json!({"cursor":list["nextCursor"].as_str().ok_or("Invalid MCP cursor")?});
        }
        Err("MCP tool inventory exceeded the page limit".into())
    }
}

/// The caller must establish package provenance. Never run a user-provided MCP command here.
pub(in super::super) async fn probe(
    node: &Path,
    server: &Path,
    agent: &str,
) -> Result<Probe, String> {
    if !node.is_absolute() || !server.is_absolute() || !node.is_file() || !server.is_file() {
        return Err("Missing local Node executable or Context Mode entry point".into());
    }
    let dir = tempfile::tempdir().map_err(|_| "Cannot isolate the MCP probe")?;
    let mut command = Command::new(node);
    command.arg(server);
    if !agent.is_empty() {
        command.args(["--agent", agent]);
    }
    command
        .env_clear()
        .env("PATH", "/usr/bin:/bin")
        .env("HOME", dir.path())
        .env("TMPDIR", dir.path())
        .env("CONTEXT_MODE_DATA_DIR", dir.path())
        .env("npm_config_offline", "true")
        .current_dir(dir.path())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    let (mut child, group) = crate::native::ProbeGroup::spawn(&mut command, false)?;
    let mut transport = Transport {
        input: child.stdin.take().ok_or("Missing MCP input")?,
        output: BufReader::new(
            child
                .stdout
                .take()
                .ok_or("Missing MCP output")?
                .take(2 * 1024 * 1024),
        ),
    };
    let result = tokio::time::timeout(Duration::from_secs(12), transport.inspect()).await;
    drop(transport);
    group.finish(child).await?;
    result.map_err(|_| "Context Mode did not initialize and list tools within twelve seconds")?
}
#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{Value, json};

    async fn fixture(name: &str, version: &str, tools: Value, id: u32) -> Result<Probe, String> {
        let dir = tempfile::tempdir().unwrap();
        let script = dir.path().join("server.mjs");
        let init = json!({"jsonrpc":"2.0","id":1,"result":{"serverInfo":{"name":name,"version":version},"protocolVersion":"2025-11-25","capabilities":{"tools":{}}}});
        let list = json!({"jsonrpc":"2.0","id":id,"result":{"tools":tools}});
        std::fs::write(&script,format!("read -r request\necho '{init}'\nread -r ready\nread -r list\ncase \"$ready\" in *notifications/initialized*) echo '{list}';; esac\n")).unwrap();
        probe(Path::new("/bin/sh"), &script, "codex").await
    }

    fn catalog() -> Value {
        Value::Array(
            ["ctx_execute", "ctx_search", "ctx_index"]
                .into_iter()
                .map(|name| json!({"name":name,"inputSchema":{"type":"object"}}))
                .collect(),
        )
    }

    #[cfg(target_os = "linux")]
    #[tokio::test]
    async fn malformed_response_settles_probe_descendants() {
        let dir = tempfile::tempdir().unwrap();
        let server = dir.path().join("probe.sh");
        std::fs::write(
            &server,
            r#"sleep 5 &
echo "$!" > "$0.pid"
read -r request
echo 'invalid'
"#,
        )
        .unwrap();
        assert!(probe(Path::new("/bin/sh"), &server, "").await.is_err());
        let pid = std::fs::read_to_string(server.with_extension("sh.pid")).unwrap();
        assert!(!Path::new("/proc").join(pid.trim()).exists());
    }

    #[tokio::test]
    async fn distinguishes_reported_release_from_dev_build() {
        let dev = fixture("context-mode", "dev", catalog(), 2).await.unwrap();
        assert_eq!(dev.version, None);
        assert!(dev.tools.iter().any(|name| name == "ctx_search"));
        let release = fixture("context-mode", "5.6.7", catalog(), 2)
            .await
            .unwrap();
        assert_eq!(release.version.as_deref(), Some("5.6.7"));
    }

    #[tokio::test]
    async fn rejects_foreign_or_malformed_inventory() {
        assert!(fixture("other", "1.0.0", catalog(), 2).await.is_err());
        assert!(
            fixture("context-mode", "1.0.0", catalog(), 3)
                .await
                .is_err()
        );
        assert!(
            fixture("context-mode", "1.0.0", json!([]), 2)
                .await
                .is_err()
        );
        let mut duplicate = catalog();
        let extra = duplicate[0].clone();
        duplicate.as_array_mut().unwrap().push(extra);
        assert!(
            fixture("context-mode", "1.0.0", duplicate, 2)
                .await
                .is_err()
        );
        let mut broken = catalog();
        broken[0]["inputSchema"] = Value::Null;
        assert!(fixture("context-mode", "1.0.0", broken, 2).await.is_err());
    }
}
