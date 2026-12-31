extern crate gpui_kit as gpui;
mod agent;
mod apps;
mod assets;
mod connect;
mod downloads;
mod engine;
mod extensions;
mod favicon;
mod folders;
mod ground;
mod history;
mod history_view;
mod http_client;
mod layout;
mod lifecycle;
mod mcp;
mod menu_bar;
mod model;
mod permissions;
mod session;
mod settings;
mod spaces;
mod suggest;
mod ui;
mod updates;
mod windows;
mod zoom;

use gpui::component::{
    Theme, ThemeMode,
    input::{InputEvent, InputState, TextareaState},
};
use gpui::{prelude::*, *};
use model::{START, SavedTab, Session};
use std::{
    collections::{HashMap, HashSet},
    rc::Rc,
    sync::Arc,
    time::Duration,
};

actions!(
    browser,
    [
        NewTab,
        NewWindow,
        NewPrivateTab,
        OpenFile,
        CloseTab,
        CloseWindow,
        ReopenTab,
        FocusAddress,
        CopyUrl,
        Back,
        Forward,
        Reload,
        NextTab,
        PreviousTab,
        RequestLab,
        ShowHistory,
        ShowSettings,
        Inspect,
        SitePermissions,
        AddExtension,
        Suspend,
        ToggleAgent,
        Find,
        FindNext,
        FindPrevious,
        ZoomIn,
        ZoomOut,
        ActualSize,
        Print,
        NewSpace,
        NewFolder,
        RenameSpace,
        DeleteSpace,
        NextSpace,
        PreviousSpace,
        ClearHistory,
        PopOut,
        PopIn,
        ToggleSidebar,
        ToggleLayout,
        Quit
    ]
);

/// What the card shows in place of the page.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Tool {
    Lab,
    History,
    Settings,
}

struct Tab {
    id: u64,
    saved: SavedTab,
    private: bool,
    loading: bool,
    revision: u64,
    page: Option<Rc<engine::Page>>,
    error: Option<String>,
    grant: Option<(String, u64)>,
    /// When an agent on a trusted site navigated the tab: that navigation
    /// leaves without the unsaved-work prompt (trusted agents act freely).
    agent_navigated: Option<std::time::Instant>,
    /// Present while the tab plays (or was paused from the sidebar); drives
    /// the expanded sidebar cell.
    media: Option<TabMedia>,
    /// The page's own color (`0xRRGGBB`); tints the control zone above it.
    tint: Option<u32>,
    /// Latest pending color report; see `settle_tint`.
    tint_epoch: u64,
    /// The page's zoom level, 1.0 at actual size; see `zoom::Zooms`.
    zoom: f64,
    /// The tab (or app window) whose page opened this one, by a link or
    /// `window.open`. Back returns there, closing this one, once it has no
    /// page of its own to go back to.
    opener: Option<u64>,
    /// The tab it's nested under in the list: the one that opened it, until
    /// it's moved elsewhere; see `folders::parents`.
    parent: Option<u64>,
    /// When it was opened, for its entrance. `None` for tabs restored or
    /// brought back: those are simply there.
    born: Option<std::time::Instant>,
    /// Devices the user declined for the current document. Its later
    /// requests are denied quietly; the next document may ask again.
    declined: Vec<permissions::Kind>,
    /// When the current document committed, so a background-only color
    /// reported right after can wait for the painted one.
    committed: Option<std::time::Instant>,
    /// The new document is held out of sight until it first paints; then it
    /// fades in over its host, which takes its color. See `reveal`.
    fade_pending: bool,
    /// A color reported while the page was held, applied when it shows.
    pending_tint: Option<Option<u32>>,
}

impl Tab {
    fn new(id: u64, url: String, private: bool) -> Self {
        Self {
            id,
            saved: SavedTab {
                title: if url == START {
                    "New Tab".into()
                } else {
                    model::display_host(&url)
                },
                url,
                ..Default::default()
            },
            private,
            loading: false,
            revision: 0,
            media: None,
            tint: None,
            tint_epoch: 0,
            page: None,
            error: None,
            grant: None,
            agent_navigated: None,
            zoom: 1.,
            opener: None,
            parent: None,
            born: None,
            declined: Vec::new(),
            committed: None,
            fade_pending: false,
            pending_tint: None,
        }
    }

    /// Lets go of its page; the address stays.
    fn rest(&mut self) {
        self.page = None;
        self.media = None;
        self.grant = None;
        self.loading = false;
        // Its history goes with the page, so an empty one no longer says it
        // came straight from there.
        self.opener = None;
        self.revision = self.revision.wrapping_add(1);
    }
}

#[derive(Clone, Debug, Default)]
struct TabMedia {
    playing: bool,
    muted: bool,
    /// The page has a media session, so previous/next track are offered.
    skips: bool,
    /// Paused from the sidebar: keep the controls so it can be resumed.
    held: bool,
    /// False while collapsing, just before the media is dropped.
    shown: bool,
}

/// Commands from a tab's context menu. They carry the tab's ID because the
/// menu acts on the tab that was right-clicked, not the active one.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Deserialize)]
enum TabCommand {
    Reload,
    CopyAddress,
    Duplicate,
    Suspend,
    Resume,
    ToggleAgent,
    Close,
    CloseOthers,
    CloseBelow,
    /// Open the tab's page in its own window.
    PopOut,
    /// Reload the tab in another Space, named by its ID.
    MoveTo([u8; 16]),
    /// Into a folder, or out of the one it's in.
    Folder(Option<u32>),
    /// Into a new folder.
    NewFolder,
    /// Shows or puts away the tabs nested under it.
    Fold,
    /// Out of the tab it's nested under.
    Unnest,
    /// With the tabs nested under it.
    CloseFamily,
    /// Into a window of its own, or another one open (by `windows::Open::key`).
    ToNewWindow,
    ToWindow(u64),
}

