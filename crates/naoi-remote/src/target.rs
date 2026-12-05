// Remote host description and `~/.ssh/config` resolution.

use std::path::{Path, PathBuf};

use anyhow::{Result, bail};
use serde::{Deserialize, Serialize};

/// A remote host as typed by the user: `user@host:port`, or an alias from `~/.ssh/config`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RemoteTarget {
    pub user: Option<String>,
    pub host: String,
    pub port: Option<u16>,
    /// Identity files from the ssh config, filled by [`RemoteTarget::resolve_with_config`].
    #[serde(default)]
    pub identity_files: Vec<PathBuf>,
    /// `IdentityAgent` from the ssh config, with `~`, `%d`, `%u`, `%h`, `%r` and `${VAR}`
    /// expanded. `none` and `SSH_AUTH_SOCK` are kept as written.
    #[serde(default)]
    pub identity_agent: Option<String>,
    /// `IdentitiesOnly yes`: only offer the keys named by `IdentityFile`.
    #[serde(default)]
    pub identities_only: bool,
}

impl RemoteTarget {
    /// Parses `[user@]host[:port]`. IPv6 hosts must be written as `[::1]:22`.
    pub fn parse(input: &str) -> Result<Self> {
        let input = input.trim();
        if input.is_empty() {
            bail!("主机不能为空");
        }
        let (user, rest) = match input.rsplit_once('@') {
            Some((u, r)) => {
                if u.is_empty() {
                    bail!("用户名不能为空");
                }
                (Some(u.to_string()), r)
            }
            None => (None, input),
        };
        let (host, port) = if let Some(stripped) = rest.strip_prefix('[') {
            let (h, after) = stripped
                .split_once(']')
                .ok_or_else(|| anyhow::anyhow!("主机地址缺少右括号"))?;
            let port = match after.strip_prefix(':') {
                Some(p) => Some(parse_port(p)?),
                None if after.is_empty() => None,
                None => bail!("主机地址格式不对"),
            };
            (h.to_string(), port)
        } else if let Some((h, p)) = rest.rsplit_once(':') {
            if h.contains(':') {
                // bare IPv6 address without a port
                (rest.to_string(), None)
            } else {
                (h.to_string(), Some(parse_port(p)?))
            }
        } else {
            (rest.to_string(), None)
        };
        if host.is_empty() {
            bail!("主机不能为空");
        }
        Ok(Self {
            user,
            host,
            port,
            identity_files: Vec::new(),
            identity_agent: None,
            identities_only: false,
        })
    }

    /// Text form used in settings and for matching: `user@host:port` with the parts that are set.
    pub fn display(&self) -> String {
        let mut out = String::new();
        if let Some(u) = &self.user {
            out.push_str(u);
            out.push('@');
        }
        if self.host.contains(':') {
            out.push_str(&format!("[{}]", self.host));
        } else {
            out.push_str(&self.host);
        }
        if let Some(p) = self.port {
            out.push_str(&format!(":{p}"));
        }
        out
    }

    pub fn effective_port(&self) -> u16 {
        self.port.unwrap_or(22)
    }

    /// Applies `~/.ssh/config` if it exists.
    pub fn resolve(&self) -> Self {
        let Some(home) = dirs::home_dir() else {
            return self.clone();
        };
        match std::fs::read_to_string(home.join(".ssh").join("config")) {
            Ok(text) => {
                self.resolve_with_config(&SshConfig::parse_with_includes(&text, &home), &home)
            }
            Err(_) => self.clone(),
        }
    }

    /// Fills host name, user, port and identity files from `config`. Values typed by the
    /// user win over the config.
    pub fn resolve_with_config(&self, config: &SshConfig, home: &Path) -> Self {
        let alias = self.host.clone();
        let found = config.lookup(&alias);
        let mut out = self.clone();
        if let Some(h) = found.hostname {
            out.host = h;
        }
        if out.user.is_none() {
            out.user = found.user;
        }
        if out.port.is_none() {
            out.port = found.port;
        }
        let remote_user = out.user.clone().unwrap_or_else(local_user);
        let ctx = Tokens {
            home,
            alias: &alias,
            host: &out.host,
            remote_user: &remote_user,
        };
        for f in found.identity_files {
            if f.eq_ignore_ascii_case("none") {
                continue;
            }
            out.identity_files.push(PathBuf::from(ctx.expand(&f)));
        }
        if out.identity_agent.is_none() {
            out.identity_agent = found.identity_agent.map(|a| {
                if a.eq_ignore_ascii_case("none") || a == "SSH_AUTH_SOCK" {
                    a
                } else {
                    ctx.expand(&a)
                }
            });
        }
        out.identities_only |= found.identities_only.unwrap_or(false);
        out
    }
}

