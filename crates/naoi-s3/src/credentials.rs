use std::fmt;
use std::sync::{Arc, RwLock};

use anyhow::{Context, Result, bail};
use keyring_core::{CredentialStore as KeyringCoreStore, Entry, Error as KeyringError};

/// Default keyring service identifier for NAoi S3 credentials.
pub const DEFAULT_KEYRING_SERVICE: &str = "io.naoi.s3";

const ACCOUNT_ACCESS_KEY_ID: &str = "access_key_id";
const ACCOUNT_SECRET_ACCESS_KEY: &str = "secret_access_key";

/// Secret S3 credentials kept strictly in memory or the OS native keyring.
///
/// This type deliberately does not implement `Serialize` or `Deserialize`
/// so secrets cannot be accidentally written to JSON or plain text files.
#[derive(Clone, PartialEq, Eq)]
pub struct S3Credentials {
    pub access_key_id: String,
    pub secret_access_key: String,
}

impl fmt::Debug for S3Credentials {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("S3Credentials")
            .field("access_key_id", &self.access_key_id)
            .field("secret_access_key", &"[REDACTED]")
            .finish()
    }
}

impl S3Credentials {
    /// Creates a new `S3Credentials` pair.
    pub fn new(access_key_id: impl Into<String>, secret_access_key: impl Into<String>) -> Self {
        Self {
            access_key_id: access_key_id.into(),
            secret_access_key: secret_access_key.into(),
        }
    }

    /// Returns true if either key is empty or whitespace-only.
    pub fn is_empty(&self) -> bool {
        self.access_key_id.trim().is_empty() || self.secret_access_key.trim().is_empty()
    }

    /// Converts these credentials to `rusty_s3::Credentials`.
    pub fn to_rusty_s3(&self) -> rusty_s3::Credentials {
        rusty_s3::Credentials::new(self.access_key_id.clone(), self.secret_access_key.clone())
    }
}

/// Abstract secure credential store for S3 access keys.
pub trait CredentialStore: Send + Sync {
    /// Stores or updates S3 credentials in the backend.
    fn save(&self, credentials: &S3Credentials) -> Result<()>;

    /// Loads S3 credentials from the backend, or returns `Ok(None)` if absent.
    fn load(&self) -> Result<Option<S3Credentials>>;

    /// Removes any stored S3 credentials from the backend.
    fn delete(&self) -> Result<()>;

    /// Returns true if credentials persist across process restarts in a native keyring.
    fn is_persistent(&self) -> bool;

    /// Returns the human-readable backend identifier.
    fn backend_name(&self) -> &'static str;
}

/// Ephemeral in-memory credential store for tests and headless environments.
#[derive(Debug, Default)]
pub struct MemoryCredentialStore {
    inner: RwLock<Option<S3Credentials>>,
}

impl MemoryCredentialStore {
    /// Creates an empty in-memory credential store.
    pub fn new() -> Self {
        Self::default()
    }

    /// Creates an in-memory credential store pre-populated with credentials.
    pub fn with_credentials(credentials: S3Credentials) -> Self {
        Self {
            inner: RwLock::new(Some(credentials)),
        }
    }
}

impl CredentialStore for MemoryCredentialStore {
    fn save(&self, credentials: &S3Credentials) -> Result<()> {
        validate_credentials(credentials)?;
        let mut guard = self
            .inner
            .write()
            .map_err(|_| anyhow::anyhow!("credential store lock poisoned"))?;
        *guard = Some(credentials.clone());
        Ok(())
    }

    fn load(&self) -> Result<Option<S3Credentials>> {
        let guard = self
            .inner
            .read()
            .map_err(|_| anyhow::anyhow!("credential store lock poisoned"))?;
        Ok(guard.clone())
    }

    fn delete(&self) -> Result<()> {
        let mut guard = self
            .inner
            .write()
            .map_err(|_| anyhow::anyhow!("credential store lock poisoned"))?;
        *guard = None;
        Ok(())
    }

    fn is_persistent(&self) -> bool {
        false
    }

    fn backend_name(&self) -> &'static str {
        "memory"
    }
}

/// Credential store backed by `keyring-core` and the OS native keyring.
///
/// Uses `apple-native-keyring-store` on macOS, `windows-native-keyring-store`
/// on Windows, and `zbus-secret-service-keyring-store` on Linux, with a
/// graceful in-memory fallback via `keyring_core::mock::Store` when headless
/// Linux Secret Service over DBus is unavailable.
#[derive(Clone)]
pub struct SystemKeyringStore {
    store: Arc<KeyringCoreStore>,
    service: String,
    native: bool,
    backend: &'static str,
}

