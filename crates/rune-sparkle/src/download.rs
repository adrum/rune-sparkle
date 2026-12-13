//! Fetching appcasts and update files.

use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use crate::error::{Error, Result};
use crate::signature::PublicKey;

/// An HTTP(S) transport. The default uses ureq; supply your own to reuse an
/// existing client, add headers or proxies, or to test.
pub trait Fetch: Send + Sync {
    /// Starts a GET request, returning the body's length when known and a
    /// reader over it. Fails for non-success statuses.
    fn get(&self, url: &str) -> Result<(Option<u64>, Box<dyn Read + Send>)>;
}

/// Cancels a download from another thread.
#[derive(Clone, Debug, Default)]
pub struct CancelToken(Arc<AtomicBool>);

impl CancelToken {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn cancel(&self) {
        self.0.store(true, Ordering::SeqCst);
    }

    pub fn is_cancelled(&self) -> bool {
        self.0.load(Ordering::SeqCst)
    }
}

/// Download progress.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Progress {
    pub received: u64,
    /// From the appcast's `length`, else the server's `Content-Length`.
    pub total: Option<u64>,
}

impl Progress {
    /// 0.0–1.0, when the total is known.
    pub fn fraction(&self) -> Option<f64> {
        self.total.filter(|&t| t > 0).map(|t| (self.received as f64 / t as f64).min(1.0))
    }
}

/// Reads a whole response, refusing more than `max` bytes.
pub fn get_bytes(fetch: &dyn Fetch, url: &str, max: usize) -> Result<Vec<u8>> {
    let (_, reader) = fetch.get(url)?;
    let mut data = Vec::new();
    reader.take(max as u64 + 1).read_to_end(&mut data).map_err(|e| Error::Network(e.to_string()))?;
    if data.len() > max {
        return Err(Error::Network(format!("{url} is larger than {max} bytes")));
    }
    Ok(data)
}

/// Downloads `url` into `dir`, checking length and EdDSA signature. The
/// file only gets its final name once it has verified.
#[allow(clippy::too_many_arguments)]
pub(crate) fn download_verified(
    fetch: &dyn Fetch,
    url: &str,
    expected_length: u64,
    ed_signature: &str,
    key: &PublicKey,
    dir: &Path,
    file_name: &str,
    progress: &mut dyn FnMut(Progress),
    cancel: &CancelToken,
) -> Result<PathBuf> {
    std::fs::create_dir_all(dir).map_err(Error::io("creating the download folder", dir))?;
    let (content_length, mut reader) = fetch.get(url)?;
    let total = (expected_length > 0).then_some(expected_length).or(content_length);
    // Keep the whole file in memory too: Ed25519 signs the full message,
    // so it has to be read once more to verify anyway.
    let mut data = Vec::with_capacity(total.unwrap_or(0).min(512 * 1024 * 1024) as usize);
    let mut buf = vec![0u8; 256 * 1024];
    let limit = total.map_or(u64::MAX, |t| t.saturating_add(1));
    progress(Progress { received: 0, total });
    let mut last_report = std::time::Instant::now();
    loop {
        if cancel.is_cancelled() {
            return Err(Error::Cancelled);
        }
        let n = reader.read(&mut buf).map_err(|e| Error::Network(e.to_string()))?;
        if n == 0 {
            break;
        }
        data.extend_from_slice(&buf[..n]);
        if data.len() as u64 > limit && expected_length > 0 {
            return Err(Error::Length { expected: expected_length, actual: data.len() as u64 });
        }
        // At most ~20 calls a second, so each can wake a UI.
        if last_report.elapsed() >= std::time::Duration::from_millis(50) {
            last_report = std::time::Instant::now();
            progress(Progress { received: data.len() as u64, total });
        }
    }
    progress(Progress { received: data.len() as u64, total });
    if expected_length > 0 && data.len() as u64 != expected_length {
        return Err(Error::Length { expected: expected_length, actual: data.len() as u64 });
    }
    key.verify(&data, ed_signature)?;

    let mut tmp = tempfile::NamedTempFile::new_in(dir).map_err(Error::io("saving the download", dir))?;
    tmp.write_all(&data).map_err(Error::io("saving the download", dir))?;
    tmp.as_file().sync_all().map_err(Error::io("saving the download", dir))?;
    let path = dir.join(file_name);
    tmp.persist(&path).map_err(|e| Error::io("saving the download", &path)(e.error))?;
    Ok(path)
}

/// A file name for a download: the URL's last segment, made safe.
pub(crate) fn file_name_for(url: &str, fallback_ext: &str) -> String {
    let last = url.split(['?', '#']).next().unwrap_or("").rsplit('/').next().unwrap_or("");
    let decoded = percent_decode(last);
    let safe: String =
        decoded.chars().map(|c| if c.is_alphanumeric() || "._-+ ()".contains(c) { c } else { '_' }).collect();
    let safe = safe.trim_matches(['.', ' ']).to_string();
    if safe.is_empty() { format!("update.{fallback_ext}") } else { safe }
}