fn parse_port(p: &str) -> Result<u16> {
    match p.parse::<u16>() {
        Ok(n) if n > 0 => Ok(n),
        _ => bail!("端口不对：{p}"),
    }
}

fn local_user() -> String {
    ["USER", "USERNAME", "LOGNAME"]
        .iter()
        .find_map(|k| std::env::var(k).ok())
        .unwrap_or_default()
}

/// Values for the `%` tokens OpenSSH allows in `IdentityFile` and `IdentityAgent`.
struct Tokens<'a> {
    home: &'a Path,
    alias: &'a str,
    host: &'a str,
    remote_user: &'a str,
}

impl Tokens<'_> {
    fn expand(&self, raw: &str) -> String {
        let raw = expand_tilde(raw, self.home);
        let mut out = String::with_capacity(raw.len());
        let mut chars = raw.chars().peekable();
        while let Some(c) = chars.next() {
            match c {
                '%' => match chars.next() {
                    Some('%') => out.push('%'),
                    Some('d') => out.push_str(&self.home.to_string_lossy()),
                    Some('h') => out.push_str(self.host),
                    Some('n') => out.push_str(self.alias),
                    Some('r') => out.push_str(self.remote_user),
                    Some('u') => out.push_str(&local_user()),
                    Some(other) => {
                        out.push('%');
                        out.push(other);
                    }
                    None => out.push('%'),
                },
                '$' if chars.peek() == Some(&'{') => {
                    chars.next();
                    let name: String = chars.by_ref().take_while(|&c| c != '}').collect();
                    out.push_str(&std::env::var(&name).unwrap_or_default());
                }
                _ => out.push(c),
            }
        }
        out
    }
}

fn expand_tilde(raw: &str, home: &Path) -> String {
    if raw == "~" {
        home.to_string_lossy().into_owned()
    } else if let Some(rest) = raw.strip_prefix("~/") {
        home.join(rest).to_string_lossy().into_owned()
    } else {
        raw.to_string()
    }
}

/// Removes surrounding double quotes, or undoes `\ ` escapes in an unquoted value.
fn unquote(value: &str) -> String {
    if value.len() >= 2 && value.starts_with('"') && value.ends_with('"') {
        value[1..value.len() - 1].to_string()
    } else {
        value.trim_matches('"').replace("\\ ", " ")
    }
}

fn parse_yes_no(value: &str) -> Option<bool> {
    match value.to_ascii_lowercase().as_str() {
        "yes" | "true" => Some(true),
        "no" | "false" => Some(false),
        _ => None,
    }
}

const MAX_INCLUDE_DEPTH: usize = 8;

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct HostSettings {
    pub hostname: Option<String>,
    pub user: Option<String>,
    pub port: Option<u16>,
    pub identity_files: Vec<String>,
    pub identity_agent: Option<String>,
    pub identities_only: Option<bool>,
}

#[derive(Debug, Clone, Default)]
struct ConfigBlock {
    /// Every pattern list must match. More than one when a `Host` block comes from a file
    /// included inside another `Host` block.
    conditions: Vec<Vec<String>>,
    hostname: Option<String>,
    user: Option<String>,
    port: Option<u16>,
    identity_files: Vec<String>,
    identity_agent: Option<String>,
    identities_only: Option<bool>,
}

/// The subset of ssh_config that matters here: Host, HostName, User, Port, IdentityFile,
/// IdentityAgent, IdentitiesOnly and Include.
#[derive(Debug, Clone, Default)]
pub struct SshConfig {
    blocks: Vec<ConfigBlock>,
}