impl fmt::Debug for SystemKeyringStore {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SystemKeyringStore")
            .field("service", &self.service)
            .field("native", &self.native)
            .field("backend", &self.backend)
            .finish()
    }
}

impl SystemKeyringStore {
    /// Connects to the native OS keyring, or falls back gracefully to an
    /// ephemeral in-memory `keyring_core::mock::Store` if unavailable.
    pub fn new() -> Self {
        match Self::try_native() {
            Ok(store) => store,
            Err(_) => Self::memory_fallback(DEFAULT_KEYRING_SERVICE),
        }
    }

    /// Connects strictly to the native OS keyring without falling back.
    pub fn try_native() -> Result<Self> {
        Self::try_native_with_service(DEFAULT_KEYRING_SERVICE)
    }

    /// Connects strictly to the native OS keyring using a custom service name.
    pub fn try_native_with_service(service: impl Into<String>) -> Result<Self> {
        let service = normalize_service(service.into())?;
        let (store, backend) = native_keyring_store()?;
        Ok(Self {
            store,
            service,
            native: true,
            backend,
        })
    }

    /// Creates an in-memory `keyring_core::mock::Store` wrapped as a `SystemKeyringStore`.
    pub fn memory_fallback(service: impl Into<String>) -> Self {
        let service = service.into();
        let effective_service = if service.trim().is_empty() {
            DEFAULT_KEYRING_SERVICE.to_string()
        } else {
            service
        };
        let store = keyring_core::mock::Store::new()
            .expect("keyring_core mock store initialization cannot fail");
        Self {
            store,
            service: effective_service,
            native: false,
            backend: "keyring-memory-fallback",
        }
    }

    /// Wraps an arbitrary `keyring_core::CredentialStore` backend.
    pub fn from_keyring_store(
        store: Arc<KeyringCoreStore>,
        service: impl Into<String>,
        native: bool,
        backend: &'static str,
    ) -> Result<Self> {
        let service = normalize_service(service.into())?;
        Ok(Self {
            store,
            service,
            native,
            backend,
        })
    }

    /// Updates the keyring service identifier used for entries.
    pub fn with_service(mut self, service: impl Into<String>) -> Result<Self> {
        self.service = normalize_service(service.into())?;
        Ok(self)
    }

    /// Returns true if backed by the real OS native keyring.
    pub fn is_native(&self) -> bool {
        self.native
    }

    /// Returns the keyring service identifier.
    pub fn service(&self) -> &str {
        &self.service
    }

    fn entry(&self, account: &str) -> Result<Entry> {
        Entry::new_in_store(&self.store, &self.service, account)
            .with_context(|| format!("failed to build keyring entry for {account}"))
    }
}

impl Default for SystemKeyringStore {
    fn default() -> Self {
        Self::new()
    }
}

impl CredentialStore for SystemKeyringStore {
    fn save(&self, credentials: &S3Credentials) -> Result<()> {
        validate_credentials(credentials)?;
        self.entry(ACCOUNT_ACCESS_KEY_ID)?
            .set_password(&credentials.access_key_id)
            .context("failed to save S3 access_key_id to keyring")?;
        self.entry(ACCOUNT_SECRET_ACCESS_KEY)?
            .set_password(&credentials.secret_access_key)
            .context("failed to save S3 secret_access_key to keyring")?;
        Ok(())
    }

    fn load(&self) -> Result<Option<S3Credentials>> {
        let access_key_id = match self.entry(ACCOUNT_ACCESS_KEY_ID)?.get_password() {
            Ok(val) => val,
            Err(KeyringError::NoEntry) => return Ok(None),
            Err(err) => return Err(err).context("failed to load S3 access_key_id from keyring"),
        };
        let secret_access_key = match self.entry(ACCOUNT_SECRET_ACCESS_KEY)?.get_password() {
            Ok(val) => val,
            Err(KeyringError::NoEntry) => return Ok(None),
            Err(err) => {
                return Err(err).context("failed to load S3 secret_access_key from keyring");
            }
        };
        Ok(Some(S3Credentials {
            access_key_id,
            secret_access_key,
        }))
    }

    fn delete(&self) -> Result<()> {
        for account in [ACCOUNT_ACCESS_KEY_ID, ACCOUNT_SECRET_ACCESS_KEY] {
            match self.entry(account)?.delete_credential() {
                Ok(()) | Err(KeyringError::NoEntry) => {}
                Err(err) => {
                    return Err(err)
                        .with_context(|| format!("failed to delete S3 {account} from keyring"));
                }
            }
        }
        Ok(())
    }

    fn is_persistent(&self) -> bool {
        self.native
    }

    fn backend_name(&self) -> &'static str {
        self.backend
    }
}

/// Profile id whose keys live under the original keyring service, so keys saved by
/// NAoi 0.3 keep working.
pub const DEFAULT_PROFILE_ID: &str = "default";