fn percent_decode(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            let hex = std::str::from_utf8(&bytes[i + 1..i + 3]).ok().and_then(|h| u8::from_str_radix(h, 16).ok());
            if let Some(b) = hex {
                out.push(b);
                i += 3;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

#[cfg(feature = "http")]
pub use http::HttpFetch;

#[cfg(feature = "http")]
mod http {
    use super::*;
    use std::time::Duration;

    /// The default transport: ureq with rustls, following redirects.
    pub struct HttpFetch {
        agent: ureq::Agent,
    }

    impl HttpFetch {
        pub fn new(user_agent: &str) -> HttpFetch {
            let config = ureq::Agent::config_builder()
                .user_agent(user_agent)
                .timeout_connect(Some(Duration::from_secs(20)))
                .timeout_recv_response(Some(Duration::from_secs(30)))
                .max_redirects(10)
                .https_only(false)
                .tls_config(
                    // ring rather than aws-lc-rs: no C toolchain or cmake to
                    // cross-compile. It lacks post-quantum key exchange,
                    // which rustls flags as deprecated; signatures, not TLS,
                    // are what make an update trustworthy here.
                    #[allow(deprecated)]
                    ureq::tls::TlsConfig::builder()
                        .provider(ureq::tls::TlsProvider::Rustls)
                        .unversioned_rustls_crypto_provider(Arc::new(rustls::crypto::ring::default_provider()))
                        .build(),
                )
                .build();
            HttpFetch { agent: config.into() }
        }
    }

    impl Fetch for HttpFetch {
        fn get(&self, url: &str) -> Result<(Option<u64>, Box<dyn Read + Send>)> {
            let response = self.agent.get(url).call().map_err(|e| Error::Network(format!("{url}: {e}")))?;
            let length = response
                .headers()
                .get("content-length")
                .and_then(|v| v.to_str().ok())
                .and_then(|v| v.trim().parse().ok());
            let reader = response.into_body().into_with_config().limit(u64::MAX).reader();
            Ok((length, Box::new(reader)))
        }
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use std::collections::HashMap;

    /// Serves canned bodies.
    #[derive(Default)]
    pub struct MemoryFetch(pub HashMap<String, Vec<u8>>);

    impl Fetch for MemoryFetch {
        fn get(&self, url: &str) -> Result<(Option<u64>, Box<dyn Read + Send>)> {
            let body = self.0.get(url).cloned().ok_or_else(|| Error::Network(format!("404 {url}")))?;
            Ok((Some(body.len() as u64), Box::new(std::io::Cursor::new(body))))
        }
    }

    #[test]
    fn file_names() {
        assert_eq!(file_name_for("https://x/App%201.0-setup.exe?t=1", "exe"), "App 1.0-setup.exe");
        assert_eq!(file_name_for("https://x/", "zip"), "update.zip");
        assert_eq!(file_name_for("https://x/..%2F..%2Fevil", "zip"), "_.._evil");
        assert_eq!(percent_decode("a%2"), "a%2");
    }

    #[test]
    fn progress_fraction() {
        assert_eq!(Progress { received: 5, total: Some(10) }.fraction(), Some(0.5));
        assert_eq!(Progress { received: 5, total: None }.fraction(), None);
    }

    #[cfg(feature = "sign")]
    #[test]
    fn verifies_downloads() {
        let key = crate::signature::PrivateKey::generate().unwrap();
        let body = b"installer bytes".to_vec();
        let sig = key.sign(&body);
        let mut fetch = MemoryFetch::default();
        fetch.0.insert("https://x/a.exe".into(), body.clone());
        let dir = tempfile::tempdir().unwrap();
        let cancel = CancelToken::new();
        let mut seen = vec![];
        let path = download_verified(
            &fetch,
            "https://x/a.exe",
            body.len() as u64,
            &sig,
            &key.public_key(),
            dir.path(),
            "a.exe",
            &mut |p| seen.push(p),
            &cancel,
        )
        .unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), body);
        assert_eq!(seen.last().unwrap().received, body.len() as u64);

        // Wrong length, wrong signature, cancelled: nothing is left behind.
        let other = tempfile::tempdir().unwrap();
        assert!(matches!(
            download_verified(
                &fetch,
                "https://x/a.exe",
                3,
                &sig,
                &key.public_key(),
                other.path(),
                "a.exe",
                &mut |_| {},
                &cancel
            ),
            Err(Error::Length { .. })
        ));
        let bad = key.sign(b"something else");
        assert!(matches!(
            download_verified(
                &fetch,
                "https://x/a.exe",
                0,
                &bad,
                &key.public_key(),
                other.path(),
                "a.exe",
                &mut |_| {},
                &cancel
            ),
            Err(Error::Signature(_))
        ));
        cancel.cancel();
        assert!(matches!(
            download_verified(
                &fetch,
                "https://x/a.exe",
                0,
                &sig,
                &key.public_key(),
                other.path(),
                "a.exe",
                &mut |_| {},
                &cancel
            ),
            Err(Error::Cancelled)
        ));
        assert_eq!(std::fs::read_dir(other.path()).unwrap().count(), 0);
    }
}
