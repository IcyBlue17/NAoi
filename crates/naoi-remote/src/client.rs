// SSH client: connects with russh, deploys and starts `naoi-server`, forwards ports,
// and exposes a blocking request API on top of the async transport.

use std::collections::{HashMap, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc as std_mpsc;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use anyhow::{Context, Result, anyhow, bail};
use russh::client::{self, Handle};
use russh::keys::{HashAlg, PrivateKeyWithHashAlg, PublicKey, known_hosts};
use russh::{ChannelMsg, Disconnect};
use serde::{Deserialize, Serialize};
use tokio::io::AsyncWriteExt;
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender, unbounded_channel};

use crate::protocol::{
    ClientMessage, FrameDecoder, PROTOCOL_VERSION, RemoteEvent, Request, Response, ServerMessage,
    encode_frame,
};
use crate::target::RemoteTarget;

pub const RELEASE_DOWNLOAD_BASE: &str = "https://github.com/IcyBlue17/NAoi/releases/download";
const CONNECT_TIMEOUT: Duration = Duration::from_secs(20);
const DEPLOY_TIMEOUT: Duration = Duration::from_secs(300);
const REQUEST_TIMEOUT: Duration = Duration::from_secs(120);
const HELLO_TIMEOUT: Duration = Duration::from_secs(20);
const STDERR_LIMIT: usize = 16 * 1024;

/// One forwarding rule from the settings file.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PortForward {
    pub remote_port: u16,
    /// Local port; defaults to `remote_port`.
    #[serde(default)]
    pub local_port: Option<u16>,
    /// Host on the remote side; defaults to `localhost`.
    #[serde(default)]
    pub remote_host: Option<String>,
}

impl PortForward {
    pub fn local_port(&self) -> u16 {
        self.local_port.unwrap_or(self.remote_port)
    }

