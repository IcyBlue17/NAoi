use std::fs;
use std::io::{Read, Write};
use std::path::Path;
use std::sync::mpsc::{Receiver, Sender, channel};
use std::thread::JoinHandle;
use std::time::Duration;

use naoi_remote::protocol::{
    ClientMessage, PROTOCOL_VERSION, RemoteEvent, Request, Response, ServerMessage,
    VersionRequest, read_frame, write_frame,
};
use naoi_remote::server::{Handler, serve};
use naoi_store::{AppDirs, SnapshotTrigger, WorkspaceEvent};

fn hello() -> Request {
    Request::Hello {
        protocol_version: PROTOCOL_VERSION,
        client_version: "test".into(),
    }
}

fn handler(base: &Path) -> Handler {
    let mut h = Handler::new(AppDirs::from_base(base.join("app")));
    h.handle(hello()).unwrap();
    h
}

fn open(h: &mut Handler, folder: &Path) -> (String, usize) {
    match h
        .handle(Request::OpenFolder {
            path: folder.to_string_lossy().into_owned(),
            ignore_patterns: vec![],
            use_cache: false,
        })
        .unwrap()
    {
        Response::Opened { root, index, .. } => (root, index.articles.len()),
        other => panic!("unexpected {other:?}"),
    }
}

fn text(resp: Response) -> String {
    match resp {
        Response::Text(t) => t,
        other => panic!("unexpected {other:?}"),
    }
}

#[test]
fn handshake_rules() {
    let tmp = tempfile::tempdir().unwrap();
    let mut h = Handler::new(AppDirs::from_base(tmp.path()));
    assert!(h.handle(Request::Rescan).is_err());
    let err = h
        .handle(Request::Hello {
            protocol_version: PROTOCOL_VERSION + 1,
            client_version: "x".into(),
        })
        .unwrap_err();
    assert!(err.to_string().contains("mismatch"));
    assert!(matches!(h.handle(hello()).unwrap(), Response::Hello { .. }));
    assert!(h.handle(Request::Rescan).is_err());
}

#[test]
fn open_read_write_rescan() {
    let tmp = tempfile::tempdir().unwrap();
    let blog = tmp.path().join("blog");
    fs::create_dir_all(blog.join("posts")).unwrap();
    fs::write(blog.join("posts/a.md"), "---\ntitle: Alpha\n---\nbody\n").unwrap();
    fs::write(tmp.path().join("outside.txt"), "secret").unwrap();

    let mut h = handler(tmp.path());
    let (root, count) = open(&mut h, &blog);
    assert_eq!(count, 1);
    assert_eq!(
        root,
        fs::canonicalize(&blog).unwrap().to_string_lossy().replace('\\', "/")
    );

    let a = text(h.handle(Request::ReadText { rel: "posts/a.md".into() }).unwrap());
    assert!(a.contains("Alpha"));

    h.handle(Request::WriteText {
        rel: "posts/b.md".into(),
        content: "---\ntitle: Beta\n---\nhello\n".into(),
    })
    .unwrap();
    assert_eq!(
        fs::read_to_string(blog.join("posts/b.md")).unwrap(),
        "---\ntitle: Beta\n---\nhello\n"
    );

    match h
        .handle(Request::RescanArticle { rel: "posts/b.md".into() })
        .unwrap()
    {
        Response::Article(Some(entry)) => assert_eq!(entry.title, "Beta"),
        other => panic!("unexpected {other:?}"),
    }
    match h.handle(Request::Rescan).unwrap() {
        Response::Index(idx) => assert_eq!(idx.articles.len(), 2),
        other => panic!("unexpected {other:?}"),
    }
    fs::remove_file(blog.join("posts/b.md")).unwrap();
    assert!(matches!(
        h.handle(Request::RescanArticle { rel: "posts/b.md".into() }).unwrap(),
        Response::Article(None)
    ));

    match h.handle(Request::FileModified { rel: "posts/a.md".into() }).unwrap() {
        Response::Modified(Some(secs)) => assert!(secs > 1_000_000_000),
        other => panic!("unexpected {other:?}"),
    }
    match h.handle(Request::ReadTexts {
        rels: vec!["posts/a.md".into(), "missing.md".into()],
    })
    .unwrap()
    {
        Response::Texts(v) => {
            assert!(v[0].is_some());
            assert!(v[1].is_none());
        }
        other => panic!("unexpected {other:?}"),
    }
}

