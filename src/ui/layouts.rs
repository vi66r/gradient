//! The chrome each layout adds (see `crate::layout`): the sidebar's head
//! row and address, the ⋯ page menu that stands in for the toolbar there,
//! and the top layout's tab strip.
use super::*;
use crate::layout::Arrangement;
use gpui::component::native_menu::NativeMenu;

/// The tab strip's tabs: wide enough for a title, narrow enough for many.
pub(super) const STRIP_TAB_MAX: f32 = 220.;
pub(super) const STRIP_TAB_MIN: f32 = 40.;
/// Room for the traffic lights at the strip's start.
const LIGHTS: f32 = 86.;

impl Browser {
    /// Hover washes for chrome over the Space's veil.
    pub(super) fn chrome_wash(&self) -> u32 {
        if self.dark { 0xffffff1f } else { 0x0000000f }
    }

    /// Back, Forward and Reload (Stop while the page loads), for the
    /// toolbar or the sidebar's head row.
    pub(super) fn nav_buttons(&self, wash: u32, cx: &mut Context<Self>) -> [AnyElement; 3] {
        let tab = &self.tabs[self.active];
        let live = tab.page.is_some() && self.tool.is_none();
        let (can_back, can_forward) = tab.page.as_ref().map_or((false, false), |page| page.can_go());
        let back = toolbar_command("back", "Back", IconName::ChevronLeft, wash, Some(Box::new(Back)), can_back)
            .when(can_back, |b| b.on_click(cx.listener(|this, _, _, _| this.history(false))));
        let forward = toolbar_command(
            "forward",
            "Forward",
            IconName::ChevronRight,
            wash,
            Some(Box::new(Forward)),
            can_forward,
        )
        .when(can_forward, |b| b.on_click(cx.listener(|this, _, _, _| this.history(true))));
        let reload = if live && tab.loading {
            toolbar_button("stop", "Stop", IconName::X, wash).on_click(cx.listener(|this, _, _, cx| {
                if let Some(page) = &this.tabs[this.active].page {
                    page.stop();
                }
                cx.notify();
            }))
        } else {
            toolbar_command("reload", "Reload", IconName::RotateCw, wash, Some(Box::new(Reload)), true)
                .on_click(cx.listener(|this, _, w, cx| this.reload(w, cx)))
        };
        [back.into_any_element(), forward.into_any_element(), reload.into_any_element()]
    }

    /// Moves this Space's tabs between the sidebar and the top.
    pub(super) fn layout_toggle(&self, wash: u32, cx: &mut Context<Self>) -> Stateful<Div> {
        let top = self.current_space().layout == model::Layout::Top;
        let name = &self.current_space().name;
        let title = if top {
            format!("Put {name}’s tabs in the sidebar")
        } else {
            format!("Put {name}’s tabs on top")
        };
        let glyph = Icon::default().path(if top {
            crate::assets::TABS_IN_SIDEBAR
        } else {
            crate::assets::TABS_ON_TOP
        });
        toolbar_command("layout-toggle", &title, glyph, wash, Some(Box::new(ToggleLayout)), true)
            .on_click(cx.listener(|this, _, w, cx| this.toggle_layout(w, cx)))
    }

    /// The sidebar layout's first row: the traffic lights, then collapse,
    /// the layout toggle and navigation. Empty space drags the window.
    pub(super) fn sidebar_head(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let wash = self.chrome_wash();
        div()
            .id("sidebar-titlebar")
            .h(px(CONTROL_ZONE))
            .flex_shrink_0()
            .px_2()
            .flex()
            .items_center()
            .justify_end()
            .gap(px(2.))
            .on_mouse_down(MouseButton::Left, move_window)
            .child(
                toolbar_command(
                    "sidebar-toggle",
                    "Collapse Sidebar",
                    IconName::PanelLeftClose,
                    wash,
                    Some(Box::new(ToggleSidebar)),
                    true,
                )
                .on_click(cx.listener(|this, _, w, cx| this.toggle_sidebar(w, cx))),
            )
            .child(self.layout_toggle(wash, cx))
            .child(div().w(px(4.)))
            .children(self.nav_buttons(wash, cx))
    }

