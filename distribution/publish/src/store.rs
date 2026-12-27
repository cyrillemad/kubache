use anyhow::{Context, Result, bail};
use dist_format::S3Config;
use rusty_s3::actions::ListObjectsV2;
use rusty_s3::{Bucket, Credentials, S3Action, UrlStyle};
use std::path::PathBuf;
use std::time::Duration;

pub trait ObjectStore {
    fn exists(&self, key: &str) -> Result<bool>;
    fn get(&self, key: &str) -> Result<Option<Vec<u8>>>;
    fn put(&self, key: &str, bytes: &[u8], public: bool) -> Result<()>;
    /// Deleting a missing key is not an error.
    fn delete(&self, key: &str) -> Result<()>;
    /// All keys starting with `prefix`, sorted.
    fn list(&self, prefix: &str) -> Result<Vec<String>>;
}

/// Keys map to files under `root`; `public` is ignored. For tests and fakes.
pub struct DirStore {
    pub root: PathBuf,
}

impl DirStore {
    fn path(&self, key: &str) -> PathBuf {
        key.split('/').fold(self.root.clone(), |p, c| p.join(c))
    }
}

impl ObjectStore for DirStore {
    fn exists(&self, key: &str) -> Result<bool> {
        Ok(self.path(key).is_file())
    }

    fn get(&self, key: &str) -> Result<Option<Vec<u8>>> {
        match std::fs::read(self.path(key)) {
            Ok(b) => Ok(Some(b)),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(e.into()),
        }
    }

    fn put(&self, key: &str, bytes: &[u8], _public: bool) -> Result<()> {
        let p = self.path(key);
        if let Some(parent) = p.parent() {
            std::fs::create_dir_all(parent)?;
        }
        std::fs::write(&p, bytes).with_context(|| format!("writing {}", p.display()))
    }

    fn delete(&self, key: &str) -> Result<()> {
        match std::fs::remove_file(self.path(key)) {
            Ok(()) => Ok(()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(e) => Err(e).with_context(|| format!("deleting {key}")),
        }
    }

    fn list(&self, prefix: &str) -> Result<Vec<String>> {
        fn rec(dir: &std::path::Path, rel: &str, prefix: &str, out: &mut Vec<String>) -> Result<()> {
            let rd = match std::fs::read_dir(dir) {
                Ok(rd) => rd,
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
                Err(e) => return Err(e.into()),
            };
            for entry in rd {
                let entry = entry?;
                let name = entry.file_name().to_string_lossy().into_owned();
                let key = if rel.is_empty() { name } else { format!("{rel}/{name}") };
                if entry.file_type()?.is_dir() {
                    rec(&entry.path(), &key, prefix, out)?;
                } else if key.starts_with(prefix) {
                    out.push(key);
                }
            }
            Ok(())
        }
        let mut out = Vec::new();
        rec(&self.root, "", prefix, &mut out)?;
        out.sort();
        Ok(out)
    }
}

pub struct S3Store {
    bucket: Bucket,
    creds: Credentials,
    http: reqwest::blocking::Client,
}

const SIGN_FOR: Duration = Duration::from_secs(300);

impl S3Store {
    pub fn new(cfg: &S3Config) -> Result<S3Store> {
        let style = if cfg.path_style { UrlStyle::Path } else { UrlStyle::VirtualHost };
        let bucket = Bucket::new(
            cfg.endpoint.parse().context("bad S3 endpoint url")?,
            style,
            cfg.bucket.clone(),
            cfg.region.clone(),
        )
        .context("bad S3 bucket settings")?;
        let creds = Credentials::new(cfg.access_key.clone(), cfg.secret_key.clone());
        let http = reqwest::blocking::Client::builder()
            .timeout(Duration::from_secs(600))
            .build()?;
        Ok(S3Store { bucket, creds, http })
    }

    /// Unsigned URL of an object, readable anonymously only if it was put with `public`.
    pub fn public_url(&self, key: &str) -> Result<String> {
        Ok(self.bucket.object_url(key)?.to_string())
    }
}

/// Response body for error messages, cut to ~500 chars.
fn body_snippet(resp: reqwest::blocking::Response) -> String {
    let text = resp.text().unwrap_or_default();
    let mut t: String = text.chars().take(500).collect();
    if text.chars().count() > 500 {
        t.push_str("...");
    }
    t
}

impl ObjectStore for S3Store {
    fn exists(&self, key: &str) -> Result<bool> {
        let url = self.bucket.head_object(Some(&self.creds), key).sign(SIGN_FOR);
        let resp = send(self.http.head(url))?;
        match resp.status().as_u16() {
            404 => Ok(false),
            s if (200..300).contains(&s) => Ok(true),
            403 => bail!(
                "S3 HEAD {key}: status 403 (some providers answer 403 for a missing key \
                 when the credentials lack ListBucket permission, as well as for a real access problem)"
            ),
            s => bail!("S3 HEAD {key}: status {s}"),
        }
    }