    pub fn remote_host(&self) -> &str {
        self.remote_host.as_deref().unwrap_or("localhost")
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ForwardState {
    Listening,
    Failed(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PortForwardStatus {
    pub forward: PortForward,
    pub local_port: u16,
    pub state: ForwardState,
}

#[derive(Debug, Clone)]
pub struct ConnectOptions {
    pub target: RemoteTarget,
    /// Path of an existing server binary on the remote host. Skips the download step.
    pub server_path: Option<String>,
    pub port_forwards: Vec<PortForward>,
    /// Tried after agent and key authentication when set.
    pub password: Option<String>,
}

impl ConnectOptions {
    pub fn new(target: RemoteTarget) -> Self {
        Self {
            target,
            server_path: None,
            port_forwards: Vec::new(),
            password: None,
        }
    }
}

/// Returned (wrapped in `anyhow::Error`) when every authentication method was refused.
#[derive(Debug, Clone)]
pub struct AuthFailed {
    pub user: String,
    pub details: Vec<String>,
    pub password_tried: bool,
}

impl std::fmt::Display for AuthFailed {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "认证失败（用户 {}）", self.user)?;
        if !self.details.is_empty() {
            write!(f, "：{}", self.details.join("；"))?;
        }
        if !self.password_tried {
            write!(f, "。请输入密码后再连接一次")?;
        }
        Ok(())
    }
}

impl std::error::Error for AuthFailed {}

/// True when `err` came from refused authentication, so the caller may ask for a password.
pub fn is_auth_failure(err: &anyhow::Error) -> bool {
    err.downcast_ref::<AuthFailed>().is_some()
}

type ReplySender = std_mpsc::Sender<Result<Response, String>>;

#[derive(Default)]
struct Shared {
    connected: AtomicBool,
    next_id: AtomicU64,
    pending: Mutex<HashMap<u64, ReplySender>>,
    events: Mutex<VecDeque<RemoteEvent>>,
    stderr: Mutex<Vec<u8>>,
    exit_status: Mutex<Option<u32>>,
    forwards: Mutex<Vec<PortForwardStatus>>,
}

impl Shared {
    fn stderr_text(&self) -> String {
        let bytes = self.stderr.lock().map(|g| g.clone()).unwrap_or_default();
        String::from_utf8_lossy(&bytes).trim().to_string()
    }

    fn push_stderr(&self, data: &[u8]) {
        if let Ok(mut g) = self.stderr.lock() {
            let room = STDERR_LIMIT.saturating_sub(g.len());
            g.extend_from_slice(&data[..data.len().min(room)]);
        }
    }

    fn disconnect_reason(&self) -> String {
        let mut msg = String::from("远程连接已断开");
        if let Some(code) = self.exit_status.lock().ok().and_then(|g| *g) {
            msg.push_str(&format!("，服务端退出码 {code}"));
        }
        let err = self.stderr_text();
        if !err.is_empty() {
            msg.push('：');
            msg.push_str(&err);
        }
        msg
    }

    fn mark_closed(&self) {
        self.connected.store(false, Ordering::Release);
        let reason = self.disconnect_reason();
        if let Ok(mut pending) = self.pending.lock() {
            for (_, tx) in pending.drain() {
                let _ = tx.send(Err(reason.clone()));
            }
        }
    }

    fn dispatch(&self, payload: &[u8]) {
        match serde_json::from_slice::<ServerMessage>(payload) {
            Ok(ServerMessage::Response { id, result }) => {
                let tx = self.pending.lock().ok().and_then(|mut p| p.remove(&id));
                if let Some(tx) = tx {
                    let _ = tx.send(result);
                }
            }
            Ok(ServerMessage::Event(ev)) => {
                if let Ok(mut q) = self.events.lock() {
                    q.push_back(ev);
                }
            }
            Err(_) => {}
        }
    }
}

struct ClientHandler {
    host: String,
    port: u16,
    failure: Arc<Mutex<Option<String>>>,
}

impl client::Handler for ClientHandler {
    type Error = russh::Error;

    async fn check_server_key(
        &mut self,
        server_public_key: &russh::keys::PublicKeyOrCertificate,
    ) -> Result<bool, Self::Error> {
        let key: PublicKey = match server_public_key {
            russh::keys::PublicKeyOrCertificate::PublicKey { key, .. } => key.clone(),
            russh::keys::PublicKeyOrCertificate::Certificate(cert) => {
                PublicKey::from(cert.public_key().clone())
            }
        };
        match known_hosts::check_known_hosts(&self.host, self.port, &key) {
            Ok(true) => Ok(true),
            Ok(false) => {
                // Unknown host: accept and record, like StrictHostKeyChecking=accept-new.
                if let Err(err) = known_hosts::learn_known_hosts(&self.host, self.port, &key) {
                    eprintln!("could not write known_hosts: {err}");
                }
                Ok(true)
            }
            Err(russh::keys::Error::KeyChanged { line }) => {
                let fp = key.fingerprint(HashAlg::Sha256);
                set_failure(
                    &self.failure,
                    format!(
                        "主机密钥与 ~/.ssh/known_hosts 第 {line} 行记录的不一致，可能有人在冒充 {}，已拒绝连接。服务器当前指纹 {fp}。如果服务器确实重装过，请删除该行后重试",
                        self.host
                    ),
                );
                Ok(false)
            }
            Err(err) => {
                set_failure(&self.failure, format!("读取 known_hosts 失败：{err}"));
                Ok(false)
            }
        }
    }
}

fn set_failure(slot: &Arc<Mutex<Option<String>>>, msg: String) {
    if let Ok(mut g) = slot.lock() {
        *g = Some(msg);
    }
}

type SshHandle = Handle<ClientHandler>;

/// Connection to one remote host. All methods are blocking and safe to call from any thread
/// that is not a tokio runtime thread.
pub struct RemoteClient {
    runtime: Mutex<Option<tokio::runtime::Runtime>>,
    shared: Arc<Shared>,
    out_tx: UnboundedSender<Vec<u8>>,
    handle: Arc<SshHandle>,
    home_dir: String,
    server_version: String,
    target: RemoteTarget,
}

impl RemoteClient {
    /// Connects, deploys the server if needed, starts it and performs the handshake.
    pub fn connect(opts: ConnectOptions) -> Result<RemoteClient> {
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .thread_name("naoi-remote")
            .enable_all()
            .build()
            .context("无法创建网络运行时")?;
        let shared = Arc::new(Shared::default());
        let target = opts.target.resolve();

        let (handle, channel) = runtime.block_on(open_server_channel(&target, &opts, &shared))?;
        let handle = Arc::new(handle);

        let (out_tx, out_rx) = unbounded_channel::<Vec<u8>>();
        shared.connected.store(true, Ordering::Release);
        runtime.spawn(run_channel(channel, out_rx, Arc::clone(&shared)));

        let statuses = runtime.block_on(start_port_forwards(&handle, &opts.port_forwards));
        let mut listeners = Vec::new();
        let mut status_list = Vec::new();
        for (status, listener) in statuses {
            status_list.push(status);
            if let Some(l) = listener {
                listeners.push(l);
            }
        }
        if let Ok(mut g) = shared.forwards.lock() {
            *g = status_list.clone();
        }
        for (listener, fwd) in listeners {
            runtime.spawn(run_forward_listener(listener, fwd, Arc::clone(&handle)));
        }

        let mut client = RemoteClient {
            runtime: Mutex::new(Some(runtime)),
            shared,
            out_tx,
            handle,
            home_dir: String::new(),
            server_version: String::new(),
            target,
        };

        let hello = client.request_with_timeout(
            Request::Hello {
                protocol_version: PROTOCOL_VERSION,
                client_version: env!("CARGO_PKG_VERSION").to_string(),
            },
            HELLO_TIMEOUT,
        );
        match hello {
            Ok(Response::Hello {
                server_version,
                protocol_version,
                home_dir,
            }) => {
                if protocol_version != PROTOCOL_VERSION {
                    client.disconnect();
                    bail!("协议版本不一致：本机 {PROTOCOL_VERSION}，远程 {protocol_version}");
                }
                client.server_version = server_version;
                client.home_dir = home_dir;
            }
            Ok(_) => {
                client.disconnect();
                bail!("远程服务端返回了意外的握手应答");
            }
            Err(err) => {
                let stderr = client.shared.stderr_text();
                client.disconnect();
                if stderr.is_empty() || err.to_string().contains(&stderr) {
                    return Err(err.context("远程服务端握手失败"));
                }
                return Err(err.context(format!("远程服务端握手失败，错误输出：{stderr}")));
            }
        }
        Ok(client)
    }

    /// Sends a request and waits for the answer (120 seconds at most).
    pub fn request(&self, req: Request) -> Result<Response> {
        self.request_with_timeout(req, REQUEST_TIMEOUT)
    }

    fn request_with_timeout(&self, req: Request, timeout: Duration) -> Result<Response> {
        if !self.is_connected() {
            bail!("{}", self.shared.disconnect_reason());
        }
        let id = self.shared.next_id.fetch_add(1, Ordering::Relaxed) + 1;
        let (tx, rx) = std_mpsc::channel();
        self.shared
            .pending
            .lock()
            .map_err(|_| anyhow!("内部状态损坏"))?
            .insert(id, tx);
        let frame = encode_frame(&ClientMessage::Request { id, req })?;
        if self.out_tx.send(frame).is_err() {
            self.drop_pending(id);
            bail!("{}", self.shared.disconnect_reason());
        }
        match rx.recv_timeout(timeout) {
            Ok(Ok(resp)) => Ok(resp),
            Ok(Err(msg)) => Err(anyhow!(msg)),
            Err(std_mpsc::RecvTimeoutError::Timeout) => {
                self.drop_pending(id);
                bail!("请求超时")
            }
            Err(std_mpsc::RecvTimeoutError::Disconnected) => {
                bail!("{}", self.shared.disconnect_reason())
            }
        }
    }

    fn drop_pending(&self, id: u64) {
        if let Ok(mut p) = self.shared.pending.lock() {
            p.remove(&id);
        }
    }

    /// Next event pushed by the server, if any.
    pub fn try_recv_event(&self) -> Option<RemoteEvent> {
        self.shared.events.lock().ok()?.pop_front()
    }

    pub fn port_forwards(&self) -> Vec<PortForwardStatus> {
        self.shared
            .forwards
            .lock()
            .map(|g| g.clone())
            .unwrap_or_default()
    }

    pub fn is_connected(&self) -> bool {
        self.shared.connected.load(Ordering::Acquire) && !self.handle.is_closed()
    }

    /// Home directory of the remote user, as reported by the server.
    pub fn home_dir(&self) -> &str {
        &self.home_dir
    }

    pub fn server_version(&self) -> &str {
        &self.server_version
    }

    /// Resolved target (host name, user and port after reading `~/.ssh/config`).
    pub fn target(&self) -> &RemoteTarget {
        &self.target
    }

    pub fn disconnect(&self) {
        let runtime = self.runtime.lock().ok().and_then(|mut g| g.take());
        self.shared.connected.store(false, Ordering::Release);
        if let Some(rt) = runtime {
            let handle = Arc::clone(&self.handle);
            let _ = rt.block_on(async move {
                tokio::time::timeout(
                    Duration::from_secs(3),
                    handle.disconnect(Disconnect::ByApplication, "", "en"),
                )
                .await
            });
            rt.shutdown_background();
        }
        self.shared.mark_closed();
    }
}

impl Drop for RemoteClient {
    fn drop(&mut self) {
        self.disconnect();
    }
}

async fn run_channel(
    mut channel: russh::Channel<client::Msg>,
    mut out_rx: UnboundedReceiver<Vec<u8>>,
    shared: Arc<Shared>,
) {
    let mut decoder = FrameDecoder::new();
    'outer: loop {
        tokio::select! {
            msg = channel.wait() => match msg {
                Some(ChannelMsg::Data { data }) => {
                    decoder.push(&data);
                    loop {
                        match decoder.next_payload() {
                            Ok(Some(p)) => shared.dispatch(&p),
                            Ok(None) => break,
                            Err(err) => {
                                shared.push_stderr(format!("{err:#}").as_bytes());
                                break 'outer;
                            }
                        }
                    }
                }
                Some(ChannelMsg::ExtendedData { data, .. }) => shared.push_stderr(&data),
                Some(ChannelMsg::ExitStatus { exit_status }) => {
                    if let Ok(mut g) = shared.exit_status.lock() {
                        *g = Some(exit_status);
                    }
                }
                Some(ChannelMsg::Eof) | Some(ChannelMsg::Close) | None => break,
                Some(_) => {}
            },
            out = out_rx.recv() => match out {
                Some(frame) => {
                    if channel.data_bytes(frame).await.is_err() {
                        break;
                    }
                }
                None => {
                    let _ = channel.eof().await;
                    break;
                }
            }
        }
    }
    shared.mark_closed();
}

type BoundForward = (TcpListener, PortForward);

async fn start_port_forwards(
    _handle: &Arc<SshHandle>,
    forwards: &[PortForward],
) -> Vec<(PortForwardStatus, Option<BoundForward>)> {
    let mut out = Vec::new();
    for fwd in forwards {
        let local = fwd.local_port();
        match TcpListener::bind(("127.0.0.1", local)).await {
            Ok(listener) => out.push((
                PortForwardStatus {
                    forward: fwd.clone(),
                    local_port: local,
                    state: ForwardState::Listening,
                },
                Some((listener, fwd.clone())),
            )),
            Err(err) => out.push((
                PortForwardStatus {
                    forward: fwd.clone(),
                    local_port: local,
                    state: ForwardState::Failed(format!("无法监听 127.0.0.1:{local}：{err}")),
                },
                None,
            )),
        }
    }
    out
}

async fn run_forward_listener(listener: TcpListener, fwd: PortForward, handle: Arc<SshHandle>) {
    loop {
        let Ok((mut tcp, peer)) = listener.accept().await else {
            break;
        };
        if handle.is_closed() {
            break;
        }
        let handle = Arc::clone(&handle);
        let host = fwd.remote_host().to_string();
        let port = u32::from(fwd.remote_port);
        tokio::spawn(async move {
            let channel = match handle
                .channel_open_direct_tcpip(host, port, "127.0.0.1", u32::from(peer.port()))
                .await
            {
                Ok(c) => c,
                Err(_) => {
                    let _ = tcp.shutdown().await;
                    return;
                }
            };
            let mut stream = channel.into_stream();
            let _ = tokio::io::copy_bidirectional(&mut tcp, &mut stream).await;
        });
    }
}

/// Opens the ssh connection, authenticates, deploys the server and starts it on a session channel.
async fn open_server_channel(
    target: &RemoteTarget,
    opts: &ConnectOptions,
    shared: &Arc<Shared>,
) -> Result<(SshHandle, russh::Channel<client::Msg>)> {
    let port = target.effective_port();
    let user = target
        .user
        .clone()
        .or_else(|| std::env::var("USER").ok())
        .or_else(|| std::env::var("USERNAME").ok())
        .or_else(|| std::env::var("LOGNAME").ok())
        .ok_or_else(|| anyhow!("没有指定用户名"))?;

    let failure = Arc::new(Mutex::new(None));
    let config = Arc::new(client::Config {
        keepalive_interval: Some(Duration::from_secs(30)),
        keepalive_max: 3,
        nodelay: true,
        ..Default::default()
    });
    let handler = ClientHandler {
        host: target.host.clone(),
        port,
        failure: Arc::clone(&failure),
    };

    let tcp = tokio::time::timeout(
        CONNECT_TIMEOUT,
        TcpStream::connect((target.host.as_str(), port)),
    )
    .await
    .map_err(|_| anyhow!("连接 {}:{port} 超时", target.host))?
    .with_context(|| format!("无法连接 {}:{port}", target.host))?;
    let _ = tcp.set_nodelay(true);

    let connected = tokio::time::timeout(
        CONNECT_TIMEOUT,
        client::connect_stream(config, tcp, handler),
    )
    .await
    .map_err(|_| anyhow!("与 {} 的 SSH 握手超时", target.host))?;
    let mut handle = match connected {
        Ok(h) => h,
        Err(err) => {
            let stored = failure.lock().ok().and_then(|g| g.clone());
            return Err(match stored {
                Some(msg) => anyhow!(msg),
                None => anyhow!("SSH 握手失败：{err}"),
            });
        }
    };

    authenticate(&mut handle, &user, target, opts.password.as_deref()).await?;

    let server_path = match &opts.server_path {
        Some(p) if !p.trim().is_empty() => p.trim().to_string(),
        _ => deploy_server(&handle).await?,
    };

    let channel = handle
        .channel_open_session()
        .await
        .context("无法打开会话通道")?;
    let command = format!("exec {} run --stdio", sh_path(&server_path));
    channel
        .exec(true, command.into_bytes())
        .await
        .context("无法启动远程服务端")?;
    let _ = shared;
    Ok((handle, channel))
}

/// Server-side `MaxAuthTries` is 6 by default. When a password is waiting, stop offering keys
/// early so the password still gets its turn.
const MAX_KEY_ATTEMPTS_BEFORE_PASSWORD: usize = 5;

async fn authenticate(
    handle: &mut SshHandle,
    user: &str,
    target: &RemoteTarget,
    password: Option<&str>,
) -> Result<()> {
    let mut details: Vec<String> = Vec::new();
    let home = dirs::home_dir();

    // Key files to use. Like OpenSSH, the default names only count when the config names none.
    let mut key_paths: Vec<PathBuf> = Vec::new();
    for path in &target.identity_files {
        if !key_paths.contains(path) {
            key_paths.push(path.clone());
        }
    }
    if key_paths.is_empty()
        && let Some(home) = &home
    {
        for name in ["id_ed25519", "id_ecdsa", "id_rsa"] {
            key_paths.push(home.join(".ssh").join(name));
        }
    }
    // Public halves of those keys: they pick which agent keys go first (all of them, or the
    // only ones offered with `IdentitiesOnly yes`). 1Password's docs have users point
    // `IdentityFile` at a `.pub` file for exactly this.
    let wanted: Vec<PublicKey> = key_paths.iter().filter_map(|p| public_half(p)).collect();
    let only_wanted = target.identities_only && !target.identity_files.is_empty();

    let budget = if password.is_some() {
        MAX_KEY_ATTEMPTS_BEFORE_PASSWORD
    } else {
        usize::MAX
    };
    let mut attempts = 0usize;
    let mut tried: Vec<PublicKey> = Vec::new();
    let mut closed = false;

    // ssh-agents
    let sources = agent_sources(target, home.as_deref());
    if sources.is_empty() {
        details.push(match target.identity_agent.as_deref() {
            Some(a) if a.eq_ignore_ascii_case("none") => {
                "ssh config 里 IdentityAgent 是 none，没用 ssh-agent".to_string()
            }
            _ => "没有可用的 ssh-agent（SSH_AUTH_SOCK 没设置，也没找到 1Password 的 agent）"
                .to_string(),
        });
    }
    'agents: for source in sources {
        let mut agent = match source.connect().await {
            Ok(a) => a,
            Err(err) => {
                if source.explicit {
                    details.push(format!("连不上 {}：{err}", source.label));
                }
                continue;
            }
        };
        let identities = match agent.request_identities().await {
            Ok(ids) => ids,
            Err(err) => {
                details.push(format!("读取 {} 失败：{err}", source.label));
                continue;
            }
        };
        let mut keys: Vec<PublicKey> = identities
            .into_iter()
            .filter_map(|identity| match identity {
                russh::keys::agent::AgentIdentity::PublicKey { key, .. } => Some(key),
                _ => None,
            })
            .collect();
        if keys.is_empty() {
            details.push(format!(
                "{} 里没有密钥{}",
                source.label,
                source.empty_hint()
            ));
            continue;
        }
        let total = keys.len();
        if only_wanted {
            keys.retain(|k| contains_key(&wanted, k));
        } else {
            // Stable sort: keys named in the config first, the rest in agent order.
            keys.sort_by_key(|k| !contains_key(&wanted, k));
        }
        keys.retain(|k| !contains_key(&tried, k));
        if keys.is_empty() {
            if only_wanted {
                details.push(format!(
                    "{} 有 {total} 个密钥，但都不是 IdentityFile 指定的（IdentitiesOnly yes）",
                    source.label
                ));
            }
            continue;
        }
        let mut refused = 0usize;
        for key in keys {
            if attempts >= budget {
                break 'agents;
            }
            attempts += 1;
            tried.push(key.clone());
            let hash = rsa_hash(handle, key.algorithm().is_rsa()).await;
            match handle
                .authenticate_publickey_with(user, key, hash, &mut agent)
                .await
            {
                Ok(res) if res.success() => return Ok(()),
                Ok(_) => refused += 1,
                Err(err) => details.push(format!("{} 签名失败：{err}", source.label)),
            }
            if handle.is_closed() {
                closed = true;
                break 'agents;
            }
        }
        if refused > 0 {
            details.push(format!(
                "服务器不接受 {} 里的 {refused} 个密钥",
                source.label
            ));
        }
    }

