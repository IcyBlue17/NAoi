use std::collections::HashMap;
use std::fs;
use std::io::{Cursor, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::thread::{self, JoinHandle};
use std::time::Duration;

use image::{DynamicImage, ImageFormat, Rgba, RgbaImage};
use image_webp::WebPDecoder;
use naoi_s3::{
    BackoffConfig, CredentialStore, ImageConfig, ImageMode, ImageProcessOptions, LocalImageConfig,
    MemoryCredentialStore, QueueWorkerEvent, S3Credentials, S3Settings, S3Uploader,
    SystemKeyringStore, UploadOrQueued, UploadQueue, UploadQueueWorker, UploadState,
    format_object_key_at, process_image, save_local_image, sha256_hex,
};
use tempfile::TempDir;

#[derive(Debug, Clone)]
struct RecordedRequest {
    method: String,
    path: String,
    query: String,
    content_type: Option<String>,
}

type ObjectStore = Arc<Mutex<HashMap<String, (Vec<u8>, Option<String>)>>>;

struct MockS3Server {
    addr: String,
    port: u16,
    objects: ObjectStore,
    requests: Arc<Mutex<Vec<RecordedRequest>>>,
    force_down: Arc<AtomicBool>,
    shutdown: Arc<AtomicBool>,
    handle: Option<JoinHandle<()>>,
}

impl MockS3Server {
    fn start() -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind mock S3 listener");
        listener
            .set_nonblocking(true)
            .expect("set mock S3 listener nonblocking");
        let port = listener.local_addr().expect("local_addr").port();
        let addr = format!("http://127.0.0.1:{port}");

        let objects = Arc::new(Mutex::new(HashMap::new()));
        let requests = Arc::new(Mutex::new(Vec::new()));
        let force_down = Arc::new(AtomicBool::new(false));
        let shutdown = Arc::new(AtomicBool::new(false));

        let srv_objects = Arc::clone(&objects);
        let srv_requests = Arc::clone(&requests);
        let srv_down = Arc::clone(&force_down);
        let srv_shutdown = Arc::clone(&shutdown);

        let handle = thread::spawn(move || {
            while !srv_shutdown.load(Ordering::Acquire) {
                match listener.accept() {
                    Ok((stream, _)) => {
                        let _ = stream.set_nonblocking(false);
                        let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
                        handle_connection(
                            stream,
                            &srv_objects,
                            &srv_requests,
                            srv_down.load(Ordering::Acquire),
                        );
                    }
                    Err(err) if err.kind() == std::io::ErrorKind::WouldBlock => {
                        thread::sleep(Duration::from_millis(5));
                    }
                    Err(_) => break,
                }
            }
        });

        Self {
            addr,
            port,
            objects,
            requests,
            force_down,
            shutdown,
            handle: Some(handle),
        }
    }

    fn set_down(&self, down: bool) {
        self.force_down.store(down, Ordering::Release);
    }

    fn requests(&self) -> Vec<RecordedRequest> {
        self.requests.lock().expect("lock requests").clone()
    }

    fn put_count(&self) -> usize {
        self.requests
            .lock()
            .expect("lock requests")
            .iter()
            .filter(|r| r.method == "PUT")
            .count()
    }

    fn head_count(&self) -> usize {
        self.requests
            .lock()
            .expect("lock requests")
            .iter()
            .filter(|r| r.method == "HEAD")
            .count()
    }

    fn stored_object(&self, path: &str) -> Option<(Vec<u8>, Option<String>)> {
        self.objects.lock().expect("lock objects").get(path).cloned()
    }
}

impl Drop for MockS3Server {
    fn drop(&mut self) {
        self.shutdown.store(true, Ordering::Release);
        let _ = TcpStream::connect(("127.0.0.1", self.port));
        if let Some(handle) = self.handle.take() {
            let _ = handle.join();
        }
    }
}