/// Hands out a credential store for each bucket profile.
pub trait CredentialVault: Send + Sync {
    fn store_for(&self, profile_id: &str) -> Arc<dyn CredentialStore>;
}

/// Keyring service for `profile_id`.
pub fn keyring_service_for(profile_id: &str) -> String {
    if profile_id == DEFAULT_PROFILE_ID || profile_id.trim().is_empty() {
        DEFAULT_KEYRING_SERVICE.to_string()
    } else {
        format!("{DEFAULT_KEYRING_SERVICE}.{profile_id}")
    }
}

/// Vault backed by the OS keyring, one keyring service per profile.
#[derive(Debug, Clone, Default)]
pub struct SystemCredentialVault {
    base: SystemKeyringStore,
}

impl SystemCredentialVault {
    pub fn new() -> Self {
        Self::default()
    }
}

impl CredentialVault for SystemCredentialVault {
    fn store_for(&self, profile_id: &str) -> Arc<dyn CredentialStore> {
        let mut store = self.base.clone();
        store.service = keyring_service_for(profile_id);
        Arc::new(store)
    }
}

/// In-memory vault for tests.
#[derive(Debug, Default)]
pub struct MemoryCredentialVault {
    stores: std::sync::Mutex<std::collections::HashMap<String, Arc<MemoryCredentialStore>>>,
}

impl MemoryCredentialVault {
    pub fn new() -> Self {
        Self::default()
    }
}

impl CredentialVault for MemoryCredentialVault {
    fn store_for(&self, profile_id: &str) -> Arc<dyn CredentialStore> {
        let mut stores = self.stores.lock().unwrap_or_else(|e| e.into_inner());
        stores
            .entry(profile_id.to_string())
            .or_insert_with(|| Arc::new(MemoryCredentialStore::new()))
            .clone()
    }
}

/// Returns the default `CredentialStore` for the current platform.
pub fn default_credential_store() -> Arc<dyn CredentialStore> {
    Arc::new(SystemKeyringStore::new())
}

fn validate_credentials(credentials: &S3Credentials) -> Result<()> {
    if credentials.access_key_id.trim().is_empty() {
        bail!("S3 access_key_id must not be empty");
    }
    if credentials.secret_access_key.trim().is_empty() {
        bail!("S3 secret_access_key must not be empty");
    }
    Ok(())
}

fn normalize_service(service: String) -> Result<String> {
    let trimmed = service.trim().to_string();
    if trimmed.is_empty() {
        bail!("keyring service name must not be empty");
    }
    Ok(trimmed)
}

/// Opens the OS native keyring backend: macOS Keychain, Windows Credential Manager or the
/// Linux Secret Service. Shared by every secret NAoi keeps.
#[cfg(target_os = "macos")]
pub fn native_keyring_store() -> Result<(Arc<KeyringCoreStore>, &'static str)> {
    let store = apple_native_keyring_store::keychain::Store::new()
        .context("failed to open macOS Keychain store")?;
    Ok((store, "apple-keychain"))
}

#[cfg(target_os = "windows")]
pub fn native_keyring_store() -> Result<(Arc<KeyringCoreStore>, &'static str)> {
    let store = windows_native_keyring_store::Store::new()
        .context("failed to open Windows Credential Manager store")?;
    Ok((store, "windows-credential-manager"))
}

#[cfg(target_os = "linux")]
pub fn native_keyring_store() -> Result<(Arc<KeyringCoreStore>, &'static str)> {
    let store = zbus_secret_service_keyring_store::Store::new()
        .context("failed to connect to Linux Secret Service over DBus")?;
    Ok((store, "linux-secret-service"))
}

#[cfg(not(any(target_os = "macos", target_os = "windows", target_os = "linux")))]
pub fn native_keyring_store() -> Result<(Arc<KeyringCoreStore>, &'static str)> {
    bail!("native keyring store is not supported on this platform")
}

#[cfg(test)]
mod vault_tests {
    use super::*;

    #[test]
    fn default_profile_keeps_the_original_service() {
        assert_eq!(
            keyring_service_for(DEFAULT_PROFILE_ID),
            DEFAULT_KEYRING_SERVICE
        );
        assert_eq!(keyring_service_for("r2"), "io.naoi.s3.r2");
    }

    #[test]
    fn memory_vault_separates_profiles() {
        let vault = MemoryCredentialVault::new();
        vault
            .store_for("a")
            .save(&S3Credentials::new("ak-a", "sk-a"))
            .unwrap();
        assert!(vault.store_for("b").load().unwrap().is_none());
        assert_eq!(
            vault.store_for("a").load().unwrap().unwrap().access_key_id,
            "ak-a"
        );
    }
}