#[derive(Clone, PartialEq, serde::Deserialize, Action)]
#[action(namespace = browser, no_json)]
struct TabMenu {
    id: u64,
    command: TabCommand,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum CopyTarget {
    Address,
    Curl,
}


struct Browser {
    /// What every browser window shares, and which of them this is; see
    /// `windows.rs`.
    shared: Rc<windows::Shared>,
    key: u64,
    /// The window that has every Space; any other shows one.
    main: bool,
    /// Its window is going away.
    closing: bool,
    /// Where the window is on screen, for the session.
    frame: Option<engine::ScreenFrame>,
    /// How the window was last laid out: the sidebar's width, the page's top,
    /// the card's inset and its top (`ui::sidebar_width` and the like are
    /// those of whichever window drew last).
    chrome: std::cell::Cell<[f32; 4]>,
    /// The sidebar shows icons only.
    compact: bool,
    /// The dragged tab, once it's clear of the list.
    torn: Option<windows::Torn>,
    /// The agents connected, as last looked; see `mcp::connected`.
    agents: Vec<String>,
    /// The setup last copied from Settings, for a moment.
    copied: Option<connect::App>,
    /// The window's title as AppKit last heard it.
    titled: String,
    // Native views must drop before the shared Linux WebContext.
    /// The tabs of the Space on screen; see `spaces.rs`.
    tabs: Vec<Tab>,
    /// The other Spaces' tabs, by Space ID. Their pages keep running.
    parked: HashMap<[u8; 16], spaces::Parked>,
    context: wry::WebContext,
    /// Every Space in switcher order, and which one is on screen.
    spaces: Vec<spaces::Space>,
    space: usize,
    /// The Space to return to when the Private Space closes.
    before_private: Option<[u8; 16]>,
    /// Bumped on every switch, so the tab list fades in afresh.
    space_epoch: u64,
    /// Bumped when a Space switch changes the layout, which jumps rather
    /// than moves (the toggle moves it; see `layout.rs`).
    layout_epoch: u64,
    /// A layout toggle in progress.
    moving: Option<layout::Move>,
    /// Counts moves, so one turned round midway isn't ended by the first.
    move_epoch: u64,
    /// Which side the incoming Space's tabs slide in from: -1, 0 or 1.
    space_slide: f32,
    /// The Spaces row, so a switch can bring the current Space into view.
    space_scroll: ScrollHandle,
    /// The tab lists (rows, icons, strip), so the active tab stays in view.
    tab_scroll: [ScrollHandle; 3],
    /// The tab they last scrolled to, where the tabs were, and whether that
    /// list had been drawn.
    shown_tab: Option<(u64, layout::Arrangement, bool)>,
    /// A sideways swipe over the tabs in progress: how far it has gone, or
    /// `None` once it switched (one Space per swipe) or between swipes.
    swipe: Option<f32>,
    /// The current Space's name while it is being edited in the switcher.
    space_name: Entity<InputState>,
    renaming: bool,
    /// A folder's name while it's being edited, and which one; see `folders.rs`.
    folder_name: Entity<InputState>,
    renaming_folder: Option<u32>,
    /// The front tab, and the one you were on when you opened it: closing it
    /// right away goes back there. Forgotten once you go to another tab.
    came_from: Option<(u64, u64)>,
    /// The current Space's data store; also keys its site permissions.
    profile: [u8; 16],
    active: usize,
    ids: engine::Ids,
    closed: Vec<folders::Closed>,
    address: Entity<InputState>,
    /// Find in page. The bar belongs to one tab (`finding`) and closes when
    /// another tab takes over.
    find: Entity<InputState>,
    finding: Option<u64>,
    /// The active page's matches for the current query, once WebKit reports.
    find_matches: Option<engine::Matches>,
    /// History in the card: its search field and the rows it shows.
    history_search: Entity<InputState>,
    history_query: String,
    history_items: Rc<Vec<history_view::Item>>,
    history_scroll: UniformListScrollHandle,
    /// The address field's suggestions list; see `suggest.rs`.
    suggest: suggest::Suggestions,
    /// The search engine's suggestions; see `suggest.rs`.
    remote: suggest::Remote,
    /// Where the address pill was last laid out, for the list beneath it.
    address_bounds: Rc<std::cell::Cell<Bounds<Pixels>>>,
    /// The page's size when its picture was taken: the picture keeps it
    /// while the card changes size around it.
    picture_size: Option<Size<Pixels>>,
    focus: FocusHandle,
    events: async_channel::Sender<engine::Event>,
    dirty: bool,
    notice: Option<String>,
    copy_feedback: Option<CopyTarget>,
    copy_epoch: u64,
    /// The tab being dragged to a new place in the list, while it is.
    dragging: Option<u64>,
    /// Pages in their own windows; see `apps.rs`.
    apps: Vec<apps::AppPage>,
    /// The field was filled and selected ahead of its focus event.
    address_primed: bool,
    /// Where a press on the resting address began, until it clicks or drags.
    address_press: Option<Point<Pixels>>,
    /// While ⌘↩ in the address field is handled: open in a new tab instead
    /// of here, behind this one (`true`) or in front.
    open_elsewhere: Option<bool>,
    discard_pending: bool,
    /// A tool shown in the card instead of the page.
    tool: Option<Tool>,
    request_method: String,
    request_url: Entity<InputState>,
    request_headers: Entity<TextareaState>,
    request_body: Entity<TextareaState>,
    response: Entity<TextareaState>,
    response_summary: String,
    requesting: bool,
    grant_epoch: u64,
    /// Follows the system appearance; see `ui::palette`.
    dark: bool,
    /// Site icons by host key, with whether the copy is fresh enough to keep.
    icons: HashMap<String, (Arc<Image>, bool)>,
    /// Hosts with a fetch in flight or no usable icon this session.
    icon_requests: HashSet<String>,
    /// Hosts History found no cached icon for this session.
    icon_misses: HashSet<String>,
    /// Newest first; memory only. See `downloads.rs`.
    downloads: Vec<downloads::Download>,
    /// A progress refresh loop is running.
    downloads_polling: bool,
    /// Tabs a page opened, and the tab that opened each, so a popup that only
    /// started a download can close and hand the download back.
    popups: HashMap<u64, u64>,
    /// The current Space's toolbar buttons for the tab in front.
    extension_actions: Vec<extensions::ActionButton>,
    extension_anchors: extensions::Anchors,
    _subscriptions: Vec<Subscription>,
}

impl Browser {
    fn new(
        shared: Rc<windows::Shared>,
        start: windows::Start,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let address =
            cx.new(|cx| InputState::new(window, cx).placeholder("Search or enter address"));
        let find = cx.new(|cx| InputState::new(window, cx).placeholder("Find on page"));
        let space_name = cx.new(|cx| InputState::new(window, cx).placeholder("Space name"));
        let space_name_events =
            cx.subscribe_in(&space_name, window, |this, _, event, window, cx| {
                if matches!(event, InputEvent::PressEnter { .. } | InputEvent::Blur) {
                    this.finish_rename(true, window, cx);
                }
            });
        let folder_name = cx.new(|cx| InputState::new(window, cx).placeholder("Folder name"));
        let folder_name_events =
            cx.subscribe_in(&folder_name, window, |this, _, event, window, cx| {
                if matches!(event, InputEvent::PressEnter { .. } | InputEvent::Blur) {
                    this.finish_folder_rename(true, window, cx);
                }
            });
        let history_search = cx.new(|cx| InputState::new(window, cx).placeholder("Search history"));
        let history_events =
            cx.subscribe_in(&history_search, window, |this, input, event, _, cx| {
                if matches!(event, InputEvent::Change) {
                    this.history_query = input.read(cx).value().to_string();
                    this.refresh_history();
                    this.history_scroll
                        .scroll_to_item(0, gpui::ScrollStrategy::Top);
                    cx.notify();
                }
            });
        let request_url = cx
            .new(|cx| InputState::new(window, cx).placeholder("https://api.example.com/v1/items"));
        let request_headers = cx.new(|cx| {
            TextareaState::new(window, cx)
                .placeholder("Accept: application/json\nAuthorization: Bearer …")
                .rows(4)
        });
        let request_body = cx.new(|cx| {
            TextareaState::new(window, cx)
                .placeholder("Request body")
                .rows(6)
        });
        let response = cx.new(|cx| {
            TextareaState::new(window, cx)
                .placeholder("Your response will appear here.")
                .rows(18)
        });
        let address_events = cx.subscribe_in(&address, window, |this, input, event, window, cx| {
            // The resting field shows the host; focus swaps in the full URL,
            // selected so typing replaces it. Setting the value clears any
            // selection, so this selects after the swap.
            if matches!(event, InputEvent::Focus) {
                // `focus_address` already did this; keys typed since must stay.
                if !std::mem::take(&mut this.address_primed) {
                    this.sync_address(window, cx);
                    input.update(cx, |input, cx| input.select_all(window, cx));
                }
                this.suggest.typed.clear();
                this.suggest.completion.clear();
            }
            if matches!(event, InputEvent::Blur) {
                this.close_suggestions();
            }
            if matches!(event, InputEvent::Focus | InputEvent::Blur) {
                cx.notify();
            }
            if matches!(event, InputEvent::Change) {
                this.address_changed(window, cx);
            }
            if let InputEvent::PressEnter { secondary, shift } = *event {
                // ⌘↩ opens what Enter would in a new tab behind this one and
                // ⇧⌘↩ in front, as ⌘-click and ⇧⌘-click do with a link.
                this.open_elsewhere = secondary.then_some(!shift);
                if this.suggest.open {
                    this.choose_suggestion(this.suggest.selected, window, cx);
                } else {
                    let value = input.read(cx).value().to_string();
                    this.enter_address(&value, window, cx);
                }
                this.open_elsewhere = None;
            }
        });
        let find_events = cx.subscribe_in(&find, window, |this, input, event, window, cx| {
            match event {
                InputEvent::Change => {
                    let query = input.read(cx).value().to_string();
                    this.run_find(&query, engine::FindStep::Typed);
                }
                InputEvent::PressEnter { shift, .. } => this.find_step(!shift, window, cx),
                InputEvent::Focus | InputEvent::Blur => {}
            }
            cx.notify();
        });
        let profile = start.spaces[start.current].id;
        let active = start.active;
        let key = Self::enlist(&shared, (!start.main).then_some(profile), window, cx);
        // Pages of tabs from another window come along, live.
        for page in start.tabs.iter().filter_map(|tab| tab.page.as_ref()) {
            page.adopt(window, true);
        }
        let mut this = Self {
            key,
            main: start.main,
            closing: false,
            frame: engine::screen_frame(window),
            chrome: Default::default(),
            compact: start.compact,
            torn: None,
            agents: mcp::connected(),
            copied: None,
            titled: String::new(),
            ids: shared.ids.clone(),
            events: shared.events.clone(),
            shared,
            tabs: start.tabs,
            parked: start.parked,
            context: wry::WebContext::new(Some(session::data_dir().join("webkit"))),
            spaces: start.spaces,
            space: start.current,
            before_private: None,
            space_epoch: 0,
            layout_epoch: 0,
            moving: None,
            move_epoch: 0,
            space_slide: 0.,
            space_scroll: ScrollHandle::new(),
            tab_scroll: Default::default(),
            shown_tab: None,
            swipe: None,
            space_name,
            renaming: false,
            folder_name,
            renaming_folder: None,
            came_from: None,
            profile,
            active,
            closed: Vec::new(),
            address,
            find,
            finding: None,
            find_matches: None,
            history_search,
            history_query: String::new(),
            history_items: Default::default(),
            history_scroll: UniformListScrollHandle::new(),
            suggest: Default::default(),
            remote: Default::default(),
            address_bounds: Default::default(),
            picture_size: None,
            focus: cx.focus_handle(),
            dirty: false,
            notice: start.notice,
            copy_feedback: None,
            copy_epoch: 0,
            apps: Vec::new(),
            dragging: None,
            address_primed: false,
            address_press: None,
            open_elsewhere: None,
            discard_pending: false,
            tool: None,
            request_method: "GET".into(),
            request_url,
            request_headers,
            request_body,
            response,
            response_summary: "No response yet".into(),
            requesting: false,
            grant_epoch: 0,
            dark: false,
            icons: HashMap::new(),
            icon_requests: HashSet::new(),
            icon_misses: HashSet::new(),
            downloads: Vec::new(),
            downloads_polling: false,
            popups: HashMap::new(),
            extension_actions: Vec::new(),
            extension_anchors: Default::default(),
            _subscriptions: vec![
                address_events,
                find_events,
                space_name_events,
                folder_name_events,
                history_events,
                cx.observe_window_appearance(window, |this, window, cx| {
                    this.follow_appearance(window, cx)
                }),
                cx.observe_window_activation(window, |this, window, cx| {
                    this.activation_changed(window, cx)
                }),
                cx.observe_window_bounds(window, |this, window, _| {
                    this.frame = engine::screen_frame(window);
                    this.dirty = true;
                }),
            ],
        };
        let weak = cx.weak_entity();
        window.on_window_should_close(cx, move |window, cx| {
            let _ = weak.update(cx, |this, cx| this.close_window(window, cx));
            false
        });
        if this.main {
            this.sync_notification_sites();
            // Before the first page, so it joins a controller with its Space's
            // extensions already loading.
            this.start_extensions(cx);
        }
        let top = ui::card_rest(this.arrangement());
        this.chrome.set([0., 0., 0., top]);
        #[cfg(target_os = "macos")]
        engine::install_backdrop(window);
        #[cfg(target_os = "macos")]
        {
            engine::round_window(window);
            // The toolbar moved them; put them back in the titlebar row.
            window.set_traffic_light_position(ui::lights_at(top));
        }
        this.follow_appearance(window, cx);
        // App windows open once the browser window exists.
        if !start.apps.is_empty() {
            cx.defer_in(window, move |this, window, cx| {
                this.reopen_apps(start.apps, window, cx)
            });
        }
        // For screenshots of debug builds only: open a tool at launch.
        #[cfg(debug_assertions)]
        cx.defer_in(window, |this, window, cx| {
            if !this.main {
                return;
            }
            match std::env::var("GRADIENT_TEST_TOOL").as_deref() {
                Ok("history") => this.show_tool(Tool::History, window, cx),
                Ok("settings") => this.show_tool(Tool::Settings, window, cx),
                _ => {}
            }
            // Types into the address field as a person would, once its
            // focus has settled.
            if let Ok(text) = std::env::var("GRADIENT_TEST_TYPE") {
                this.focus_address(window, cx);
                cx.spawn_in(window, async move |this, cx| {
                    cx.background_executor()
                        .timer(Duration::from_millis(500))
                        .await;
                    let _ = this.update_in(cx, |this, window, cx| {
                        use gpui::EntityInputHandler;
                        this.address.update(cx, |input, cx| {
                            input.replace_text_in_range(None, &text, window, cx)
                        });
                    });
                })
                .detach();
            }
            // "out" pops the front tab into an app window after it loads;
            // "return" also brings it back three seconds later.
            if let Ok(step) = std::env::var("GRADIENT_TEST_APP") {
                cx.spawn_in(window, async move |this, cx| {
                    let pause = Duration::from_secs(3);
                    cx.background_executor().timer(pause).await;
                    let _ = this
                        .update_in(cx, |this, window, cx| this.pop_out(this.active, window, cx));
                    if step == "return" {
                        cx.background_executor().timer(pause).await;
                        let _ = this.update_in(cx, |this, window, cx| {
                            if let Some(id) = this.apps.first().map(|app| app.tab.id) {
                                this.return_app(id, window, cx);
                            }
                        });
                    }
                })
                .detach();
            }
            // Rests the pointer at "x,y" (window points), as for a tooltip.
            if let Ok(at) = std::env::var("GRADIENT_TEST_HOVER")
                && let Some((x, y)) = at.split_once(',')
                && let (Ok(x), Ok(y)) = (x.parse::<f32>(), y.parse::<f32>())
            {
                cx.spawn_in(window, async move |_, cx| {
                    for step in 0..4 {
                        cx.background_executor()
                            .timer(Duration::from_millis(300))
                            .await;
                        let _ = cx.update(|window, cx| {
                            window.dispatch_event(
                                PlatformInput::MouseMove(MouseMoveEvent {
                                    position: point(px(x - 3. + step as f32), px(y)),
                                    pressed_button: None,
                                    modifiers: Modifiers::default(),
                                }),
                                cx,
                            )
                        });
                    }
                })
                .detach();
            }
        });
        // Restored tabs show cached icons before (or without) loading.
        for tab in this.tabs.iter().filter(|tab| !tab.private) {
            if let Some(key) = favicon::host_key(&tab.saved.url)
                && !this.icons.contains_key(&key)
                && let Some((bytes, fresh)) = this.shared.icon_cache.read(&key)
                && let Some(format) = favicon::sniff(&bytes)
            {
                this.icons
                    .insert(key, (Arc::new(Image::from_bytes(format, bytes)), fresh));
            }
        }
        this.activate(active, window, cx);
        cx.spawn_in(window, async move |this, cx| {
            loop {
                cx.background_executor().timer(Duration::from_secs(1)).await;
                if this
                    .update_in(cx, |this, window, cx| {
                        if let Some(page) = &this.tabs[this.active].page
                            && !page.navigation_pending()
                            && let Ok(url) = page.url()
                            && model::allowed_address(&url)
                            && url != "about:blank"
                            && url != this.tabs[this.active].saved.url
                        {
                            this.tabs[this.active].saved.url = url;
                            // An app that changed its address in place.
                            this.record_visit(this.tabs[this.active].id);
                            this.revoke_changed_origins();
                            this.dirty = true;
                            if !this.address.read(cx).focus_handle(cx).is_focused(window) {
                                this.sync_address(window, cx);
                            }
                        }
                        for tab in &mut this.tabs {
                            if tab.loading && tab.page.as_ref().is_some_and(|page|page.initial_load_failed()) {
                                tab.page = None;
                                tab.loading = false;
                                tab.grant = None;
                                tab.error = Some(if model::is_file_url(&tab.saved.url) {
                                    "This file couldn’t be opened. Check that it still exists and that you can read it, then try again.".into()
                                } else {
                                    "The page could not be reached. Check the address and your connection. For a localhost page, make sure its development server is running, then try again.".into()
                                });
                                cx.notify();
                            }
                        }
                        this.look_for_agents(cx);
                        // The drag ended without the button coming up here.
                        if this.torn.is_some() && !cx.has_active_drag() {
                            this.torn = None;
                            cx.notify();
                        }
                        if this.dirty {
                            this.save();
                        }
                        if let Err(error) = this.shared.history.borrow_mut().flush() {
                            log::error!("History not saved: {error}");
                        }
                    })
                    .is_err()
                {
                    break;
                }
            }
        })
        .detach();
        this
    }

    fn follow_appearance(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // GRADIENT_APPEARANCE=light|dark pins the window's appearance for
        // visual checks without touching the system setting.
        let pinned = match std::env::var("GRADIENT_APPEARANCE").as_deref() {
            Ok("light") => Some(false),
            Ok("dark") => Some(true),
            _ => None,
        };
        #[cfg(target_os = "macos")]
        if pinned.is_some() {
            engine::pin_appearance(window, pinned);
        }
        self.dark = pinned.unwrap_or_else(|| {
            matches!(
                window.appearance(),
                WindowAppearance::Dark | WindowAppearance::VibrantDark
            )
        });
        let mode = if self.dark {
            ThemeMode::Dark
        } else {
            ThemeMode::Light
        };
        Theme::change(mode, Some(window), cx);
        // Switches keep a white thumb on the accent, as macOS draws them;
        // the dark theme's thumb is its near-black background.
        Theme::global_mut(cx).tokens.switch_thumb = gpui::white().into();
        // Pages re-report their colors themselves (theme observer); only the
        // fallback panel color depends on the shell's theme.
        for tab in self.all_tabs() {
            if let Some(page) = &tab.page {
                page.set_backdrop(ui::page_color(tab.tint, self.dark));
            }
        }
        cx.notify();
    }

