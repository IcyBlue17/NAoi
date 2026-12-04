// Wire protocol: 4 byte big endian length followed by a JSON payload.

use std::io::{Read, Write};

use anyhow::{Context, Result, bail};
use naoi_store::{
    ArticleEntry, SnapshotTrigger, StorageMode, VersionEntry, WorkspaceEvent, WorkspaceIndex,
};
use serde::{Deserialize, Serialize};

pub const PROTOCOL_VERSION: u32 = 1;
pub const MAX_FRAME_BYTES: usize = 64 * 1024 * 1024;

/// Serde adapter that stores byte vectors as base64 strings.
mod b64 {
    use base64::Engine;
    use base64::engine::general_purpose::STANDARD;
    use serde::{Deserialize, Deserializer, Serializer};

    pub fn serialize<S: Serializer>(bytes: &[u8], s: S) -> Result<S::Ok, S::Error> {
        s.serialize_str(&STANDARD.encode(bytes))
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<Vec<u8>, D::Error> {
        let text = String::deserialize(d)?;
        STANDARD.decode(text).map_err(serde::de::Error::custom)
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum ClientMessage {
    Request { id: u64, req: Request },
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum ServerMessage {
    Response {
        id: u64,
        result: Result<Response, String>,
    },
    Event(RemoteEvent),
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum RemoteEvent {
    Workspace(WorkspaceEvent),
}

/// Requests from client to server. All paths named `rel` are relative to the opened folder
/// and use `/` as separator.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum Request {
    Hello {
        protocol_version: u32,
        client_version: String,
    },
    /// Opens a folder, builds or loads the index, opens the version store and starts watching.
    OpenFolder {
        path: String,
        ignore_patterns: Vec<String>,
        use_cache: bool,
    },
    /// Full rescan of the opened folder.
    Rescan,
    /// Refreshes one article in the server index and returns its entry (None when gone or ignored).
    RescanArticle {
        rel: String,
    },
    ReadText {
        rel: String,
    },
    ReadTexts {
        rels: Vec<String>,
    },
    /// Reads a file. Absolute paths are accepted for image files, everything else must be
    /// inside the opened folder.
    ReadBytes {
        path: String,
    },
    /// Atomic write; records the content as a self save so the watcher stays quiet.
    WriteText {
        rel: String,
        content: String,
    },
    /// Modification time of a file in epoch seconds.
    FileModified {
        rel: String,
    },
    SetOpenFile {
        rel: Option<String>,
        content: Option<String>,
    },
    UpdateIgnorePatterns {
        patterns: Vec<String>,
    },
    SaveLocalImage {
        article_rel: String,
        dir_template: String,
        #[serde(with = "b64")]
        bytes: Vec<u8>,
        ext: String,
    },
    Version(VersionRequest),
    /// Lists sub directories and files of a directory on the remote machine.
    ListDir {
        path: String,
    },
}

/// One variant per public method of `VersionStore` the app uses.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum VersionRequest {
    StorageMode,
    ListLocalBranches,
    RecordEditActivity {
        rel: String,
        content: String,
    },
    HasPendingEdit {
        rel: String,
    },
    FlushIdleSnapshots,
    FlushSnapshotNow {
        rel: String,
        content: String,
        trigger: SnapshotTrigger,
    },
    FlushAllPending,
    TagVersion {
        rel: String,
        content: String,
        tag_name: String,
    },
    ArticleTimeline {
        rel: String,
    },
    ReadVersionContent {
        version_id: String,
        rel: String,
    },
    /// Restores a version. When `write_to_disk` is set the server records the self save first.
    RestoreVersion {
        rel: String,
        version_id: String,
        current_content: String,
        write_to_disk: bool,
    },
    LatestTaggedContent {
        rel: String,
    },
    PruneSnapshots,
    RecordRename {
        old_rel: String,
        new_rel: String,
    },
    CommitArticleToGit {
        rel: String,
        message: Option<String>,
    },
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DirEntryInfo {
    pub name: String,
    pub is_dir: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SavedImage {
    pub abs_path: String,
    pub markdown_link: String,
    pub sha256_hex: String,
    pub deduplicated: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum Response {
    Hello {
        server_version: String,
        protocol_version: u32,
        home_dir: String,
    },
    Unit,
    Opened {
        root: String,
        index: WorkspaceIndex,
        storage_mode: StorageMode,
    },
    Index(WorkspaceIndex),
    Article(Option<ArticleEntry>),
    Text(String),
    OptText(Option<String>),
    Texts(Vec<Option<String>>),
    Bytes(#[serde(with = "b64")] Vec<u8>),
    Modified(Option<i64>),
    Bool(bool),
    Count(usize),
    Strings(Vec<String>),
    StorageMode(StorageMode),
    Entry(VersionEntry),
    OptEntry(Option<VersionEntry>),
    Entries(Vec<VersionEntry>),
    SavedImage(SavedImage),
    DirListing(Vec<DirEntryInfo>),
}

/// Encodes `msg` as a length prefixed frame.
pub fn encode_frame<T: Serialize>(msg: &T) -> Result<Vec<u8>> {
    let payload = serde_json::to_vec(msg).context("failed to encode message")?;
    if payload.len() > MAX_FRAME_BYTES {
        bail!("message of {} bytes exceeds the frame limit", payload.len());
    }
    let mut out = Vec::with_capacity(payload.len() + 4);
    out.extend_from_slice(&(payload.len() as u32).to_be_bytes());
    out.extend_from_slice(&payload);
    Ok(out)
}

pub fn write_frame<W: Write, T: Serialize>(w: &mut W, msg: &T) -> Result<()> {
    let frame = encode_frame(msg)?;
    w.write_all(&frame)?;
    w.flush()?;
    Ok(())
}

/// Reads one frame. Returns `Ok(None)` on a clean end of stream before a frame starts.
pub fn read_frame<R: Read, T: for<'de> Deserialize<'de>>(r: &mut R) -> Result<Option<T>> {
    let mut len_buf = [0u8; 4];
    let mut got = 0;
    while got < 4 {
        let n = r.read(&mut len_buf[got..])?;
        if n == 0 {
            if got == 0 {
                return Ok(None);
            }
            bail!("stream ended inside a frame header");
        }
        got += n;
    }
    let len = u32::from_be_bytes(len_buf) as usize;
    if len > MAX_FRAME_BYTES {
        bail!("frame of {len} bytes exceeds the frame limit");
    }
    let mut payload = vec![0u8; len];
    r.read_exact(&mut payload)
        .context("stream ended inside a frame")?;
    let msg = serde_json::from_slice(&payload).context("invalid message payload")?;
    Ok(Some(msg))
}

/// Incremental frame splitter for async readers.
#[derive(Debug, Default)]
pub struct FrameDecoder {
    buf: Vec<u8>,
}

impl FrameDecoder {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn push(&mut self, data: &[u8]) {
        self.buf.extend_from_slice(data);
    }

    /// Pops the next complete frame payload, if any.
    pub fn next_payload(&mut self) -> Result<Option<Vec<u8>>> {
        if self.buf.len() < 4 {
            return Ok(None);
        }
        let len = u32::from_be_bytes([self.buf[0], self.buf[1], self.buf[2], self.buf[3]]) as usize;
        if len > MAX_FRAME_BYTES {
            bail!("frame of {len} bytes exceeds the frame limit");
        }
        if self.buf.len() < 4 + len {
            return Ok(None);
        }
        let payload = self.buf[4..4 + len].to_vec();
        self.buf.drain(..4 + len);
        Ok(Some(payload))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn request_roundtrip() {
        let msg = ClientMessage::Request {
            id: 7,
            req: Request::SaveLocalImage {
                article_rel: "a/b.md".into(),
                dir_template: "./{article_stem}".into(),
                bytes: vec![0, 1, 2, 255],
                ext: "png".into(),
            },
        };
        let mut buf = Vec::new();
        write_frame(&mut buf, &msg).unwrap();
        assert_eq!(
            u32::from_be_bytes(buf[..4].try_into().unwrap()) as usize,
            buf.len() - 4
        );
        let back: ClientMessage = read_frame(&mut buf.as_slice()).unwrap().unwrap();
        assert_eq!(back, msg);
    }

    #[test]
    fn response_and_event_roundtrip() {
        let msgs = vec![
            ServerMessage::Response {
                id: 1,
                result: Ok(Response::Bytes(vec![9, 8, 7])),
            },
            ServerMessage::Response {
                id: 2,
                result: Err("boom".into()),
            },
            ServerMessage::Event(RemoteEvent::Workspace(WorkspaceEvent::FilesChanged {
                rel_paths: vec!["x.md".into()],
            })),
        ];
        let mut buf = Vec::new();
        for m in &msgs {
            write_frame(&mut buf, m).unwrap();
        }
        let mut cursor = buf.as_slice();
        for m in &msgs {
            let back: ServerMessage = read_frame(&mut cursor).unwrap().unwrap();
            assert_eq!(&back, m);
        }
        assert!(read_frame::<_, ServerMessage>(&mut cursor).unwrap().is_none());
    }

    #[test]
    fn rejects_oversized_frame() {
        let mut data = ((MAX_FRAME_BYTES as u32) + 1).to_be_bytes().to_vec();
        data.extend_from_slice(b"{}");
        assert!(read_frame::<_, ClientMessage>(&mut data.as_slice()).is_err());
    }

    #[test]
    fn truncated_frame_is_an_error() {
        let msg = ClientMessage::Request {
            id: 1,
            req: Request::Rescan,
        };
        let mut buf = encode_frame(&msg).unwrap();
        buf.truncate(buf.len() - 1);
        assert!(read_frame::<_, ClientMessage>(&mut buf.as_slice()).is_err());
    }

    #[test]
    fn decoder_splits_frames_across_chunks() {
        let a = encode_frame(&ClientMessage::Request {
            id: 1,
            req: Request::Rescan,
        })
        .unwrap();
        let b = encode_frame(&ClientMessage::Request {
            id: 2,
            req: Request::ReadText { rel: "a.md".into() },
        })
        .unwrap();
        let all: Vec<u8> = a.iter().chain(b.iter()).copied().collect();
        let mut dec = FrameDecoder::new();
        let mut out = Vec::new();
        for chunk in all.chunks(3) {
            dec.push(chunk);
            while let Some(p) = dec.next_payload().unwrap() {
                out.push(serde_json::from_slice::<ClientMessage>(&p).unwrap());
            }
        }
        assert_eq!(out.len(), 2);
    }
}
