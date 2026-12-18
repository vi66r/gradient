//! The window's two layouts, chosen per Space. In the sidebar layout the
//! tabs, the address and navigation share one column and the page runs to
//! the top of the window; in the top layout the tabs run along the top over a
//! toolbar. The compact sidebar keeps the toolbar over the page (`Classic`):
//! its column has no room for an address.
//!
//! Toggling moves the chrome in 340 ms. A live page can't follow that
//! smoothly (each frame would relayout it), so it waits as a picture, as it
//! does under the address suggestions, and comes back at its new size once
//! the move ends.
use crate::model::Layout;
use crate::{Browser, suggest::Cover};
use gpui::{Context, Window};
use std::time::Duration;

/// How long the chrome takes to move between layouts.
pub(crate) const MOVE: Duration = Duration::from_millis(340);

/// What the window draws, from the Space's layout and the sidebar setting.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Arrangement {
    /// Tabs, address and navigation in the sidebar; no toolbar.
    Sidebar,
    /// The compact sidebar beside a toolbar over the page.
    Classic,
    /// A tab strip over a toolbar; no sidebar.
    Top,
}

impl Arrangement {
    pub(crate) fn of(layout: Layout, compact: bool) -> Self {
        match layout {
            Layout::Top => Arrangement::Top,
            Layout::Sidebar if compact => Arrangement::Classic,
            Layout::Sidebar => Arrangement::Sidebar,
        }
    }
}

/// A layout change in progress.
pub(crate) enum Move {
    /// The page's picture was asked for; the chrome moves when it arrives.
    Waiting(Layout),
    /// The chrome is moving over the picture.
    Running,
    /// The chrome has arrived; the page, still hidden, lays out at its new
    /// size behind the picture before it's shown.
    Settling,
}

impl Browser {
    pub(crate) fn arrangement(&self) -> Arrangement {
        Arrangement::of(self.current_space().layout, self.settings.compact_sidebar)
    }

    /// Whether the page should stand behind its picture: under the
    /// suggestions, under the widened address, or while the chrome moves.
    pub(crate) fn covering(&self) -> bool {
        self.suggest.open || self.address_wide || self.moving.is_some()
    }

    /// Puts this Space's tabs on top, or back in the sidebar.
    pub(crate) fn toggle_layout(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.moving.is_some() {
            return;
        }
        let target = match self.current_space().layout {
            Layout::Sidebar => Layout::Top,
            Layout::Top => Layout::Sidebar,
        };
        if self.address_focused(window, cx) {
            self.release_address(window, cx);
        }
        let tab = &self.tabs[self.active];
        let live = self.tool.is_none() && tab.page.is_some();
        if !live || cx.reduce_motion() {
            self.apply_layout(target, cx);
            return;
        }
        let id = tab.id;
        self.moving = Some(Move::Waiting(target));
        self.cover_page();
        // Already behind its picture (the suggestions were just open).
        if matches!(self.suggest.cover, Cover::Ready(ready, _) if ready == id) {
            self.apply_layout(target, cx);
            return;
        }
        // WebKit answers within a frame or two; don't hang the toggle on it.
        cx.spawn_in(window, async move |this, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(250))
                .await;
            let _ = this.update(cx, |this, cx| {
                if let Some(Move::Waiting(target)) = this.moving {
                    this.apply_layout(target, cx);
                }
            });
        })
        .detach();
        cx.notify();
    }

    /// The page's picture is up (or won't come): move the chrome.
    pub(crate) fn picture_ready(&mut self, cx: &mut Context<Self>) {
        if let Some(Move::Waiting(target)) = self.moving {
            self.apply_layout(target, cx);
        }
    }

    fn apply_layout(&mut self, target: Layout, cx: &mut Context<Self>) {
        self.spaces[self.space].layout = target;
        self.moving = Some(Move::Running);
        self.save();
        cx.spawn(async move |this, cx| {
            let executor = cx.background_executor().clone();
            let timer = |ms| executor.timer(Duration::from_millis(ms));
            timer(MOVE.as_millis() as u64 + 20).await;
            let _ = this.update(cx, |this, cx| {
                this.moving = Some(Move::Settling);
                cx.notify();
            });
            // WebKit relayouts on the next turn or two after a resize.
            timer(140).await;
            let _ = this.update(cx, |this, cx| {
                this.moving = None;
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[core::prelude::v1::test]
    fn the_compact_sidebar_keeps_its_toolbar() {
        assert_eq!(Arrangement::of(Layout::Sidebar, false), Arrangement::Sidebar);
        assert_eq!(Arrangement::of(Layout::Sidebar, true), Arrangement::Classic);
        assert_eq!(Arrangement::of(Layout::Top, true), Arrangement::Top);
    }

    #[core::prelude::v1::test]
    fn older_sessions_read_as_the_sidebar_layout() {
        let space: crate::model::SavedSpace = serde_json::from_str(
            r#"{"id":"00000000-0000-0000-0000-000000000000","name":"Personal","color":0,"tabs":[],"active":0}"#,
        )
        .unwrap();
        assert_eq!(space.layout, Layout::Sidebar);
        let top = crate::model::SavedSpace { layout: Layout::Top, ..space.clone() };
        let json = serde_json::to_string(&top).unwrap();
        assert!(json.contains(r#""layout":"top""#));
        assert!(!serde_json::to_string(&space).unwrap().contains("layout"));
    }
}
