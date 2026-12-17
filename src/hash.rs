use anyhow::Result;
use md5::{Digest, Md5};
use sha1::Sha1;
use sha2::Sha256;
use std::fs::File;
use std::io::Read;
use std::path::Path;
use std::process::Command;

fn digest_file<D: Digest + Default>(path: &Path) -> Result<String> {
    let mut file = File::open(path)?;
    let mut hasher = D::new();
    let mut buffer = [0u8; 128 * 1024];

    loop {
        let read = file.read(&mut buffer)?;
        if read == 0 {
            break;
        }
        hasher.update(&buffer[..read]);
    }

    let digest = hasher.finalize();
    Ok(digest.iter().map(|byte| format!("{byte:02x}")).collect())
}

fn external_digest(tool: &str, path: &Path) -> Result<String> {
    let output = Command::new(tool).arg(path).output()?;
    if !output.status.success() {
        anyhow::bail!("{tool} failed");
    }
    let text = String::from_utf8_lossy(&output.stdout);
    let value = text.split_whitespace().next().unwrap_or("").to_string();
    if value.is_empty() {
        anyhow::bail!("{tool} returned no hash");
    }
    Ok(value)
}

pub fn md5_file(path: &Path) -> Result<String> {
    external_digest("md5sum", path).or_else(|_| digest_file::<Md5>(path))
}

pub fn hash_file_all(path: &Path) -> Result<(String, String, String)> {
    let path = path.to_path_buf();
    let handles: Vec<_> = ["md5sum", "sha1sum", "sha256sum"]
        .into_iter()
        .map(|tool| {
            let path = path.clone();
            std::thread::spawn(move || external_digest(tool, &path))
        })
        .collect();

    let mut values = Vec::new();
    let mut ok = true;
    for handle in handles {
        match handle.join() {
            Ok(Ok(value)) if !value.is_empty() => values.push(value),
            _ => {
                ok = false;
                break;
            }
        }
    }

    if ok && values.len() == 3 {
        return Ok((values[0].clone(), values[1].clone(), values[2].clone()));
    }

    rust_hash_file_all(&path)
}

fn rust_hash_file_all(path: &Path) -> Result<(String, String, String)> {
    let mut file = File::open(path)?;
    let mut md5 = Md5::new();
    let mut sha1 = Sha1::new();
    let mut sha256 = Sha256::new();
    let mut buffer = [0u8; 128 * 1024];

    loop {
        let read = file.read(&mut buffer)?;
        if read == 0 {
            break;
        }
        let chunk = &buffer[..read];
        md5.update(chunk);
        sha1.update(chunk);
        sha256.update(chunk);
    }

    let hex =
        |digest: &[u8]| -> String { digest.iter().map(|byte| format!("{byte:02x}")).collect() };
    Ok((
        hex(&md5.finalize()),
        hex(&sha1.finalize()),
        hex(&sha256.finalize()),
    ))
}

pub fn sha1_file(path: &Path) -> Result<String> {
    external_digest("sha1sum", path).or_else(|_| digest_file::<Sha1>(path))
}

pub fn sha256_file(path: &Path) -> Result<String> {
    external_digest("sha256sum", path).or_else(|_| digest_file::<Sha256>(path))
}