    // key files
    let mut found_key_file = false;
    if !closed {
        for path in &key_paths {
            if attempts >= budget {
                break;
            }
            let private = match path.extension() {
                // A `.pub` IdentityFile names a key that lives in an agent; use the private
                // half next to it only if there is one.
                Some(ext) if ext == "pub" => path.with_extension(""),
                _ => path.clone(),
            };
            if !private.is_file() {
                continue;
            }
            found_key_file = true;
            if public_half(&private).is_some_and(|k| contains_key(&tried, &k)) {
                continue;
            }
            let key = match russh::keys::load_secret_key(&private, None) {
                Ok(k) => k,
                Err(russh::keys::Error::KeyIsEncrypted) => {
                    details.push(format!(
                        "{} 有密码保护，NAoi 不能解开它，请把它加进 ssh-agent",
                        private.display()
                    ));
                    continue;
                }
                Err(err) => {
                    details.push(format!("无法使用 {}：{err}", private.display()));
                    continue;
                }
            };
            let public = key.public_key().clone();
            if contains_key(&tried, &public) {
                continue;
            }
            attempts += 1;
            tried.push(public);
            let hash = rsa_hash(handle, key.algorithm().is_rsa()).await;
            let key = PrivateKeyWithHashAlg::new(Arc::new(key), hash);
            match handle.authenticate_publickey(user, key).await {
                Ok(res) if res.success() => return Ok(()),
                Ok(_) => details.push(format!("服务器不接受 {}", private.display())),
                Err(err) => details.push(format!("{} 认证出错：{err}", private.display())),
            }
            if handle.is_closed() {
                closed = true;
                break;
            }
        }
    }

