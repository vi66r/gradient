//! The address bar: the top section of the page's card, in the page's own
//! color. The page sits below it.
//!
//! Beside the compact sidebar it's out of sight until it's wanted, unless
//! `Settings::keep_address_bar`. The page slides down off it at its full size
//! and slides back, so nothing reflows and no picture stands in for it.
//! Pointing at the card's top edge shows it, and so does anything that needs
//! it: editing the address, find, a tab with no page. It shows itself for a
//! moment on arriving at another site, and once up it waits for a page to
//! finish loading.
use crate::layout::Arrangement;
use crate::{Browser, engine, favicon};
use gpui::{Context, Window};
use std::time::Duration;

/// How long the pointer rests on the edge first, so one on its way to the
/// site's own menu, or out of the window, doesn't bring the bar down.
const DWELL: Duration = Duration::from_millis(130);
/// How often to look whether the pointer has left, and how many looks in a
/// row it must be gone for: a slip off the bar doesn't close it.
const LOOK: Duration = Duration::from_millis(90);
const GONE: u8 = 3;
/// How long the bar shows itself for.
const PEEK: Duration = Duration::from_millis(1800);

#[derive(Default)]
pub(crate) struct Bar {
    /// The pointer asked for it and is still there.
    pointer: bool,
    /// Showing itself for a moment.
    peeking: bool,
    /// Whether it was wanted when last drawn.
    up: bool,
    /// Latest visit to the edge, and latest peek: older timers do nothing.
    visit: u64,
    peek: u64,
}

impl Browser {
    /// Whether the bar is always there, with the page laid out below it.
    pub(crate) fn bar_fixed(&self) -> bool {
        self.settings.keep_address_bar || self.arrangement() != Arrangement::Classic
    }

    /// Keeps the bar in sight beside the compact sidebar, or lets it hide.
    pub(crate) fn toggle_keep_bar(&mut self, cx: &mut Context<Self>) {
        self.settings.keep_address_bar = !self.settings.keep_address_bar;
        if let Err(error) = self.settings.save(self.store.dir()) {
            self.notice = Some(format!("Setting not saved: {error}"));
        }
        cx.notify();
    }

    /// Whether the bar should show, decided once per frame.
    pub(crate) fn bar_wanted(&mut self, window: &Window, cx: &Context<Self>) -> bool {
        let tab = &self.tabs[self.active];
        let live = self.tool.is_none() && tab.page.is_some();
        let wanted = self.bar_fixed()
            || !live
            || self.bar.pointer
            || self.bar.peeking
            || self.finding == Some(tab.id)
            || self.suggest.open
            || self.address_focused(window, cx)
            || (tab.loading && self.bar.up);
        self.bar.up = wanted;
        wanted
    }

    /// The pointer reached the card's top edge.
    pub(crate) fn top_edge(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.bar.pointer {
            return;
        }
        self.bar.visit = self.bar.visit.wrapping_add(1);
        let visit = self.bar.visit;
        cx.spawn_in(window, async move |this, cx| {
            let timer = cx.background_executor().clone();
            timer.timer(DWELL).await;
            let shown = this.update_in(cx, |this, window, cx| {
                let stayed = this.bar.visit == visit
                    && engine::pointer(window) == engine::Pointer::Edge
                    && !engine::pointer_busy();
                if stayed {
                    this.bar.pointer = true;
                    cx.notify();
                }
                stayed
            });
            if !shown.unwrap_or(false) {
                return;
            }
            // Its leaving is looked for, not listened for: out through the
            // window's top there are no more events.
            let mut gone = 0;
            while gone < GONE {
                timer.timer(LOOK).await;
                let Ok(away) = this.update_in(cx, |_, window, _| {
                    engine::pointer(window) == engine::Pointer::Away && !engine::pointer_busy()
                }) else {
                    return;
                };
                gone = if away { gone + 1 } else { 0 };
            }
            let _ = this.update(cx, |this, cx| {
                this.bar.pointer = false;
                cx.notify();
            });
        })
        .detach();
    }

    /// Shows the bar for a moment.
    pub(crate) fn peek_bar(&mut self, cx: &mut Context<Self>) {
        self.bar.peek = self.bar.peek.wrapping_add(1);
        self.bar.peeking = true;
        let peek = self.bar.peek;
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(PEEK).await;
            let _ = this.update(cx, |this, cx| {
                if this.bar.peek == peek {
                    this.bar.peeking = false;
                    cx.notify();
                }
            });
        })
        .detach();
        cx.notify();
    }

    /// A document committed: if it's another site's, the bar says whose.
    pub(crate) fn arrived(&mut self, id: u64, cx: &mut Context<Self>) {
        let front = self.tabs[self.active].id == id;
        let Some(tab) = self.tab_mut(id) else {
            return;
        };
        let url = tab.page.as_ref().and_then(|page| page.url().ok());
        let site = url.map(|url| favicon::host_key(&url).unwrap_or(url));
        if tab.site != site {
            tab.site = site;
            if front {
                self.peek_bar(cx);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::engine::{Pointer, TopEdge};

    #[core::prelude::v1::test]
    fn the_edge_reaches_from_the_windows_top_to_just_inside_the_page() {
        let edge = TopEdge { left: 84., right: 1240., edge: 11., bar: 60. };
        assert_eq!(edge.locate(600., 0.), Pointer::Edge);
        assert_eq!(edge.locate(600., 11.), Pointer::Edge);
        // A site's own menu starts below it.
        assert_eq!(edge.locate(600., 20.), Pointer::Bar);
        assert_eq!(edge.locate(600., 61.), Pointer::Away);
        // Over the sidebar, or out through the window's top.
        assert_eq!(edge.locate(40., 5.), Pointer::Away);
        assert_eq!(edge.locate(600., -1.), Pointer::Away);
    }
}
