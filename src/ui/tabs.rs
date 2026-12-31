//! The tab lists: one order (`crate::folders`) drawn as the sidebar's rows,
//! the compact sidebar's icons and the top layout's strip; and the dock, the
//! panel at the sidebar's foot for what isn't a tab.
use super::*;
use crate::assets::{FOLDER, FOLDER_NEW, FOLDER_OPEN};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum List {
    Rows,
    Icons,
    Strip,
}

/// The lists' gap between cells, which a folded one gives up too.
const GAP: f32 = 4.;
/// How far a folder's tabs stand in from it, and nested tabs from theirs.
const INSET: f32 = 12.;

/// The ground a folder and its tabs share among the icons, and a tab and
/// those nested under it.
fn folder_ground(p: Palette) -> Rgba {
    rgba((p.muted << 8) | 0x1c)
}

impl Browser {
    /// Everything in a tab list. Every tab and folder is one item whether or
    /// not it shows, so `active_item` can count them.
    pub(super) fn tab_list(
        &self,
        list: List,
        p: Palette,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let mut items = Vec::new();
        let standings = self.standings();
        let mut index = 0;
        for folder in self.folders() {
            items.push(self.folder_header(list, folder, &standings, p, cx));
            while index < self.tabs.len() && self.tabs[index].saved.folder == Some(folder.id) {
                items.push(self.placed_tab(list, index, &standings, p, window, cx));
                index += 1;
            }
        }
        if list != List::Strip {
            if !self.folders().is_empty() {
                let line = self.zone_line().my_1();
                items.push(match list {
                    List::Icons => line.w(px(36.)).into_any_element(),
                    _ => line.into_any_element(),
                });
            }
            items.push(self.new_tab_cell(list, p, cx));
        }
        items.extend(
            (index..self.tabs.len()).map(|index| self.placed_tab(list, index, &standings, p, window, cx)),
        );
        items
    }

    /// The front tab's place among `tab_list`'s items.
    pub(crate) fn active_item(&self, strip: bool) -> usize {
        let folder = self.tabs[self.active].saved.folder;
        let folders = self.folders();
        match folder.and_then(|id| folders.iter().position(|folder| folder.id == id)) {
            Some(at) => self.active + at + 1,
            None if strip => self.active + folders.len(),
            None => self.active + folders.len() + 1 + usize::from(!folders.is_empty()),
        }
    }

    /// A hairline between two zones of the sidebar.
    fn zone_line(&self) -> Div {
        div()
            .h(px(1.))
            .mx_2()
            .flex_shrink_0()
            .bg(rgba(if self.dark { 0xffffff17 } else { 0x0f172a1a }))
    }

    fn tab_cell(
        &self,
        list: List,
        index: usize,
        standing: Standing,
        p: Palette,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        match list {
            List::Rows => self.tab_row(index, standing, p, window, cx).into_any_element(),
            List::Icons => self.tab_square(index, standing, p, window, cx).into_any_element(),
            List::Strip => self.strip_tab(index, standing, p, window, cx).into_any_element(),
        }
    }

    /// How many tabs a folded one hides, at its end; under the pointer the
    /// controls take its place.
    pub(super) fn fold_tally(&self, tab: &Tab, standing: Standing, p: Palette) -> Option<Div> {
        (tab.saved.folded && standing.nested > 0).then(|| {
            div()
                .flex_shrink_0()
                .pr_1()
                .flex()
                .items_center()
                .gap(px(2.))
                .text_size(px(11.5))
                .text_color(rgb(p.muted))
                .child(standing.nested.to_string())
                .child(Icon::new(IconName::ChevronRight).size_3())
        })
    }

    /// Shows or puts away the tabs nested under one.
    pub(super) fn fold_control(
        &self,
        tab: &Tab,
        standing: Standing,
        p: Palette,
        cx: &mut Context<Self>,
    ) -> Option<Stateful<Div>> {
        let (id, folded) = (tab.id, tab.saved.folded);
        (standing.nested > 0).then(|| {
            let label = if folded { "Show Nested Tabs" } else { "Hide Nested Tabs" };
            row_control(("fold-tab", id), label.into(), self.dark, p)
                .tooltip(placed(move || Tooltip::new(label)))
                .child(
                    Icon::new(if folded { IconName::ChevronRight } else { IconName::ChevronDown }).size_3p5(),
                )
                .on_click(cx.listener(move |this, _, _, cx| {
                    cx.stop_propagation();
                    this.toggle_fold(id, cx);
                }))
        })
    }