    if !found_key_file && tried.is_empty() {
        details.push(
            "没找到私钥文件（~/.ssh/id_ed25519、id_ecdsa、id_rsa 或 ssh config 里的 IdentityFile）"
                .to_string(),
        );
    }

    if closed {
        details.push(format!(
            "试了 {attempts} 个密钥后服务器断开了连接，多半是超过了它的 MaxAuthTries。请在 ~/.ssh/config 里给这台主机写上 IdentityFile（可以是从 1Password 导出的 .pub 公钥）并加上 IdentitiesOnly yes"
        ));
        return Err(AuthFailed {
            user: user.to_string(),
            details,
            password_tried: true,
        }
        .into());
    }

    // password
    let mut password_tried = false;
    if let Some(pw) = password {
        password_tried = true;
        match handle.authenticate_password(user, pw).await {
            Ok(res) if res.success() => return Ok(()),
            Ok(_) => details.push("密码不对".to_string()),
            Err(err) => details.push(format!("密码认证出错：{err}")),
        }
    }

    Err(AuthFailed {
        user: user.to_string(),
        details,
        password_tried,
    }
    .into())
}

fn contains_key(list: &[PublicKey], key: &PublicKey) -> bool {
    list.iter().any(|k| k.key_data() == key.key_data())
}