    fn sync_address(&self, window: &mut Window, cx: &mut Context<Self>) {
        let url = &self.tabs[self.active].saved.url;
        let value = if url == START { "" } else { url };
        self.address.update(cx, |input, cx| {
            input.set_value(value.to_string(), window, cx)
        });
    }

    fn ensure_page(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        let tab = &mut self.tabs[index];
        if tab.saved.url == START || tab.page.is_some() || self.closing {
            return;
        }
        // A restored file may have moved since; rest with Try again.
        if model::is_file_url(&tab.saved.url)
            && let Some(problem) = model::file_problem(&tab.saved.url)
        {
            tab.error = Some(problem);
            tab.loading = false;
            return;
        }
        match engine::Page::create(
            engine::PageOptions {
                id: tab.id,
                url: &tab.saved.url,
                private: tab.private,
                profile: self.profile,
                ids: &self.ids,
            },
            &mut self.context,
            self.events.clone(),
            window,
            cx,
        ) {
            Ok(page) => {
                page.set_backdrop(ui::page_color(tab.tint, self.dark));
                // Before the first paint, so a zoomed site never flashes at 100%.
                tab.zoom = zoom::site(&tab.saved.url)
                    .map_or(1., |site| self.shared.zooms.borrow().get(&site, tab.private));
                if !zoom::is_actual_size(tab.zoom) {
                    page.set_zoom(tab.zoom);
                }
                tab.revision = tab.revision.wrapping_add(1);
                tab.page = Some(page);
                tab.loading = true;
                tab.error = None;
            }
            Err(error) => {
                tab.error = Some(format!("Could not open this page: {error}"));
                tab.loading = false;
            }
        }
    }

    fn activate(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        if self.finding.is_some_and(|id| id != self.tabs[index].id) {
            self.end_find();
        }
        for (tab_index, tab) in self.tabs.iter().enumerate() {
            if tab_index != index
                && let Some(page) = &tab.page
            {
                page.hide();
            }
        }
        if self.came_from.is_some_and(|(tab, _)| tab != self.tabs[index].id) {
            self.came_from = None;
        }
        self.active = index;
        self.tool = None;
        self.reset_suggestions();
        self.ensure_page(index, window, cx);
        self.sync_address(window, cx);
        window.focus(&self.focus, cx);
        self.dirty = true;
        cx.notify();
    }

    /// Keeps the active tab in view: when another comes to the front, or the
    /// same one shows in another list, the lists scroll just enough.
    fn follow_active_tab(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let arrangement = self.arrangement();
        let list = &self.tab_scroll[match arrangement {
            layout::Arrangement::Sidebar => 0,
            layout::Arrangement::Classic => 1,
            layout::Arrangement::Top => 2,
        }];
        // A list ignores the request in the first frame it's drawn in (the
        // strip comes in partway through a move), so ask again after it.
        let drawn = list.bounds().size.width > px(0.);
        let shown = Some((self.tabs[self.active].id, arrangement, drawn));
        if self.shown_tab == shown {
            return;
        }
        self.shown_tab = shown;
        self.show_active_tab();
        cx.on_next_frame(window, |_, _, cx| cx.notify());
    }

    fn show_active_tab(&self) {
        let [rows, icons, strip] = &self.tab_scroll;
        rows.scroll_to_item(self.active_item(false));
        icons.scroll_to_item(self.active_item(false));
        strip.scroll_to_item(self.active_item(true));
    }

    fn new_tab(&mut self, url: String, private: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.new_tab_at(folders::Place::Fresh, None, url, private, window, cx);
    }

    fn new_tab_at(
        &mut self,
        place: folders::Place,
        opener: Option<u64>,
        url: String,
        private: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // Private tabs live in the Private Space; everything opened there is
        // private too.
        let mut place = place;
        if private && !self.current_space().private {
            self.enter_private(window, cx);
            place = folders::Place::Fresh;
        }
        // A Space's lone blank tab (a new Space, a fresh Private Space, the
        // last tab closed) gives way to the next tab instead of trailing it.
        let placeholder = (self.tabs.len() == 1
            && self.tabs[0].saved.url == START
            && self.tabs[0].page.is_none())
        .then(|| self.tabs[0].id);
        let private = private || self.current_space().private;
        if self.full() {
            self.notice = Some("Tab limit reached.".into());
            return;
        }
        let id = engine::next_id(&self.ids);
        let previous = self.tabs.get(self.active).map(|tab| tab.id);
        let spot = self.place(place);
        let mut tab = Tab::new(id, url, private);
        tab.opener = opener;
        tab.born = Some(std::time::Instant::now());
        self.insert_tab(tab, spot);
        if let Some(blank) = placeholder
            && blank != id
            && let Some(index) = self.tabs.iter().position(|tab| tab.id == blank)
            && self.tabs[index].saved.url == START
        {
            self.tabs.remove(index);
        }
        self.arrange_tabs();
        let position = self.tabs.iter().position(|tab| tab.id == id).unwrap_or(0);
        self.activate(position, window, cx);
        self.came_from = previous.map(|previous| (id, previous));
        if self.tabs[self.active].saved.url == START {
            self.focus_address(window, cx);
        }
    }

    /// A tab opened behind the current one (a ⌘- or middle-clicked link, a
    /// middle-clicked History row): nested under its opener, or on top. It loads
    /// right away, in the current Space, which already holds `private`.
    fn new_background_tab(
        &mut self,
        opener: Option<u64>,
        url: String,
        private: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.full() {
            self.notice = Some("Tab limit reached.".into());
            return;
        }
        let id = engine::next_id(&self.ids);
        let spot = self.place(opener.map_or(folders::Place::Fresh, folders::Place::Under));
        let position = spot.index;
        let mut tab = Tab::new(id, url, private);
        tab.opener = opener;
        tab.born = Some(std::time::Instant::now());
        self.insert_tab(tab, spot);
        if position <= self.active {
            self.active += 1;
        }
        self.ensure_page(position, window, cx);
        self.dirty = true;
        cx.notify();
    }

    /// Enter in the address field: an address, a search or an app link.
    fn enter_address(&mut self, value: &str, window: &mut Window, cx: &mut Context<Self>) {
        let search = self.shared.settings.borrow().search;
        match model::entry(value, search) {
            Ok(model::Entry::Web(url)) => self.navigate(url, window, cx),
            Ok(model::Entry::App(url)) => self.typed_app_link(url, window, cx),
            Err(error) => {
                self.notice = Some(error.to_string());
                cx.notify();
            }
        }
    }

    /// Settings ▸ Search engine.
    fn set_search_engine(&mut self, engine: model::SearchEngine, cx: &mut Context<Self>) {
        self.shared.settings.borrow_mut().search = engine;
        if let Err(error) = self.shared.settings.borrow().save(self.shared.store.dir()) {
            self.notice = Some(format!("Search engine not saved: {error}"));
        }
        self.refresh_others(cx);
        cx.notify();
    }

    /// An app link typed into the address field (`mailto:…`). Private tabs may
    /// hand off too: like a link click, it's the user's own request. Typing
    /// it is the consent, so it opens without asking; only links a page
    /// starts ask first.
    fn typed_app_link(&mut self, url: url::Url, window: &mut Window, cx: &mut Context<Self>) {
        let scheme = url.scheme().to_string();
        match engine::app_handler(url.as_str()) {
            engine::AppHandler::App(app) => {
                self.release_address(window, cx);
                if !engine::open_app_link(url.as_str()) {
                    self.notice = Some(format!("{app} didn’t open the link."));
                }
            }
            engine::AppHandler::None => {
                self.notice = Some(format!("No app on this Mac opens “{scheme}:” links."));
            }
            engine::AppHandler::Unsupported => {
                self.notice = Some("This prototype supports HTTP and HTTPS links only.".into());
            }
        }
        cx.notify();
    }