#[test]
fn rejects_paths_outside_the_folder() {
    let tmp = tempfile::tempdir().unwrap();
    let blog = tmp.path().join("blog");
    fs::create_dir_all(&blog).unwrap();
    fs::write(tmp.path().join("outside.txt"), "secret").unwrap();
    fs::write(tmp.path().join("pic.png"), [1u8, 2, 3]).unwrap();
    let mut h = handler(tmp.path());
    open(&mut h, &blog);

    for rel in ["../outside.txt", "a/../../outside.txt", "/etc/passwd", ""] {
        assert!(h.handle(Request::ReadText { rel: rel.into() }).is_err(), "{rel}");
        assert!(
            h.handle(Request::WriteText {
                rel: rel.into(),
                content: "x".into()
            })
            .is_err(),
            "{rel}"
        );
        assert!(h.handle(Request::RescanArticle { rel: rel.into() }).is_err());
        assert!(
            h.handle(Request::Version(VersionRequest::TagVersion {
                rel: rel.into(),
                content: "x".into(),
                tag_name: "v".into(),
            }))
            .is_err()
        );
    }
    assert!(!tmp.path().join("outside.txt").to_string_lossy().is_empty());
    assert_eq!(fs::read_to_string(tmp.path().join("outside.txt")).unwrap(), "secret");

    // Absolute paths: images are readable, other files outside the folder are not.
    let abs_txt = tmp.path().join("outside.txt");
    assert!(
        h.handle(Request::ReadBytes {
            path: abs_txt.to_string_lossy().into_owned()
        })
        .is_err()
    );
    let abs_png = tmp.path().join("pic.png");
    match h
        .handle(Request::ReadBytes {
            path: abs_png.to_string_lossy().into_owned(),
        })
        .unwrap()
    {
        Response::Bytes(b) => assert_eq!(b, vec![1, 2, 3]),
        other => panic!("unexpected {other:?}"),
    }
}

#[test]
fn version_tag_and_restore() {
    let tmp = tempfile::tempdir().unwrap();
    let blog = tmp.path().join("blog");
    fs::create_dir_all(&blog).unwrap();
    let v1 = "---\ntitle: T\n---\nfirst\n";
    let v2 = "---\ntitle: T\n---\nsecond\n";
    fs::write(blog.join("p.md"), v1).unwrap();
    let mut h = handler(tmp.path());
    open(&mut h, &blog);

    assert!(matches!(
        h.handle(Request::Version(VersionRequest::StorageMode)).unwrap(),
        Response::StorageMode(_)
    ));
    let entry = match h
        .handle(Request::Version(VersionRequest::TagVersion {
            rel: "p.md".into(),
            content: v1.into(),
            tag_name: "first".into(),
        }))
        .unwrap()
    {
        Response::Entry(e) => e,
        other => panic!("unexpected {other:?}"),
    };
    assert_eq!(entry.tag_name.as_deref(), Some("first"));

    h.handle(Request::WriteText {
        rel: "p.md".into(),
        content: v2.into(),
    })
    .unwrap();
    h.handle(Request::Version(VersionRequest::RecordEditActivity {
        rel: "p.md".into(),
        content: v2.into(),
    }))
    .unwrap();
    assert!(matches!(
        h.handle(Request::Version(VersionRequest::HasPendingEdit { rel: "p.md".into() }))
            .unwrap(),
        Response::Bool(true)
    ));
    h.handle(Request::Version(VersionRequest::FlushSnapshotNow {
        rel: "p.md".into(),
        content: v2.into(),
        trigger: SnapshotTrigger::ArticleSwitch,
    }))
    .unwrap();

    let timeline = match h
        .handle(Request::Version(VersionRequest::ArticleTimeline { rel: "p.md".into() }))
        .unwrap()
    {
        Response::Entries(e) => e,
        other => panic!("unexpected {other:?}"),
    };
    assert!(timeline.len() >= 2);

    let old = text(
        h.handle(Request::Version(VersionRequest::ReadVersionContent {
            version_id: entry.version_id.clone(),
            rel: "p.md".into(),
        }))
        .unwrap(),
    );
    assert_eq!(old, v1);

    let restored = text(
        h.handle(Request::Version(VersionRequest::RestoreVersion {
            rel: "p.md".into(),
            version_id: entry.version_id.clone(),
            current_content: v2.into(),
            write_to_disk: true,
        }))
        .unwrap(),
    );
    assert_eq!(restored, v1);
    assert_eq!(fs::read_to_string(blog.join("p.md")).unwrap(), v1);

    match h
        .handle(Request::Version(VersionRequest::LatestTaggedContent { rel: "p.md".into() }))
        .unwrap()
    {
        Response::OptText(Some(t)) => assert_eq!(t, v1),
        other => panic!("unexpected {other:?}"),
    }
}

