//! What a web view needs of the surface that it belongs to.

use meolli_discord_render::{WebView, web_view};
use meolli_store::{DispatchCommit, Record, Store, SurfaceKey};

use super::{Saved, Surfaces, restore};
use crate::runtime::Result;

/// A surface seen by a view that knows one of its revisions.
pub(in crate::runtime) enum Look {
    Same,
    Changed(u64, Box<WebView>),
    /// The surface has ended or no longer has this view.
    Gone,
}

impl Saved {
    pub(super) fn web_view(&self, name: &str, component: &str) -> Result<Option<WebView>> {
        let state = restore(self.snapshot.as_ref())?;
        Ok(web_view(&state, name, component))
    }
}

impl Surfaces {
    pub(in crate::runtime) fn look(
        &self,
        scope: &SurfaceKey,
        component: &str,
        known: Option<u64>,
    ) -> Result<Look> {
        let board = self.board();
        let Some(saved) = board.get(scope).map(|live| &live.saved) else {
            return Ok(Look::Gone);
        };
        if known == Some(saved.revision) {
            return Ok(Look::Same);
        }
        Ok(saved
            .web_view(&scope.name, component)?
            .map_or(Look::Gone, |view| {
                Look::Changed(saved.revision, Box::new(view))
            }))
    }

    /// Queues an input of a web view for the session, once, under the next number. `record`
    /// gets that number and the surface's marker. None when the surface has changed since
    /// `revision` or no number is left.
    ///
    /// No number up to `answered` is used, because the session's own data may hold one.
    pub(in crate::runtime) fn take_input(
        &self,
        store: &mut Store,
        scope: &SurfaceKey,
        (revision, answered): (u64, u64),
        record: impl FnOnce(u64, u32) -> Record,
    ) -> Result<Option<u64>> {
        let mut board = self.board();
        let Some(live) = board
            .get_mut(scope)
            .filter(|live| live.saved.revision == revision && live.saved.snapshot.is_some())
        else {
            return Ok(None);
        };
        let mut saved = live.saved.clone();
        let Some(number) = saved.web_inputs.max(answered).checked_add(1) else {
            return Ok(None);
        };
        saved.web_inputs = number;
        store.commit_dispatch(DispatchCommit {
            record: Some(&record(number, saved.marker)),
            surface: Some(&saved.change(scope)?),
            ..DispatchCommit::default()
        })?;
        live.saved = saved;
        Ok(Some(number))
    }
}