    /// Asks before handing a link to another app; Cancel is the default.
    /// `reply` reports the answer to the page's per-tab abuse guard.
    fn prompt_app_link(
        &mut self,
        url: String,
        app: &str,
        detail: &str,
        reply: Option<async_channel::Sender<bool>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.discard_pending = true;
        let answer = window.prompt(
            PromptLevel::Info,
            &format!("Open “{app}”?"),
            Some(detail),
            &["Cancel", "Open"],
            cx,
        );
        cx.spawn_in(window, async move |this, cx| {
            let confirmed = answer.await == Ok(1);
            let _ = this.update_in(cx, |this, window, cx| {
                this.discard_pending = false;
                // A typed link leaves the field; a page's request must not
                // discard an address the user is editing.
                if reply.is_none() {
                    this.release_address(window, cx);
                }
                match reply {
                    // The page's guard opens it, so a closed tab's request
                    // still opens once the user agreed.
                    Some(reply) => {
                        let _ = reply.try_send(confirmed);
                    }
                    None if confirmed && !engine::open_app_link(&url) => {
                        this.notice = Some("The app didn’t open the link.".into());
                    }
                    None => {}
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// A page WebKit opened (a `window.open` popup, a `target=_blank` link).
    /// It's nested under its opener, which comes back to the front when it
    /// closes, and keeps the opener's private store.
    fn opened(
        &mut self,
        opener: u64,
        id: u64,
        url: String,
        background: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // Dropping the page closes WebKit's new window again.
        let Some(page) = engine::take_opened(id) else {
            return;
        };
        // A page in an app window opens its pages in the browser window,
        // in the app's Space, on top.
        if self.app(opener).is_some() {
            self.show_app_space(opener, window, cx);
        }
        let index = self.tabs.iter().position(|tab| tab.id == opener);
        if index.is_none() && self.app(opener).is_none() {
            return;
        }
        if self.full() {
            self.notice = Some("Tab limit reached.".into());
            return;
        }
        let private = index.is_some_and(|index| self.tabs[index].private);
        // Its view starts beside its opener's, which may be an app window.
        page.adopt(window, true);
        let spot = self.place(folders::Place::Under(opener));
        let position = spot.index;
        page.set_backdrop(ui::page_color(None, self.dark));
        let mut tab = Tab::new(id, url, private);
        tab.page = Some(page);
        tab.loading = true;
        tab.revision = 1;
        tab.opener = Some(opener);
        tab.born = Some(std::time::Instant::now());
        self.insert_tab(tab, spot);
        // Lets a page opened only to start a download hand it back.
        self.popups.insert(id, opener);
        if background {
            if position <= self.active {
                self.active += 1;
            }
            self.dirty = true;
        } else {
            let previous = self.tabs[self.active + usize::from(position <= self.active)].id;
            self.activate(position, window, cx);
            self.came_from = Some((id, previous));
        }
    }

    /// A page closed itself. WebKit allows that only in a window a script
    /// opened or one with no history, so there is no draft check: the page
    /// decided. A popup's opener comes back to the front.
    fn page_closed(&mut self, id: u64, window: &mut Window, cx: &mut Context<Self>) {
        if self.app(id).is_some() {
            self.close_app_unchecked(id, cx);
            return;
        }
        let Some(index) = self.tabs.iter().position(|tab| tab.id == id) else {
            return;
        };
        let active = index == self.active;
        folders::bequeath(&mut self.tabs, &[id]);
        let tab = self.tabs.remove(index);
        // A sign-in popup an app window opened hands the front back to it.
        if let Some(opener) = tab.opener.filter(|opener| self.app(*opener).is_some()) {
            self.show_app(opener, cx);
        } else if let Some(opener) = tab.opener.filter(|_| active) {
            self.show_elsewhere(opener, cx);
        }
        if self.tabs.is_empty() {
            self.emptied(window, cx);
        } else if active {
            let opener = tab
                .opener
                .and_then(|opener| self.tabs.iter().position(|tab| tab.id == opener));
            let next = opener.unwrap_or(index.min(self.tabs.len() - 1));
            self.activate(next, window, cx);
        } else if index < self.active {
            self.active -= 1;
        }
        drop(tab);
        self.save();
    }

    /// A site asks for a device. A remembered "Allow" answers at once.
    /// Otherwise only the frontmost tab asks, never over another dialog, with
    /// "Don't Allow" as the default. A declined device stays quiet until the
    /// tab's next document. Private tabs neither use nor keep grants.
    fn permission(
        &mut self,
        id: u64,
        site: String,
        kinds: Vec<permissions::Kind>,
        reply: async_channel::Sender<bool>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // The front tab asks, and so does a page in its own window.
        let index = self.tabs.iter().position(|tab| tab.id == id);
        let front = index == Some(self.active) && self.tool.is_none();
        let (tab, profile) = match (index, self.app(id)) {
            (Some(index), _) => (&self.tabs[index], self.profile),
            (None, Some(app)) => (&app.tab, app.space),
            (None, None) => return,
        };
        if !tab.private && self.shared.permissions.borrow().allowed(&profile, &site, &kinds) {
            let _ = reply.try_send(true);
            return;
        }
        if self.discard_pending
            || !(front || index.is_none())
            || kinds.iter().any(|kind| tab.declined.contains(kind))
        {
            return;
        }
        let remember = !tab.private && kinds.iter().all(|kind| kind.rememberable());
        let detail = if tab.private {
            Some("Private tabs don’t remember this choice.")
        } else if remember {
            Some("“Allow” remembers this for the site. Reset it in Settings.")
        } else {
            None
        };
        let mut buttons = vec![PromptButton::cancel("Don’t Allow")];
        if remember && kinds.iter().all(|kind| kind.offers_once()) {
            buttons.push(PromptButton::new("Allow Once"));
        }
        let always = buttons.len();
        buttons.push(PromptButton::new("Allow"));
        self.discard_pending = true;
        let answer = self.prompt_in(
            Some(id),
            PromptLevel::Info,
            &permissions::question(&site, &kinds),
            detail,
            &buttons,
            window,
            cx,
        );
        cx.spawn_in(window, async move |this, cx| {
            let answer = answer.await;
            let _ = this.update_in(cx, |this, _, cx| {
                this.discard_pending = false;
                let allow = answer.is_some_and(|answer| answer > 0);
                if !allow && let Some(tab) = this.tab_mut(id) {
                    tab.declined.extend(kinds.iter().copied());
                }
                if remember && answer == Some(always) {
                    if let Err(error) = this.shared.permissions.borrow_mut().allow(&profile, &site, &kinds) {
                        this.notice = Some(error.to_string());
                    }
                    if kinds.contains(&permissions::Kind::Notifications) {
                        engine::set_notification_site(profile, &site, true);
                    }
                }
                let _ = reply.try_send(allow);
                cx.notify();
            });
        })
        .detach();
    }

    /// Tab ▸ Site Permissions: shows what the current site may use and
    /// forgets it on request, stopping any capture it has running.
    fn site_permissions(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let tab = &self.tabs[self.active];
        let Some(site) = mcp::origin(&tab.saved.url) else {
            self.notice = Some("Only websites can have site permissions.".into());
            cx.notify();
            return;
        };
        let host = model::display_host(&site);
        if tab.private {
            self.notice = Some("Private tabs don’t keep site permissions.".into());
            cx.notify();
            return;
        }
        if self.shared.permissions.borrow().site(&self.profile, &site).is_empty() {
            self.notice = Some(format!("{host} has no saved permissions."));
            cx.notify();
            return;
        }
        self.reset_site_permissions(site, window, cx);
    }

    /// Forgets what a site in the current Space may use, after asking, and
    /// stops any capture it has running. Agent trust goes with the rest.
    fn reset_site_permissions(
        &mut self,
        site: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let host = model::display_host(&site);
        let granted = self.shared.permissions.borrow().site(&self.profile, &site);
        if granted.is_empty() || self.discard_pending {
            return;
        }
        self.discard_pending = true;
        let answer = window.prompt(
            PromptLevel::Info,
            &format!("Reset permissions for “{host}”?"),
            Some(&format!(
                "Allowed: {}. The site will ask again next time.",
                permissions::summary(&granted)
            )),
            &["Cancel", "Reset"],
            cx,
        );
        cx.spawn_in(window, async move |this, cx| {
            let confirmed = answer.await == Ok(1);
            let _ = this.update_in(cx, |this, _, cx| {
                this.discard_pending = false;
                if !confirmed {
                    return;
                }
                if let Err(error) = this.shared.permissions.borrow_mut().forget(&this.profile, &site) {
                    this.notice = Some(error.to_string());
                }
                if granted.contains(&permissions::Kind::Notifications) {
                    engine::set_notification_site(this.profile, &site, false);
                }
                for tab in this.tabs.iter().filter(|tab| !tab.private) {
                    if let Some(page) = &tab.page
                        && mcp::origin(&tab.saved.url).as_ref() == Some(&site)
                    {
                        page.stop_capture();
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn navigate(&mut self, url: String, window: &mut Window, cx: &mut Context<Self>) {
        // ⌘↩: a new tab below this one, unless this tab is a blank one
        // waiting for exactly this address.
        if let Some(background) = self.open_elsewhere.take() {
            let tab = &self.tabs[self.active];
            let blank = tab.saved.url == START && tab.page.is_none();
            if !blank && url != START {
                let (id, private) = (tab.id, tab.private);
                self.sync_address(window, cx);
                if background {
                    self.new_background_tab(Some(id), url, private, window, cx);
                } else {
                    self.new_tab_at(folders::Place::Under(id), Some(id), url, private, window, cx);
                }
                return;
            }
        }
        if url == START && self.tabs[self.active].page.is_some() {
            self.request_discard(
                lifecycle::Discard::Start(self.tabs[self.active].id),
                window,
                cx,
            );
            return;
        }
        self.navigate_unchecked(url, window, cx);
    }

    fn navigate_unchecked(&mut self, url: String, window: &mut Window, cx: &mut Context<Self>) {
        // Keep the current page when a typed path names nothing showable.
        if model::is_file_url(&url)
            && self.tabs[self.active].page.is_some()
            && let Some(problem) = model::file_problem(&url)
        {
            self.notice = Some(problem);
            cx.notify();
            return;
        }
        self.tool = None;
        self.notice = None;
        let tab = &mut self.tabs[self.active];
        tab.error = None;
        // An extension's own page needs a view made for it.
        if model::is_extension_url(&url) {
            tab.page = None;
        }
        if url != START
            && let Some(page) = &tab.page
        {
            if let Err(error) = page.load_url(&url) {
                tab.error = Some(error.to_string());
            }
            // Keep the committed address, title, and grant until WebKit commits.
            // A canceled native navigation must not appear in session recovery.
            window.focus(&self.focus, cx);
            cx.notify();
            return;
        }
        tab.revision = tab.revision.wrapping_add(1);
        if tab
            .grant
            .as_ref()
            .is_some_and(|(origin, _)| mcp::origin(&url).as_ref() != Some(origin))
        {
            tab.grant = None;
        }
        tab.saved.url = url.clone();
        tab.saved.title = if url == START {
            "New Tab".into()
        } else {
            model::display_host(&url)
        };
        if url == START {
            tab.page = None;
            tab.loading = false;
        } else if let Some(page) = &tab.page {
            if let Err(error) = page.load_url(&url) {
                tab.error = Some(error.to_string());
            }
        } else {
            self.ensure_page(self.active, window, cx);
        }
        self.sync_address(window, cx);
        window.focus(&self.focus, cx);
        if let Some(page) = &self.tabs[self.active].page {
            let _ = page.raw.focus();
        }
        self.dirty = true;
        cx.notify();
    }

    /// Opens local files (drop, open panel) as new tabs. The first one ends up
    /// on top and selected, matching the order they were chosen in.
    fn open_paths(
        &mut self,
        paths: &[std::path::PathBuf],
        private: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (folders, files): (Vec<_>, Vec<_>) = paths.iter().partition(|path| path.is_dir());
        let urls = files
            .into_iter()
            .filter_map(|path| model::file_url_from_path(path).ok())
            .collect();
        self.open_files(urls, private, window, cx);
        if !folders.is_empty() {
            self.notice = Some("Gradient can’t show folders. Open a file instead.".into());
        }
        cx.notify();
    }

    fn open_files(
        &mut self,
        urls: Vec<String>,
        private: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        for url in urls.into_iter().rev() {
            if model::is_file_url(&url) {
                self.new_tab(url, private, window, cx);
            }
        }
    }

    fn prompt_open_file(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let chosen = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: true,
            prompt: Some("Open".into()),
        });
        cx.spawn_in(window, async move |this, cx| {
            if let Ok(Ok(Some(paths))) = chosen.await {
                let _ = this.update_in(cx, |this, window, cx| {
                    this.open_paths(&paths, false, window, cx)
                });
            }
        })
        .detach();
    }

    fn close(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        self.request_discard(lifecycle::Discard::Close(self.tabs[index].id), window, cx);
    }

    fn remember_closed(&mut self, closed: folders::Closed) {
        self.closed.push(closed);
        if self.closed.len() > folders::MAX_CLOSED {
            self.closed.remove(0);
        }
    }

    /// Removes `ids` in one step so the survivors aren't activated (and their
    /// pages loaded) one by one. The menu's own tab takes over if needed.
    fn close_tabs_unchecked(
        &mut self,
        keep: u64,
        ids: &[u64],
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let active = self.tabs[self.active].id;
        let active = if ids.contains(&active) { keep } else { active };
        let closing_parents: Vec<Option<u64>> = self.tabs.iter().map(|tab| tab.parent).collect();
        folders::bequeath(&mut self.tabs, ids);
        let (closing, kept): (Vec<_>, Vec<_>) = std::mem::take(&mut self.tabs)
            .into_iter()
            .enumerate()
            .partition(|(_, tab)| ids.contains(&tab.id));
        self.tabs = kept.into_iter().map(|(_, tab)| tab).collect();
        // Reopen restores the topmost of them first, so each one's place is
        // there again when its turn comes.
        for (index, tab) in closing.into_iter().rev().filter(|(_, tab)| !tab.private) {
            let parent = closing_parents[index];
            self.remember_closed(folders::Closed { saved: tab.saved, index, parent });
        }
        self.prune_downloads();
        match self.tabs.iter().position(|tab| tab.id == active) {
            Some(index) => self.activate(index, window, cx),
            None if self.tabs.is_empty() => self.emptied(window, cx),
            None => self.activate(0, window, cx),
        }
        self.save();
    }

    fn close_unchecked(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        let gone = self.tabs[index].id;
        folders::bequeath(&mut self.tabs, &[gone]);
        let tab = self.tabs.remove(index);
        if !tab.private {
            let (saved, parent) = (tab.saved.clone(), tab.parent);
            self.remember_closed(folders::Closed { saved, index, parent });
        }
        let (id, parent, folder) = (tab.id, tab.parent, tab.saved.folder);
        let came_from = self.came_from.filter(|(tab, _)| *tab == id).map(|(_, from)| from);
        drop(tab);
        self.prune_downloads();
        if self.tabs.is_empty() && self.current_space().private {
            self.leave_private(window, cx);
        } else if self.tabs.is_empty() {
            self.emptied(window, cx);
        } else {
            let active = if index != self.active {
                self.active - usize::from(index < self.active)
            } else {
                folders::after_closing(&self.tabs, index, parent, folder, came_from)
            };
            self.activate(active, window, cx);
        }
        self.save();
    }

    fn address_focused(&self, window: &Window, cx: &App) -> bool {
        self.address.read(cx).focus_handle(cx).is_focused(window)
    }

    /// Abandons an address edit and hands focus back to the page.
    fn release_address(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.close_suggestions();
        self.sync_address(window, cx);
        window.focus(&self.focus, cx);
        if self.tool.is_none()
            && let Some(page) = &self.tabs[self.active].page
        {
            let _ = page.raw.focus();
        }
        cx.notify();
    }

    /// Fills in and selects the URL, then focuses the field. GPUI reports
    /// the focus on its next frame; doing this first keeps keys typed right
    /// after ⌘L instead of replacing them with the URL.
    fn focus_address(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(page) = &self.tabs[self.active].page {
            let _ = page.raw.focus_parent();
        }
        engine::focus_shell(window);
        if self.address_focused(window, cx) {
            // Already editing, so no focus event: select here.
            self.address
                .update(cx, |input, cx| input.select_all(window, cx));
            return;
        }
        self.sync_address(window, cx);
        self.address_primed = true;
        self.address.update(cx, |input, cx| {
            input.select_all(window, cx);
            input.focus(window, cx);
        });
    }

    fn tab_menu(&self, id: u64, position: Point<Pixels>, window: &mut Window, cx: &mut App) {
        use TabCommand::*;
        use gpui::component::native_menu::NativeMenu;
        let Some(index) = self.tabs.iter().position(|tab| tab.id == id) else {
            return;
        };
        let tab = &self.tabs[index];
        let item = |command| Box::new(TabMenu { id, command }) as Box<dyn Action>;
        let live = tab.page.is_some();
        let addressed = tab.saved.url != START;
        let mut menu = NativeMenu::new();
        if live {
            menu = menu.menu("Reload", item(Reload));
        }
        menu = menu
            .menu_with_disabled("Copy Address", !addressed, item(CopyAddress))
            .menu("Duplicate Tab", item(Duplicate))
            .menu_with_disabled(
                "Open in App Window",
                tab.private || !addressed,
                item(PopOut),
            )
            .separator();
        menu = if live {
            menu.menu("Suspend Tab", item(Suspend))
        } else {
            menu.menu_with_disabled("Resume Tab", !addressed, item(Resume))
        };
        if let Some(agent) = self.agent_item(tab) {
            let share = agent == menu_bar::Agent::Share;
            menu = menu.menu_with_disabled(agent.label(), share && !live, item(ToggleAgent));
        }
        let elsewhere: Vec<&spaces::Space> = self
            .spaces
            .iter()
            .filter(|space| !space.private && space.id != self.profile)
            .collect();
        if !tab.private && !elsewhere.is_empty() {
            let mut spaces = gpui::component::native_menu::NativeMenu::new();
            for space in elsewhere {
                spaces = spaces.menu(space.name.clone(), item(MoveTo(space.id)));
            }
            menu = menu.separator().submenu("Move to Space", spaces);
        }
        if !tab.private {
            menu = menu.separator().menu_with_disabled(
                "Move to New Window",
                !self.may_leave(index),
                item(ToNewWindow),
            );
            let mut windows = NativeMenu::new();
            let others = self.windows_for_tabs(cx);
            for (key, title) in &others {
                windows = windows.menu(title.clone(), item(ToWindow(*key)));
            }
            if !others.is_empty() {
                menu = menu.submenu("Move to Window", windows);
            }
        }
        let own = tab.saved.folder;
        let standing = self.standings()[index];
        let mut folders = NativeMenu::new();
        for folder in self.folders() {
            folders = folders.menu_with_disabled(
                folder.name.clone(),
                own == Some(folder.id),
                item(Folder(Some(folder.id))),
            );
        }
        if !self.folders().is_empty() {
            folders = folders.separator();
        }
        menu = menu.submenu("Move to Folder", folders.menu("New Folder", item(NewFolder)));
        if own.is_some() {
            menu = menu.menu("Take Out of Folder", item(Folder(None)));
        }
        if standing.inside {
            menu = menu.menu("Take Out of Group", item(Unnest));
        }
        if standing.nested > 0 {
            menu = menu.menu(
                if tab.saved.folded { "Show Nested Tabs" } else { "Hide Nested Tabs" },
                item(Fold),
            );
        }
        menu = menu.separator().menu("Close Tab", item(Close));
        if standing.nested > 0 {
            menu = menu.menu(
                format!("Close Tab and {} Nested", standing.nested),
                item(CloseFamily),
            );
        }
        menu.menu_with_disabled("Close Other Tabs", self.tabs.len() < 2, item(CloseOthers))
            .menu_with_disabled(
                "Close Tabs Below",
                index + 1 >= self.tabs.len(),
                item(CloseBelow),
            )
            .show(position, window, cx);
    }

    fn tab_command(&mut self, action: &TabMenu, window: &mut Window, cx: &mut Context<Self>) {
        use TabCommand::*;
        // The menu was built for a tab that may have moved or closed since.
        let Some(index) = self.tabs.iter().position(|tab| tab.id == action.id) else {
            return;
        };
        let id = action.id;
        match action.command {
            Reload => {
                if let Some(page) = &self.tabs[index].page {
                    let _ = page.raw.reload();
                }
            }
            CopyAddress => {
                let url = self.tab_url(index);
                if url != START {
                    cx.write_to_clipboard(ClipboardItem::new_string(url));
                    if index == self.active && self.tool.is_none() {
                        self.flash_copy(CopyTarget::Address, cx);
                    }
                }
            }
            Duplicate => {
                let (url, private) = (self.tab_url(index), self.tabs[index].private);
                // Below the original, at its level: a copy, not its child.
                self.new_tab_at(folders::Place::Beside(id), None, url, private, window, cx);
            }
            Suspend => self.request_discard(lifecycle::Discard::Suspend(id), window, cx),
            Resume => self.ensure_page(index, window, cx),
            ToggleAgent => self.toggle_agent_for(index, window, cx),
            Close => self.close(index, window, cx),
            PopOut => self.pop_out(index, window, cx),
            Folder(folder) => self.move_to_folder(id, folder, cx),
            NewFolder => self.new_folder(Some(id), window, cx),
            Fold => self.toggle_fold(id, cx),
            Unnest => self.unnest(id, cx),
            ToNewWindow => {
                self.send_tab(id, windows::Destination::New { dropped: None }, window, cx)
            }
            ToWindow(key) => self.send_tab(id, windows::Destination::Window(key), window, cx),
            CloseFamily => {
                let end = folders::family_end(&self.tabs, index);
                let ids: Vec<u64> = self.tabs[index..end].iter().map(|tab| tab.id).collect();
                // The nearest tab outside takes over if the front one closes.
                let keep = (0..self.tabs.len())
                    .filter(|at| !(index..end).contains(at))
                    .min_by_key(|&at| at.abs_diff(index))
                    .map_or(0, |at| self.tabs[at].id);
                self.request_discard(lifecycle::Discard::CloseTabs { keep, ids }, window, cx);
            }
            MoveTo(space) => {
                self.request_discard(lifecycle::Discard::MoveTab { id, space }, window, cx)
            }
            CloseOthers | CloseBelow => {
                let ids: Vec<u64> = self
                    .tabs
                    .iter()
                    .enumerate()
                    .filter(|(i, _)| match action.command {
                        CloseBelow => *i > index,
                        _ => *i != index,
                    })
                    .map(|(_, tab)| tab.id)
                    .collect();
                if !ids.is_empty() {
                    self.request_discard(
                        lifecycle::Discard::CloseTabs { keep: id, ids },
                        window,
                        cx,
                    );
                }
            }
        }
        cx.notify();
    }

    fn media_changed(&mut self, id: u64, cx: &mut Context<Self>) {
        let events = self.events.clone();
        let Some(tab) = self.tab_mut(id) else {
            return;
        };
        let Some(page) = &tab.page else {
            return;
        };
        let state = page.media_state();
        if state.playing || state.session || tab.media.as_ref().is_some_and(|media| media.held) {
            let media = tab.media.get_or_insert_with(TabMedia::default);
            media.playing = state.playing;
            media.muted = state.muted;
            media.shown = true;
            if state.playing {
                media.held = false;
            }
            page.request_media_session(id, events);
        } else if tab.media.is_some() {
            self.collapse_media_later(id, cx);
        }
    }

    /// Pages stop briefly between tracks; only collapse if playback stays off.
    fn collapse_media_later(&mut self, id: u64, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(2500))
                .await;
            let collapsed = this
                .update(cx, |this, cx| {
                    let Some(tab) = this.tab_mut(id) else {
                        return false;
                    };
                    let idle = tab.page.as_ref().is_none_or(|page| {
                        let state = page.media_state();
                        !state.playing && !state.session
                    });
                    match &mut tab.media {
                        Some(media) if idle && !media.held => {
                            media.shown = false;
                            cx.notify();
                            true
                        }
                        _ => false,
                    }
                })
                .unwrap_or(false);
            if !collapsed {
                return;
            }
            // Let the cell animate closed before dropping its contents.
            cx.background_executor()
                .timer(Duration::from_millis(300))
                .await;
            let _ = this.update(cx, |this, cx| {
                if let Some(tab) = this.tabs.iter_mut().find(|tab| tab.id == id)
                    && tab.media.as_ref().is_some_and(|media| !media.shown)
                {
                    tab.media = None;
                    cx.notify();
                }
            });
        })
        .detach();
    }

    fn toggle_media_playback(&mut self, id: u64, cx: &mut Context<Self>) {
        let Some(tab) = self.tabs.iter_mut().find(|tab| tab.id == id) else {
            return;
        };
        let (Some(page), Some(media)) = (&tab.page, &mut tab.media) else {
            return;
        };
        if media.playing {
            page.pause_media();
            media.playing = false;
            media.held = true;
        } else {
            page.play_media();
            media.held = false;
        }
        cx.notify();
    }

    fn skip_track(&mut self, id: u64, forward: bool) {
        if let Some(page) = self
            .tabs
            .iter()
            .find(|tab| tab.id == id)
            .and_then(|tab| tab.page.as_ref())
        {
            page.skip_track(forward);
        }
    }

    fn toggle_media_muted(&mut self, id: u64, cx: &mut Context<Self>) {
        let Some(tab) = self.tabs.iter_mut().find(|tab| tab.id == id) else {
            return;
        };
        let (Some(page), Some(media)) = (&tab.page, &mut tab.media) else {
            return;
        };
        media.muted = !media.muted;
        page.set_muted(media.muted);
        cx.notify();
    }

    /// Samples the page's top edge as loading ends and over the next few
    /// seconds, so apps that open on a splash screen (Gmail) end up with their
    /// real color. Stops early if the tab closes, suspends or navigates.
    fn sample_theme_after_load(&mut self, id: u64, cx: &mut Context<Self>) {
        let Some(revision) = self
            .all_tabs()
            .find(|tab| tab.id == id)
            .map(|tab| tab.revision)
        else {
            return;
        };
        cx.spawn(async move |this, cx| {
            let mut elapsed = 0;
            for at in [0, 700, 2000, 4500] {
                cx.background_executor()
                    .timer(Duration::from_millis(at - elapsed))
                    .await;
                elapsed = at;
                let current = this
                    .update(cx, |this, _| {
                        let tab = this.all_tabs().find(|tab| tab.id == id)?;
                        let page = tab.page.as_ref().filter(|_| tab.revision == revision)?;
                        page.sample_theme();
                        Some(())
                    })
                    .ok()
                    .flatten();
                if current.is_none() {
                    break;
                }
            }
        })
        .detach();
    }

    /// WebKit reports its default white for a moment after each commit, before
    /// the page's own background arrives; apply only colors that hold briefly
    /// so the page's backdrop doesn't flash on dark sites.
    fn settle_tint(&mut self, id: u64, tint: Option<u32>, definite: bool, cx: &mut Context<Self>) {
        /// How long after a commit a background-only color waits for the
        /// page's painted one, so the backdrop doesn't go old → white → dark.
        const PAINT_GRACE: Duration = Duration::from_millis(600);
        let Some(tab) = self.tab_mut(id) else {
            return;
        };
        tab.tint_epoch = tab.tint_epoch.wrapping_add(1);
        let epoch = tab.tint_epoch;
        // One frame: WebKit reports its colors in a burst, and waiting
        // longer would leave the backdrop behind the page.
        let mut wait = Duration::from_millis(16);
        if !definite && let Some(committed) = tab.committed {
            wait = wait.max(PAINT_GRACE.saturating_sub(committed.elapsed()));
        }
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(wait).await;
            let _ = this.update(cx, |this, cx| {
                let Some(tab) = this.tab_mut(id).filter(|tab| tab.tint_epoch == epoch) else {
                    return;
                };
                // A held page shows its color when it shows itself.
                if tab.fade_pending {
                    tab.pending_tint = Some(tint);
                    return;
                }
                this.apply_tint(id, tint, cx);
            });
        })
        .detach();
    }

    fn apply_tint(&mut self, id: u64, tint: Option<u32>, cx: &mut Context<Self>) {
        let dark = self.dark;
        if let Some(tab) = self.tab_mut(id)
            && !ui::same_color(tab.tint, tint)
        {
            tab.tint = tint;
            if let Some(page) = &tab.page {
                page.set_backdrop(ui::page_color(tint, dark));
            }
            cx.notify();
        }
    }

    /// A held page painted: it fades in while its host takes its color, at
    /// one speed.
    fn reveal(&mut self, id: u64, cx: &mut Context<Self>) {
        let Some(tab) = self.tab_mut(id).filter(|tab| tab.fade_pending) else {
            return;
        };
        tab.fade_pending = false;
        let tint = tab.pending_tint.take();
        if let Some(page) = &tab.page {
            page.fade_in();
        }
        if let Some(tint) = tint {
            self.apply_tint(id, tint, cx);
        }
        cx.notify();
    }

    /// A page that never reports its first paint still shows, after a beat.
    fn fade_in_late(&mut self, id: u64, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(650))
                .await;
            let _ = this.update(cx, |this, cx| this.reveal(id, cx));
        })
        .detach();
    }

    /// The live address when the page has one, else the saved address.
    fn tab_url(&self, index: usize) -> String {
        let tab = &self.tabs[index];
        tab.page
            .as_ref()
            .and_then(|page| page.url().ok())
            .filter(|url| model::allowed_address(url))
            .unwrap_or_else(|| tab.saved.url.clone())
    }

    fn copy_url(&mut self, cx: &mut Context<Self>) {
        let url = self.tab_url(self.active);
        cx.write_to_clipboard(ClipboardItem::new_string(url));
        self.flash_copy(CopyTarget::Address, cx);
    }

    fn flash_copy(&mut self, target: CopyTarget, cx: &mut Context<Self>) {
        self.copy_feedback = Some(target);
        self.copy_epoch = self.copy_epoch.wrapping_add(1);
        let epoch = self.copy_epoch;
        cx.notify();
        cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(1500))
                .await;
            let _ = this.update(cx, |this, cx| {
                // Repeated copies get a full feedback interval of their own.
                if this.copy_epoch == epoch {
                    this.copy_feedback = None;
                    cx.notify();
                }
            });
        })
        .detach();
    }