#[test]
fn save_local_image_and_list_dir() {
    let tmp = tempfile::tempdir().unwrap();
    let blog = tmp.path().join("blog");
    fs::create_dir_all(blog.join("sub")).unwrap();
    fs::write(blog.join("post.md"), "x").unwrap();
    let mut h = handler(tmp.path());
    open(&mut h, &blog);

    let saved = match h
        .handle(Request::SaveLocalImage {
            article_rel: "post.md".into(),
            dir_template: "./{article_stem}".into(),
            bytes: vec![7, 7, 7],
            ext: "png".into(),
        })
        .unwrap()
    {
        Response::SavedImage(s) => s,
        other => panic!("unexpected {other:?}"),
    };
    assert!(saved.markdown_link.starts_with("./post/"));
    assert!(Path::new(&saved.abs_path).is_file());
    assert!(
        h.handle(Request::SaveLocalImage {
            article_rel: "../post.md".into(),
            dir_template: String::new(),
            bytes: vec![1],
            ext: "png".into(),
        })
        .is_err()
    );

    match h
        .handle(Request::ListDir {
            path: blog.to_string_lossy().into_owned(),
        })
        .unwrap()
    {
        Response::DirListing(list) => {
            assert!(list.iter().any(|e| e.name == "sub" && e.is_dir));
            assert!(list.iter().any(|e| e.name == "post.md" && !e.is_dir));
            assert!(list[0].is_dir);
        }
        other => panic!("unexpected {other:?}"),
    }
}

struct PipeReader {
    rx: Receiver<Vec<u8>>,
    buf: Vec<u8>,
    pos: usize,
}

impl Read for PipeReader {
    fn read(&mut self, out: &mut [u8]) -> std::io::Result<usize> {
        while self.pos >= self.buf.len() {
            match self.rx.recv() {
                Ok(chunk) => {
                    self.buf = chunk;
                    self.pos = 0;
                }
                Err(_) => return Ok(0),
            }
        }
        let n = out.len().min(self.buf.len() - self.pos);
        out[..n].copy_from_slice(&self.buf[self.pos..self.pos + n]);
        self.pos += n;
        Ok(n)
    }
}

struct PipeWriter(Sender<Vec<u8>>);