impl SshConfig {
    /// Parses one file and ignores `Include` lines.
    pub fn parse(text: &str) -> Self {
        Self::parse_inner(text, None)
    }

    /// Parses `~/.ssh/config` and follows `Include` lines (relative paths are under `~/.ssh`).
    pub fn parse_with_includes(text: &str, home: &Path) -> Self {
        Self::parse_inner(text, Some(home))
    }

    fn parse_inner(text: &str, home: Option<&Path>) -> Self {
        // The first block holds options before any Host line and matches every host.
        let mut blocks = vec![ConfigBlock {
            conditions: vec![vec!["*".to_string()]],
            ..Default::default()
        }];
        parse_into(text, home, &[], &mut blocks, 0);
        Self { blocks }
    }

    /// First value wins per option, identity files accumulate, as in OpenSSH.
    pub fn lookup(&self, host: &str) -> HostSettings {
        let mut out = HostSettings::default();
        for block in &self.blocks {
            if !block.conditions.iter().all(|p| host_matches(p, host)) {
                continue;
            }
            if out.hostname.is_none() {
                out.hostname = block.hostname.as_ref().map(|h| h.replace("%h", host));
            }
            if out.user.is_none() {
                out.user = block.user.clone();
            }
            if out.port.is_none() {
                out.port = block.port;
            }
            if out.identity_agent.is_none() {
                out.identity_agent = block.identity_agent.clone();
            }
            if out.identities_only.is_none() {
                out.identities_only = block.identities_only;
            }
            out.identity_files
                .extend(block.identity_files.iter().cloned());
        }
        out
    }
}

/// Appends the blocks of `text` to `blocks`. `outer` are the conditions of the `Host` block
/// the text was included from.
fn parse_into(
    text: &str,
    home: Option<&Path>,
    outer: &[Vec<String>],
    blocks: &mut Vec<ConfigBlock>,
    depth: usize,
) {
    for raw in text.lines() {
        let line = raw.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let (key, value) = match line.split_once(|c: char| c.is_whitespace() || c == '=') {
            Some((k, v)) => (k, v.trim_start_matches([' ', '\t', '=']).trim()),
            None => continue,
        };
        let key = key.to_ascii_lowercase();
        if key == "host" {
            let mut conditions = outer.to_vec();
            conditions.push(value.split_whitespace().map(str::to_string).collect());
            blocks.push(ConfigBlock {
                conditions,
                ..Default::default()
            });
            continue;
        }
        if key == "match" {
            // Match blocks are not supported; make them match nothing.
            blocks.push(ConfigBlock {
                conditions: vec![Vec::new()],
                ..Default::default()
            });
            continue;
        }
        if key == "include" {
            let (Some(home), true) = (home, depth < MAX_INCLUDE_DEPTH) else {
                continue;
            };
            let current = blocks
                .last()
                .map(|b| b.conditions.clone())
                .unwrap_or_default();
            for file in include_files(value, home) {
                if let Ok(inner) = std::fs::read_to_string(&file) {
                    // Lines before the first Host of the included file belong to the
                    // block the Include sits in.
                    blocks.push(ConfigBlock {
                        conditions: current.clone(),
                        ..Default::default()
                    });
                    parse_into(&inner, Some(home), &current, blocks, depth + 1);
                }
            }
            // Lines after the Include belong to the enclosing block again.
            blocks.push(ConfigBlock {
                conditions: current,
                ..Default::default()
            });
            continue;
        }
        let value = unquote(value);
        let value = value.as_str();
        let block = blocks.last_mut().expect("at least one block");
        match key.as_str() {
            "hostname" => block.hostname = block.hostname.take().or(Some(value.to_string())),
            "user" => block.user = block.user.take().or(Some(value.to_string())),
            "port" => {
                if block.port.is_none() {
                    block.port = value.parse().ok();
                }
            }
            "identityfile" => block.identity_files.push(value.to_string()),
            "identityagent" => {
                if block.identity_agent.is_none() {
                    block.identity_agent = Some(value.to_string());
                }
            }
            "identitiesonly" if block.identities_only.is_none() => {
                block.identities_only = parse_yes_no(value);
            }
            _ => {}
        }
    }
}