/// Public key for an IdentityFile: the file itself when it is a `.pub`, otherwise the `.pub`
/// next to it.
fn public_half(path: &Path) -> Option<PublicKey> {
    let pub_path = if path.extension().is_some_and(|e| e == "pub") {
        path.to_path_buf()
    } else {
        let mut p = path.as_os_str().to_owned();
        p.push(".pub");
        PathBuf::from(p)
    };
    russh::keys::load_public_key(&pub_path).ok()
}

async fn rsa_hash(handle: &SshHandle, is_rsa: bool) -> Option<HashAlg> {
    if !is_rsa {
        return None;
    }
    handle
        .best_supported_rsa_hash()
        .await
        .ok()
        .flatten()
        .flatten()
}

type DynAgent = russh::keys::agent::client::AgentClient<
    Box<dyn russh::keys::agent::client::AgentStream + Send + Unpin>,
>;

/// Where 1Password's ssh-agent listens on macOS. GUI apps on macOS do not inherit the
/// `SSH_AUTH_SOCK` set in shell profiles, and the launchd agent they get is usually empty.
pub const ONEPASSWORD_AGENT_MACOS: &str =
    "Library/Group Containers/2BUA8C4S2C.com.1password/t/agent.sock";
/// Where 1Password's ssh-agent listens on Linux (also a common symlink on macOS).
pub const ONEPASSWORD_AGENT_LINUX: &str = ".1password/agent.sock";