    fn save(&mut self) -> bool {
        self.publish_session();
        if let Err(error) = self.shared.save() {
            self.notice = Some(format!("Session not saved: {error}"));
            return false;
        }
        self.dirty = false;
        true
    }

    fn event(&mut self, event: engine::Event, window: &mut Window, cx: &mut Context<Self>) {
        match event {
            engine::Event::QuitRequested => {
                self.request_discard(lifecycle::Discard::Quit, window, cx)
            }
            engine::Event::NavigationDecision { id, reply } => {
                let agent = self
                    .tab_mut(id)
                    .and_then(|tab| tab.agent_navigated.take())
                    .is_some_and(|at| at.elapsed() < Duration::from_secs(5));
                if agent {
                    let _ = reply.try_send(true);
                    return;
                }
                let shown = self.tabs.iter().chain(self.apps.iter().map(|app| &app.tab));
                let Some(host) = shown
                    .filter(|tab| tab.id == id && tab.page.is_some())
                    .map(|tab| model::display_host(&tab.saved.url))
                    .next()
                    .filter(|_| !self.discard_pending)
                else {
                    let _ = reply.try_send(false);
                    return;
                };
                self.discard_pending = true;
                let detail = format!(
                    "{host} has edits you haven’t saved, or you were working in content Gradient can’t check. Leaving may discard them."
                );
                let answer = self.prompt_in(
                    Some(id),
                    PromptLevel::Warning,
                    "Leave this page?",
                    Some(&detail),
                    &["Cancel", "Leave page"],
                    window,
                    cx,
                );
                cx.spawn_in(window, async move |this, cx| {
                    let confirmed = answer.await == Some(1);
                    let _ = this.update_in(cx, |this, window, cx| {
                        this.discard_pending = false;
                        this.sync_address(window, cx);
                        let _ = reply.try_send(confirmed);
                        cx.notify();
                    });
                })
                .detach();
            }
            engine::Event::AppLink {
                id,
                url,
                app,
                site,
                scheme,
                reply,
            } => {
                // Only the frontmost tab may ask, and never over another
                // dialog. Dropping `reply` leaves the page free to ask again.
                let front = self.tool.is_none() && self.tabs[self.active].id == id;
                if self.discard_pending || !(front || self.app(id).is_some()) {
                    return;
                }
                let detail = format!("{site} wants to open a “{scheme}:” link in {app}.");
                self.prompt_app_link(url, &app, &detail, Some(reply), window, cx);
            }
            engine::Event::Title(id, title) => {
                if let Some(tab) = self.tab_mut(id) {
                    tab.saved.title = title;
                    self.dirty = true;
                    self.record_title(id);
                }
            }
            engine::Event::Snapshot { id, image } => {
                self.page_snapshot(id, image, window, cx);
            }
            engine::Event::MediaChanged(id) => self.media_changed(id, cx),
            engine::Event::PageTint(id, tint, definite) => self.settle_tint(id, tint, definite, cx),
            engine::Event::Painted(id) => {
                self.reveal(id, cx);
                #[cfg(debug_assertions)]
                self.test_agent_access(id);
            }
            engine::Event::Committed(id) => {
                self.follow_site_zoom(id);
                self.record_visit(id);
                // The old document's matches are gone. The bar stays open and
                // Enter searches the new one.
                if self.finding == Some(id) {
                    self.find_matches = None;
                    if let Some(page) = self.page(id) {
                        page.end_find();
                    }
                }
                let fade = !cx.reduce_motion();
                if let Some(tab) = self.tab_mut(id) {
                    tab.declined.clear();
                    tab.committed = Some(std::time::Instant::now());
                    // Held out of sight, over the host painted in the old
                    // color, until WebKit presents it; then it fades in as the
                    // host takes its color.
                    tab.fade_pending = fade;
                    tab.pending_tint = None;
                    if let Some(page) = &tab.page {
                        page.reset_theme();
                        if fade {
                            page.hold();
                        }
                    }
                }
                if fade {
                    // Native layer changes reach the screen with the shell's
                    // next frame (Metal presents in step with Core Animation),
                    // so ask for one now, before WebKit shows its blank page.
                    cx.notify();
                    self.fade_in_late(id, cx);
                }
            }
            engine::Event::FindMatches { id, query, matches } => {
                // Late reports for an older query or another tab are stale.
                if self.finding == Some(id) && *self.find.read(cx).value() == query {
                    self.find_matches = Some(matches);
                }
            }
            engine::Event::MediaSession { id, session } => {
                if let Some(media) = self.tab_mut(id).and_then(|tab| tab.media.as_mut()) {
                    media.skips = session;
                }
            }
            engine::Event::Loading(id, loading, url) => {
                if let Some(index) = self.tabs.iter().position(|tab| tab.id == id) {
                    if loading {
                        self.tabs[index].revision = self.tabs[index].revision.wrapping_add(1);
                        // A new document starts without media; WebKit reports
                        // again if it plays.
                        self.tabs[index].media = None;
                    }
                    self.tabs[index].loading = loading;
                    if self.tabs[index]
                        .grant
                        .as_ref()
                        .is_some_and(|(origin, _)| mcp::origin(&url).as_ref() != Some(origin))
                    {
                        self.tabs[index].grant = None;
                    }
                    if model::allowed_address(&url) && url != "about:blank" {
                        self.tabs[index].saved.url = url;
                        self.dirty = true;
                    }
                    if !loading {
                        self.request_icon(index);
                        self.sample_theme_after_load(id, cx);
                    }
                    if index == self.active
                        && !self.address.read(cx).focus_handle(cx).is_focused(window)
                    {
                        self.sync_address(window, cx);
                    }
                } else if let Some(tab) = self.tab_mut(id) {
                    // A page in a parked Space: keep its tab current for
                    // when the Space comes back.
                    if loading {
                        tab.revision = tab.revision.wrapping_add(1);
                        tab.media = None;
                    }
                    tab.loading = loading;
                    if tab
                        .grant
                        .as_ref()
                        .is_some_and(|(origin, _)| mcp::origin(&url).as_ref() != Some(origin))
                    {
                        tab.grant = None;
                    }
                    if model::allowed_address(&url) && url != "about:blank" {
                        tab.saved.url = url;
                        self.dirty = true;
                    }
                    if !loading {
                        self.sample_theme_after_load(id, cx);
                    }
                }
            }
            engine::Event::Opened {
                opener,
                id,
                url,
                background,
            } => self.opened(opener, id, url, background, window, cx),
            engine::Event::Closed(id) => self.page_closed(id, window, cx),
            engine::Event::Permission {
                id,
                site,
                kinds,
                reply,
            } => self.permission(id, site, kinds, reply, window, cx),
            engine::Event::NewTab {
                id,
                url,
                background,
            } => {
                // A tab in the browser window, in its opener's Space (an app
                // window opens there too).
                self.show_app_space(id, window, cx);
                if let Some(tab) = self
                    .tabs
                    .iter()
                    .find(|tab| tab.id == id)
                    .or(self.app(id).map(|app| &app.tab))
                {
                    let popup = self.ids.get();
                    let private = tab.private;
                    if background {
                        self.new_background_tab(Some(id), url, private, window, cx);
                    } else {
                        let place = folders::Place::Under(id);
                        self.new_tab_at(place, Some(id), url, private, window, cx);
                    }
                    if self.ids.get() > popup {
                        self.popups.insert(popup, id);
                    }
                }
            }
            engine::Event::OpenFiles(id, urls) => {
                self.show_app_space(id, window, cx);
                if let Some(tab) = self
                    .tabs
                    .iter()
                    .find(|tab| tab.id == id)
                    .or(self.app(id).map(|app| &app.tab))
                {
                    self.open_files(urls, tab.private, window, cx);
                }
            }
            engine::Event::Notice(message) => self.notice = Some(message),
            engine::Event::Changed => {}
            engine::Event::DownloadStarted {
                id,
                tab,
                name,
                path,
            } => self.download_started(id, tab, name, path, cx),
            engine::Event::DownloadEnded { id, ok } => self.download_ended(id, ok),
            engine::Event::PageBecameDownload { id, empty } => {
                self.page_became_download(id, empty, window, cx)
            }
            engine::Event::NativeClick(_, point) => {
                let on_page = self.tool.is_none()
                    && self.tabs[self.active]
                        .page
                        .as_ref()
                        .is_some_and(|page| page.contains(point));
                if on_page && self.address_focused(window, cx) {
                    self.release_address(window, cx);
                }
            }
            // `windows::Shared::deliver` sees to these.
            engine::Event::NotificationClicked(_)
            | engine::Event::Icon(..)
            | engine::Event::FingersLifted => {}
            engine::Event::Extension(event) => self.extension_event(event, window, cx),
        }
        cx.notify();
    }