/// Files named by an `Include` value: whitespace separated, `~` expanded, relative to
/// `~/.ssh`, with `*` and `?` allowed in the file name.
fn include_files(value: &str, home: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    for word in value.split_whitespace() {
        let word = word.trim_matches('"');
        let expanded = PathBuf::from(expand_tilde(word, home));
        let path = if expanded.is_absolute() {
            expanded
        } else {
            home.join(".ssh").join(expanded)
        };
        let name = path.file_name().map(|n| n.to_string_lossy().into_owned());
        match (name, path.parent()) {
            (Some(name), Some(dir)) if name.contains(['*', '?']) => {
                let mut found: Vec<PathBuf> = std::fs::read_dir(dir)
                    .into_iter()
                    .flatten()
                    .flatten()
                    .filter(|e| glob_match(&name, &e.file_name().to_string_lossy()))
                    .map(|e| e.path())
                    .filter(|p| p.is_file())
                    .collect();
                found.sort();
                out.extend(found);
            }
            _ => out.push(path),
        }
    }
    out
}

fn host_matches(patterns: &[String], host: &str) -> bool {
    let mut matched = false;
    for pat in patterns {
        if let Some(neg) = pat.strip_prefix("\u{21}") {
            if glob_match(neg, host) {
                return false;
            }
        } else if glob_match(pat, host) {
            matched = true;
        }
    }
    matched
}