#[derive(Debug, Clone, PartialEq, Eq)]
enum AgentAddr {
    #[cfg_attr(not(unix), allow(dead_code))]
    Socket(PathBuf),
    #[cfg_attr(not(windows), allow(dead_code))]
    Pipe(String),
    #[cfg_attr(not(windows), allow(dead_code))]
    Pageant,
}

#[derive(Debug, Clone)]
struct AgentSource {
    label: String,
    addr: AgentAddr,
    /// Named by IdentityAgent or SSH_AUTH_SOCK, so failing to connect is worth reporting.
    explicit: bool,
    onepassword: bool,
}

impl AgentSource {
    #[cfg_attr(windows, allow(dead_code))]
    fn socket(path: PathBuf, explicit: bool) -> Self {
        let onepassword = is_onepassword_path(&path);
        let label = if onepassword {
            "1Password 的 ssh-agent".to_string()
        } else {
            format!("ssh-agent（{}）", path.display())
        };
        Self {
            label,
            addr: AgentAddr::Socket(path),
            explicit,
            onepassword,
        }
    }

    fn empty_hint(&self) -> &'static str {
        if self.onepassword {
            "（请确认 1Password 已解锁，设置 → 开发者 里开了“使用 SSH agent”，并且密钥在允许的保险库里）"
        } else {
            ""
        }
    }

    async fn connect(&self) -> Result<DynAgent, russh::keys::Error> {
        match &self.addr {
            #[cfg(unix)]
            AgentAddr::Socket(path) => {
                Ok(russh::keys::agent::client::AgentClient::connect_uds(path)
                    .await?
                    .dynamic())
            }
            #[cfg(windows)]
            AgentAddr::Pipe(name) => Ok(
                russh::keys::agent::client::AgentClient::connect_named_pipe(name)
                    .await?
                    .dynamic(),
            ),
            #[cfg(windows)]
            AgentAddr::Pageant => Ok(russh::keys::agent::client::AgentClient::connect_pageant()
                .await?
                .dynamic()),
            #[allow(unreachable_patterns)]
            _ => Err(russh::keys::Error::AgentFailure),
        }
    }
}

fn is_onepassword_path(path: &Path) -> bool {
    path.to_string_lossy()
        .to_ascii_lowercase()
        .contains("1password")
}

/// Agents to try, in order. Like OpenSSH, `IdentityAgent` from the ssh config wins over
/// `SSH_AUTH_SOCK`. Without `IdentityAgent`, 1Password's agent is tried after `SSH_AUTH_SOCK`
/// so it works for apps started from the Dock too.
fn agent_sources(target: &RemoteTarget, home: Option<&Path>) -> Vec<AgentSource> {
    let env_sock = std::env::var_os("SSH_AUTH_SOCK").filter(|v| !v.is_empty());
    agent_sources_with(
        target.identity_agent.as_deref(),
        env_sock.map(PathBuf::from),
        home,
    )
}