fn handle_connection(
    mut stream: TcpStream,
    objects: &ObjectStore,
    requests: &Arc<Mutex<Vec<RecordedRequest>>>,
    force_down: bool,
) {
    let mut buf = Vec::new();
    let mut temp = [0u8; 4096];
    let header_end = loop {
        match stream.read(&mut temp) {
            Ok(0) => return,
            Ok(n) => {
                buf.extend_from_slice(&temp[..n]);
                if let Some(pos) = find_subslice(&buf, b"\r\n\r\n") {
                    break pos + 4;
                }
            }
            Err(_) => return,
        }
    };

    let header_text = String::from_utf8_lossy(&buf[..header_end]);
    let mut lines = header_text.split("\r\n");
    let request_line = lines.next().unwrap_or_default();
    let mut parts = request_line.split_whitespace();
    let method = parts.next().unwrap_or_default().to_string();
    let target = parts.next().unwrap_or_default();
    let (path, query) = match target.split_once('?') {
        Some((p, q)) => (p.to_string(), q.to_string()),
        None => (target.to_string(), String::new()),
    };

    let mut content_length: usize = 0;
    let mut content_type: Option<String> = None;
    for line in lines {
        if let Some((k, v)) = line.split_once(':') {
            let key = k.trim().to_ascii_lowercase();
            let val = v.trim().to_string();
            if key == "content-length" {
                content_length = val.parse().unwrap_or(0);
            } else if key == "content-type" {
                content_type = Some(val);
            }
        }
    }

    let mut body = buf[header_end..].to_vec();
    while body.len() < content_length {
        let missing = content_length - body.len();
        let mut chunk = vec![0u8; missing.min(16384)];
        match stream.read(&mut chunk) {
            Ok(0) | Err(_) => break,
            Ok(n) => body.extend_from_slice(&chunk[..n]),
        }
    }
    body.truncate(content_length);

    requests.lock().expect("lock requests").push(RecordedRequest {
        method: method.clone(),
        path: path.clone(),
        query,
        content_type: content_type.clone(),
    });

    if force_down {
        let resp = "HTTP/1.1 503 Service Unavailable\r\nContent-Length: 11\r\nConnection: close\r\n\r\nserver down";
        let _ = stream.write_all(resp.as_bytes());
        let _ = stream.flush();
        return;
    }

    match method.as_str() {
        "HEAD" => {
            let exists = objects.lock().expect("lock objects").contains_key(&path);
            let status = if exists {
                "200 OK"
            } else {
                "404 Not Found"
            };
            let resp = format!("HTTP/1.1 {status}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
            let _ = stream.write_all(resp.as_bytes());
        }
        "PUT" => {
            objects
                .lock()
                .expect("lock objects")
                .insert(path, (body, content_type));
            let resp = "HTTP/1.1 200 OK\r\nETag: \"mock-etag\"\r\nContent-Length: 0\r\nConnection: close\r\n\r\n";
            let _ = stream.write_all(resp.as_bytes());
        }
        _ => {
            let resp = "HTTP/1.1 405 Method Not Allowed\r\nContent-Length: 0\r\nConnection: close\r\n\r\n";
            let _ = stream.write_all(resp.as_bytes());
        }
    }
    let _ = stream.flush();
}

fn find_subslice(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack.windows(needle.len()).position(|w| w == needle)
}

fn encode_test_png(width: u32, height: u32, with_alpha: bool) -> Vec<u8> {
    let mut img = RgbaImage::new(width, height);
    for (x, y, pixel) in img.enumerate_pixels_mut() {
        let r = ((x * 255) / width.max(1)) as u8;
        let g = ((y * 255) / height.max(1)) as u8;
        let b = (((x + y) * 127) / (width + height).max(1)) as u8;
        let a = if with_alpha && (x + y) % 2 == 0 {
            180
        } else {
            255
        };
        *pixel = Rgba([r, g, b, a]);
    }
    let dyn_img = if with_alpha {
        DynamicImage::ImageRgba8(img)
    } else {
        DynamicImage::ImageRgb8(DynamicImage::ImageRgba8(img).to_rgb8())
    };
    let mut out = Vec::new();
    dyn_img
        .write_to(&mut Cursor::new(&mut out), ImageFormat::Png)
        .expect("encode test PNG");
    out
}

fn test_settings(endpoint: &str, prefix: &str) -> S3Settings {
    S3Settings {
        endpoint: endpoint.to_string(),
        region: "us-east-1".to_string(),
        bucket: "naoi-bucket".to_string(),
        public_url_prefix: prefix.to_string(),
        path_style: true,
        compress_webp: true,
        max_edge_px: 1920,
        key_template: "{year}/{month}/{hash}.{ext}".to_string(),
    }
}

#[test]
fn defaults_match_spec() {
    assert_eq!(ImageMode::default(), ImageMode::Local);
    assert_eq!(LocalImageConfig::default().dir_template, "./{article_stem}");
    let s3 = S3Settings::default();
    assert!(!s3.path_style);
    assert!(s3.compress_webp);
    assert_eq!(s3.max_edge_px, 1920);
    assert_eq!(s3.key_template, "{year}/{month}/{hash}.{ext}");
}

#[test]
fn local_image_save_and_deduplication() {
    let dir = TempDir::new().expect("tempdir");
    let article_path = dir.path().join("posts").join("winter-cocoa.md");
    fs::create_dir_all(article_path.parent().expect("parent")).expect("mkdir");
    fs::write(&article_path, "# Winter Cocoa\n").expect("write article");

    let png = encode_test_png(64, 48, false);
    let expected_hash = sha256_hex(&png);
    let expected_hash8 = &expected_hash[..8];

    let first = save_local_image(&article_path, "./{article_stem}", &png, ".PNG")
        .expect("save first local image");
    assert!(!first.deduplicated);
    assert_eq!(first.sha256_hex, expected_hash);
    assert_eq!(
        first.markdown_link,
        format!("./winter-cocoa/{expected_hash8}.png")
    );
    assert_eq!(
        first.abs_path,
        dir.path()
            .join("posts")
            .join("winter-cocoa")
            .join(format!("{expected_hash8}.png"))
    );
    assert_eq!(fs::read(&first.abs_path).expect("read saved"), png);

    let second = save_local_image(&article_path, "./{article_stem}", &png, "png")
        .expect("save duplicate local image");
    assert!(second.deduplicated);
    assert_eq!(second.abs_path, first.abs_path);
    assert_eq!(second.markdown_link, first.markdown_link);

    // Custom nested dir template
    let nested = save_local_image(&article_path, "assets/{article_stem}/", &png, "png")
        .expect("save custom template");
    assert_eq!(
        nested.markdown_link,
        format!("./assets/winter-cocoa/{expected_hash8}.png")
    );
    assert!(nested.abs_path.exists());

    // Dot dir template stores beside article
    let flat = save_local_image(&article_path, ".", &png, "png").expect("save flat template");
    assert_eq!(flat.markdown_link, format!("./{expected_hash8}.png"));
    assert_eq!(
        flat.abs_path,
        dir.path()
            .join("posts")
            .join(format!("{expected_hash8}.png"))
    );
}

#[test]
fn webp_compression_and_max_edge_resize() {
    // Large landscape PNG exceeds 1920px default max edge
    let landscape_png = encode_test_png(2000, 1000, false);
    let opts = ImageProcessOptions {
        compress_webp: true,
        max_edge_px: 1920,
        webp_quality: 85,
    };
    let processed = process_image(&landscape_png, "png", &opts).expect("process landscape");
    assert!(processed.was_resized);
    assert!(processed.was_converted);
    assert_eq!(processed.width, 1920);
    assert_eq!(processed.height, 960);
    assert_eq!(processed.extension, "webp");
    assert_eq!(processed.content_type, "image/webp");
    assert_eq!(&processed.bytes[0..4], b"RIFF");
    assert_eq!(&processed.bytes[8..12], b"WEBP");

    let decoder = WebPDecoder::new(Cursor::new(&processed.bytes)).expect("decode output webp");
    assert_eq!(decoder.dimensions(), (1920, 960));

    // Portrait RGBA PNG with alpha channel
    let portrait_png = encode_test_png(400, 1000, true);
    let portrait_opts = ImageProcessOptions {
        compress_webp: true,
        max_edge_px: 500,
        webp_quality: 80,
    };
    let portrait = process_image(&portrait_png, "png", &portrait_opts).expect("process portrait");
    assert!(portrait.was_resized);
    assert_eq!(portrait.width, 200);
    assert_eq!(portrait.height, 500);
    assert_eq!(&portrait.bytes[0..4], b"RIFF");
    assert_eq!(&portrait.bytes[8..12], b"WEBP");
    let portrait_dec = WebPDecoder::new(Cursor::new(&portrait.bytes)).expect("decode rgba webp");
    assert_eq!(portrait_dec.dimensions(), (200, 500));

    // JPEG and GIF inputs decode and convert cleanly to WebP
    let rgb_img = DynamicImage::ImageRgb8(
        DynamicImage::ImageRgba8(RgbaImage::from_pixel(120, 80, Rgba([40, 120, 200, 255])))
            .to_rgb8(),
    );
    let mut jpeg_bytes = Vec::new();
    rgb_img
        .write_to(&mut Cursor::new(&mut jpeg_bytes), ImageFormat::Jpeg)
        .expect("encode jpeg");
    let jpeg_webp = process_image(&jpeg_bytes, "jpg", &opts).expect("convert jpeg to webp");
    assert_eq!(jpeg_webp.extension, "webp");
    assert_eq!(&jpeg_webp.bytes[0..4], b"RIFF");
    assert_eq!(&jpeg_webp.bytes[8..12], b"WEBP");

    let mut gif_bytes = Vec::new();
    rgb_img
        .write_to(&mut Cursor::new(&mut gif_bytes), ImageFormat::Gif)
        .expect("encode gif");
    let gif_webp = process_image(&gif_bytes, "gif", &opts).expect("convert gif to webp");
    assert_eq!(gif_webp.extension, "webp");
    assert_eq!(&gif_webp.bytes[0..4], b"RIFF");
    assert_eq!(&gif_webp.bytes[8..12], b"WEBP");

    // WebP input within max_edge_px passes through unchanged
    let webp_passthrough =
        process_image(&jpeg_webp.bytes, "webp", &opts).expect("preserve webp");
    assert!(!webp_passthrough.was_resized);
    assert!(!webp_passthrough.was_converted);
    assert_eq!(webp_passthrough.bytes, jpeg_webp.bytes);

    // Disabled compression preserves exact PNG/JPEG bytes when within max edge
    let small_png = encode_test_png(120, 80, false);
    let passthrough_opts = ImageProcessOptions {
        compress_webp: false,
        max_edge_px: 1920,
        webp_quality: 85,
    };
    let preserved = process_image(&small_png, "png", &passthrough_opts).expect("preserve png");
    assert!(!preserved.was_resized);
    assert!(!preserved.was_converted);
    assert_eq!(preserved.bytes, small_png);
    assert_eq!(preserved.extension, "png");

    // Disabled compression still resizes if over max_edge_px while keeping JPEG format
    let resize_only_opts = ImageProcessOptions {
        compress_webp: false,
        max_edge_px: 60,
        webp_quality: 85,
    };
    let resized_jpeg =
        process_image(&jpeg_bytes, "jpg", &resize_only_opts).expect("resize jpeg");
    assert!(resized_jpeg.was_resized);
    assert!(!resized_jpeg.was_converted);
    assert_eq!(resized_jpeg.extension, "jpg");
    assert_eq!(resized_jpeg.width, 60);
    assert_eq!(resized_jpeg.height, 40);

    // Unsupported format (SVG) preserves raw bytes cleanly
    let svg_bytes = b"<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"10\" height=\"10\"></svg>";
    let svg_out = process_image(svg_bytes, "svg", &opts).expect("preserve svg");
    assert!(!svg_out.was_converted);
    assert_eq!(svg_out.extension, "svg");
    assert_eq!(svg_out.content_type, "image/svg+xml");
    assert_eq!(svg_out.bytes, svg_bytes);
}

#[test]
fn credential_store_and_settings_never_serialize_secrets() {
    let mem_store = MemoryCredentialStore::new();
    assert!(!mem_store.is_persistent());
    assert_eq!(mem_store.load().expect("initial load"), None);

    let creds = S3Credentials::new("AKIA_TEST_KEY_ID", "SUPER_SECRET_ACCESS_KEY_VALUE");
    mem_store.save(&creds).expect("save credentials");
    let loaded = mem_store.load().expect("load credentials");
    assert_eq!(loaded.as_ref(), Some(&creds));

    let debug_text = format!("{creds:?}");
    assert!(debug_text.contains("[REDACTED]"));
    assert!(!debug_text.contains("SUPER_SECRET_ACCESS_KEY_VALUE"));

    mem_store.delete().expect("delete credentials");
    assert_eq!(mem_store.load().expect("after delete"), None);

    // Also test the keyring_core::Entry backend path via SystemKeyringStore memory fallback
    let keyring_mem = SystemKeyringStore::memory_fallback("io.naoi.s3.test");
    assert!(!keyring_mem.is_native());
    assert_eq!(keyring_mem.load().expect("initial keyring load"), None);
    keyring_mem.save(&creds).expect("keyring save");
    assert_eq!(keyring_mem.load().expect("keyring load"), Some(creds));
    keyring_mem.delete().expect("keyring delete");
    assert_eq!(keyring_mem.load().expect("keyring after delete"), None);

    // Ensure SystemKeyringStore::new() degrades gracefully on headless systems
    let auto_store = SystemKeyringStore::new();
    let _ = auto_store.backend_name();

    // Verify S3Settings and ImageConfig serialization never contain secrets
    let cfg = ImageConfig {
        mode: ImageMode::S3,
        local: LocalImageConfig::default(),
        s3: S3Settings {
            endpoint: "https://s3.us-east-1.amazonaws.com".to_string(),
            region: "us-east-1".to_string(),
            bucket: "my-blog".to_string(),
            public_url_prefix: "https://cdn.example.com".to_string(),
            ..S3Settings::default()
        },
    };
    let json = serde_json::to_string_pretty(&cfg).expect("serialize ImageConfig");
    assert!(!json.contains("access_key_id"));
    assert!(!json.contains("secret_access_key"));
    assert!(!json.contains("AKIA_TEST_KEY_ID"));
    assert!(!json.contains("SUPER_SECRET_ACCESS_KEY_VALUE"));
}

#[test]
fn s3_provider_urls_and_object_key_template() {
    // AWS S3 virtual-hosted
    let aws = S3Settings {
        endpoint: "https://s3.us-west-2.amazonaws.com".to_string(),
        region: "us-west-2".to_string(),
        bucket: "naoi-assets".to_string(),
        path_style: false,
        ..S3Settings::default()
    };
    assert_eq!(
        aws.public_url("2026/12/abcd.webp").expect("aws url"),
        "https://naoi-assets.s3.us-west-2.amazonaws.com/2026/12/abcd.webp"
    );

    // Cloudflare R2 with custom CDN prefix
    let r2 = S3Settings {
        endpoint: "https://account123.r2.cloudflarestorage.com".to_string(),
        region: "auto".to_string(),
        bucket: "blog".to_string(),
        public_url_prefix: "https://img.example.com/blog/".to_string(),
        path_style: false,
        ..S3Settings::default()
    };
    assert_eq!(
        r2.public_url("/2026/12/abcd.webp").expect("r2 cdn url"),
        "https://img.example.com/blog/2026/12/abcd.webp"
    );

    // MinIO path-style
    let minio = S3Settings {
        endpoint: "http://127.0.0.1:9000".to_string(),
        region: "us-east-1".to_string(),
        bucket: "media".to_string(),
        path_style: true,
        ..S3Settings::default()
    };
    assert_eq!(
        minio.public_url("2026/12/abcd.webp").expect("minio url"),
        "http://127.0.0.1:9000/media/2026/12/abcd.webp"
    );

    // Aliyun OSS and Tencent COS virtual-hosted
    let oss = S3Settings {
        endpoint: "https://oss-cn-hangzhou.aliyuncs.com".to_string(),
        region: "cn-hangzhou".to_string(),
        bucket: "naoi-oss".to_string(),
        path_style: false,
        ..S3Settings::default()
    };
    assert_eq!(
        oss.public_url("2026/12/abcd.webp").expect("oss url"),
        "https://naoi-oss.oss-cn-hangzhou.aliyuncs.com/2026/12/abcd.webp"
    );

    let cos = S3Settings {
        endpoint: "https://cos.ap-shanghai.myqcloud.com".to_string(),
        region: "ap-shanghai".to_string(),
        bucket: "naoi-1250000000".to_string(),
        path_style: false,
        ..S3Settings::default()
    };
    assert_eq!(
        cos.public_url("2026/12/abcd.webp").expect("cos url"),
        "https://naoi-1250000000.cos.ap-shanghai.myqcloud.com/2026/12/abcd.webp"
    );

    let key = format_object_key_at(
        "{year}/{month}/{hash}.{ext}",
        2026,
        2,
        4,
        "0123456789abcdef",
        ".WEBP",
    )
    .expect("format object key");
    assert_eq!(key, "2026/02/0123456789abcdef.webp");
}

#[test]
fn mock_s3_head_404_put_200_progress_and_dedup() {
    let server = MockS3Server::start();
    let creds = Arc::new(MemoryCredentialStore::with_credentials(S3Credentials::new(
        "AKIA_MOCK_KEY",
        "SECRET_MOCK_KEY",
    )));
    let settings = test_settings(&server.addr, "https://cdn.naoi.dev/media");
    let uploader = S3Uploader::new(settings, creds).expect("create uploader");

    let png = encode_test_png(160, 120, false);
    let mut states = Vec::new();
    let first = uploader
        .upload_image(&png, "png", |st| states.push(st))
        .expect("first upload succeeds");

    assert!(!first.deduplicated);
    let expected_cdn_url = format!("https://cdn.naoi.dev/media/{}", first.object_key);
    assert_eq!(first.url, expected_cdn_url);
    assert_eq!(server.head_count(), 1);
    assert_eq!(server.put_count(), 1);

    // Check progress reached 100% and Uploaded state emitted
    assert!(matches!(states.first(), Some(UploadState::Queued)));
    assert!(states.contains(&UploadState::Uploading { percent: 0 }));
    assert!(states.contains(&UploadState::Uploading { percent: 100 }));
    assert_eq!(
        states.last(),
        Some(&UploadState::Uploaded {
            url: expected_cdn_url.clone()
        })
    );

    // Check signed requests and stored WebP payload
    let reqs = server.requests();
    let mock_path = format!("/naoi-bucket/{}", first.object_key);
    assert_eq!(reqs[0].method, "HEAD");
    assert_eq!(reqs[0].path, mock_path);
    assert!(reqs[0].query.contains("X-Amz-Algorithm=AWS4-HMAC-SHA256"));
    assert!(reqs[0].query.contains("X-Amz-Signature="));
    assert_eq!(reqs[1].method, "PUT");
    assert_eq!(reqs[1].path, mock_path);
    assert!(reqs[1].query.contains("X-Amz-Algorithm=AWS4-HMAC-SHA256"));
    assert!(reqs[1].query.contains("X-Amz-Signature="));
    assert_eq!(reqs[1].content_type.as_deref(), Some("image/webp"));

    let (stored_bytes, stored_ct) = server.stored_object(&mock_path).expect("object stored");
    assert_eq!(stored_ct.as_deref(), Some("image/webp"));
    assert_eq!(&stored_bytes[0..4], b"RIFF");
    assert_eq!(&stored_bytes[8..12], b"WEBP");

    // Upload identical image again: HEAD 200 skips PUT
    let mut dedup_states = Vec::new();
    let second = uploader
        .upload_image(&png, "png", |st| dedup_states.push(st))
        .expect("deduplicated upload succeeds");
    assert!(second.deduplicated);
    assert_eq!(second.url, expected_cdn_url);
    assert_eq!(server.head_count(), 2);
    assert_eq!(server.put_count(), 1);
    assert_eq!(
        dedup_states.last(),
        Some(&UploadState::Uploaded {
            url: expected_cdn_url
        })
    );
}

#[test]
fn mock_s3_large_payload_progress_and_endpoint_fallback_url() {
    let server = MockS3Server::start();
    let creds = Arc::new(MemoryCredentialStore::with_credentials(S3Credentials::new(
        "AKIA_MOCK_KEY",
        "SECRET_MOCK_KEY",
    )));
    // Empty public_url_prefix falls back to endpoint + bucket URL
    let settings = test_settings(&server.addr, "");
    let uploader = S3Uploader::new(settings, creds).expect("create uploader");

    let payload = vec![0x42u8; 160 * 1024];
    let mut states = Vec::new();
    let outcome = uploader
        .upload_object("2026/12/large-test.bin", &payload, "application/octet-stream", |s| {
            states.push(s);
        })
        .expect("upload large object");

    assert_eq!(
        outcome.url,
        format!("{}/naoi-bucket/2026/12/large-test.bin", server.addr)
    );
    let intermediate_pcts: Vec<u8> = states
        .iter()
        .filter_map(|s| match s {
            UploadState::Uploading { percent } if *percent > 0 && *percent < 100 => Some(*percent),
            _ => None,
        })
        .collect();
    assert!(
        !intermediate_pcts.is_empty(),
        "expected intermediate progress percentages for 160KB upload, got: {states:?}"
    );
    assert!(intermediate_pcts.windows(2).all(|w| w[0] <= w[1]));
    assert!(states.contains(&UploadState::Uploading { percent: 100 }));
}

#[test]
fn mock_s3_offline_failure_persists_across_restart_and_retry_all_pending_clears_queue() {
    let server = MockS3Server::start();
    server.set_down(true);

    let data_dir = TempDir::new().expect("tempdir");
    let queue = UploadQueue::with_data_dir(data_dir.path()).expect("create upload queue");
    assert_eq!(
        queue.queue_dir(),
        data_dir.path().join("naoi").join("upload_queue")
    );

    let creds = Arc::new(MemoryCredentialStore::with_credentials(S3Credentials::new(
        "AKIA_QUEUE_KEY",
        "SECRET_QUEUE_VALUE",
    )));
    let settings = test_settings(&server.addr, "https://cdn.naoi.dev");
    let uploader = S3Uploader::new(settings.clone(), Arc::clone(&creds) as Arc<dyn CredentialStore>)
        .expect("create uploader");

    let png = encode_test_png(100, 100, false);
    let article_path = Path::new("/tmp/blog/offline-test.md");
    let mut states = Vec::new();
    let queued_result = queue
        .upload_or_enqueue(
            &uploader,
            article_path,
            "naoi-pending://img-1",
            &png,
            "png",
            |s| states.push(s),
        )
        .expect("upload_or_enqueue queues on failure");

    assert!(states
        .iter()
        .any(|s| matches!(s, UploadState::Failed { .. })));

    let queued_item = match queued_result {
        UploadOrQueued::Queued { item, .. } => item,
        UploadOrQueued::Uploaded(_) => panic!("expected queued outcome while server is down"),
    };

    assert!(queued_item.cached_file_path.exists());
    assert!(
        queued_item
            .cached_file_path
            .starts_with(data_dir.path().join("naoi").join("upload_queue"))
    );

    // Ensure persisted queue manifest never stores secrets
    let manifest_raw =
        fs::read_to_string(queue.queue_dir().join("queue.json")).expect("read queue.json");
    assert!(!manifest_raw.contains("AKIA_QUEUE_KEY"));
    assert!(!manifest_raw.contains("SECRET_QUEUE_VALUE"));

    // Simulate app restart by dropping and recreating UploadQueue from the same data_dir
    drop(queue);
    let reopened_queue = UploadQueue::with_data_dir(data_dir.path()).expect("reopen queue");
    let pending = reopened_queue.list_pending().expect("list pending");
    assert_eq!(pending.len(), 1);
    assert_eq!(pending[0].id, queued_item.id);
    assert_eq!(pending[0].placeholder_token, "naoi-pending://img-1");

    // Server comes back online
    server.set_down(false);
    let mut retry_states = Vec::new();
    let reports = reopened_queue
        .retry_all_pending(&uploader, |item, st| {
            retry_states.push((item.id.clone(), st));
        })
        .expect("retry_all_pending");

    assert_eq!(reports.len(), 1);
    let outcome = reports[0].result.as_ref().expect("retry succeeded");
    assert_eq!(
        outcome.url,
        format!("https://cdn.naoi.dev/{}", queued_item.object_key)
    );
    assert_eq!(reopened_queue.pending_count().expect("pending count"), 0);
    assert!(!queued_item.cached_file_path.exists());
}

#[test]
fn mock_s3_network_refused_and_manual_retry_item() {
    // Grab an unused port and close it immediately to trigger real TCP connection refused
    let dead_listener = TcpListener::bind("127.0.0.1:0").expect("bind ephemeral");
    let dead_port = dead_listener.local_addr().expect("addr").port();
    drop(dead_listener);

    let data_dir = TempDir::new().expect("tempdir");
    let queue = UploadQueue::with_data_dir(data_dir.path()).expect("create queue");

    let creds = Arc::new(MemoryCredentialStore::with_credentials(S3Credentials::new(
        "AKIA_NET",
        "SECRET_NET",
    )));
    let offline_settings = test_settings(&format!("http://127.0.0.1:{dead_port}"), "https://cdn.naoi.dev");
    let offline_uploader = S3Uploader::with_timeouts(
        offline_settings,
        Arc::clone(&creds) as Arc<dyn CredentialStore>,
        Duration::from_secs(2),
        Duration::from_secs(5),
    )
    .expect("offline uploader");

    let png = encode_test_png(64, 64, false);
    let mut states = Vec::new();
    let res = queue
        .upload_or_enqueue(
            &offline_uploader,
            Path::new("/tmp/blog/net.md"),
            "naoi-pending://net-1",
            &png,
            "png",
            |s| states.push(s),
        )
        .expect("queued on connection refused");

    assert!(states
        .iter()
        .any(|s| matches!(s, UploadState::Failed { .. })));

    let item = match res {
        UploadOrQueued::Queued { item, .. } => item,
        UploadOrQueued::Uploaded(_) => panic!("expected network error to queue item"),
    };

    // Bring up a healthy mock server and manually retry_item
    let server = MockS3Server::start();
    let online_settings = test_settings(&server.addr, "https://cdn.naoi.dev");
    let online_uploader =
        S3Uploader::new(online_settings, creds).expect("online uploader");

    let outcome = queue
        .retry_item(&item.id, &online_uploader, |_| {})
        .expect("manual retry_item succeeds");
    assert_eq!(outcome.object_key, item.object_key);
    assert_eq!(queue.pending_count().expect("count after retry"), 0);
}

#[test]
fn background_worker_retries_with_backoff() {
    let server = MockS3Server::start();
    server.set_down(true);

    let data_dir = TempDir::new().expect("tempdir");
    let backoff = BackoffConfig {
        initial_delay: Duration::from_millis(30),
        max_delay: Duration::from_millis(120),
    };
    assert_eq!(backoff.delay_for_attempt(1), Duration::from_millis(30));
    assert_eq!(backoff.delay_for_attempt(2), Duration::from_millis(60));
    assert_eq!(backoff.delay_for_attempt(3), Duration::from_millis(120));
    assert_eq!(backoff.delay_for_attempt(4), Duration::from_millis(120));

    let queue = Arc::new(
        UploadQueue::with_data_dir(data_dir.path())
            .expect("create queue")
            .with_backoff(backoff),
    );

    let creds = Arc::new(MemoryCredentialStore::with_credentials(S3Credentials::new(
        "AKIA_WORKER",
        "SECRET_WORKER",
    )));
    let settings = test_settings(&server.addr, "https://cdn.naoi.dev");
    let uploader = S3Uploader::new(settings, creds).expect("uploader");

    let png = encode_test_png(48, 48, false);
    let queued = queue
        .upload_or_enqueue(
            &uploader,
            Path::new("/tmp/blog/worker.md"),
            "naoi-pending://worker-1",
            &png,
            "png",
            |_| {},
        )
        .expect("queued");
    let item = match queued {
        UploadOrQueued::Queued { item, .. } => item,
        UploadOrQueued::Uploaded(_) => panic!("expected queued"),
    };

    let (tx, rx) = mpsc::channel();
    let uploaded_count = Arc::new(AtomicUsize::new(0));
    let uploaded_count_clone = Arc::clone(&uploaded_count);

    let worker = UploadQueueWorker::spawn(
        Arc::clone(&queue),
        uploader,
        Duration::from_millis(25),
        move |event| {
            if let QueueWorkerEvent::ItemUploaded { item, outcome } = event {
                uploaded_count_clone.fetch_add(1, Ordering::AcqRel);
                let _ = tx.send((item.id, outcome.url));
            }
        },
    );

    // Recover server after initial queue failure and wake worker
    thread::sleep(Duration::from_millis(50));
    server.set_down(false);
    worker.wake();

    let (done_id, done_url) = rx
        .recv_timeout(Duration::from_secs(5))
        .expect("background worker completes upload");
    assert_eq!(done_id, item.id);
    assert_eq!(done_url, format!("https://cdn.naoi.dev/{}", item.object_key));
    assert_eq!(uploaded_count.load(Ordering::Acquire), 1);
    assert_eq!(queue.pending_count().expect("queue cleared"), 0);

    worker.shutdown();
}