    /// The sidebar's address, with the find bar and extension buttons below
    /// it when there are any.
    pub(super) fn sidebar_address(&self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let glass = Glass { over_dark: self.dark, solid: None };
        let wash = self.chrome_wash();
        let (background, ink, _) = self.toolbar_look(palette(self.dark));
        let extensions = if self.tool.is_none() {
            self.extension_buttons(wash, ink, background, cx)
        } else {
            Vec::new()
        };
        div()
            .flex_shrink_0()
            .px_2()
            .pb(px(10.))
            .flex()
            .flex_col()
            .gap_1()
            .child(self.address(glass, true, window, cx))
            .children(self.find_bar(glass, wash, SIDEBAR - 16., window, cx))
            .when(!extensions.is_empty(), |block| {
                block.child(
                    div()
                        .flex()
                        .items_center()
                        .gap_0p5()
                        .px_1()
                        .children(extensions),
                )
            })
    }

    /// ⋯ in the sidebar's address: the toolbar's page actions, as a menu.
    pub(super) fn more_button(&self, cx: &mut Context<Self>) -> Stateful<Div> {
        toolbar_command(
            "page-actions",
            "Page actions",
            Icon::default().path(crate::assets::MORE),
            self.chrome_wash(),
            None,
            true,
        )
        .size(px(26.))
        .rounded(px(R_CONTROL - 4.))
        .on_click(cx.listener(|this, event: &ClickEvent, window, cx| {
            cx.stop_propagation();
            this.page_menu(event.position(), window, cx);
        }))
    }

    fn page_menu(&self, position: Point<Pixels>, window: &mut Window, cx: &mut App) {
        let tab = &self.tabs[self.active];
        let live = tab.page.is_some() && self.tool.is_none();
        let addressed = tab.saved.url != START;
        let item = |action: Box<dyn Action>| action;
        let mut menu = NativeMenu::new();
        if let Some(agent) = self.agent_item(tab) {
            let share = agent == menu_bar::Agent::Share;
            menu = menu
                .menu_with_disabled(agent.label(), share && !live, item(Box::new(ToggleAgent)))
                .separator();
        }
        menu = menu
            .menu_with_disabled("Copy Address", !addressed, item(Box::new(CopyUrl)))
            .menu_with_disabled("Find on Page…", !live, item(Box::new(Find)))
            .menu_with_disabled("Print…", !live, item(Box::new(Print)))
            .separator()
            .menu_with_disabled(
                format!("Actual Size ({}%)", (tab.zoom * 100.).round()),
                !live || zoom::is_actual_size(tab.zoom),
                item(Box::new(ActualSize)),
            )
            .menu_with_disabled("Zoom In", !live, item(Box::new(ZoomIn)))
            .menu_with_disabled("Zoom Out", !live, item(Box::new(ZoomOut)))
            .separator()
            .menu_with_disabled("Site Permissions…", !addressed, item(Box::new(SitePermissions)))
            .menu_with_disabled("Open in App Window", tab.private || !addressed, item(Box::new(PopOut)))
            .menu_with_disabled("Inspect Page", !live, item(Box::new(Inspect)));
        menu.show(position, window, cx);
    }

