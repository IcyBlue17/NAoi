// End to end test over a real ssh connection. Needs an sshd that accepts the current user.
//
// NAOI_TEST_SSH_TARGET   user@host:port of an ssh server that runs on this machine
// NAOI_TEST_SERVER_PATH  absolute path of a built naoi-server binary
//
// Run with: cargo test -p naoi-remote --test ssh_e2e -- --ignored

use std::fs;
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use naoi_remote::{
    ConnectOptions, ForwardState, PortForward, RemoteClient, RemoteEvent, RemoteTarget, Request,
    Response,
};
use naoi_store::WorkspaceEvent;

fn free_port() -> u16 {
    TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port()
}

struct KillOnDrop(Child);

impl Drop for KillOnDrop {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

#[test]
#[ignore = "needs NAOI_TEST_SSH_TARGET and NAOI_TEST_SERVER_PATH"]
fn ssh_roundtrip_events_and_port_forward() {
    let (Ok(target), Ok(server_path)) = (
        std::env::var("NAOI_TEST_SSH_TARGET"),
        std::env::var("NAOI_TEST_SERVER_PATH"),
    ) else {
        panic!("set NAOI_TEST_SSH_TARGET and NAOI_TEST_SERVER_PATH");
    };

    let tmp = tempfile::tempdir().unwrap();
    let blog = tmp.path().join("blog");
    fs::create_dir_all(&blog).unwrap();
    fs::write(blog.join("a.md"), "---\ntitle: Alpha\n---\nbody\n").unwrap();
    let web = tmp.path().join("web");
    fs::create_dir_all(&web).unwrap();
    fs::write(web.join("hello.txt"), "forwarded ok").unwrap();

    let remote_port = free_port();
    let local_port = free_port();
    let _http = KillOnDrop(
        Command::new("python3")
            .args(["-m", "http.server", &remote_port.to_string(), "--bind", "127.0.0.1"])
            .current_dir(&web)
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .expect("python3 is needed for the forward check"),
    );
    // A forward whose local port is taken must report a failure without breaking the connection.
    let busy = TcpListener::bind("127.0.0.1:0").unwrap();
    let busy_port = busy.local_addr().unwrap().port();

    let mut opts = ConnectOptions::new(RemoteTarget::parse(&target).unwrap());
    opts.server_path = Some(server_path);
    opts.port_forwards = vec![
        PortForward {
            remote_port,
            local_port: Some(local_port),
            remote_host: None,
        },
        PortForward {
            remote_port,
            local_port: Some(busy_port),
            remote_host: Some("127.0.0.1".into()),
        },
    ];
    let client = RemoteClient::connect(opts).expect("connect");
    assert!(client.is_connected());
    assert!(!client.home_dir().is_empty());

    let statuses = client.port_forwards();
    assert_eq!(statuses.len(), 2);
    assert_eq!(statuses[0].state, ForwardState::Listening);
    assert!(matches!(statuses[1].state, ForwardState::Failed(_)));

    // Request round trip.
    let opened = client
        .request(Request::OpenFolder {
            path: blog.to_string_lossy().into_owned(),
            ignore_patterns: vec![],
            use_cache: false,
        })
        .unwrap();
    let Response::Opened { index, .. } = opened else {
        panic!("unexpected response");
    };
    assert_eq!(index.articles.len(), 1);
    client
        .request(Request::WriteText {
            rel: "b.md".into(),
            content: "---\ntitle: Beta\n---\n".into(),
        })
        .unwrap();
    assert!(blog.join("b.md").is_file());
    let err = client
        .request(Request::ReadText {
            rel: "../x".into(),
        })
        .unwrap_err();
    assert!(err.to_string().contains("folder"));

    // Event push.
    fs::write(blog.join("c.md"), "new file").unwrap();
    let deadline = Instant::now() + Duration::from_secs(10);
    let mut got_event = false;
    while Instant::now() < deadline && !got_event {
        while let Some(RemoteEvent::Workspace(ev)) = client.try_recv_event() {
            if let WorkspaceEvent::FilesChanged { rel_paths } = ev
                && rel_paths.iter().any(|p| p == "c.md")
            {
                got_event = true;
            }
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    assert!(got_event, "no file event arrived");

    // Port forward carries a real HTTP exchange.
    let mut tcp = TcpStream::connect(("127.0.0.1", local_port)).unwrap();
    tcp.set_read_timeout(Some(Duration::from_secs(10))).unwrap();
    tcp.write_all(b"GET /hello.txt HTTP/1.0\r\nHost: localhost\r\n\r\n")
        .unwrap();
    let mut body = String::new();
    tcp.read_to_string(&mut body).unwrap();
    assert!(body.contains("forwarded ok"), "unexpected reply: {body}");

    client.disconnect();
    assert!(!client.is_connected());
    assert!(client.request(Request::Rescan).is_err());
}

#[test]
#[ignore = "needs NAOI_TEST_SSH_TARGET and NAOI_TEST_SERVER_PATH"]
fn deploy_script_reuses_installed_binary() {
    let (Ok(target), Ok(server_path)) = (
        std::env::var("NAOI_TEST_SSH_TARGET"),
        std::env::var("NAOI_TEST_SERVER_PATH"),
    ) else {
        panic!("set NAOI_TEST_SSH_TARGET and NAOI_TEST_SERVER_PATH");
    };
    let dir = home_dir().join(".naoi_server");
    let dest = dir.join(format!("naoi-server-{}", env!("CARGO_PKG_VERSION")));
    fs::create_dir_all(&dir).unwrap();
    let existed = dest.exists();
    if !existed {
        fs::copy(&server_path, &dest).unwrap();
    }
    let client = RemoteClient::connect(ConnectOptions::new(RemoteTarget::parse(&target).unwrap()));
    if !existed {
        let _ = fs::remove_file(&dest);
    }
    let client = client.expect("connect without server_path");
    assert_eq!(client.server_version(), env!("CARGO_PKG_VERSION"));
}

#[test]
#[ignore = "needs NAOI_TEST_SSH_TARGET"]
fn refused_login_is_an_auth_failure() {
    let target = std::env::var("NAOI_TEST_SSH_TARGET").expect("set NAOI_TEST_SSH_TARGET");
    let mut t = RemoteTarget::parse(&target).unwrap().resolve();
    t.user = Some("no_such_user_naoi".into());
    t.identity_files.clear();
    let mut opts = ConnectOptions::new(t);
    opts.password = Some("wrong".into());
    let err = RemoteClient::connect(opts).err().expect("must fail");
    assert!(naoi_remote::is_auth_failure(&err), "{err:#}");
}

fn home_dir() -> std::path::PathBuf {
    std::env::var_os("HOME").map(Into::into).expect("HOME")
}
