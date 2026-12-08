pub fn engine_asset(platform: &str, accelerated: bool) -> Option<&'static str> {
    match (platform, accelerated) {
        ("linux-x64", true) => Some("whisper-cli-avx2"),
        ("linux-x64", false) => Some("whisper-cli-portable"),
        ("darwin-arm64", _) => Some("whisper-cli-metal"),
        _ => None,
    }
}
