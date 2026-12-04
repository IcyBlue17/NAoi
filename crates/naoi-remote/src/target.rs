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
            Ok(text) => self.resolve_with_config(&SshConfig::parse(&text), &home),
            Err(_) => self.clone(),
        }
    }

    /// Fills host name, user, port and identity files from `config`. Values typed by the
    /// user win over the config.
    pub fn resolve_with_config(&self, config: &SshConfig, home: &Path) -> Self {
        let found = config.lookup(&self.host);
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
        for f in found.identity_files {
            out.identity_files.push(expand_tilde(&f, home));
        }
        out
    }
}

fn parse_port(p: &str) -> Result<u16> {
    match p.parse::<u16>() {
        Ok(n) if n > 0 => Ok(n),
        _ => bail!("端口不对：{p}"),
    }
}

fn expand_tilde(raw: &str, home: &Path) -> PathBuf {
    if raw == "~" {
        home.to_path_buf()
    } else if let Some(rest) = raw.strip_prefix("~/") {
        home.join(rest)
    } else {
        PathBuf::from(raw)
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct HostSettings {
    pub hostname: Option<String>,
    pub user: Option<String>,
    pub port: Option<u16>,
    pub identity_files: Vec<String>,
}

#[derive(Debug, Clone, Default)]
struct ConfigBlock {
    patterns: Vec<String>,
    hostname: Option<String>,
    user: Option<String>,
    port: Option<u16>,
    identity_files: Vec<String>,
}

/// The subset of ssh_config that matters here: Host, HostName, User, Port, IdentityFile.
#[derive(Debug, Clone, Default)]
pub struct SshConfig {
    blocks: Vec<ConfigBlock>,
}

impl SshConfig {
    pub fn parse(text: &str) -> Self {
        // The first block has no patterns and holds options before any Host line.
        let mut blocks = vec![ConfigBlock {
            patterns: vec!["*".to_string()],
            ..Default::default()
        }];
        for raw in text.lines() {
            let line = raw.trim();
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            let (key, value) = match line.split_once(|c: char| c.is_whitespace() || c == '=') {
                Some((k, v)) => (k, v.trim_start_matches([' ', '\t', '=']).trim()),
                None => continue,
            };
            let value = value.trim_matches('"');
            let key = key.to_ascii_lowercase();
            if key == "host" {
                blocks.push(ConfigBlock {
                    patterns: value.split_whitespace().map(str::to_string).collect(),
                    ..Default::default()
                });
                continue;
            }
            if key == "match" {
                // Match blocks are not supported; make them match nothing.
                blocks.push(ConfigBlock::default());
                continue;
            }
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
                _ => {}
            }
        }
        Self { blocks }
    }

    /// First value wins per option, identity files accumulate, as in OpenSSH.
    pub fn lookup(&self, host: &str) -> HostSettings {
        let mut out = HostSettings::default();
        for block in &self.blocks {
            if !host_matches(&block.patterns, host) {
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
            out.identity_files
                .extend(block.identity_files.iter().map(|f| f.replace("%h", host)));
        }
        out
    }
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
        let t = RemoteTarget::parse("blog").unwrap().resolve_with_config(&cfg, home);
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

        let t = RemoteTarget::parse("me@blog:22").unwrap().resolve_with_config(&cfg, home);
        assert_eq!(t.user.as_deref(), Some("me"));
        assert_eq!(t.port, Some(22));
        assert_eq!(t.host, "10.0.0.5");

        let t = RemoteTarget::parse("other.host").unwrap().resolve_with_config(&cfg, home);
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
}
