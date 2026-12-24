//! The web views that are open, and what comes back from them.
//!
//! The lane of events opens a view and settles drafts, because both are presses in Discord. The
//! rest happens in the views' own [`Lane`], which has a link to the Worker only while a view is
//! open, and in the [`Scribe`], which writes to Discord for it.

mod draft;
mod lane;
mod scribe;
mod words;

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::SystemTime;

use meolli_discord::Snowflake;
use meolli_store::SurfaceKey;
use meolli_web::{LinkConfig, ViewId, Views};
use serde_json::{Value, json};
use tokio::sync::mpsc;

use super::Result;
use crate::files::Files;
use draft::Drafts;
pub(super) use draft::{DraftPress, Settling};
pub(super) use lane::Lane;
pub(super) use scribe::Scribe;
use words::Words;

/// Shared by the lane that answers presses and the one that shows the views.
pub(super) struct Web {
    worker: Option<Arc<LinkConfig>>,
    files: Files,
    views: Mutex<Views>,
    pub(super) drafts: Drafts,
    wake: mpsc::UnboundedSender<Wake>,
    stopped: AtomicBool,
}

pub(super) enum Wake {
    Opened(Box<Opening>),
    /// What became of a draft: its marker and address, or None when Discord did not take it.
    Posted {
        view: ViewId,
        kind: &'static str,
        posted: Option<(u32, String)>,
    },
    Stop,
}

/// A press on the button of a `WebView`.
pub(super) struct Press<'a> {
    pub(super) scope: &'a SurfaceKey,
    pub(super) component: &'a str,
    pub(super) title: &'a str,
    /// The address of the app's file.
    pub(super) app: &'a str,
    pub(super) person: Snowflake,
    /// None in a direct message.
    pub(super) guild: Option<Snowflake>,
    pub(super) locale: Option<&'a str>,
}

/// A view that was just opened, for its lane.
#[derive(Clone)]
pub(super) struct Opening {
    view: ViewId,
    scope: SurfaceKey,
    component: String,
    person: Snowflake,
    guild: Option<Snowflake>,
    words: &'static Words,
}

impl Web {
    /// Without a Worker no view opens.
    pub(super) fn new(
        worker: Option<LinkConfig>,
        files: Files,
    ) -> (Self, mpsc::UnboundedReceiver<Wake>) {
        let (wake, woken) = mpsc::unbounded_channel();
        let web = Self {
            worker: worker.map(Arc::new),
            files,
            views: Mutex::default(),
            drafts: Drafts::default(),
            wake,
            stopped: AtomicBool::new(false),
        };
        (web, woken)
    }

    /// Opens a view and returns the answer that shows its link to the one who pressed. None
    /// without a Worker.
    pub(super) fn open(&self, press: &Press<'_>) -> Result<Option<Value>> {
        let Some(worker) = &self.worker else {
            return Ok(None);
        };
        let words = Words::of(press.locale);
        if let Err(reason) = self.files.app(press.app) {
            tracing::warn!(reason, "a web view's app cannot be shown");
            return Ok(Some(ephemeral(&json!({"content": words.no_app}))));
        }
        let opened = self.views().open(press.title, SystemTime::now())?;
        let opening = Opening {
            view: opened.view,
            scope: press.scope.clone(),
            component: press.component.to_owned(),
            person: press.person,
            guild: press.guild,
            words,
        };
        if !self.wake(Wake::Opened(Box::new(opening))) {
            self.views().end(opened.view);
            return Ok(Some(ephemeral(&json!({"content": words.stopped}))));
        }
        Ok(Some(ephemeral(&json!({
            "content": words.once,
            "components": [{"type": 1, "components": [{
                "type": 2, "style": 5, "label": words.open, "url": worker.page(&opened),
            }]}],
        }))))
    }

    /// Ends the open views and their lane.
    pub(super) fn stop(&self) {
        self.stopped.store(true, Ordering::Relaxed);
        self.wake(Wake::Stop);
    }

    fn is_stopped(&self) -> bool {
        self.stopped.load(Ordering::Relaxed)
    }

    /// False when the lane is gone.
    fn wake(&self, wake: Wake) -> bool {
        self.wake.send(wake).is_ok()
    }

    fn views(&self) -> MutexGuard<'_, Views> {
        // Every change is one assignment, so a panic leaves no partial state.
        self.views.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// An answer that only the one who pressed sees.
fn ephemeral(data: &Value) -> Value {
    let mut data = data.clone();
    data["flags"] = json!(64);
    json!({"type": 4, "data": data})
}