    /// A tab in its place: set in from its folder and from the tab it's nested
    /// under, and put away while either is closed over it. The tab you're on
    /// always shows.
    fn placed_tab(
        &self,
        list: List,
        index: usize,
        standings: &[Standing],
        p: Palette,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let tab = &self.tabs[index];
        let standing = standings[index];
        let foldered = tab.saved.folder.is_some();
        let depth = usize::from(standing.inside) + usize::from(foldered);
        let open = motion::transition(
            format!("fold-{list:?}-{}", tab.id),
            if standing.shows { 1. } else { 0. },
            Transition::new(NORMAL).ease(ease_out_quint()),
            window,
            cx,
        );
        let inset = motion::transition(
            format!("inset-{list:?}-{}", tab.id),
            depth as f32 * INSET,
            Transition::new(NORMAL).ease(ease_out_quint()),
            window,
            cx,
        );
        let gap = px(-GAP * (1. - open));
        let place = div().flex_shrink_0();
        let place = if list == List::Strip { place.ml(gap) } else { place.mt(gap) };
        if open < 0.005 {
            return place.into_any_element();
        }
        let cell = self.tab_cell(list, index, standing, p, window, cx);
        let folding = open < 0.995;
        let place = place
            .relative()
            .flex()
            .when(folding, |place| place.overflow_hidden().opacity(open));
        // The next tab on show, if it's of the same family or folder.
        let next = (index + 1..self.tabs.len()).find(|&next| standings[next].shows);
        let family = standing.inside || standing.nested > 0;
        match list {
            List::Rows => {
                let playing = tab.page.is_some() && tab.media.as_ref().is_some_and(|media| media.shown);
                let height = 34. + if playing { MEDIA_STRIP } else { 0. };
                place
                    .flex_col()
                    .pl(px(inset))
                    .when(folding, |place| place.h(px(height * open)))
                    .child(cell)
            }
            List::Icons => place
                .w_full()
                .justify_center()
                .when(folding, |place| place.h(px(SQUARE * open)))
                // No room to stand in: a folder and its tabs share a ground,
                // and so do a tab and those nested under it.
                .when(foldered || family, |place| {
                    let first = !foldered && !standing.inside;
                    let last = next.is_none_or(|next| {
                        if foldered {
                            self.tabs[next].saved.folder != tab.saved.folder
                        } else {
                            !standings[next].inside
                        }
                    });
                    place.child(
                        div()
                            .absolute()
                            .left(px((COMPACT - SQUARE) / 2.))
                            .w(px(SQUARE))
                            .top(px(if first { 0. } else { -GAP }))
                            .bottom_0()
                            .bg(folder_ground(p))
                            .when(first, |ground| ground.rounded_t(px(R_CONTROL)))
                            .when(last, |ground| ground.rounded_b(px(R_CONTROL))),
                    )
                })
                .child(cell),
            List::Strip => place
                .flex_1()
                // A tab's padding, so all tabs come out one width.
                .flex_basis(px(12. * open))
                .h_full()
                .items_center()
                .min_w(px(layouts::STRIP_TAB_MIN * open))
                .max_w(px(layouts::STRIP_TAB_MAX * open))
                // Under a folder's tabs, or a tab and those nested under it.
                .when(foldered || family, |place| {
                    let first = !foldered && !standing.inside;
                    place.child(
                        div()
                            .absolute()
                            .bg(rgba((p.muted << 8) | if self.dark { 0x47 } else { 0x52 }))
                            .left(px(if first { 8. } else { -GAP }))
                            .right_0()
                            .bottom(px(2.))
                            .h(px(1.)),
                    )
                })
                .child(cell),
        }
        .into_any_element()
    }