    /// A site icon was fetched, or couldn't be.
    fn icon_arrived(&mut self, key: String, bytes: Option<Vec<u8>>) {
        match bytes.and_then(|bytes| Some((favicon::sniff(&bytes)?, bytes))) {
            Some((format, bytes)) => {
                self.icon_requests.remove(&key);
                self.icons
                    .insert(key, (Arc::new(Image::from_bytes(format, bytes)), true));
            }
            // Leave the host marked so a failing site isn't asked again.
            None => {
                self.icon_requests.insert(key);
            }
        }
    }

    /// Uses the disk copy when fresh; otherwise asks the page which icon it
    /// declares and fetches that off the UI thread. Never for private tabs.
    fn request_icon(&mut self, index: usize) {
        let tab = &self.tabs[index];
        let Some(key) = (!tab.private)
            .then(|| favicon::host_key(&tab.saved.url))
            .flatten()
        else {
            return;
        };
        if self.icons.get(&key).is_some_and(|(_, fresh)| *fresh)
            || self.icon_requests.contains(&key)
        {
            return;
        }
        if !self.icons.contains_key(&key)
            && let Some((bytes, fresh)) = self.shared.icon_cache.read(&key)
            && let Some(format) = favicon::sniff(&bytes)
        {
            self.icons.insert(
                key.clone(),
                (Arc::new(Image::from_bytes(format, bytes)), fresh),
            );
            if fresh {
                return;
            }
        }
        let Some(page) = &tab.page else {
            return;
        };
        self.icon_requests.insert(key.clone());
        let page_url = tab.saved.url.clone();
        let events = self.events.clone();
        let cache = self.shared.icon_cache.clone();
        let _ = page
            .raw
            .evaluate_script_with_callback(favicon::DISCOVER, move |json| {
                let found: serde_json::Value = serde_json::from_str(&json).unwrap_or_default();
                let text = |field: &str| found.get(field).and_then(|value| value.as_str());
                // The tab may have moved on before the script ran.
                let same_host = text("page").and_then(favicon::host_key).as_ref() == Some(&key);
                let icon = same_host
                    .then(|| favicon::icon_url(&page_url, text("href")))
                    .flatten();
                let agent = text("agent").unwrap_or_default().to_string();
                let (key, cache, events) = (key.clone(), cache.clone(), events.clone());
                std::thread::spawn(move || {
                    let bytes = icon.and_then(|icon| favicon::fetch(&icon, &agent).ok());
                    if let Some(bytes) = &bytes {
                        let _ = cache.write(&key, bytes);
                    }
                    let _ = events.try_send(engine::Event::Icon(key, bytes));
                });
            });
    }

    /// ⌘F: shows the find bar, or selects its query if it's already open.
    fn open_find(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(page) = self.tabs[self.active]
            .page
            .clone()
            .filter(|_| self.tool.is_none())
        else {
            return;
        };
        let _ = page.raw.focus_parent();
        let reopened = self.finding.is_none();
        self.finding = Some(self.tabs[self.active].id);
        self.find.update(cx, |input, cx| {
            input.focus(window, cx);
            input.select_all(window, cx);
        });
        // Reopening shows the last query's matches again.
        let query = self.find.read(cx).value().to_string();
        if reopened && !query.is_empty() {
            page.find(&query, engine::FindStep::Typed);
        }
        cx.notify();
    }

