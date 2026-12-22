use crate::media_events::{MetadataInfo, PlaybackInfo, SessionInfo};

// keeps the image bytes out of the debug logs
#[cfg(target_os = "windows")]
pub struct AlbumArtBytes(pub Vec<u8>);

#[cfg(target_os = "windows")]
impl std::fmt::Debug for AlbumArtBytes {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "AlbumArtBytes({} bytes)", self.0.len())
    }
}

#[derive(Debug)]
pub enum JniCallback {
    TrayItemClicked(String),
    FilePicked(i32, String),
    SessionsChanged(Vec<SessionInfo>),
    MetadataChanged(String, MetadataInfo),
    PlaybackStateChanged(String, PlaybackInfo),
    // None = no album art
    #[cfg(target_os = "windows")]
    AlbumArtChanged(String, Option<AlbumArtBytes>),
    IpcCallback(String, String),
    DarkModeChanged(bool),
    IsAppIdAllowed(String),
}