    /// A folder: click to open or close it, drop a tab on it to put it in.
    fn folder_header(
        &self,
        list: List,
        folder: &model::SavedFolder,
        standings: &[Standing],
        p: Palette,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let id = folder.id;
        let key = u64::from(id);
        let count = self.tabs.iter().filter(|tab| tab.saved.folder == Some(id)).count();
        let renaming = self.renaming_folder == Some(id) && list != List::Icons;
        let name: SharedString = folder.name.clone().into();
        let group: SharedString = format!("folder-{id}").into();
        let glyph = Icon::default().path(if folder.open { FOLDER_OPEN } else { FOLDER });
        let lit = rgba((p.accent << 8) | 0x38);
        let label = if renaming {
            div()
                .flex_1()
                .min_w(px(80.))
                .child(
                    Input::new(&self.folder_name)
                        .appearance(false)
                        .aria_label("Folder name")
                        .h(px(24.))
                        .py_0()
                        .px_0()
                        .text_size(px(13.)),
                )
                .into_any_element()
        } else {
            div()
                .min_w_0()
                .when(list == List::Rows, |label| label.flex_1())
                .truncate()
                .child(name.clone())
                .into_any_element()
        };
        let tally = (count > 0 && !folder.open && !renaming).then(|| {
            div()
                .flex_shrink_0()
                .text_size(px(11.5))
                .text_color(rgb(p.muted))
                .child(count.to_string())
        });
        let header = div()
            .id(("folder", key))
            .group(group.clone())
            .role(Role::Button)
            .aria_label(format!(
                "{} folder {name}, {count} {}",
                if folder.open { "Close" } else { "Open" },
                if count == 1 { "tab" } else { "tabs" }
            ))
            .relative()
            .flex_shrink_0()
            .flex()
            .items_center()
            .cursor_pointer()
            .text_color(rgb(p.ink))
            .font_weight(FontWeight::MEDIUM)
            .hover(|s| s.bg(rgb(p.hover)));
        let header = match list {
            List::Rows => header
                .h(px(32.))
                .pl_2()
                .pr_2()
                .gap_2()
                .rounded(px(R_CONTROL))
                .text_size(px(13.))
                .child(glyph.size_4().text_color(rgb(p.muted)))
                .child(label)
                .children(tally.map(|tally| tally.group_hover(group.clone(), |s| s.opacity(0.))))
                .when(!renaming, |header| {
                    header.child(
                        row_control(("folder-menu", key), format!("Actions for folder {name}"), self.dark, p)
                            .absolute()
                            .right(px(4.))
                            .opacity(0.)
                            .group_hover(group, |s| s.opacity(1.))
                            .child(Icon::default().path(crate::assets::MORE).size_3p5())
                            .on_click(cx.listener(move |this, event: &ClickEvent, window, cx| {
                                cx.stop_propagation();
                                this.folder_menu(id, event.position(), window, cx);
                            })),
                    )
                }),
            // The folder's letter on a tile: square, where Spaces are round.
            List::Icons => header
                .size(px(SQUARE))
                .justify_center()
                .rounded(px(R_CONTROL))
                .when(
                    self.tabs
                        .iter()
                        .zip(standings)
                        .any(|(tab, standing)| tab.saved.folder == Some(id) && standing.shows),
                    |header| header.rounded_b_none().bg(folder_ground(p)),
                )
                .child(
                    div()
                        .size(px(26.))
                        .rounded(px(8.))
                        .flex()
                        .items_center()
                        .justify_center()
                        .border_1()
                        .border_color(rgba((p.muted << 8) | if folder.open { 0x80 } else { 0x00 }))
                        .when(!folder.open, |tile| tile.bg(rgba((p.muted << 8) | 0x33)))
                        .text_size(px(12.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(monogram(&folder.name)),
                ),
            List::Strip => header
                .h(px(28.))
                .max_w(px(180.))
                .pl(px(9.))
                .pr(px(10.))
                .gap(px(6.))
                .rounded(px(R_BUTTON))
                .bg(rgba((p.muted << 8) | 0x24))
                .text_size(px(12.5))
                .child(glyph.size_3p5().text_color(rgb(p.muted)))
                .child(label)
                .children(tally),
        };
        header
            .drag_over::<DraggedTab>(move |style, _, _, _| style.bg(lit))
            .on_drop(cx.listener(move |this, dragged: &DraggedTab, _, cx| {
                this.dragging = None;
                this.move_to_folder(dragged.id, Some(id), cx);
                this.save();
            }))
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |this, event: &MouseDownEvent, window, cx| {
                    cx.stop_propagation();
                    this.folder_menu(id, event.position, window, cx);
                }),
            )
            .when(renaming, |header| {
                header.on_mouse_down_out(cx.listener(|this, _, window, cx| {
                    this.finish_folder_rename(true, window, cx)
                }))
            })
            .when(!renaming, |header| {
                header.on_click(cx.listener(move |this, event: &ClickEvent, window, cx| {
                    if event.click_count() == 2 && list != List::Icons {
                        // Its first click opened or closed it; put that back.
                        this.toggle_folder(id, cx);
                        this.begin_folder_rename(id, window, cx);
                    } else {
                        this.toggle_folder(id, cx);
                    }
                }))
            })
            .into_any_element()
    }

