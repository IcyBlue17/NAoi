use std::collections::HashMap;
use std::io::{Cursor, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::Duration;

use image::{DynamicImage, ImageFormat, Rgba, RgbaImage};
use image_webp::WebPDecoder;
use naoi_s3::{
    CredentialStore, DEFAULT_KEY_TEMPLATE, ImageProcessOptions, MemoryCredentialStore,
    S3Credentials, S3Settings, S3Uploader, SystemKeyringStore, UploadState, process_image,
};

#[derive(Debug, Clone)]
struct RecordedRequest {
    method: String,
    path: String,
    query: String,
    content_type: Option<String>,
}

#[derive(Debug, Clone)]
struct StoredObject {
    bytes: Vec<u8>,
    content_type: Option<String>,
    sha_meta: Option<String>,
}

type ObjectStore = Arc<Mutex<HashMap<String, StoredObject>>>;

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

    fn stored_object(&self, path: &str) -> Option<StoredObject> {
        self.objects
            .lock()
            .expect("lock objects")
            .get(path)
            .cloned()
    }

    /// Puts an object as if another tool had uploaded it (no NAoi hash metadata).
    fn insert_foreign(&self, path: &str, bytes: &[u8]) {
        self.objects.lock().expect("lock objects").insert(
            path.to_string(),
            StoredObject {
                bytes: bytes.to_vec(),
                content_type: None,
                sha_meta: None,
            },
        );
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
    let mut sha_meta: Option<String> = None;
    for line in lines {
        if let Some((k, v)) = line.split_once(':') {
            let key = k.trim().to_ascii_lowercase();
            let val = v.trim().to_string();
            if key == "content-length" {
                content_length = val.parse().unwrap_or(0);
            } else if key == "content-type" {
                content_type = Some(val);
            } else if key == "x-amz-meta-naoi-sha256" {
                sha_meta = Some(val);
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

    requests
        .lock()
        .expect("lock requests")
        .push(RecordedRequest {
            method: method.clone(),
            path: path.clone(),
            query: query.clone(),
            content_type: content_type.clone(),
        });

    if force_down {
        let resp = "HTTP/1.1 503 Service Unavailable\r\nContent-Length: 11\r\nConnection: close\r\n\r\nserver down";
        let _ = stream.write_all(resp.as_bytes());
        let _ = stream.flush();
        return;
    }

    let response = match method.as_str() {
        "HEAD" => match objects.lock().expect("lock objects").get(&path) {
            Some(obj) => {
                let meta = obj
                    .sha_meta
                    .as_ref()
                    .map(|s| format!("x-amz-meta-naoi-sha256: {s}\r\n"))
                    .unwrap_or_default();
                format!("HTTP/1.1 200 OK\r\n{meta}Content-Length: 0\r\nConnection: close\r\n\r\n")
            }
            None => "HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
                .to_string(),
        },
        "PUT" => {
            objects.lock().expect("lock objects").insert(
                path,
                StoredObject {
                    bytes: body,
                    content_type,
                    sha_meta,
                },
            );
            "HTTP/1.1 200 OK\r\nETag: \"mock-etag\"\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
                .to_string()
        }
        "GET" if !query.contains("list-type=2") => {
            match objects.lock().expect("lock objects").get(&path) {
                Some(obj) => {
                    let mut head = format!(
                        "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                        obj.bytes.len()
                    )
                    .into_bytes();
                    head.extend_from_slice(&obj.bytes);
                    let _ = stream.write_all(&head);
                    let _ = stream.flush();
                    return;
                }
                None => "HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
                    .to_string(),
            }
        }
        "DELETE" => {
            objects.lock().expect("lock objects").remove(&path);
            "HTTP/1.1 204 No Content\r\nConnection: close\r\n\r\n".to_string()
        }
        "GET" if query.contains("list-type=2") => {
            let prefix = query
                .split('&')
                .find_map(|kv| kv.strip_prefix("prefix="))
                .map(|p| p.replace("%2F", "/"))
                .unwrap_or_default();
            let bucket_root = format!("{}/", path.trim_end_matches('/'));
            let mut keys: Vec<(String, usize)> = objects
                .lock()
                .expect("lock objects")
                .iter()
                .filter_map(|(k, v)| {
                    k.strip_prefix(&bucket_root)
                        .filter(|key| key.starts_with(&prefix))
                        .map(|key| (key.to_string(), v.bytes.len()))
                })
                .collect();
            keys.sort();
            let contents: String = keys
                .iter()
                .enumerate()
                .map(|(i, (k, size))| {
                    format!(
                        "<Contents><Key>{k}</Key><LastModified>2026-12-0{}T10:00:00.000Z</LastModified><ETag>\"e\"</ETag><Size>{size}</Size><StorageClass>STANDARD</StorageClass></Contents>",
                        i + 1
                    )
                })
                .collect();
            let xml = format!(
                "<?xml version=\"1.0\" encoding=\"UTF-8\"?><ListBucketResult xmlns=\"http://s3.amazonaws.com/doc/2006-03-01/\"><Name>naoi-bucket</Name><Prefix>{prefix}</Prefix><KeyCount>{}</KeyCount><MaxKeys>1000</MaxKeys><IsTruncated>false</IsTruncated>{contents}</ListBucketResult>",
                keys.len()
            );
            format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/xml\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{xml}",
                xml.len()
            )
        }
        _ => "HTTP/1.1 405 Method Not Allowed\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
            .to_string(),
    };
    let _ = stream.write_all(response.as_bytes());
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
        key_template: DEFAULT_KEY_TEMPLATE.to_string(),
    }
}

#[test]
fn defaults_match_spec() {
    let s3 = S3Settings::default();
    assert!(!s3.path_style);
    assert!(s3.compress_webp);
    assert_eq!(s3.max_edge_px, 1920);
    assert_eq!(s3.key_template, "{dir}/{year}/{month}/{name}-{hash8}.{ext}");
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
    let webp_passthrough = process_image(&jpeg_webp.bytes, "webp", &opts).expect("preserve webp");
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
    let resized_jpeg = process_image(&jpeg_bytes, "jpg", &resize_only_opts).expect("resize jpeg");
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
    assert_eq!(mem_store.load().expect("load").as_ref(), Some(&creds));

    let debug_text = format!("{creds:?}");
    assert!(debug_text.contains("[REDACTED]"));
    assert!(!debug_text.contains("SUPER_SECRET_ACCESS_KEY_VALUE"));

    mem_store.delete().expect("delete credentials");
    assert_eq!(mem_store.load().expect("after delete"), None);

    let keyring_mem = SystemKeyringStore::memory_fallback("io.naoi.s3.test");
    assert!(!keyring_mem.is_native());
    keyring_mem.save(&creds).expect("keyring save");
    assert_eq!(keyring_mem.load().expect("keyring load"), Some(creds));
    keyring_mem.delete().expect("keyring delete");
    assert_eq!(keyring_mem.load().expect("keyring after delete"), None);

    let _ = SystemKeyringStore::new().backend_name();

    let settings = S3Settings {
        endpoint: "https://s3.us-east-1.amazonaws.com".to_string(),
        region: "us-east-1".to_string(),
        bucket: "my-blog".to_string(),
        ..S3Settings::default()
    };
    let json = serde_json::to_string_pretty(&settings).expect("serialize settings");
    assert!(!json.contains("access_key_id"));
    assert!(!json.contains("secret_access_key"));
}

#[test]
fn s3_provider_urls() {
    let aws = S3Settings {
        endpoint: "https://s3.us-west-2.amazonaws.com".to_string(),
        region: "us-west-2".to_string(),
        bucket: "naoi-assets".to_string(),
        ..S3Settings::default()
    };
    assert_eq!(
        aws.public_url("2026/12/abcd.webp").expect("aws url"),
        "https://naoi-assets.s3.us-west-2.amazonaws.com/2026/12/abcd.webp"
    );

    let r2 = S3Settings {
        endpoint: "https://account123.r2.cloudflarestorage.com".to_string(),
        region: "auto".to_string(),
        bucket: "blog".to_string(),
        public_url_prefix: "https://img.example.com/blog/".to_string(),
        ..S3Settings::default()
    };
    assert_eq!(
        r2.public_url("/2026/12/abcd.webp").expect("r2 cdn url"),
        "https://img.example.com/blog/2026/12/abcd.webp"
    );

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

    let oss = S3Settings {
        endpoint: "https://oss-cn-hangzhou.aliyuncs.com".to_string(),
        region: "cn-hangzhou".to_string(),
        bucket: "naoi-oss".to_string(),
        ..S3Settings::default()
    };
    assert_eq!(
        oss.public_url("2026/12/abcd.webp").expect("oss url"),
        "https://naoi-oss.oss-cn-hangzhou.aliyuncs.com/2026/12/abcd.webp"
    );
}

fn mock_uploader(server: &MockS3Server, prefix: &str) -> S3Uploader {
    let creds = Arc::new(MemoryCredentialStore::with_credentials(S3Credentials::new(
        "AKIA_MOCK_KEY",
        "SECRET_MOCK_KEY",
    )));
    S3Uploader::new(test_settings(&server.addr, prefix), creds).expect("create uploader")
}

#[test]
fn mock_s3_head_404_put_200_progress_and_dedup() {
    let server = MockS3Server::start();
    let uploader = mock_uploader(&server, "https://cdn.naoi.dev/media");

    let png = encode_test_png(160, 120, false);
    let mut states = Vec::new();
    let first = uploader
        .upload_image(&png, "png", "Cover Image", "posts/hello", |st| {
            states.push(st)
        })
        .expect("first upload succeeds");

    assert!(!first.deduplicated);
    assert!(first.object_key.starts_with("posts/hello/"));
    assert!(first.object_key.contains("/cover-image-"));
    assert!(first.object_key.ends_with(".webp"));
    assert_eq!((first.width, first.height), (160, 120));
    let expected_cdn_url = format!("https://cdn.naoi.dev/media/{}", first.object_key);
    assert_eq!(first.url, expected_cdn_url);
    assert_eq!(server.head_count(), 1);
    assert_eq!(server.put_count(), 1);

    assert!(matches!(states.first(), Some(UploadState::Queued)));
    assert!(states.contains(&UploadState::Uploading { percent: 0 }));
    assert!(states.contains(&UploadState::Uploading { percent: 100 }));
    assert_eq!(
        states.last(),
        Some(&UploadState::Uploaded {
            url: expected_cdn_url.clone()
        })
    );

    let reqs = server.requests();
    let mock_path = format!("/naoi-bucket/{}", first.object_key);
    assert_eq!(reqs[0].method, "HEAD");
    assert_eq!(reqs[0].path, mock_path);
    assert!(reqs[0].query.contains("X-Amz-Signature="));
    assert_eq!(reqs[1].method, "PUT");
    assert_eq!(reqs[1].path, mock_path);
    assert!(reqs[1].query.contains("X-Amz-Signature="));
    assert!(reqs[1].query.contains("x-amz-meta-naoi-sha256"));
    assert_eq!(reqs[1].content_type.as_deref(), Some("image/webp"));

    let stored = server.stored_object(&mock_path).expect("object stored");
    assert_eq!(stored.content_type.as_deref(), Some("image/webp"));
    assert_eq!(stored.sha_meta.as_deref(), Some(first.sha256_hex.as_str()));
    assert_eq!(&stored.bytes[0..4], b"RIFF");

    // Same image again: HEAD finds the same hash and skips the PUT.
    let second = uploader
        .upload_image(&png, "png", "Cover Image", "posts/hello", |_| {})
        .expect("deduplicated upload succeeds");
    assert!(second.deduplicated);
    assert_eq!(second.url, expected_cdn_url);
    assert_eq!(server.put_count(), 1);
}

#[test]
fn name_clash_with_a_different_file_gets_a_hash_suffix() {
    let server = MockS3Server::start();
    let creds = Arc::new(MemoryCredentialStore::with_credentials(S3Credentials::new(
        "AKIA_MOCK_KEY",
        "SECRET_MOCK_KEY",
    )));
    let settings = S3Settings {
        key_template: "img/{name}.{ext}".to_string(),
        compress_webp: false,
        ..test_settings(&server.addr, "https://cdn.naoi.dev")
    };
    let uploader = S3Uploader::new(settings, creds).expect("create uploader");
    server.insert_foreign("/naoi-bucket/img/photo.png", b"someone else's file");

    let png = encode_test_png(20, 20, false);
    let outcome = uploader
        .upload_image(&png, "png", "photo", "", |_| {})
        .expect("upload");
    assert!(!outcome.deduplicated);
    let hash8 = &outcome.sha256_hex[..8];
    assert_eq!(outcome.object_key, format!("img/photo-{hash8}.png"));
    assert_eq!(
        server
            .stored_object("/naoi-bucket/img/photo.png")
            .expect("original kept")
            .bytes,
        b"someone else's file"
    );

    // Uploading the same image again finds it under the renamed key.
    let again = uploader
        .upload_image(&png, "png", "photo", "", |_| {})
        .expect("upload again");
    assert!(again.deduplicated);
    assert_eq!(again.object_key, outcome.object_key);
    assert_eq!(server.put_count(), 1);
}

#[test]
fn list_and_delete_objects() {
    let server = MockS3Server::start();
    let uploader = mock_uploader(&server, "");
    server.insert_foreign("/naoi-bucket/blog/a.png", b"aaaa");
    server.insert_foreign("/naoi-bucket/blog/b.png", b"bb");
    server.insert_foreign("/naoi-bucket/other/c.png", b"c");

    let all = uploader.list_objects("").expect("list all");
    assert_eq!(all.len(), 3);
    // Newest first.
    assert_eq!(all[0].key, "other/c.png");

    let blog = uploader.list_objects("blog/").expect("list prefix");
    let keys: Vec<&str> = blog.iter().map(|o| o.key.as_str()).collect();
    assert_eq!(keys, ["blog/b.png", "blog/a.png"]);
    assert_eq!(blog[1].size_bytes, 4);

    assert_eq!(
        uploader.get_object("blog/a.png", 100).expect("get"),
        b"aaaa"
    );
    assert!(uploader.get_object("blog/a.png", 3).is_err());
    assert!(uploader.get_object("blog/missing.png", 100).is_err());

    uploader.delete_object("blog/a.png").expect("delete");
    assert!(server.stored_object("/naoi-bucket/blog/a.png").is_none());
    assert_eq!(uploader.list_objects("blog/").expect("list again").len(), 1);

    uploader.test_connection().expect("connection ok");
}

#[test]
fn missing_credentials_and_server_errors_are_reported() {
    let server = MockS3Server::start();
    let uploader = S3Uploader::new(
        test_settings(&server.addr, ""),
        Arc::new(MemoryCredentialStore::new()),
    )
    .expect("create uploader");
    let png = encode_test_png(4, 4, false);
    let mut states = Vec::new();
    assert!(
        uploader
            .upload_image(&png, "png", "a", "", |s| states.push(s))
            .is_err()
    );
    assert!(matches!(states.last(), Some(UploadState::Failed { .. })));
    assert!(uploader.test_connection().is_err());

    let uploader = mock_uploader(&server, "");
    server.set_down(true);
    assert!(uploader.upload_image(&png, "png", "a", "", |_| {}).is_err());
    assert!(uploader.list_objects("").is_err());
}

#[test]
fn large_payload_reports_intermediate_progress_and_endpoint_url() {
    let server = MockS3Server::start();
    let creds = Arc::new(MemoryCredentialStore::with_credentials(S3Credentials::new(
        "AKIA_MOCK_KEY",
        "SECRET_MOCK_KEY",
    )));
    let settings = S3Settings {
        compress_webp: false,
        key_template: "big/{name}.{ext}".to_string(),
        ..test_settings(&server.addr, "")
    };
    let uploader = S3Uploader::new(settings, creds).expect("create uploader");

    // Noise does not compress, so the PNG stays large.
    let mut img = RgbaImage::new(300, 300);
    let mut seed: u32 = 12345;
    for pixel in img.pixels_mut() {
        seed = seed.wrapping_mul(1_103_515_245).wrapping_add(12345);
        let b = seed.to_le_bytes();
        *pixel = Rgba([b[0], b[1], b[2], 255]);
    }
    let mut png = Vec::new();
    DynamicImage::ImageRgba8(img)
        .write_to(&mut Cursor::new(&mut png), ImageFormat::Png)
        .expect("encode noise PNG");
    assert!(png.len() > 100 * 1024);

    let mut states = Vec::new();
    let outcome = uploader
        .upload_image(&png, "png", "noise", "", |s| states.push(s))
        .expect("upload large image");
    assert_eq!(
        outcome.url,
        format!("{}/naoi-bucket/big/noise.png", server.addr)
    );
    let mid: Vec<u8> = states
        .iter()
        .filter_map(|s| match s {
            UploadState::Uploading { percent } if *percent > 0 && *percent < 100 => Some(*percent),
            _ => None,
        })
        .collect();
    assert!(
        !mid.is_empty(),
        "expected intermediate progress, got {states:?}"
    );
    assert!(mid.windows(2).all(|w| w[0] <= w[1]));
}