    /// The top layout's first row: the traffic lights, the Space, the tabs
    /// and New Tab, then the app's tools and the layout toggle.
    pub(super) fn tab_strip(&self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = palette(self.dark);
        let wash = self.chrome_wash();
        let lab = self.tool == Some(Tool::Lab);
        div()
            .id("tab-strip")
            .h(px(CONTROL_ZONE))
            .flex_shrink_0()
            .pl(px(LIGHTS))
            .pr_2()
            .flex()
            .items_center()
            .gap_1()
            .on_mouse_down(MouseButton::Left, move_window)
            .child(self.space_chip(p, cx))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .flex()
                    .items_center()
                    .gap_1()
                    // The tabs take no more than they can use, so New Tab
                    // follows the last one; past that they scroll beside it.
                    .child(
                        div()
                            .id("strip-tabs")
                            .flex_1()
                            .min_w_0()
                            .max_w(px(self.strip_width()))
                            .h_full()
                            .flex()
                            .items_center()
                            .gap_1()
                            .overflow_x_scroll()
                            .track_scroll(&self.tab_scroll[2])
                            .children(self.tab_list(super::tabs::List::Strip, p, window, cx)),
                    )
                    .child(
                        toolbar_command("new-tab", "New Tab", IconName::Plus, wash, Some(Box::new(NewTab)), true)
                            .on_click(cx.listener(|this, _, w, cx| this.new_tab(START.into(), false, w, cx))),
                    ),
            )
            .child(
                toolbar_command("request-lab", "Request Lab", IconName::Terminal, wash, Some(Box::new(RequestLab)), true)
                    .when(lab, |b| b.bg(rgba(wash)).opacity(1.))
                    .on_click(cx.listener(|this, _, w, cx| this.toggle_tool(Tool::Lab, w, cx))),
            )
            .child(
                toolbar_command("show-history", "History", IconName::Clock, wash, Some(Box::new(ShowHistory)), true)
                    .when(self.tool == Some(Tool::History), |b| b.bg(rgba(wash)).opacity(1.))
                    .on_click(cx.listener(|this, _, w, cx| this.toggle_tool(Tool::History, w, cx))),
            )
            .child(
                toolbar_command("show-settings", "Settings", IconName::Settings, wash, Some(Box::new(ShowSettings)), true)
                    .when(self.tool == Some(Tool::Settings), |b| b.bg(rgba(wash)).opacity(1.))
                    .on_click(cx.listener(|this, _, w, cx| this.toggle_tool(Tool::Settings, w, cx))),
            )
            .child(div().w(px(4.)))
            .child(self.layout_toggle(wash, cx))
    }

    /// The most the strip's tabs and folders can use.
    fn strip_width(&self) -> f32 {
        let tabs = (0..self.tabs.len()).filter(|&index| self.tab_shows(index)).count();
        let folders = self.folders().iter().map(|folder| {
            (64. + folder.name.chars().count() as f32 * 7.5).min(180.) + 4.
        });
        tabs as f32 * (STRIP_TAB_MAX + 4.) - 4. + folders.sum::<f32>()
    }

    /// The current Space as a chip; a click lists the others.
    fn space_chip(&self, p: Palette, cx: &mut Context<Self>) -> impl IntoElement {
        let space = self.current_space();
        let color = space_color(space, self.dark);
        let wash = if self.dark { 0xffffff14 } else { 0x0000000d };
        div()
            .id("space-chip")
            .role(Role::Button)
            .aria_label(format!("Space: {}", space.name))
            .h(px(28.))
            .pl(px(10.))
            .pr(px(8.))
            .flex_shrink_0()
            .flex()
            .items_center()
            .gap(px(7.))
            .rounded_full()
            .cursor_pointer()
            .bg(rgba(wash))
            .hover(move |s| s.bg(rgba(wash + 0x0a)))
            .text_size(px(12.5))
            .font_weight(FontWeight::MEDIUM)
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .tooltip(placed(|| Tooltip::new("Switch Space")))
            .child(if space.private {
                Icon::new(IconName::Lock).size_3().text_color(rgb(color)).into_any_element()
            } else {
                div().size(px(8.)).rounded_full().bg(rgb(color)).into_any_element()
            })
            .child(div().max_w(px(120.)).truncate().child(space.name.clone()))
            .child(Icon::new(IconName::ChevronDown).size_3().text_color(rgb(p.muted)))
            .on_click(cx.listener(|this, event: &ClickEvent, window, cx| {
                this.spaces_menu(event.position(), window, cx)
            }))
    }

    fn spaces_menu(&self, position: Point<Pixels>, window: &mut Window, cx: &mut App) {
        let mut menu = NativeMenu::new();
        for (index, space) in self.spaces.iter().enumerate() {
            let label = if index < 9 && !space.private {
                format!("{}    ⌃{}", space.name, index + 1)
            } else {
                space.name.clone()
            };
            menu = menu.menu_with_disabled(
                label,
                index == self.space,
                Box::new(spaces::SwitchSpace { index }) as Box<dyn Action>,
            );
        }
        let saved = self.spaces.iter().filter(|space| !space.private).count();
        menu.separator()
            .menu_with_disabled("New Space", saved >= model::MAX_SPACES, Box::new(NewSpace))
            .show(position, window, cx);
    }

    /// A tab in the strip: icon and title, lifted when selected, with ✕
    /// under the pointer. It drags sideways to reorder.
    pub(super) fn strip_tab(
        &self,
        index: usize,
        p: Palette,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let tab = &self.tabs[index];
        let selected = index == self.active && self.tool.is_none();
        let resting = tab.page.is_none() && tab.saved.url != START;
        let title = tab_title(tab);
        let id = tab.id;
        let group: SharedString = format!("strip-tab-{id}").into();
        let background = motion::transition(
            format!("strip-bg-{id}"),
            hsla(p.selected).opacity(if selected { 1. } else { 0. }),
            Transition::new(NORMAL),
            window,
            cx,
        );
        let cell = div()
            .id(("strip-tab", id))
            .group(group.clone())
            .role(Role::Tab)
            .aria_selected(selected)
            .aria_label(title.clone())
            .relative()
            .h(px(32.))
            .flex_1()
            .min_w(px(STRIP_TAB_MIN))
            .max_w(px(STRIP_TAB_MAX))
            .pl_2()
            .pr_1()
            .flex()
            .items_center()
            .gap_2()
            .overflow_hidden()
            .rounded(px(R_CONTROL))
            .cursor_pointer()
            .bg(background)
            .when(selected, |d| d.shadow(selection_shadow(self.dark)))
            .when(!selected, |d| d.hover(|s| s.bg(rgb(p.hover))))
            .tooltip({
                let title = title.clone();
                placed(move || Tooltip::new(title.clone()))
            })
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(self.tab_icon(tab, selected, p))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_size(px(13.))
                    .text_color(rgb(if selected {
                        p.ink
                    } else if resting {
                        p.muted
                    } else {
                        p.title
                    }))
                    .when(selected, |d| d.font_weight(FontWeight::MEDIUM))
                    .child(title.clone()),
            )
            .child(
                div()
                    .absolute()
                    .top(px(5.))
                    .right(px(5.))
                    .rounded(px(R_CONTROL - 4.))
                    .bg(rgb(if selected { p.selected } else { p.hover }))
                    .opacity(0.)
                    .group_hover(group, |s| s.opacity(1.))
                    .child(
                        row_control(("strip-close", id), format!("Close {title}"), self.dark, p)
                            .tooltip(placed(|| Tooltip::new("Close Tab")))
                            .child(Icon::new(IconName::X).size_3())
                            .on_click(cx.listener(move |this, _, w, cx| {
                                cx.stop_propagation();
                                this.close(index, w, cx);
                            })),
                    ),
            )
            .on_click(cx.listener(move |this, _, w, cx| this.activate(index, w, cx)))
            .on_aux_click(cx.listener(move |this, event: &ClickEvent, w, cx| {
                if event.is_middle_click() {
                    this.close(index, w, cx);
                }
            }));
        self.reorderable(cell, id, title, true, p, cx).on_mouse_down(
            MouseButton::Right,
            cx.listener(move |this, event: &MouseDownEvent, window, cx| {
                cx.stop_propagation();
                this.tab_menu(id, event.position, window, cx);
            }),
        )
    }

    /// Downloads in the top layout, which has no sidebar footer: a shelf
    /// under the toolbar while there are any.
    pub(super) fn download_shelf(&self, window: &mut Window, cx: &mut Context<Self>) -> Option<impl IntoElement> {
        if self.downloads.is_empty() || self.arrangement() != Arrangement::Top {
            return None;
        }
        let p = palette(self.dark);
        Some(
            div()
                .id("download-shelf")
                .flex_shrink_0()
                .px_2()
                .pb_1()
                .flex()
                .gap_1()
                .overflow_x_scroll()
                .children(
                    self.downloads
                        .iter()
                        .map(|download| div().w(px(SIDEBAR - 16.)).flex_shrink_0().child(self.download_row(download, p, window, cx))),
                ),
        )
    }
}
