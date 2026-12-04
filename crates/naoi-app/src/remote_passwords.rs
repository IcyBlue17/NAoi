// SSH passwords remembered in the OS keychain, one entry per `user@host:port`.
//
// Passwords never go into settings.json or state.json; only the keychain holds them.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use anyhow::{Context, Result};
use keyring_core::{CredentialStore as KeyringCoreStore, Entry, Error as KeyringError};
use naoi_remote::RemoteTarget;

/// Keychain service under which remote passwords are filed.
pub const REMOTE_PASSWORD_SERVICE: &str = "io.naoi.ssh";

pub trait PasswordStore: Send + Sync {
    fn get(&self, key: &str) -> Result<Option<String>>;
    fn set(&self, key: &str, password: &str) -> Result<()>;
    /// Removes the password for `key`. Removing one that is not there is not an error.
    fn delete(&self, key: &str) -> Result<()>;
}

/// Keychain account name for a host as typed: `user@host:port`, with port 22 filled in so
/// `me@blog` and `me@blog:22` share one entry. `None` when the text is not a valid host.
pub fn password_key(target_text: &str) -> Option<String> {
    let target = RemoteTarget::parse(target_text).ok()?;
    let host = if target.host.contains(':') {
        format!("[{}]", target.host)
    } else {
        target.host.clone()
    };
    let port = target.effective_port();
    Some(match &target.user {
        Some(user) => format!("{user}@{host}:{port}"),
        None => format!("{host}:{port}"),
    })
}

/// Passwords kept in memory only. Used by tests and when no keychain is reachable.
#[derive(Default)]
pub struct MemoryPasswordStore {
    inner: Mutex<HashMap<String, String>>,
}

impl MemoryPasswordStore {
    pub fn new() -> Self {
        Self::default()
    }
}

impl PasswordStore for MemoryPasswordStore {
    fn get(&self, key: &str) -> Result<Option<String>> {
        Ok(self.inner.lock().unwrap().get(key).cloned())
    }

    fn set(&self, key: &str, password: &str) -> Result<()> {
        self.inner
            .lock()
            .unwrap()
            .insert(key.to_string(), password.to_string());
        Ok(())
    }

    fn delete(&self, key: &str) -> Result<()> {
        self.inner.lock().unwrap().remove(key);
        Ok(())
    }
}

/// Passwords in the OS keychain (macOS Keychain, Windows Credential Manager, Secret Service).
pub struct KeyringPasswordStore {
    store: Arc<KeyringCoreStore>,
}

impl KeyringPasswordStore {
    pub fn native() -> Result<Self> {
        let (store, _backend) = naoi_s3::credentials::native_keyring_store()?;
        Ok(Self { store })
    }

    fn entry(&self, key: &str) -> Result<Entry> {
        Entry::new_in_store(&self.store, REMOTE_PASSWORD_SERVICE, key)
            .with_context(|| format!("无法打开钥匙串条目 {key}"))
    }
}

impl PasswordStore for KeyringPasswordStore {
    fn get(&self, key: &str) -> Result<Option<String>> {
        match self.entry(key)?.get_password() {
            Ok(pw) => Ok(Some(pw)),
            Err(KeyringError::NoEntry) => Ok(None),
            Err(err) => Err(err).context("读取钥匙串失败"),
        }
    }

    fn set(&self, key: &str, password: &str) -> Result<()> {
        self.entry(key)?
            .set_password(password)
            .context("写入钥匙串失败")
    }

    fn delete(&self, key: &str) -> Result<()> {
        match self.entry(key)?.delete_credential() {
            Ok(()) | Err(KeyringError::NoEntry) => Ok(()),
            Err(err) => Err(err).context("删除钥匙串条目失败"),
        }
    }
}

/// The OS keychain, or memory when none can be opened (for example headless Linux).
pub fn default_password_store() -> Arc<dyn PasswordStore> {
    match KeyringPasswordStore::native() {
        Ok(store) => Arc::new(store),
        Err(_) => Arc::new(MemoryPasswordStore::new()),
    }
}

/// What to do with the keychain around one connection attempt.
pub(crate) struct PasswordPlan {
    pub key: Option<String>,
    /// The user typed this password in the dialog.
    pub typed: bool,
    pub remember: bool,
}

