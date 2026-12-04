pub mod compress;
pub mod config;
pub mod credentials;
pub mod local;
pub mod queue;
pub mod uploader;

pub use compress::{ImageProcessOptions, ProcessedImage, mime_for_extension, process_image};
pub use config::{
    ImageConfig, ImageMode, LocalImageConfig, S3Settings, format_object_key, format_object_key_at,
    normalize_extension, sha256_hex, validate_object_key,
};
pub use credentials::{
    CredentialStore, DEFAULT_KEYRING_SERVICE, MemoryCredentialStore, S3Credentials,
    SystemKeyringStore, default_credential_store,
};
pub use local::{SavedLocalImage, save_local_image};
pub use queue::{
    BackoffConfig, PendingUpload, QueueWorkerEvent, RetryItemReport, UploadOrQueued, UploadQueue,
    UploadQueueWorker,
};
pub use uploader::{PreparedUpload, S3Uploader, UploadOutcome, UploadState};

/// Returns the crate identifier.
pub fn crate_name() -> &'static str {
    "naoi-s3"
}
