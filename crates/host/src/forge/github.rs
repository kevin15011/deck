//! Resolve GitHub.com names using the same sign-in as the Forge child.
use super::*;
use tokio::io::AsyncReadExt;

pub(super) fn github_env(cmd: &mut Command) {
    cmd.env("PATH", "/usr/bin:/bin:/usr/local/bin:/opt/homebrew/bin");
    for key in [
        "HOME",
        "XDG_CONFIG_HOME",
        "GH_CONFIG_DIR",
        "DBUS_SESSION_BUS_ADDRESS",
        "XDG_RUNTIME_DIR",
        "GH_TOKEN",
        "GITHUB_TOKEN",
        "HTTPS_PROXY",
        "HTTP_PROXY",
        "NO_PROXY",
        "https_proxy",
        "http_proxy",
        "no_proxy",
        "SSL_CERT_FILE",
        "SSL_CERT_DIR",
    ] {
        if let Some(value) = std::env::var_os(key) {
            cmd.env(key, value);
        }
    }
    cmd.env("GH_PROMPT_DISABLED", "1")
        .env("GH_HOST", "github.com");
}

fn name(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 128
        && s.bytes()
            .all(|c| c.is_ascii_alphanumeric() || b"-_.".contains(&c))
        && !matches!(s, "." | "..")
}

pub(super) fn origin(url: &str) -> Option<String> {
    let value = url.trim().trim_end_matches('/');
    let path = if let Some(path) = value.strip_prefix("https://github.com/") {
        path
    } else {
        let (host, path) = value
            .strip_prefix("ssh://git@")
            .and_then(|v| v.split_once('/'))
            .or_else(|| value.strip_prefix("git@")?.split_once(':'))?;
        // Like Forge, accept a dotless SSH alias. The GitHub lookup confirms the suggestion.
        let alias = name(host) && !host.starts_with('-') && !host.contains('.');
        (host == "github.com" || alias).then_some(path)?
    };
    let path = path.strip_suffix(".git").unwrap_or(path);
    let (owner, repo) = path.split_once('/')?;
    (name(owner) && name(repo)).then(|| path.into())
}

async fn page(launch: &Launch, query: &str) -> Result<Value> {
    #[cfg(test)]
    let binary = launch.state.join("gh");
    #[cfg(not(test))]
    let binary = "gh";
    let mut cmd = Command::new(binary);
    cmd.env_clear()
        .current_dir(&launch.state)
        .args([
            "api",
            "graphql",
            "--hostname",
            "github.com",
            "-H",
            "X-Github-Next-Global-ID: 1",
            "-f",
            &format!("query={query}"),
        ])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    github_env(&mut cmd);
    crate::platform::child::private_stdio(cmd.as_std_mut());
    let (mut child, group) = ProbeGroup::spawn(&mut cmd, false).map_err(|e| {
        if e == "Selected native executable missing" {
            Error::GhMissing
        } else {
            Error::GithubUnavailable
        }
    })?;
    let mut stdout = child.stdout.take().unwrap().take(4 * 1024 * 1024);
    let mut stderr = child.stderr.take().unwrap().take(8192);
    let (mut output, mut error) = (Vec::new(), String::new());
    let (_, _, status) = tokio::try_join!(
        stdout.read_to_end(&mut output),
        stderr.read_to_string(&mut error),
        child.wait()
    )
    .map_err(|_| Error::GithubUnavailable)?;
    group
        .finish(child)
        .await
        .map_err(|_| Error::GithubUnavailable)?;
    let mut reply = serde_json::from_slice::<Value>(&output).unwrap_or_default();
    if !status.success() || reply.get("errors").is_some() {
        if ["gh auth login", "HTTP 401", "Bad credentials", "GH_TOKEN"]
            .iter()
            .any(|v| error.contains(v))
        {
            return Err(Error::SignIn);
        }
        if reply["errors"][0]["type"] == "NOT_FOUND" {
            return Err(Error::Repository);
        }
        return Err(Error::GithubUnavailable);
    }
    if !reply["data"].is_object() {
        return Err(Error::GithubUnavailable);
    }
    Ok(reply["data"].take())
}

pub(super) async fn lookup(launch: &Launch, repository: &str) -> Result<Value> {
    let (owner, repo) = repository
        .split_once('/')
        .filter(|(o, r)| name(o) && name(r))
        .ok_or(Error::Repository)?;
    let mut after = Value::Null;
    let mut labels = Vec::new();
    let mut first = None;
    let mut cursors = HashSet::new();
    loop {
        let query = format!(
            "query DeckForgeSettings {{viewer{{login}} repository(owner:{owner:?},name:{repo:?}){{id owner{{id __typename}} defaultBranchRef{{name}} labels(first:100,after:{after}){{nodes{{id name}} pageInfo{{hasNextPage endCursor}}}}}}}}"
        );
        let data = page(launch, &query).await?;
        let r = &data["repository"];
        if r.is_null() {
            return Err(Error::Repository);
        }
        if !wire::id(&r["id"])
            || !wire::id(&r["owner"]["id"])
            || !matches!(
                r["owner"]["__typename"].as_str(),
                Some("User" | "Organization")
            )
        {
            return Err(Error::GithubUnavailable);
        }
        if !wire::id(&data["viewer"]["login"]) {
            return Err(Error::GithubUnavailable);
        }
        let mut info = json!({
            "owner":owner,"repository":repo,"repositoryId":r["id"],
            "ownerId":r["owner"]["id"],"ownerType":r["owner"]["__typename"],
            "viewerLogin":data["viewer"]["login"],"target":r["defaultBranchRef"]["name"]
        });
        if first.get_or_insert_with(|| info.clone()) != &info {
            return Err(Error::Stale);
        }
        let list = &r["labels"];
        labels.extend(
            list["nodes"]
                .as_array()
                .ok_or(Error::GithubUnavailable)?
                .iter()
                .cloned(),
        );
        if list["pageInfo"]["hasNextPage"] == false {
            info["labels"] = json!(labels);
            return Ok(info);
        }
        after = list["pageInfo"]["endCursor"].clone();
        if !after.is_string() || !cursors.insert(after.clone()) {
            return Err(Error::GithubUnavailable);
        }
    }
}
