use std::io::{self, Cursor, Read};
use std::sync::{Arc, mpsc};
use std::time::Duration;

use anyhow::{Context, Result, bail};
use reqwest::StatusCode;
use reqwest::blocking::{Body, Client};
use rusty_s3::S3Action;
use serde::{Deserialize, Serialize};

use crate::compress::process_image;
use crate::config::{KeyVars, S3Settings, key_with_suffix, sha256_hex, validate_object_key};
use crate::credentials::CredentialStore;

const DEFAULT_CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
const DEFAULT_REQUEST_TIMEOUT: Duration = Duration::from_secs(120);
const DEFAULT_PRESIGN_TTL: Duration = Duration::from_secs(300);
const PROGRESS_CHUNK_BYTES: usize = 16 * 1024;
/// Metadata header holding the SHA-256 of the uploaded bytes, used to tell whether an
/// existing object under the same key is the same image.
const SHA256_META_HEADER: &str = "x-amz-meta-naoi-sha256";
const MAX_LIST_PAGES: usize = 50;

/// Lifecycle state of an S3 image upload.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum UploadState {
    Queued,
    Uploading { percent: u8 },
    Uploaded { url: String },
    Failed { error: String },
}

/// Prepared image payload and metadata ready for upload or offline caching.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PreparedUpload {
    pub bytes: Vec<u8>,
    pub object_key: String,
    pub content_type: String,
    pub sha256_hex: String,
    pub extension: String,
    pub width: u32,
    pub height: u32,
}

/// Successful S3 upload result.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UploadOutcome {
    pub url: String,
    pub width: u32,
    pub height: u32,
    pub object_key: String,
    pub sha256_hex: String,
    pub deduplicated: bool,
    pub size_bytes: usize,
}

/// One object returned by [`S3Uploader::list_objects`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RemoteObject {
    pub key: String,
    pub size_bytes: u64,
    /// RFC 3339 time as returned by the server, may be empty.
    pub last_modified: String,
}

/// S3-compatible object uploader with `HEAD` deduplication and `PUT` progress callbacks.
#[derive(Clone)]
pub struct S3Uploader {
    settings: S3Settings,
    credentials: Arc<dyn CredentialStore>,
    client: Client,
    presign_ttl: Duration,
}

impl std::fmt::Debug for S3Uploader {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("S3Uploader")
            .field("settings", &self.settings)
            .field("credential_backend", &self.credentials.backend_name())
            .field("presign_ttl", &self.presign_ttl)
            .finish()
    }
}

impl S3Uploader {
    /// Creates a new `S3Uploader` with default HTTP timeouts.
    pub fn new(settings: S3Settings, credentials: Arc<dyn CredentialStore>) -> Result<Self> {
        Self::with_timeouts(
            settings,
            credentials,
            DEFAULT_CONNECT_TIMEOUT,
            DEFAULT_REQUEST_TIMEOUT,
        )
    }

    /// Creates a new `S3Uploader` with explicit HTTP connect and request timeouts.
    pub fn with_timeouts(
        settings: S3Settings,
        credentials: Arc<dyn CredentialStore>,
        connect_timeout: Duration,
        request_timeout: Duration,
    ) -> Result<Self> {
        let mut builder = Client::builder()
            .connect_timeout(connect_timeout)
            .timeout(request_timeout);

        if is_loopback_endpoint(&settings.endpoint) {
            builder = builder.no_proxy();
        }

        let client = builder.build().context("failed to build S3 HTTP client")?;

        Ok(Self {
            settings,
            credentials,
            client,
            presign_ttl: DEFAULT_PRESIGN_TTL,
        })
    }

    /// Sets the presigned URL validity duration.
    pub fn with_presign_ttl(mut self, ttl: Duration) -> Self {
        self.presign_ttl = ttl;
        self
    }

    /// Returns the non-secret S3 settings.
    pub fn settings(&self) -> &S3Settings {
        &self.settings
    }

    /// Returns the credential store used to sign requests.
    pub fn credential_store(&self) -> &Arc<dyn CredentialStore> {
        &self.credentials
    }

    /// Processes `raw_bytes` (resize and optional WebP conversion) and formats the S3
    /// object key from the original file `name` and the upload folder `dir`.
    pub fn prepare_image(
        &self,
        raw_bytes: &[u8],
        original_ext: &str,
        name: &str,
        dir: &str,
    ) -> Result<PreparedUpload> {
        let processed = process_image(
            raw_bytes,
            original_ext,
            &self.settings.image_process_options(),
        )?;
        let hash = sha256_hex(&processed.bytes);
        let vars = KeyVars::now(&processed.bytes, name, dir, &processed.extension);
        let object_key = self.settings.format_object_key(&vars)?;

        Ok(PreparedUpload {
            bytes: processed.bytes,
            object_key,
            content_type: processed.content_type,
            sha256_hex: hash,
            extension: processed.extension,
            width: processed.width,
            height: processed.height,
        })
    }

