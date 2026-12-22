use super::windows_smtc::send_outgoing_event;
use crate::jni_callback::{AlbumArtBytes, JniCallback};
use crate::media_events::MetadataInfo;
use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::sync::mpsc;
use windows::Media::Control::GlobalSystemMediaTransportControlsSession;
use windows::Storage::Streams::DataReader;

const FETCH_DELAY: Duration = Duration::from_secs(1);

static NEED_ALBUM_ART: AtomicBool = AtomicBool::new(false);

pub fn set_need_album_art(need: bool) {
    NEED_ALBUM_ART.store(need, Ordering::Relaxed);
}

fn need_album_art() -> bool {
    NEED_ALBUM_ART.load(Ordering::Relaxed)
}

#[derive(Debug, Default)]
struct ArtState {
    fingerprint: Option<(String, String, String)>,
    // whether anything (including "no art") was sent to the jvm since the last reset
    emitted: bool,
    last_hash: Option<u64>,
    // bumped on every fetch request, results of older generations are discarded
    generation: u64,
    in_flight: bool,
}

impl ArtState {
    fn reset(&mut self) {
        self.fingerprint = None;
        self.emitted = false;
        self.last_hash = None;
        self.generation += 1;
    }
}

#[derive(Debug)]
pub struct AlbumArtTracker {
    app_id: String,
    session: GlobalSystemMediaTransportControlsSession,
    // fetches run on the listener's thread, as the WinRT stream types are not Send
    fetch_tx: mpsc::Sender<Arc<AlbumArtTracker>>,
    state: Mutex<ArtState>,
}

impl AlbumArtTracker {
    pub fn new(
        app_id: String,
        session: GlobalSystemMediaTransportControlsSession,
        fetch_tx: mpsc::Sender<Arc<AlbumArtTracker>>,
    ) -> Self {
        Self {
            app_id,
            session,
            fetch_tx,
            state: Mutex::new(ArtState::default()),
        }
    }

    pub fn on_metadata(self: &Arc<Self>, metadata: &MetadataInfo) {
        if !need_album_art() {
            return;
        }

        let fingerprint = (
            metadata.title.clone(),
            metadata.artist.clone(),
            metadata.album.clone(),
        );

        let mut state = self.state.lock().unwrap();
        let same = state.fingerprint.as_ref() == Some(&fingerprint);

        if same {
            // the ongoing fetch covers this
            if state.in_flight || state.emitted {
                return;
            }
        } else {
            state.fingerprint = Some(fingerprint);
            // emit the art for track changes even if its hash didnt
            state.emitted = false;
        }

        self.request_fetch(&mut state);
    }

    pub fn reset_and_fetch(self: &Arc<Self>) {
        let mut state = self.state.lock().unwrap();
        state.reset();
        self.request_fetch(&mut state);
    }

    fn request_fetch(self: &Arc<Self>, state: &mut ArtState) {
        state.generation += 1;

        if state.in_flight {
            return;
        }

        state.in_flight = true;

        if self.fetch_tx.try_send(self.clone()).is_err() {
            state.in_flight = false;
        }
    }

    // run on the listener's LocalSet
    pub async fn fetch_loop(&self) {
        loop {
            // bail out early if disabled mid-flight, instead of doing one more useless read
            if !need_album_art() {
                self.state.lock().unwrap().in_flight = false;
                return;
            }

            let generation = self.state.lock().unwrap().generation;

            // reading right after a metadata change can return the previous art
            tokio::time::sleep(FETCH_DELAY).await;

            // a newer request came in, restart the delay for it
            if self.state.lock().unwrap().generation != generation {
                continue;
            }

            let art = read_art(&self.session).await.unwrap_or_else(|e| {
                log::debug!("No album art: {e}");
                None
            });

            let mut state = self.state.lock().unwrap();

            if state.generation != generation {
                continue;
            }

            state.in_flight = false;

            let id = art.as_ref().map(|(id, _)| *id);

            if !state.emitted || state.last_hash != id {
                state.emitted = true;
                state.last_hash = id;

                send_outgoing_event(JniCallback::AlbumArtChanged(
                    self.app_id.clone(),
                    art.map(|(_, bytes)| AlbumArtBytes(bytes)),
                ));
            }

            return;
        }
    }
}

async fn read_art(
    session: &GlobalSystemMediaTransportControlsSession,
) -> windows::core::Result<Option<(u64, Vec<u8>)>> {
    let stream = session
        .TryGetMediaPropertiesAsync()?
        .await?
        .Thumbnail()?
        .OpenReadAsync()?
        .await?;

    let size = stream.Size()?;

    if size == 0 || size > super::MAX_ART_BYTES {
        return Ok(None);
    }

    let reader = DataReader::CreateDataReader(&stream)?;
    let loaded = reader.LoadAsync(size as u32)?.await?;

    let mut bytes = vec![0u8; loaded as usize];
    reader.ReadBytes(&mut bytes)?;

    let mut hasher = DefaultHasher::new();
    bytes.hash(&mut hasher);

    let id = hasher.finish();

    Ok(Some((id, bytes)))
}