fn agent_sources_with(
    identity_agent: Option<&str>,
    env_sock: Option<PathBuf>,
    home: Option<&Path>,
) -> Vec<AgentSource> {
    let mut out: Vec<AgentSource> = Vec::new();
    let mut add_fallbacks = true;
    match identity_agent {
        Some(a) if a.eq_ignore_ascii_case("none") => return out,
        Some("SSH_AUTH_SOCK") | None => {
            if let Some(sock) = env_sock {
                push_unique(&mut out, platform_source(sock, true));
            }
        }
        Some(path) => {
            add_fallbacks = false;
            push_unique(&mut out, platform_source(PathBuf::from(path), true));
        }
    }
    if add_fallbacks {
        for source in default_sources(home) {
            push_unique(&mut out, source);
        }
    }
    out
}

fn push_unique(out: &mut Vec<AgentSource>, source: AgentSource) {
    let same = |a: &AgentAddr, b: &AgentAddr| match (a, b) {
        (AgentAddr::Socket(x), AgentAddr::Socket(y)) => {
            x == y
                || matches!((std::fs::canonicalize(x), std::fs::canonicalize(y)), (Ok(p), Ok(q)) if p == q)
        }
        _ => a == b,
    };
    if !out.iter().any(|s| same(&s.addr, &source.addr)) {
        out.push(source);
    }
}

#[cfg(windows)]
fn platform_source(path: PathBuf, explicit: bool) -> AgentSource {
    let name = path.to_string_lossy().into_owned();
    AgentSource {
        label: format!("ssh-agent（{name}）"),
        addr: AgentAddr::Pipe(name),
        explicit,
        onepassword: false,
    }
}

#[cfg(not(windows))]
fn platform_source(path: PathBuf, explicit: bool) -> AgentSource {
    AgentSource::socket(path, explicit)
}

#[cfg(windows)]
fn default_sources(_home: Option<&Path>) -> Vec<AgentSource> {
    // 1Password on Windows serves the standard OpenSSH pipe.
    vec![
        platform_source(PathBuf::from(r"\\.\pipe\openssh-ssh-agent"), false),
        AgentSource {
            label: "Pageant".to_string(),
            addr: AgentAddr::Pageant,
            explicit: false,
            onepassword: false,
        },
    ]
}

#[cfg(not(windows))]
fn default_sources(home: Option<&Path>) -> Vec<AgentSource> {
    let Some(home) = home else {
        return Vec::new();
    };
    [ONEPASSWORD_AGENT_MACOS, ONEPASSWORD_AGENT_LINUX]
        .iter()
        .map(|rel| home.join(rel))
        .filter(|p| p.exists())
        .map(|p| AgentSource::socket(p, false))
        .collect()
}

/// POSIX sh script run on the remote host. Prints the server path on success.
/// Arguments: version, download base url.
pub const DEPLOY_SCRIPT: &str = r#"set -eu
ver="$1"
base="$2"
os=$(uname -s)
if [ "$os" != "Linux" ]; then
  echo "远程系统不支持：$os（只支持 Linux）" >&2
  exit 3
fi
machine=$(uname -m)
case "$machine" in
  x86_64|amd64) arch=x86_64 ;;
  aarch64|arm64) arch=aarch64 ;;
  *) echo "远程系统不支持：处理器架构 $machine" >&2; exit 3 ;;
esac
dir="$HOME/.naoi_server"
dest="$dir/naoi-server-$ver"
if [ -x "$dest" ]; then
  :
else
  mkdir -p "$dir"
  url="$base/v$ver/naoi-server-$ver-linux-$arch.gz"
  tmp="$dir/.download.$$"
  gz="$tmp.gz"
  if command -v curl >/dev/null 2>&1; then
    ok=0; curl -fsSL -o "$gz" "$url" 2>/dev/null || ok=$?
  elif command -v wget >/dev/null 2>&1; then
    ok=0; wget -q -O "$gz" "$url" 2>/dev/null || ok=$?
  else
    echo "远程主机上没有 curl 或 wget" >&2
    exit 4
  fi
  if [ "$ok" -ne 0 ]; then
    rm -f "$gz"
    echo "下载失败：$url（文件不存在或无法访问；仓库是私有的话 Release 文件不能匿名下载）" >&2
    exit 5
  fi
  gunzip -c "$gz" > "$tmp" || { rm -f "$gz" "$tmp"; echo "解压失败：$url" >&2; exit 5; }
  rm -f "$gz"
  chmod +x "$tmp"
  mv "$tmp" "$dest"
fi
printf '%s\n' "$dest"
"#;

async fn deploy_server(handle: &SshHandle) -> Result<String> {
    let command = format!(
        "sh -c {} naoi-deploy {} {}",
        sh_quote(DEPLOY_SCRIPT),
        sh_quote(env!("CARGO_PKG_VERSION")),
        sh_quote(RELEASE_DOWNLOAD_BASE)
    );
    let (status, stdout, stderr) = exec_collect(handle, &command, DEPLOY_TIMEOUT).await?;
    if status != 0 {
        let msg = stderr.trim();
        if msg.is_empty() {
            bail!("部署远程服务端失败，退出码 {status}");
        }
        bail!("{msg}");
    }
    let path = stdout.lines().last().unwrap_or("").trim().to_string();
    if path.is_empty() {
        bail!("部署脚本没有返回服务端路径");
    }
    Ok(path)
}