    /// Processes and uploads an image. See [`Self::upload_prepared`].
    pub fn upload_image<F>(
        &self,
        raw_bytes: &[u8],
        original_ext: &str,
        name: &str,
        dir: &str,
        mut on_state: F,
    ) -> Result<UploadOutcome>
    where
        F: FnMut(UploadState),
    {
        let prepared = match self.prepare_image(raw_bytes, original_ext, name, dir) {
            Ok(p) => p,
            Err(err) => {
                on_state(UploadState::Failed {
                    error: err.to_string(),
                });
                return Err(err);
            }
        };
        self.upload_prepared(&prepared, on_state)
    }

    /// Uploads a prepared payload. A `HEAD` first checks the key: if the same bytes are
    /// already there nothing is sent; if a different file holds the key, the content
    /// hash is appended to the name instead of overwriting it.
    pub fn upload_prepared<F>(
        &self,
        prepared: &PreparedUpload,
        on_state: F,
    ) -> Result<UploadOutcome>
    where
        F: FnMut(UploadState),
    {
        let mut outcome = self.upload_object_inner(
            &prepared.object_key,
            &prepared.bytes,
            &prepared.content_type,
            &prepared.sha256_hex,
            on_state,
        )?;
        outcome.width = prepared.width;
        outcome.height = prepared.height;
        Ok(outcome)
    }

    fn signing_credentials(&self) -> Result<rusty_s3::Credentials> {
        match self.credentials.load()? {
            Some(c) if !c.is_empty() => Ok(c.to_rusty_s3()),
            _ => bail!("还没有填写这个存储的 Access Key"),
        }
    }

    /// Lists objects under `prefix`, newest first. Stops after a few thousand keys.
    pub fn list_objects(&self, prefix: &str) -> Result<Vec<RemoteObject>> {
        let bucket = self.settings.bucket()?;
        let creds = self.signing_credentials()?;
        let mut out = Vec::new();
        let mut token: Option<String> = None;
        for _ in 0..MAX_LIST_PAGES {
            let mut action = bucket.list_objects_v2(Some(&creds));
            if !prefix.is_empty() {
                action.with_prefix(prefix);
            }
            if let Some(t) = token.as_deref() {
                action.with_continuation_token(t);
            }
            let url = action.sign(self.presign_ttl);
            let resp = self
                .client
                .get(url)
                .send()
                .context("S3 list request failed")?;
            let status = resp.status();
            let body = resp.text().unwrap_or_default();
            if !status.is_success() {
                bail!("S3 list returned HTTP {status}: {}", snippet(&body));
            }
            let parsed = rusty_s3::actions::ListObjectsV2::parse_response(&body)
                .map_err(|err| anyhow::anyhow!("could not parse S3 list response: {err}"))?;
            out.extend(parsed.contents.into_iter().map(|c| RemoteObject {
                key: c.key,
                size_bytes: c.size.unwrap_or(0),
                last_modified: c.last_modified.unwrap_or_default(),
            }));
            match parsed.next_continuation_token {
                Some(next) if !next.is_empty() => token = Some(next),
                _ => break,
            }
        }
        out.sort_by(|a, b| {
            b.last_modified
                .cmp(&a.last_modified)
                .then(a.key.cmp(&b.key))
        });
        Ok(out)
    }

    /// Deletes one object.
    pub fn delete_object(&self, key: &str) -> Result<()> {
        let clean_key = validate_object_key(key)?;
        let bucket = self.settings.bucket()?;
        let creds = self.signing_credentials()?;
        let url = bucket
            .delete_object(Some(&creds), &clean_key)
            .sign(self.presign_ttl);
        let resp = self
            .client
            .delete(url)
            .send()
            .context("S3 DELETE request failed")?;
        let status = resp.status();
        if !status.is_success() {
            let body = resp.text().unwrap_or_default();
            bail!("S3 DELETE returned HTTP {status}: {}", snippet(&body));
        }
        Ok(())
    }

    /// Downloads one object, refusing anything larger than `max_bytes`.
    pub fn get_object(&self, key: &str, max_bytes: u64) -> Result<Vec<u8>> {
        let clean_key = validate_object_key(key)?;
        let bucket = self.settings.bucket()?;
        let creds = self.signing_credentials()?;
        let url = bucket
            .get_object(Some(&creds), &clean_key)
            .sign(self.presign_ttl);
        let resp = self
            .client
            .get(url)
            .send()
            .context("S3 GET request failed")?;
        let status = resp.status();
        if !status.is_success() {
            bail!("S3 GET returned HTTP {status}");
        }
        if resp.content_length().is_some_and(|len| len > max_bytes) {
            bail!("object is larger than {max_bytes} bytes");
        }
        let mut out = Vec::new();
        resp.take(max_bytes + 1)
            .read_to_end(&mut out)
            .context("failed to read S3 object")?;
        if out.len() as u64 > max_bytes {
            bail!("object is larger than {max_bytes} bytes");
        }
        Ok(out)
    }