fn glob_match(pattern: &str, text: &str) -> bool {
    let p: Vec<char> = pattern.chars().collect();
    let t: Vec<char> = text.chars().collect();
    let (mut pi, mut ti) = (0usize, 0usize);
    let (mut star, mut mark) = (None, 0usize);
    while ti < t.len() {
        if pi < p.len() && (p[pi] == '?' || p[pi] == t[ti]) {
            pi += 1;
            ti += 1;
        } else if pi < p.len() && p[pi] == '*' {
            star = Some(pi);
            mark = ti;
            pi += 1;
        } else if let Some(s) = star {
            pi = s + 1;
            mark += 1;
            ti = mark;
        } else {
            return false;
        }
    }
    while pi < p.len() && p[pi] == '*' {
        pi += 1;
    }
    pi == p.len()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_target_forms() {
        let t = RemoteTarget::parse("alice@example.com:2200").unwrap();
        assert_eq!(t.user.as_deref(), Some("alice"));
        assert_eq!(t.host, "example.com");
        assert_eq!(t.port, Some(2200));
        assert_eq!(t.display(), "alice@example.com:2200");

        let t = RemoteTarget::parse("blog").unwrap();
        assert_eq!(t.user, None);
        assert_eq!(t.port, None);
        assert_eq!(t.effective_port(), 22);

        let t = RemoteTarget::parse("bob@[::1]:22").unwrap();
        assert_eq!(t.host, "::1");
        assert_eq!(t.port, Some(22));
        assert_eq!(t.display(), "bob@[::1]:22");

        assert!(RemoteTarget::parse("").is_err());
        assert!(RemoteTarget::parse("host:abc").is_err());
        assert!(RemoteTarget::parse("@host").is_err());
    }

    #[test]
    fn resolves_alias_from_config() {
        let cfg = SshConfig::parse(
            "# comment\nHost blog\n  HostName 10.0.0.5\n  User deploy\n  Port 2222\n  IdentityFile ~/.ssh/blog_key\n\nHost *\n  User fallback\n  IdentityFile ~/.ssh/other\n",
        );
        let home = Path::new("/home/me");
        let t = RemoteTarget::parse("blog")
            .unwrap()
            .resolve_with_config(&cfg, home);
        assert_eq!(t.host, "10.0.0.5");
        assert_eq!(t.user.as_deref(), Some("deploy"));
        assert_eq!(t.port, Some(2222));
        assert_eq!(
            t.identity_files,
            vec![
                PathBuf::from("/home/me/.ssh/blog_key"),
                PathBuf::from("/home/me/.ssh/other")
            ]
        );

        let t = RemoteTarget::parse("me@blog:22")
            .unwrap()
            .resolve_with_config(&cfg, home);
        assert_eq!(t.user.as_deref(), Some("me"));
        assert_eq!(t.port, Some(22));
        assert_eq!(t.host, "10.0.0.5");

        let t = RemoteTarget::parse("other.host")
            .unwrap()
            .resolve_with_config(&cfg, home);
        assert_eq!(t.host, "other.host");
        assert_eq!(t.user.as_deref(), Some("fallback"));
    }

    #[test]
    fn glob_and_negation() {
        let cfg = SshConfig::parse("Host *.example.com !secret.example.com\n  User web\n");
        assert_eq!(cfg.lookup("a.example.com").user.as_deref(), Some("web"));
        assert_eq!(cfg.lookup("secret.example.com").user, None);
        assert_eq!(cfg.lookup("other.org").user, None);
    }

    #[test]
    fn key_equals_value_syntax() {
        let cfg = SshConfig::parse("Host x\n  Port=2020\n");
        assert_eq!(cfg.lookup("x").port, Some(2020));
    }

    #[test]
    fn onepassword_agent_settings() {
        let cfg = SshConfig::parse(
            "Host *\n  IdentityAgent \"~/Library/Group Containers/2BUA8C4S2C.com.1password/t/agent.sock\"\nHost box\n  HostName 10.0.0.9\n  User root\n  IdentityFile ~/.ssh/%h.pub\n  IdentitiesOnly yes\n",
        );
        let home = Path::new("/Users/me");
        let t = RemoteTarget::parse("box")
            .unwrap()
            .resolve_with_config(&cfg, home);
        assert_eq!(
            t.identity_agent.as_deref(),
            Some("/Users/me/Library/Group Containers/2BUA8C4S2C.com.1password/t/agent.sock")
        );
        assert!(t.identities_only);
        assert_eq!(
            t.identity_files,
            vec![PathBuf::from("/Users/me/.ssh/10.0.0.9.pub")]
        );

        let cfg = SshConfig::parse("Host *\n  IdentityAgent %d/a\\ b/agent.sock\n");
        let t = RemoteTarget::parse("x")
            .unwrap()
            .resolve_with_config(&cfg, home);
        assert_eq!(
            t.identity_agent.as_deref(),
            Some("/Users/me/a b/agent.sock")
        );

        let cfg = SshConfig::parse(
            "Host x\n  IdentityAgent none\nHost *\n  IdentityAgent SSH_AUTH_SOCK\n",
        );
        let t = RemoteTarget::parse("x")
            .unwrap()
            .resolve_with_config(&cfg, home);
        assert_eq!(t.identity_agent.as_deref(), Some("none"));
        let t = RemoteTarget::parse("y")
            .unwrap()
            .resolve_with_config(&cfg, home);
        assert_eq!(t.identity_agent.as_deref(), Some("SSH_AUTH_SOCK"));
        assert!(!t.identities_only);
    }

    #[test]
    fn include_follows_files_and_keeps_host_scope() {
        let home = tempfile::tempdir().unwrap();
        let ssh = home.path().join(".ssh");
        std::fs::create_dir_all(ssh.join("conf.d")).unwrap();
        std::fs::write(
            ssh.join("conf.d").join("a.conf"),
            "Host box\n  HostName 10.1.1.1\n  Port 2200\n",
        )
        .unwrap();
        std::fs::write(ssh.join("conf.d").join("skip.txt"), "Host box\n  Port 1\n").unwrap();
        std::fs::write(
            ssh.join("agent.conf"),
            "IdentityAgent ~/.1password/agent.sock\n",
        )
        .unwrap();
        let cfg = SshConfig::parse_with_includes(
            "Include conf.d/*.conf\nHost web\n  Include agent.conf\n  User www\nHost *\n  User fallback\n",
            home.path(),
        );
        let found = cfg.lookup("box");
        assert_eq!(found.hostname.as_deref(), Some("10.1.1.1"));
        assert_eq!(found.port, Some(2200));
        assert_eq!(found.identity_agent, None);
        assert_eq!(found.user.as_deref(), Some("fallback"));
        let found = cfg.lookup("web");
        assert_eq!(
            found.identity_agent.as_deref(),
            Some("~/.1password/agent.sock")
        );
        assert_eq!(found.user.as_deref(), Some("www"));
    }
}