    /// Esc or the bar's close button: clears the matches, back to the page.
    fn close_find(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.end_find();
        window.focus(&self.focus, cx);
        if let Some(page) = &self.tabs[self.active].page {
            let _ = page.raw.focus();
        }
        cx.notify();
    }

    /// Closes the bar without moving focus (switching tabs, Request Lab).
    fn end_find(&mut self) {
        let Some(id) = self.finding.take() else {
            return;
        };
        self.find_matches = None;
        if let Some(page) = self.page(id) {
            page.end_find();
        }
    }

    fn run_find(&mut self, query: &str, step: engine::FindStep) {
        let Some(page) = self.finding.and_then(|id| self.page(id)).cloned() else {
            return;
        };
        if query.is_empty() {
            self.find_matches = None;
            page.end_find();
        } else {
            page.find(query, step);
        }
    }

    /// ⌘G / ⇧⌘G and Enter / ⇧Enter in the bar. With no query yet, opens it.
    fn find_step(&mut self, forward: bool, window: &mut Window, cx: &mut Context<Self>) {
        let query = self.find.read(cx).value().to_string();
        if self.finding.is_none() || query.is_empty() {
            self.open_find(window, cx);
            if query.is_empty() {
                return;
            }
        }
        let step = if forward {
            engine::FindStep::Next
        } else {
            engine::FindStep::Previous
        };
        self.run_find(&query, step);
        cx.notify();
    }

    /// ⌘+ / ⌘− (`Some(larger)`) or ⌘0 (`None`) on the active page. The level
    /// is remembered for the site and follows to its other open tabs.
    fn zoom_by(&mut self, change: Option<bool>, cx: &mut Context<Self>) {
        let index = self.active;
        let tab = &self.tabs[index];
        let Some(page) = tab.page.clone().filter(|_| self.tool.is_none()) else {
            return;
        };
        let zoom = match change {
            Some(larger) => zoom::step(tab.zoom, larger),
            None => 1.,
        };
        let private = tab.private;
        let site = zoom::site(&self.tab_url(index));
        let Some(site) = site else {
            // Local files keep a level until their next document.
            self.tabs[index].zoom = zoom;
            page.set_zoom(zoom);
            cx.notify();
            return;
        };
        if let Err(error) = self.shared.zooms.borrow_mut().set(site.clone(), zoom, private) {
            self.notice = Some(format!("Zoom level not saved: {error}"));
        }
        self.apply_site_zoom(&site);
        self.tell_others(cx, move |this, _, cx| {
            this.apply_site_zoom(&site);
            cx.notify();
        });
        cx.notify();
    }

    /// Takes a site's zoom level in the tabs open on it.
    fn apply_site_zoom(&mut self, site: &str) {
        for tab in &mut self.tabs {
            let Some(page) = &tab.page else {
                continue;
            };
            if page
                .url()
                .ok()
                .and_then(|url| zoom::site(&url))
                .is_some_and(|other| other == site)
            {
                tab.zoom = self.shared.zooms.borrow().get(site, tab.private);
                page.set_zoom(tab.zoom);
            }
        }
    }

    /// A new document: take its site's level (WebKit keeps the previous
    /// document's zoom across navigations).
    fn follow_site_zoom(&mut self, id: u64) {
        let Some(tab) = self.tabs.iter_mut().find(|tab| tab.id == id) else {
            return;
        };
        let Some(page) = &tab.page else {
            return;
        };
        let zoom = page
            .url()
            .ok()
            .and_then(|url| zoom::site(&url))
            .map_or(1., |site| self.shared.zooms.borrow().get(&site, tab.private));
        if (zoom - tab.zoom).abs() > 1e-3 {
            tab.zoom = zoom;
            page.set_zoom(zoom);
        }
    }

    fn page(&self, id: u64) -> Option<&Rc<engine::Page>> {
        self.tabs
            .iter()
            .find(|tab| tab.id == id)
            .and_then(|tab| tab.page.as_ref())
    }

    fn print(&self) {
        let tab = &self.tabs[self.active];
        if let Some(page) = tab.page.as_ref().filter(|_| self.tool.is_none()) {
            page.print(&tab.saved.title);
        }
    }

    /// Back and Forward. Back with no page left to go to, in a tab another
    /// tab opened, closes it and returns to that one, as in Safari.
    fn history(&mut self, forward: bool, window: &mut Window, cx: &mut Context<Self>) {
        let tab = &self.tabs[self.active];
        if !forward && let Some(to) = self.back_to(self.active) {
            self.request_discard(lifecycle::Discard::Back { id: tab.id, to }, window, cx);
            return;
        }
        if let Some(page) = &tab.page {
            let _ = if forward {
                page.raw.go_forward()
            } else {
                page.raw.go_back()
            };
        }
    }

    /// The tab Back returns to by closing this one: what opened it, if that's
    /// still open and this one has no page to go back to.
    fn back_to(&self, index: usize) -> Option<u64> {
        let tab = &self.tabs[index];
        if self.tool.is_some() || tab.page.as_ref().is_some_and(|page| page.can_go().0) {
            return None;
        }
        tab.opener.filter(|&id| {
            self.tabs.iter().any(|tab| tab.id == id)
                || self.app(id).is_some()
                || self.shared.holder(id).is_some_and(|open| open.key != self.key)
        })
    }

    fn reload(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(page) = &self.tabs[self.active].page {
            let _ = page.raw.reload();
        } else {
            self.ensure_page(self.active, window, cx);
        }
        cx.notify();
    }
    /// Shows a tool in the card in place of the page; the page keeps its tab.
    /// A tool's button: opens it, or goes back to the page when it's open.
    fn toggle_tool(&mut self, tool: Tool, window: &mut Window, cx: &mut Context<Self>) {
        if self.tool == Some(tool) {
            self.activate(self.active, window, cx);
        } else {
            self.show_tool(tool, window, cx);
        }
    }

    fn show_tool(&mut self, tool: Tool, window: &mut Window, cx: &mut Context<Self>) {
        self.end_find();
        self.close_suggestions();
        for tab in &self.tabs {
            if let Some(page) = &tab.page {
                page.hide();
                let _ = page.raw.focus_parent();
            }
        }
        // Keys go to the shell, so Esc closes the tool.
        engine::focus_shell(window);
        self.tool = Some(tool);
        if tool == Tool::History {
            self.open_history(window, cx);
        } else {
            window.focus(&self.focus, cx);
        }
        cx.notify();
    }
    fn suspend(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.request_discard(
            lifecycle::Discard::Suspend(self.tabs[self.active].id),
            window,
            cx,
        );
    }

    /// The live pages an action would discard, every window's if it
    /// concerns them.
    fn pages_at_stake(
        &self,
        action: &lifecycle::Discard,
        cx: &App,
    ) -> Vec<(lifecycle::LivePage, Rc<engine::Page>)> {
        let of = |browser: &Self| -> Vec<_> {
            browser
                .all_tabs()
                .filter(|tab| action.includes(tab.id))
                .filter_map(|tab| {
                    let live = lifecycle::LivePage { id: tab.id, revision: tab.revision };
                    Some((live, tab.page.clone()?))
                })
                .collect()
        };
        let mut pages = of(self);
        if action.everywhere() {
            for other in self.other_browsers() {
                pages.extend(of(other.read(cx)));
            }
        }
        pages
    }

    fn live_pages(&self, action: &lifecycle::Discard, cx: &App) -> Vec<lifecycle::LivePage> {
        self.pages_at_stake(action, cx).into_iter().map(|(live, _)| live).collect()
    }

    /// Whether the Request Lab holds something typed or under way.
    fn drafting(&self, cx: &App) -> bool {
        self.requesting
            || !self.request_url.read(cx).value().is_empty()
            || !self.request_headers.read(cx).value().is_empty()
            || !self.request_body.read(cx).value().is_empty()
    }

    async fn check_work(
        pages: &[(u64, Rc<engine::Page>)],
        background: BackgroundExecutor,
    ) -> Vec<(u64, lifecycle::WorkState)> {
        futures_lite::future::race(
            async {
                let mut states = Vec::new();
                for (id, page) in pages {
                    states.push((*id, page.work_state(background.clone()).await));
                }
                states
            },
            async {
                background.timer(Duration::from_secs(2)).await;
                pages
                    .iter()
                    .map(|(id, _)| (*id, lifecycle::WorkState::unknown()))
                    .collect()
            },
        )
        .await
    }

    fn request_discard(
        &mut self,
        action: lifecycle::Discard,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // Keyboard repeat, window close, and Dock Quit all share one decision.
        if self.discard_pending {
            return;
        }
        let (expected, pages): (Vec<_>, Vec<_>) = self
            .pages_at_stake(&action, cx)
            .into_iter()
            .map(|(live, page)| (live, (live.id, page)))
            .unzip();
        self.discard_pending = true;
        let background = cx.background_executor().clone();
        cx.spawn_in(window, async move |this, cx| {
            let states = Self::check_work(&pages, background.clone()).await;
            let answer = this.update_in(cx, |this, window, cx| {
                if !lifecycle::consent_matches(&expected, &this.live_pages(&action, cx)) {
                    this.discard_pending = false;
                    this.notice = Some("The open pages changed during the check. Nothing was discarded; try again.".into());
                    cx.notify();
                    return None;
                }
                let quitting = action == lifecycle::Discard::Quit;
                let closing = matches!(action, lifecycle::Discard::CloseWindow { .. });
                let others = if quitting { this.other_browsers() } else { Vec::new() };
                let lab_draft = (quitting || closing) && this.drafting(cx)
                    || others.iter().any(|other| other.read(cx).drafting(cx));
                let edits = !states.iter().all(|(_, state)| state.clear()) || lab_draft;
                let active = |browser: &Self| browser.downloads.iter().filter(|download| download.active()).count();
                let downloading = if quitting {
                    active(this) + others.iter().map(|other| active(other.read(cx))).sum::<usize>()
                } else {
                    0
                };
                if !edits && downloading == 0 {
                    this.discard_pending = false;
                    this.discard(action.clone(), window, cx);
                    return None;
                }
                let (title, confirm, detail) = action.labels();
                let detail = match (edits, downloading) {
                    (true, 0) => detail.to_string(),
                    (edits, count) => {
                        let downloads = if count == 1 { "A download is still in progress. Quitting cancels it.".to_string() } else { format!("{count} downloads are still in progress. Quitting cancels them.") };
                        if edits { format!("{detail}\n\n{downloads}") } else { downloads }
                    }
                };
                // On the window that shows the page, when it's an app window.
                let target = match &action {
                    lifecycle::Discard::Close(id) | lifecycle::Discard::Back { id, .. } | lifecycle::Discard::CloseApp(id) | lifecycle::Discard::Suspend(id) => Some(*id),
                    _ => None,
                };
                Some(this.prompt_in(target, PromptLevel::Warning, title, Some(&detail), &["Cancel", confirm], window, cx))
            }).ok().flatten();
            let Some(answer) = answer else { return; };
            let confirmed = answer.await == Some(1);
            let covered = if confirmed {
                let current = Self::check_work(&pages, background).await;
                states.iter().zip(&current).all(|((id, before), (current_id, after))| id == current_id && before.still_covered(after))
            } else { true };
            let _ = this.update_in(cx, |this, window, cx| {
                this.discard_pending = false;
                if confirmed {
                    if covered && lifecycle::consent_matches(&expected, &this.live_pages(&action, cx)) {
                        this.discard(action, window, cx);
                    } else {
                        this.notice = Some("The open pages changed while the dialog was open. Nothing was discarded; try again.".into());
                    }
                }
                cx.notify();
            });
        }).detach();
    }