    /// Checks that the bucket can be listed with the saved keys.
    pub fn test_connection(&self) -> Result<()> {
        let bucket = self.settings.bucket()?;
        let creds = self.signing_credentials()?;
        let mut action = bucket.list_objects_v2(Some(&creds));
        action.with_max_keys(1);
        let url = action.sign(self.presign_ttl);
        let resp = self.client.get(url).send().context("无法连接到 S3")?;
        let status = resp.status();
        if !status.is_success() {
            let body = resp.text().unwrap_or_default();
            bail!("S3 返回 HTTP {status}: {}", snippet(&body));
        }
        Ok(())
    }

    /// Looks up `key`: `None` when free, `Some(sha)` when taken (`sha` empty if the
    /// object carries no NAoi hash).
    fn head_existing(
        &self,
        bucket: &rusty_s3::Bucket,
        creds: &rusty_s3::Credentials,
        key: &str,
    ) -> Result<Option<String>> {
        let head_url = bucket.head_object(Some(creds), key).sign(self.presign_ttl);
        let resp = self
            .client
            .head(head_url)
            .send()
            .map_err(|err| anyhow::anyhow!("S3 HEAD request failed: {err}"))?;
        let status = resp.status();
        if status.is_success() {
            let sha = resp
                .headers()
                .get(SHA256_META_HEADER)
                .and_then(|v| v.to_str().ok())
                .unwrap_or_default()
                .to_string();
            return Ok(Some(sha));
        }
        if status == StatusCode::NOT_FOUND || status == StatusCode::FORBIDDEN {
            return Ok(None);
        }
        bail!("S3 HEAD returned unexpected status: {status}")
    }

