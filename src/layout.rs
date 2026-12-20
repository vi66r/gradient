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
/// How long the sidebar takes to collapse or expand.
const COLLAPSE: Duration = Duration::from_millis(240);

/// What the window draws, from the Space's layout and the sidebar setting.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Arrangement {
    /// Tabs, address and navigation in the sidebar; no toolbar.
    Sidebar,
    /// The compact sidebar; the address waits in the page's card, out of
    /// sight (see `crate::bar`).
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

/// What the chrome is about to become.
#[derive(Clone, Copy)]
pub(crate) enum Change {
    Layout(Layout),
    /// The sidebar collapses to icons, or expands.
    Compact(bool),
}

impl Change {
    /// Collapsing is small and frequent, so it's quicker than a new layout.
    pub(crate) fn duration(self) -> Duration {
        match self {
            Change::Layout(_) => MOVE,
            Change::Compact(_) => COLLAPSE,
        }
    }
}

/// A layout change in progress.
pub(crate) enum Move {
    /// The page's picture was asked for; the chrome moves when it arrives.
    Waiting(Change),
    /// The chrome is moving over the picture.
    Running(Change),
    /// The chrome has arrived; the page, still hidden, lays out at its new
    /// size behind the picture before it's shown.
    Settling,
}

impl Browser {
    pub(crate) fn arrangement(&self) -> Arrangement {
        Arrangement::of(self.current_space().layout, self.settings.compact_sidebar)
    }

    /// Whether the page should stand behind its picture: under the
    /// suggestions, or while the chrome moves. In the sidebar layout the
    /// suggestions stay inside the sidebar and leave the page alone.
    pub(crate) fn covering(&self) -> bool {
        self.moving.is_some()
            || (self.suggest.open && self.arrangement() != Arrangement::Sidebar)
    }

    /// Puts this Space's tabs on top, or back in the sidebar.
    pub(crate) fn toggle_layout(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let target = match self.current_space().layout {
            Layout::Sidebar => Layout::Top,
            Layout::Top => Layout::Sidebar,
        };
        self.move_chrome(Change::Layout(target), window, cx);
    }

    /// Collapses the sidebar to icons, or expands it. With tabs on top there
    /// is no sidebar, so there's nothing to do.
    pub(crate) fn toggle_sidebar(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.arrangement() == Arrangement::Top {
            return;
        }
        self.move_chrome(Change::Compact(!self.settings.compact_sidebar), window, cx);
    }

    /// Moves the chrome over a picture of the page, so the page relayouts
    /// once, at the end, instead of on every frame.
    fn move_chrome(&mut self, target: Change, window: &mut Window, cx: &mut Context<Self>) {
        match self.moving {
            // Pressed twice before it began.
            Some(Move::Waiting(_)) => return,
            // Pressed again on the way: it turns round from where it is,
            // still behind the picture.
            Some(_) => return self.apply_change(target, cx),
            None => {}
        }
        if self.address_focused(window, cx) {
            self.release_address(window, cx);
        }
        let tab = &self.tabs[self.active];
        let live = self.tool.is_none() && tab.page.is_some();
        if !live || cx.reduce_motion() {
            self.apply_change(target, cx);
            return;
        }
        let id = tab.id;
        self.moving = Some(Move::Waiting(target));
        self.cover_page();
        // Already behind its picture (the suggestions were just open).
        if matches!(self.suggest.cover, Cover::Ready(ready, _) if ready == id) {
            self.apply_change(target, cx);
            return;
        }
        // WebKit answers within a frame or two; don't hang the toggle on it.
        cx.spawn_in(window, async move |this, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(250))
                .await;
            let _ = this.update(cx, |this, cx| {
                if let Some(Move::Waiting(target)) = this.moving {
                    this.apply_change(target, cx);
                }
            });
        })
        .detach();
        cx.notify();
    }

    /// The page's picture is up (or won't come): move the chrome.
    pub(crate) fn picture_ready(&mut self, cx: &mut Context<Self>) {
        if let Some(Move::Waiting(target)) = self.moving {
            self.apply_change(target, cx);
        }
    }

    fn apply_change(&mut self, target: Change, cx: &mut Context<Self>) {
        match target {
            Change::Layout(layout) => self.spaces[self.space].layout = layout,
            Change::Compact(compact) => {
                self.settings.compact_sidebar = compact;
                if compact {
                    // Where the address went.
                    self.peek_bar(cx);
                }
                if let Err(error) = self.settings.save(self.store.dir()) {
                    self.notice = Some(format!("Setting not saved: {error}"));
                }
            }
        }
        self.moving = Some(Move::Running(target));
        self.move_epoch += 1;
        let epoch = self.move_epoch;
        self.save();
        cx.spawn(async move |this, cx| {
            let executor = cx.background_executor().clone();
            let timer = |ms| executor.timer(Duration::from_millis(ms));
            timer(target.duration().as_millis() as u64 + 20).await;
            let _ = this.update(cx, |this, cx| {
                if this.move_epoch == epoch {
                    this.moving = Some(Move::Settling);
                    cx.notify();
                }
            });
            // WebKit relayouts on the next turn or two after a resize.
            timer(140).await;
            let _ = this.update(cx, |this, cx| {
                if this.move_epoch == epoch {
                    this.moving = None;
                    cx.notify();
                }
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
    fn the_compact_sidebar_is_an_arrangement_of_its_own() {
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