impl Write for PipeWriter {
    fn write(&mut self, data: &[u8]) -> std::io::Result<usize> {
        self.0
            .send(data.to_vec())
            .map_err(|_| std::io::Error::from(std::io::ErrorKind::BrokenPipe))?;
        Ok(data.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

struct Session {
    to_server: Option<Sender<Vec<u8>>>,
    from_server: PipeReader,
    next_id: u64,
    join: Option<JoinHandle<()>>,
}

impl Session {
    fn start(base: &Path) -> Session {
        let (c2s_tx, c2s_rx) = channel();
        let (s2c_tx, s2c_rx) = channel();
        let dirs = AppDirs::from_base(base.join("app"));
        let join = std::thread::spawn(move || {
            let reader = PipeReader {
                rx: c2s_rx,
                buf: Vec::new(),
                pos: 0,
            };
            serve(reader, PipeWriter(s2c_tx), dirs).unwrap();
        });
        Session {
            to_server: Some(c2s_tx),
            from_server: PipeReader {
                rx: s2c_rx,
                buf: Vec::new(),
                pos: 0,
            },
            next_id: 0,
            join: Some(join),
        }
    }

    fn call(&mut self, req: Request) -> Result<Response, String> {
        self.next_id += 1;
        let id = self.next_id;
        let mut frame = Vec::new();
        write_frame(&mut frame, &ClientMessage::Request { id, req }).unwrap();
        self.to_server.as_ref().unwrap().send(frame).unwrap();
        loop {
            match read_frame::<_, ServerMessage>(&mut self.from_server).unwrap().unwrap() {
                ServerMessage::Response { id: rid, result } if rid == id => return result,
                _ => {}
            }
        }
    }

    /// Waits for an event matching `pred`, for at most `secs` seconds.
    fn wait_event(&mut self, secs: u64, pred: impl Fn(&WorkspaceEvent) -> bool) -> bool {
        let deadline = std::time::Instant::now() + Duration::from_secs(secs);
        // Read on a helper thread so the deadline holds even when nothing arrives.
        let (tx, rx) = channel::<ServerMessage>();
        let mut reader = std::mem::replace(
            &mut self.from_server,
            PipeReader {
                rx: channel().1,
                buf: Vec::new(),
                pos: 0,
            },
        );
        let helper = std::thread::spawn(move || {
            while let Ok(Some(msg)) = read_frame::<_, ServerMessage>(&mut reader) {
                if tx.send(msg).is_err() {
                    break;
                }
            }
            reader
        });
        let mut found = false;
        while let Some(left) = deadline.checked_duration_since(std::time::Instant::now()) {
            match rx.recv_timeout(left) {
                Ok(ServerMessage::Event(RemoteEvent::Workspace(ev))) if pred(&ev) => {
                    found = true;
                    break;
                }
                Ok(_) => {}
                Err(_) => break,
            }
        }
        // Leave the helper to finish when the session closes; it owns the reader now.
        std::mem::forget(helper);
        found
    }

    fn finish(mut self) {
        drop(self.to_server.take());
        if let Some(j) = self.join.take() {
            j.join().unwrap();
        }
    }
}

#[test]
fn watcher_events_are_pushed() {
    let tmp = tempfile::tempdir().unwrap();
    let blog = tmp.path().join("blog");
    fs::create_dir_all(&blog).unwrap();
    fs::write(blog.join("open.md"), "one").unwrap();

    let mut s = Session::start(tmp.path());
    s.call(hello()).unwrap();
    s.call(Request::OpenFolder {
        path: blog.to_string_lossy().into_owned(),
        ignore_patterns: vec![],
        use_cache: false,
    })
    .unwrap();
    s.call(Request::SetOpenFile {
        rel: Some("open.md".into()),
        content: Some("one".into()),
    })
    .unwrap();

    fs::write(blog.join("new.md"), "fresh").unwrap();
    fs::write(blog.join("open.md"), "two").unwrap();

    let mut changed = false;
    let mut modified = false;
    // Both events can arrive in one go; poll until both are seen or time runs out.
    let deadline = std::time::Instant::now() + Duration::from_secs(10);
    let (tx, rx) = channel::<ServerMessage>();
    let mut reader = std::mem::replace(
        &mut s.from_server,
        PipeReader {
            rx: channel().1,
            buf: Vec::new(),
            pos: 0,
        },
    );
    std::thread::spawn(move || {
        while let Ok(Some(msg)) = read_frame::<_, ServerMessage>(&mut reader) {
            if tx.send(msg).is_err() {
                break;
            }
        }
    });
    while !(changed && modified) {
        let Some(left) = deadline.checked_duration_since(std::time::Instant::now()) else {
            break;
        };
        match rx.recv_timeout(left) {
            Ok(ServerMessage::Event(RemoteEvent::Workspace(WorkspaceEvent::FilesChanged {
                rel_paths,
            }))) => {
                if rel_paths.iter().any(|p| p == "new.md") {
                    changed = true;
                }
            }
            Ok(ServerMessage::Event(RemoteEvent::Workspace(
                WorkspaceEvent::OpenFileModifiedExternally {
                    rel_path,
                    new_disk_content,
                },
            ))) => {
                if rel_path == "open.md" && new_disk_content == "two" {
                    modified = true;
                }
            }
            Ok(_) => {}
            Err(_) => break,
        }
    }
    assert!(changed, "no FilesChanged event for new.md");
    assert!(modified, "no OpenFileModifiedExternally event");
    s.finish();
}

#[test]
fn self_saves_do_not_raise_external_modification() {
    let tmp = tempfile::tempdir().unwrap();
    let blog = tmp.path().join("blog");
    fs::create_dir_all(&blog).unwrap();
    fs::write(blog.join("open.md"), "one").unwrap();

    let mut s = Session::start(tmp.path());
    s.call(hello()).unwrap();
    s.call(Request::OpenFolder {
        path: blog.to_string_lossy().into_owned(),
        ignore_patterns: vec![],
        use_cache: false,
    })
    .unwrap();
    s.call(Request::SetOpenFile {
        rel: Some("open.md".into()),
        content: Some("one".into()),
    })
    .unwrap();
    s.call(Request::WriteText {
        rel: "open.md".into(),
        content: "saved by client".into(),
    })
    .unwrap();
    let got = s.wait_event(2, |ev| {
        matches!(ev, WorkspaceEvent::OpenFileModifiedExternally { .. })
    });
    assert!(!got, "self save was reported as external");
}