    fn upload_object_inner<F>(
        &self,
        object_key: &str,
        bytes: &[u8],
        content_type: &str,
        sha256_hex: &str,
        mut on_state: F,
    ) -> Result<UploadOutcome>
    where
        F: FnMut(UploadState),
    {
        let clean_key = match validate_object_key(object_key) {
            Ok(k) => k,
            Err(err) => {
                on_state(UploadState::Failed {
                    error: err.to_string(),
                });
                return Err(err);
            }
        };

        let bucket = match self.settings.bucket() {
            Ok(b) => b,
            Err(err) => {
                on_state(UploadState::Failed {
                    error: err.to_string(),
                });
                return Err(err);
            }
        };

        let public_url = match self.settings.public_url(&clean_key) {
            Ok(u) => u,
            Err(err) => {
                on_state(UploadState::Failed {
                    error: err.to_string(),
                });
                return Err(err);
            }
        };

        let s3_creds = match self.signing_credentials() {
            Ok(c) => c,
            Err(err) => {
                on_state(UploadState::Failed {
                    error: err.to_string(),
                });
                return Err(err);
            }
        };

        on_state(UploadState::Queued);

        let content_addressed = self.settings.key_is_content_addressed();
        let mut clean_key = clean_key;
        let mut public_url = public_url;
        let mut renamed = false;
        loop {
            match self.head_existing(&bucket, &s3_creds, &clean_key) {
                Ok(None) => break,
                Ok(Some(existing)) => {
                    let same = existing == sha256_hex || (existing.is_empty() && content_addressed);
                    if same {
                        on_state(UploadState::Uploaded {
                            url: public_url.clone(),
                        });
                        return Ok(UploadOutcome {
                            url: public_url,
                            width: 0,
                            height: 0,
                            object_key: clean_key,
                            sha256_hex: sha256_hex.to_string(),
                            deduplicated: true,
                            size_bytes: bytes.len(),
                        });
                    }
                    if renamed {
                        let msg = format!("{clean_key} 已被另一个文件占用");
                        on_state(UploadState::Failed { error: msg.clone() });
                        bail!("{msg}");
                    }
                    renamed = true;
                    let hash8: String = sha256_hex.chars().take(8).collect();
                    clean_key = key_with_suffix(&clean_key, &hash8);
                    public_url = match self.settings.public_url(&clean_key) {
                        Ok(u) => u,
                        Err(err) => {
                            on_state(UploadState::Failed {
                                error: err.to_string(),
                            });
                            return Err(err);
                        }
                    };
                }
                Err(err) => {
                    on_state(UploadState::Failed {
                        error: err.to_string(),
                    });
                    return Err(err);
                }
            }
        }

        // Signed PUT with streaming upload progress.
        on_state(UploadState::Uploading { percent: 0 });

        let mut put_action = bucket.put_object(Some(&s3_creds), &clean_key);
        put_action
            .headers_mut()
            .insert("content-type", content_type);
        put_action
            .headers_mut()
            .insert(SHA256_META_HEADER, sha256_hex.to_string());
        let put_url = put_action.sign(self.presign_ttl);

        let size_bytes = bytes.len();
        let owned_bytes = bytes.to_vec();
        let (tx, rx) = mpsc::channel::<StreamMsg>();

        let put_result = std::thread::scope(|scope| {
            let client = &self.client;
            let sender_tx = tx.clone();
            let handle = scope.spawn(move || {
                let reader = ProgressReader::new(owned_bytes, tx);
                let mut req = client
                    .put(put_url)
                    .header(reqwest::header::CONTENT_TYPE, content_type)
                    .header(SHA256_META_HEADER, sha256_hex);
                if size_bytes == 0 {
                    req = req.header(reqwest::header::CONTENT_LENGTH, 0);
                } else {
                    req = req.body(Body::sized(reader, size_bytes as u64));
                }
                let res = req.send();
                let _ = sender_tx.send(StreamMsg::Done(res));
            });

            let mut final_resp = None;
            while let Ok(msg) = rx.recv() {
                match msg {
                    StreamMsg::Progress(percent) => {
                        on_state(UploadState::Uploading { percent });
                    }
                    StreamMsg::Done(res) => {
                        final_resp = Some(res);
                        break;
                    }
                }
            }

            let _ = handle.join();
            final_resp
        });

        let put_resp = match put_result {
            Some(Ok(resp)) => resp,
            Some(Err(err)) => {
                let msg = format!("S3 PUT request failed: {err}");
                on_state(UploadState::Failed { error: msg.clone() });
                bail!("{msg}");
            }
            None => {
                let msg = "S3 PUT worker exited without a response".to_string();
                on_state(UploadState::Failed { error: msg.clone() });
                bail!("{msg}");
            }
        };

        let put_status = put_resp.status();
        if !put_status.is_success() {
            let body_snippet = put_resp.text().unwrap_or_default();
            let snippet_trimmed = body_snippet.trim();
            let msg = if snippet_trimmed.is_empty() {
                format!("S3 PUT returned HTTP {put_status}")
            } else {
                let truncated: String = snippet_trimmed.chars().take(200).collect();
                format!("S3 PUT returned HTTP {put_status}: {truncated}")
            };
            on_state(UploadState::Failed { error: msg.clone() });
            bail!("{msg}");
        }

        on_state(UploadState::Uploading { percent: 100 });
        on_state(UploadState::Uploaded {
            url: public_url.clone(),
        });

        Ok(UploadOutcome {
            url: public_url,
            width: 0,
            height: 0,
            object_key: clean_key,
            sha256_hex: sha256_hex.to_string(),
            deduplicated: false,
            size_bytes,
        })
    }
}

enum StreamMsg {
    Progress(u8),
    Done(reqwest::Result<reqwest::blocking::Response>),
}

struct ProgressReader {
    cursor: Cursor<Vec<u8>>,
    total: u64,
    sent: u64,
    last_percent: u8,
    tx: mpsc::Sender<StreamMsg>,
}

impl ProgressReader {
    fn new(bytes: Vec<u8>, tx: mpsc::Sender<StreamMsg>) -> Self {
        let total = bytes.len() as u64;
        Self {
            cursor: Cursor::new(bytes),
            total,
            sent: 0,
            last_percent: 0,
            tx,
        }
    }
}

impl Read for ProgressReader {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if buf.is_empty() {
            return Ok(0);
        }
        let max_len = buf.len().min(PROGRESS_CHUNK_BYTES);
        let n = self.cursor.read(&mut buf[..max_len])?;
        if n > 0 && self.total > 0 {
            self.sent = self.sent.saturating_add(n as u64);
            let pct = ((self.sent.saturating_mul(100)) / self.total).min(99) as u8;
            if pct > self.last_percent {
                self.last_percent = pct;
                let _ = self.tx.send(StreamMsg::Progress(pct));
            }
        }
        Ok(n)
    }
}

fn snippet(body: &str) -> String {
    body.trim().chars().take(200).collect()
}

fn is_loopback_endpoint(endpoint: &str) -> bool {
    let Ok(url) = url::Url::parse(endpoint.trim()) else {
        return false;
    };
    matches!(
        url.host_str(),
        Some("127.0.0.1" | "::1" | "[::1]" | "localhost")
    )
}