    fn discard(&mut self, action: lifecycle::Discard, window: &mut Window, cx: &mut Context<Self>) {
        use lifecycle::Discard;
        if action == Discard::Quit {
            for other in self.other_browsers() {
                other.read(cx).publish_session();
            }
            if !self.save() {
                let expected = self.live_pages(&action, cx);
                self.discard_pending = true;
                let detail = format!(
                    "{}\n\nQuit anyway? The current tab addresses won’t be saved, and unsaved page edits and Request Lab drafts will be lost.",
                    self.notice
                        .as_deref()
                        .unwrap_or("Session could not be saved.")
                );
                let answer = window.prompt(
                    PromptLevel::Warning,
                    "Quit without saving the session?",
                    Some(&detail),
                    &["Cancel", "Quit without saving"],
                    cx,
                );
                cx.spawn_in(window, async move |this, cx| {
                    let confirmed = answer.await == Ok(1);
                    let _ = this.update_in(cx, |this, _, cx| {
                        this.discard_pending = false;
                        if confirmed
                            && lifecycle::consent_matches(&expected, &this.live_pages(&action, cx))
                        {
                            this.finish_quit(cx);
                        }
                        cx.notify();
                    });
                })
                .detach();
                cx.notify();
                return;
            }
            self.finish_quit(cx);
            return;
        }
        match &action {
            Discard::MoveTab { id, space } => {
                self.move_tab_unchecked(*id, *space, window, cx);
                return;
            }
            Discard::DeleteSpace { space, .. } => {
                self.delete_space_unchecked(*space, window, cx);
                return;
            }
            Discard::CloseApp(id) => {
                self.close_app_unchecked(*id, cx);
                return;
            }
            Discard::CloseWindow { .. } => {
                self.close_window_unchecked(window, cx);
                return;
            }
            _ => {}
        }
        if let Discard::CloseTabs { keep, ids } = &action {
            self.close_tabs_unchecked(*keep, ids, window, cx);
            return;
        }
        let Some(index) = self.tabs.iter().position(|tab| action.includes(tab.id)) else {
            return;
        };
        match action {
            Discard::Close(_) => self.close_unchecked(index, window, cx),
            Discard::Back { id, to } => {
                if self.app(to).is_some() {
                    self.show_app(to, cx);
                }
                self.show_elsewhere(to, cx);
                self.came_from = Some((id, to));
                self.close_unchecked(index, window, cx);
            }
            Discard::Suspend(_) => {
                self.tabs[index].rest();
                cx.notify();
            }
            Discard::Start(_) => {
                self.activate(index, window, cx);
                self.navigate_unchecked(START.into(), window, cx);
            }
            Discard::Quit
            | Discard::CloseApp(_)
            | Discard::CloseWindow { .. }
            | Discard::CloseTabs { .. }
            | Discard::MoveTab { .. }
            | Discard::DeleteSpace { .. } => unreachable!(),
        }
    }

    fn finish_quit(&mut self, cx: &App) {
        if let Err(error) = self.shared.history.borrow_mut().flush() {
            log::error!("History not saved: {error}");
        }
        // Partial files would otherwise stay in Downloads.
        engine::cancel_downloads();
        #[cfg(target_os = "macos")]
        if let Some(guard) = &*self.shared.termination.borrow() {
            guard.allow();
        }
        cx.quit();
    }
    fn request(&self, cx: &App) -> http_client::Request {
        http_client::Request {
            method: self.request_method.clone(),
            url: self.request_url.read(cx).value().to_string(),
            headers: self.request_headers.read(cx).value().to_string(),
            body: self.request_body.read(cx).value().to_string(),
        }
    }
    fn send_request(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.requesting {
            return;
        }
        let request = self.request(cx);
        self.requesting = true;
        self.response_summary = "Sending…".into();
        let (send, receive) = async_channel::bounded(1);
        std::thread::spawn(move || {
            let _ = send
                .send_blocking(http_client::execute(request).map_err(|error| error.to_string()));
        });
        cx.spawn_in(window, async move |this, cx| {
            if let Ok(result) = receive.recv().await {
                let _ = this.update_in(cx, |this, window, cx| {
                    this.requesting = false;
                    let text = match result {
                        Ok(response) => {
                            this.response_summary = format!(
                                "{}  ·  {} ms  ·  {} bytes",
                                response.status, response.elapsed_ms, response.bytes
                            );
                            response.text
                        }
                        Err(error) => {
                            this.response_summary = "Request failed".into();
                            error
                        }
                    };
                    this.response
                        .update(cx, |response, cx| response.set_value(text, window, cx));
                    cx.notify();
                });
            }
        })
        .detach();
        cx.notify();
    }
}

fn profile_id(dir: &std::path::Path) -> anyhow::Result<[u8; 16]> {
    let path = dir.join("profile-id");
    if path.exists() {
        return Ok(*uuid::Uuid::parse_str(std::fs::read_to_string(path)?.trim())?.as_bytes());
    }
    let uuid = uuid::Uuid::new_v4();
    use std::io::Write;
    let mut file = tempfile::NamedTempFile::new_in(dir)?;
    write!(file, "{uuid}")?;
    file.as_file().sync_all()?;
    file.persist(path)?;
    Ok(*uuid.as_bytes())
}

fn main() -> anyhow::Result<()> {
    env_logger::Builder::from_env(env_logger::Env::default().default_filter_or("error")).init();
    let dir = session::data_dir();
    if std::env::args().nth(1).as_deref() == Some("mcp") {
        return mcp::bridge(&dir);
    }
    let mut store = session::Store::open(dir.clone())?;
    let (agent_send, agent_receive) = async_channel::bounded(32);
    mcp::start(&dir, agent_send)?;
    // The data store sessions used before Spaces; it becomes the first Space.
    let profile = profile_id(&dir)?;
    let (mut saved, notice) = match store.load(profile) {
        Ok(saved) => (saved, None),
        Err(error) => (
            Session::fresh(profile),
            Some(format!(
                "Recovery unavailable; original session preserved: {error}"
            )),
        ),
    };
    let search = settings::Settings::load(&dir).search;
    let initial = std::env::args()
        .nth(1)
        .map(|url| model::destination(&url, search))
        .transpose()?;
    #[cfg(target_os = "linux")]
    let app = gpui::platform::linux(WindowingModes::X11);
    #[cfg(not(target_os = "linux"))]
    let app = gpui::application();
    let (urls_send, urls_receive) = async_channel::bounded(32);
    app.on_open_urls(move |urls| {
        let _ = urls_send.try_send(urls);
    });
    app.with_assets(assets::Assets).run(move |cx| {
        gpui::init(cx);
        Theme::change(ThemeMode::Light, None, cx);
        let modifier = if cfg!(target_os = "macos") {
            "cmd"
        } else {
            "ctrl"
        };
        cx.bind_keys([
            KeyBinding::new(&format!("{modifier}-t"), NewTab, None),
            KeyBinding::new(&format!("{modifier}-n"), NewWindow, None),
            KeyBinding::new(&format!("{modifier}-shift-n"), NewPrivateTab, None),
            KeyBinding::new(&format!("{modifier}-o"), OpenFile, None),
            KeyBinding::new(&format!("{modifier}-w"), CloseTab, None),
            KeyBinding::new(&format!("{modifier}-shift-w"), CloseWindow, None),
            KeyBinding::new(&format!("{modifier}-shift-t"), ReopenTab, None),
            KeyBinding::new(&format!("{modifier}-l"), FocusAddress, None),
            KeyBinding::new(&format!("{modifier}-shift-c"), CopyUrl, None),
            KeyBinding::new(&format!("{modifier}-["), Back, None),
            KeyBinding::new(&format!("{modifier}-]"), Forward, None),
            KeyBinding::new(&format!("{modifier}-r"), Reload, None),
            // Listed first, so the menu shows them: GPUI can't give a menu
            // item the Tab key, and would arm ⌃T instead.
            KeyBinding::new(&format!("{modifier}-shift-]"), NextTab, None),
            KeyBinding::new(&format!("{modifier}-shift-["), PreviousTab, None),
            KeyBinding::new("ctrl-tab", NextTab, None),
            KeyBinding::new("ctrl-shift-tab", PreviousTab, None),
            KeyBinding::new(&format!("{modifier}-shift-j"), RequestLab, None),
            KeyBinding::new(&format!("{modifier}-y"), ShowHistory, None),
            KeyBinding::new(&format!("{modifier}-,"), ShowSettings, None),
            KeyBinding::new(&format!("{modifier}-alt-i"), Inspect, None),
            KeyBinding::new(&format!("{modifier}-f"), Find, None),
            KeyBinding::new(&format!("{modifier}-g"), FindNext, None),
            KeyBinding::new(&format!("{modifier}-shift-g"), FindPrevious, None),
            KeyBinding::new(&format!("{modifier}-="), ZoomIn, None),
            KeyBinding::new(&format!("{modifier}-+"), ZoomIn, None),
            KeyBinding::new(&format!("{modifier}--"), ZoomOut, None),
            KeyBinding::new(&format!("{modifier}-0"), ActualSize, None),
            KeyBinding::new(&format!("{modifier}-p"), Print, None),
            KeyBinding::new(&format!("{modifier}-q"), Quit, None),
            KeyBinding::new(&format!("{modifier}-shift-l"), ToggleSidebar, None),
            // Text fields bind Esc themselves; this is for the rest of the
            // shell, where it closes History, Settings and the Request Lab.
            KeyBinding::new("escape", gpui::component::input::Escape, None),
            KeyBinding::new(&format!("{modifier}-z"), menu_bar::EditUndo, None),
            KeyBinding::new(&format!("{modifier}-shift-z"), menu_bar::EditRedo, None),
            KeyBinding::new(&format!("{modifier}-m"), menu_bar::Minimize, None),
            KeyBinding::new("cmd-h", menu_bar::Hide, None),
            KeyBinding::new("cmd-alt-h", menu_bar::HideOthers, None),
            KeyBinding::new("ctrl-]", NextSpace, None),
            KeyBinding::new("ctrl-[", PreviousSpace, None),
            // The text field binds Enter, ⇧Enter and ⌘Enter but not ⇧⌘Enter,
            // which opens the address field's entry in a tab in front.
            KeyBinding::new(
                &format!("{modifier}-shift-enter"),
                gpui::component::input::Enter {
                    secondary: true,
                    shift: true,
                },
                Some("Input"),
            ),
        ]);
        cx.bind_keys((1..=9).map(|number| {
            KeyBinding::new(
                &format!("ctrl-{number}"),
                spaces::SwitchSpace { index: number - 1 },
                None,
            )
        }));
        cx.bind_keys((1..=9).map(|number| {
            KeyBinding::new(
                &format!("{modifier}-{number}"),
                menu_bar::SelectTab { index: number - 1 },
                None,
            )
        }));
        let (events, received) = async_channel::bounded(256);
        #[cfg(target_os = "macos")]
        engine::watch_native_clicks(events.clone());
        #[cfg(target_os = "macos")]
        engine::watch_swipes(events.clone());
        updates::start();
        let beside = std::mem::take(&mut saved.windows);
        let restored = spaces::restore_session(saved);
        let shared = windows::Shared::new(store, restored.next_id, events);
        let start = windows::Start {
            main: true,
            spaces: restored.spaces,
            current: restored.current,
            tabs: restored.tabs,
            active: restored.active,
            parked: restored.parked,
            apps: restored.apps,
            notice,
            compact: shared.settings.borrow().compact_sidebar,
            frame: None,
        };
        let main = windows::open(&shared, start, cx).expect("Could not open Browser window");
        if let Some(url) = initial {
            main.update(cx, |this, window, cx| this.navigate(url, window, cx));
        }
        #[cfg(target_os = "macos")]
        shared
            .termination
            .replace(Some(engine::TerminationGuard::install(shared.events.clone())));
        windows::reopen(&shared, beside, cx);
        let router = shared.clone();
        cx.spawn(async move |cx| {
            while let Ok(event) = received.recv().await {
                cx.update(|cx| router.deliver(event, cx));
            }
        })
        .detach();
        let agents = shared.clone();
        cx.spawn(async move |cx| {
            while let Ok(command) = agent_receive.recv().await {
                cx.update(|cx| agents.agent_command(command, cx));
            }
        })
        .detach();
        cx.spawn(async move |cx| {
            while let Ok(urls) = urls_receive.recv().await {
                cx.update(|cx| shared.open_urls(urls, cx));
            }
        })
        .detach();
        cx.activate(true);
    });
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::{START, Tab, folders::child_position};

    /// Tabs as (id, the one it's nested under).
    fn tabs(list: &[(u64, Option<u64>)]) -> Vec<Tab> {
        list.iter()
            .map(|&(id, parent)| {
                let mut tab = Tab::new(id, START.into(), false);
                (tab.parent, tab.opener) = (parent, parent);
                tab
            })
            .collect()
    }

    #[test]
    fn children_open_below_their_opener_in_order() {
        // 1 opened 3 and 4 (and 3 opened 5); 2 is unrelated.
        let list = tabs(&[
            (1, None),
            (3, Some(1)),
            (5, Some(3)),
            (4, Some(1)),
            (2, None),
        ]);
        assert_eq!(child_position(&list, 1), Some(4));
        assert_eq!(child_position(&list, 3), Some(3));
        assert_eq!(child_position(&list, 2), Some(5));
        assert_eq!(child_position(&list, 9), None);
        // A child that isn't next to its opener any more starts a new run.
        let list = tabs(&[(1, None), (2, None), (3, Some(1))]);
        assert_eq!(child_position(&list, 1), Some(1));
    }
}