async fn exec_collect(
    handle: &SshHandle,
    command: &str,
    timeout: Duration,
) -> Result<(u32, String, String)> {
    let mut channel = handle.channel_open_session().await?;
    channel.exec(true, command.as_bytes().to_vec()).await?;
    let work = async {
        let mut out = Vec::new();
        let mut err = Vec::new();
        let mut status = None;
        while let Some(msg) = channel.wait().await {
            match msg {
                ChannelMsg::Data { data } => out.extend_from_slice(&data),
                ChannelMsg::ExtendedData { data, .. } => err.extend_from_slice(&data),
                ChannelMsg::ExitStatus { exit_status } => status = Some(exit_status),
                ChannelMsg::Close => break,
                _ => {}
            }
        }
        (
            status.unwrap_or(255),
            String::from_utf8_lossy(&out).into_owned(),
            String::from_utf8_lossy(&err).into_owned(),
        )
    };
    tokio::time::timeout(timeout, work)
        .await
        .map_err(|_| anyhow!("远程命令执行超时"))
}

/// Single quotes `s` for a POSIX shell.
pub fn sh_quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', "'\\''"))
}

/// Quotes a path for the remote shell, keeping a leading `~/` expandable.
pub fn sh_path(path: &str) -> String {
    if let Some(rest) = path.strip_prefix("~/") {
        format!("\"$HOME\"/{}", sh_quote(rest))
    } else if path == "~" {
        "\"$HOME\"".to_string()
    } else {
        sh_quote(path)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn auth_failure_asks_for_password_until_one_was_tried() {
        let mut err = AuthFailed {
            user: "root".to_string(),
            details: vec!["ssh-agent 里没有密钥".to_string()],
            password_tried: false,
        };
        assert_eq!(
            err.to_string(),
            "认证失败（用户 root）：ssh-agent 里没有密钥。请输入密码后再连接一次"
        );
        err.password_tried = true;
        assert_eq!(
            err.to_string(),
            "认证失败（用户 root）：ssh-agent 里没有密钥"
        );
    }

    #[test]
    fn quoting() {
        assert_eq!(sh_quote("a b"), "'a b'");
        assert_eq!(sh_quote("it's"), "'it'\\''s'");
        assert_eq!(sh_path("~/bin/naoi"), "\"$HOME\"/'bin/naoi'");
        assert_eq!(sh_path("/opt/naoi server"), "'/opt/naoi server'");
    }

    #[test]
    fn forward_defaults() {
        let f: PortForward = serde_json::from_str(r#"{"remote_port":1313}"#).unwrap();
        assert_eq!(f.local_port(), 1313);
        assert_eq!(f.remote_host(), "localhost");
        let f: PortForward =
            serde_json::from_str(r#"{"remote_port":4000,"local_port":14000,"remote_host":"db"}"#)
                .unwrap();
        assert_eq!(f.local_port(), 14000);
        assert_eq!(f.remote_host(), "db");
    }

    #[test]
    fn deploy_script_names_release_asset() {
        assert!(DEPLOY_SCRIPT.contains("naoi-server-$ver-linux-$arch.gz"));
        assert!(DEPLOY_SCRIPT.contains(".naoi_server"));
    }

    #[cfg(unix)]
    #[test]
    fn agent_order_follows_identity_agent_then_onepassword() {
        let home = tempfile::tempdir().unwrap();
        let op = home.path().join(ONEPASSWORD_AGENT_MACOS);
        std::fs::create_dir_all(op.parent().unwrap()).unwrap();
        std::fs::write(&op, "").unwrap();
        let env = Some(PathBuf::from("/tmp/launchd.sock"));
        let addrs = |srcs: Vec<AgentSource>| -> Vec<AgentAddr> {
            srcs.into_iter().map(|s| s.addr).collect()
        };

        // No IdentityAgent: SSH_AUTH_SOCK first, then 1Password.
        assert_eq!(
            addrs(agent_sources_with(None, env.clone(), Some(home.path()))),
            vec![
                AgentAddr::Socket("/tmp/launchd.sock".into()),
                AgentAddr::Socket(op.clone())
            ]
        );
        // IdentityAgent wins and nothing else is tried.
        assert_eq!(
            addrs(agent_sources_with(
                Some("/x/agent.sock"),
                env.clone(),
                Some(home.path())
            )),
            vec![AgentAddr::Socket("/x/agent.sock".into())]
        );
        // Same socket is not tried twice.
        let srcs = agent_sources_with(op.to_str(), env.clone(), Some(home.path()));
        assert_eq!(srcs.len(), 1);
        assert!(srcs[0].onepassword);
        assert!(agent_sources_with(Some("none"), env.clone(), Some(home.path())).is_empty());
        assert_eq!(
            addrs(agent_sources_with(
                Some("SSH_AUTH_SOCK"),
                None,
                Some(home.path())
            )),
            vec![AgentAddr::Socket(op)]
        );
    }
}
