use anyhow::{anyhow, bail, Context, Result};
use serde_json::Value;
use std::fs::{self, File};
use std::io::{Read, Write};
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

fn agent() -> ureq::Agent {
    ureq::AgentBuilder::new()
        .timeout(Duration::from_secs(60))
        .user_agent(&format!("gearlever/{}", env!("CARGO_PKG_VERSION")))
        .build()
}

pub fn get_text(url: &str) -> Result<String> {
    let response = agent()
        .get(url)
        .call()
        .map_err(|error| anyhow!("Request to {url} failed: {error}"))?;

    response
        .into_string()
        .with_context(|| format!("Invalid response body from {url}"))
}

pub fn get_json(url: &str) -> Result<Value> {
    let text = get_text(url)?;
    serde_json::from_str(&text).with_context(|| format!("Invalid JSON response from {url}"))
}

pub fn head_length(url: &str) -> Result<Option<u64>> {
    let response = agent()
        .head(url)
        .call()
        .map_err(|error| anyhow!("HEAD request to {url} failed: {error}"))?;

    if let Some(length) = response
        .header("content-length")
        .and_then(|value| value.parse::<u64>().ok())
    {
        return Ok(Some(length));
    }

    // Some servers omit Content-Length on HEAD; retry with a streaming GET and
    // reuse its headers, as the Python implementation does.
    let response = agent()
        .get(url)
        .call()
        .map_err(|error| anyhow!("GET request to {url} failed: {error}"))?;

    Ok(response
        .header("content-length")
        .and_then(|value| value.parse::<u64>().ok()))
}

pub fn download(
    url: &str,
    destination: &Path,
    status_cb: &mut dyn FnMut(f32),
    cancel: &AtomicBool,
) -> Result<u64> {
    let response = agent()
        .get(url)
        .call()
        .map_err(|error| anyhow!("Download from {url} failed: {error}"))?;

    let total_size = response
        .header("content-length")
        .and_then(|value| value.parse::<u64>().ok())
        .unwrap_or(0);

    let mut reader = response.into_reader();
    let mut file = File::create(destination)
        .with_context(|| format!("Cannot write {}", destination.display()))?;

    let mut written = 0u64;
    let mut next_notify = 0.1f32;
    let mut buffer = [0u8; 64 * 1024];

    loop {
        if cancel.load(Ordering::Relaxed) {
            let _ = fs::remove_file(destination);
            bail!("Download interrupted");
        }

        let read = reader.read(&mut buffer)?;
        if read == 0 {
            break;
        }

        file.write_all(&buffer[..read])?;
        written += read as u64;

        if total_size > 0 {
            let progress = written as f32 / total_size as f32;
            if progress >= next_notify {
                status_cb(progress.min(1.0));
                next_notify += 0.01;
            }
        }
    }

    file.flush()?;

    if total_size > 0 && written < total_size {
        bail!("Download interrupted");
    }

    Ok(written)
}

pub fn check_internet(timeout_secs: u64) -> bool {
    const URLS: [&str; 2] = [
        "https://fedoraproject.org/static/hotspot.txt",
        "http://fedoraproject.org/static/hotspot.txt",
    ];

    for url in URLS {
        let agent = ureq::AgentBuilder::new()
            .timeout(Duration::from_secs(timeout_secs))
            .build();

        if agent.get(url).call().is_ok() {
            return true;
        }
    }

    false
}