/// Fills in a saved password when none was typed, connects, then updates the keychain:
/// a typed password is saved (or removed when "remember" is off) once it worked, and a
/// saved password that the server refused is removed so the dialog asks again.
/// Runs on the connect thread, so a slow keychain never blocks the window.
pub(crate) fn connect_with_saved_password<T>(
    store: &dyn PasswordStore,
    plan: PasswordPlan,
    mut opts: naoi_remote::ConnectOptions,
    connect: impl FnOnce(naoi_remote::ConnectOptions) -> Result<T>,
) -> Result<T> {
    let Some(key) = plan.key else {
        return connect(opts);
    };
    let mut used_saved = false;
    if opts.password.is_none()
        && let Ok(Some(saved)) = store.get(&key)
    {
        opts.password = Some(saved);
        used_saved = true;
    }
    let typed_password = if plan.typed {
        opts.password.clone()
    } else {
        None
    };
    let result = connect(opts);
    match &result {
        Ok(_) => {
            if let Some(pw) = typed_password {
                let outcome = if plan.remember {
                    store.set(&key, &pw)
                } else {
                    store.delete(&key)
                };
                if let Err(err) = outcome {
                    eprintln!("naoi: remote password for {key}: {err:#}");
                }
            }
        }
        Err(err) if used_saved && naoi_remote::is_auth_failure(err) => {
            let _ = store.delete(&key);
        }
        Err(_) => {}
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use naoi_remote::{AuthFailed, ConnectOptions};

    fn opts(pw: Option<&str>) -> ConnectOptions {
        let mut o = ConnectOptions::new(RemoteTarget::parse("me@host").unwrap());
        o.password = pw.map(str::to_string);
        o
    }

    fn refuse() -> anyhow::Error {
        anyhow::Error::new(AuthFailed {
            user: "me".into(),
            details: vec![],
            password_tried: true,
        })
    }

    fn plan(typed: bool, remember: bool) -> PasswordPlan {
        PasswordPlan {
            key: password_key("me@host"),
            typed,
            remember,
        }
    }

    #[test]
    fn key_fills_default_port() {
        assert_eq!(password_key("me@host").as_deref(), Some("me@host:22"));
        assert_eq!(password_key("me@host:22").as_deref(), Some("me@host:22"));
        assert_eq!(
            password_key("me@host:2200").as_deref(),
            Some("me@host:2200")
        );
        assert_eq!(password_key("blog").as_deref(), Some("blog:22"));
        assert_eq!(password_key("me@[::1]").as_deref(), Some("me@[::1]:22"));
        assert_eq!(password_key(""), None);
    }

    #[test]
    fn typed_password_is_saved_after_success_and_used_next_time() {
        let store = MemoryPasswordStore::new();
        let r = connect_with_saved_password(&store, plan(true, true), opts(Some("pw")), |_| Ok(()));
        assert!(r.is_ok());
        assert_eq!(store.get("me@host:22").unwrap().as_deref(), Some("pw"));

        let mut seen = None;
        connect_with_saved_password(&store, plan(false, true), opts(None), |o| {
            seen = o.password;
            Ok(())
        })
        .unwrap();
        assert_eq!(seen.as_deref(), Some("pw"));
    }

    #[test]
    fn failed_typed_password_is_not_saved() {
        let store = MemoryPasswordStore::new();
        let r: Result<()> =
            connect_with_saved_password(&store, plan(true, true), opts(Some("bad")), |_| {
                Err(refuse())
            });
        assert!(r.is_err());
        assert_eq!(store.get("me@host:22").unwrap(), None);
    }

    #[test]
    fn remember_off_forgets_saved_password() {
        let store = MemoryPasswordStore::new();
        store.set("me@host:22", "old").unwrap();
        connect_with_saved_password(&store, plan(true, false), opts(Some("new")), |_| Ok(()))
            .unwrap();
        assert_eq!(store.get("me@host:22").unwrap(), None);
    }

    #[test]
    fn refused_saved_password_is_removed() {
        let store = MemoryPasswordStore::new();
        store.set("me@host:22", "stale").unwrap();
        let r: Result<()> =
            connect_with_saved_password(&store, plan(false, true), opts(None), |_| Err(refuse()));
        assert!(r.is_err());
        assert_eq!(store.get("me@host:22").unwrap(), None);
    }

    #[test]
    fn network_error_keeps_saved_password() {
        let store = MemoryPasswordStore::new();
        store.set("me@host:22", "pw").unwrap();
        let r: Result<()> =
            connect_with_saved_password(&store, plan(false, true), opts(None), |_| {
                Err(anyhow::anyhow!("timeout"))
            });
        assert!(r.is_err());
        assert_eq!(store.get("me@host:22").unwrap().as_deref(), Some("pw"));
    }
}
