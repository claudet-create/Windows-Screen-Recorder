//! Where to stream to. Stream keys are passwords: they stay in Windows Credential Manager.

pub const SERVICES: [&str; 4] = ["twitch", "youtube", "facebook", "custom"];

fn entry(id: &str) -> Result<keyring::Entry, String> {
    if !SERVICES.contains(&id) {
        return Err("WSS doesn't know that service.".into());
    }
    keyring::Entry::new("WSS stream key", id).map_err(|e| e.to_string())
}

/// Saves a key; an empty one forgets it.
pub fn set_key(id: &str, key: &str) -> Result<(), String> {
    let key = key.trim();
    if key.chars().any(|c| c.is_whitespace() || c.is_control()) {
        return Err("A stream key has no spaces in it. Copy it again.".into());
    }
    let done = if key.is_empty() { entry(id)?.delete_credential() } else { entry(id)?.set_password(key) };
    match done {
        Ok(()) | Err(keyring::Error::NoEntry) => Ok(()),
        Err(e) => Err(format!("Couldn't save the key: {e}")),
    }
}

pub fn key(id: &str) -> Option<String> {
    entry(id).ok()?.get_password().ok()
}

fn server<'a>(id: &str, custom: &'a str) -> Result<&'a str, String> {
    match id {
        "twitch" => Ok("rtmps://ingest.global-contribute.live-video.net:443/app"),
        "youtube" => Ok("rtmps://a.rtmps.youtube.com:443/live2"),
        "facebook" => Ok("rtmps://live-api-s.facebook.com:443/rtmp"),
        _ if custom.starts_with("rtmp://") || custom.starts_with("rtmps://") => Ok(custom.trim().trim_end_matches('/')),
        _ => Err("The server address has to start with rtmp:// or rtmps://. Copy it from the service's stream settings.".into()),
    }
}

pub fn address(id: &str, custom: &str, key: &str) -> Result<String, String> {
    Ok(format!("{}/{key}", server(id, custom)?))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn addresses_only_go_to_streaming_servers() {
        assert_eq!(address("custom", "rtmp://x/app/", "k").unwrap(), "rtmp://x/app/k");
        assert!(address("custom", "C:\\file", "k").is_err());
        assert!(address("twitch", "", "k").unwrap().starts_with("rtmps://"));
        assert!(set_key("nope", "k").is_err() && set_key("custom", "a b").is_err());
    }
}