    /// New Tab, on top of the loose tabs; a tab dropped here leaves its
    /// folder. New Folder is at its end.
    fn new_tab_cell(&self, list: List, p: Palette, cx: &mut Context<Self>) -> AnyElement {
        let wash = self.chrome_wash();
        let cell = match list {
            List::Icons => square_button("new-tab", "Open New Tab", IconName::Plus, p).size(px(SQUARE)),
            _ => div()
                .id("new-tab")
                .role(Role::Button)
                .aria_label("New Tab")
                .h(px(32.))
                .flex_shrink_0()
                .pl_2()
                .pr(px(5.))
                .flex()
                .items_center()
                .gap_2()
                .rounded(px(R_CONTROL))
                .cursor_pointer()
                .text_size(px(13.))
                .text_color(rgb(p.muted))
                .hover(|s| s.bg(rgb(p.hover)).text_color(rgb(p.ink)))
                .child(Icon::new(IconName::Plus).size_4())
                .child(div().flex_1().child("New Tab"))
                .child(
                    div()
                        .text_size(px(11.5))
                        .child(if cfg!(target_os = "macos") { "⌘T" } else { "Ctrl+T" }),
                )
                .child(
                    toolbar_command(
                        "new-folder",
                        "New Folder",
                        Icon::default().path(FOLDER_NEW),
                        wash,
                        None,
                        true,
                    )
                    .size(px(22.))
                    .rounded(px(R_CONTROL - 4.))
                    .on_click(cx.listener(|this, _, window, cx| {
                        cx.stop_propagation();
                        this.new_folder(None, window, cx);
                    })),
                ),
        };
        cell.drag_over::<DraggedTab>(move |style, _, _, _| style.bg(rgba((p.accent << 8) | 0x38)))
            .on_drop(cx.listener(|this, dragged: &DraggedTab, _, cx| {
                this.dragging = None;
                this.move_to_folder(dragged.id, None, cx);
                this.save();
            }))
            .on_click(cx.listener(|this, _, w, cx| this.new_tab(START.into(), false, w, cx)))
            .into_any_element()
    }

    /// The panel at the sidebar's foot: the Spaces, then the app's tools. Its
    /// ground and its corners (the card's) set it apart from the tabs.
    pub(super) fn dock(&self) -> Div {
        let (ground, edge) = if self.dark {
            (white(0.045), white(0.06))
        } else {
            (black(0.035), black(0.07))
        };
        div()
            .flex_shrink_0()
            .mx_2()
            .mt_2()
            .mb(px(CARD_MARGIN))
            .flex()
            .flex_col()
            .rounded(px(card_radius()))
            .bg(ground)
            .border_1()
            .border_color(edge)
    }

    /// The line across the dock, between Spaces and tools.
    pub(super) fn dock_line(&self) -> Div {
        self.zone_line()
    }
}