    fn get(&self, key: &str) -> Result<Option<Vec<u8>>> {
        let url = self.bucket.get_object(Some(&self.creds), key).sign(SIGN_FOR);
        let resp = send(self.http.get(url))?;
        match resp.status().as_u16() {
            404 => Ok(None),
            s if (200..300).contains(&s) => Ok(Some(resp.bytes().map_err(|e| e.without_url())?.to_vec())),
            s => bail!("S3 GET {key}: status {s}: {}", body_snippet(resp)),
        }
    }

    fn put(&self, key: &str, bytes: &[u8], public: bool) -> Result<()> {
        let mut action = self.bucket.put_object(Some(&self.creds), key);
        if public {
            // Signed into the URL, so the request must send the same header.
            action.headers_mut().insert("x-amz-acl", "public-read");
        }
        let url = action.sign(SIGN_FOR);
        let mut req = self.http.put(url).body(bytes.to_vec());
        if public {
            req = req.header("x-amz-acl", "public-read");
        }
        let resp = send(req)?;
        if !resp.status().is_success() {
            let status = resp.status();
            bail!("S3 PUT {key}: status {status}: {}", body_snippet(resp));
        }
        Ok(())
    }

    fn delete(&self, key: &str) -> Result<()> {
        let url = self.bucket.delete_object(Some(&self.creds), key).sign(SIGN_FOR);
        let resp = send(self.http.delete(url))?;
        let status = resp.status();
        if status.is_success() || status.as_u16() == 404 {
            return Ok(());
        }
        bail!("S3 DELETE {key}: status {status}: {}", body_snippet(resp))
    }

    fn list(&self, prefix: &str) -> Result<Vec<String>> {
        let mut keys = Vec::new();
        let mut token: Option<String> = None;
        loop {
            let mut action = self.bucket.list_objects_v2(Some(&self.creds));
            action.with_prefix(prefix);
            if let Some(t) = &token {
                action.with_continuation_token(t.as_str());
            }
            let resp = send(self.http.get(action.sign(SIGN_FOR)))?;
            let status = resp.status();
            if !status.is_success() {
                bail!("S3 LIST {prefix}: status {status}: {}", body_snippet(resp));
            }
            let text = resp.text().map_err(|e| e.without_url())?;
            let page = ListObjectsV2::parse_response(&text)
                .with_context(|| format!("S3 LIST {prefix}: unparseable response"))?;
            for c in page.contents {
                keys.push(percent_decode(&c.key).with_context(|| format!("S3 LIST: bad key {:?}", c.key))?);
            }
            match page.next_continuation_token {
                Some(t) if !t.is_empty() => token = Some(t),
                _ => break,
            }
        }
        keys.sort();
        Ok(keys)
    }
}

/// Sends a request; the error never contains the presigned URL (it carries the access key
/// id and a replayable signature).
fn send(req: reqwest::blocking::RequestBuilder) -> Result<reqwest::blocking::Response> {
    req.send().map_err(|e| anyhow::Error::new(e.without_url()))
}

/// ListObjectsV2 is asked for `encoding-type=url`, so keys come back percent-encoded.
fn percent_decode(s: &str) -> Result<String> {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' {
            let hex = s.get(i + 1..i + 3).context("truncated %-escape")?;
            out.push(u8::from_str_radix(hex, 16).context("bad %-escape")?);
            i += 3;
        } else {
            out.push(b[i]);
            i += 1;
        }
    }
    String::from_utf8(out).context("key is not utf-8")
}

#[cfg(test)]
mod tests {
    use super::percent_decode;

    #[test]
    fn list_keys_are_percent_decoded() {
        assert_eq!(percent_decode("builds/b1/linux-x64.json").unwrap(), "builds/b1/linux-x64.json");
        assert_eq!(percent_decode("a%2Fb%20c%C3%A9").unwrap(), "a/b c\u{e9}");
        assert!(percent_decode("bad%2").is_err());
        assert!(percent_decode("bad%zz").is_err());
    }
}
