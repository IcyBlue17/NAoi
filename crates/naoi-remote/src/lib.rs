// Remote editing support: wire protocol, server logic and an SSH client.

pub mod client;
mod local_image;
pub mod protocol;
pub mod server;
pub mod target;

pub use client::{
    AuthFailed, ConnectOptions, ForwardState, PortForward, PortForwardStatus, RemoteClient,
    is_auth_failure,
};
pub use protocol::{
    ClientMessage, DirEntryInfo, PROTOCOL_VERSION, RemoteEvent, Request, Response, SavedImage,
    ServerMessage, VersionRequest,
};
pub use target::{RemoteTarget, SshConfig};
