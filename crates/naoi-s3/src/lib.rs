pub mod compress;
pub mod config;
pub mod credentials;
pub mod uploader;

pub use compress::{ImageProcessOptions, ProcessedImage, mime_for_extension, process_image};
pub use config::{
    DEFAULT_KEY_TEMPLATE, KEY_TEMPLATE_VARS, KeyVars, S3Settings, clean_dir, clean_name,
    format_object_key, key_with_suffix, normalize_extension, sha256_hex, validate_object_key,
};
pub use credentials::{
    CredentialStore, CredentialVault, DEFAULT_KEYRING_SERVICE, DEFAULT_PROFILE_ID,
    MemoryCredentialStore, MemoryCredentialVault, S3Credentials, SystemCredentialVault,
    SystemKeyringStore, default_credential_store, keyring_service_for,
};
pub use uploader::{PreparedUpload, RemoteObject, S3Uploader, UploadOutcome, UploadState};
