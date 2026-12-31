//! Browser windows. The main one holds every Space. Others are opened beside
//! it, by ⌘N or by dragging a tab out: each shows one Space, with tabs of its
//! own, on that Space's data store. A tab is in one window at a time and moves
//! between them live.
//!
//! Each window is a `Browser` of its own (GPUI ties an entity to one window).
//! What they have in common is in `Shared`: the stores, the session file, and
//! the list of windows. Engine events arrive once for the whole app and are
//! handed to the window they're about; see `Shared::deliver`.
//!
//! A window never reads another while either draws or updates itself: what one
//! asks of another it asks through `cx.defer`, or `Shared`.
use crate::layout::Arrangement;
use crate::model::{SavedFolder, SavedWindow, Session};
use crate::*;
use std::cell::{Cell, RefCell};

/// How far past the tab list a tab is dragged before it comes loose.
const LOOSE: f32 = 24.;

/// What every browser window shares.
pub(crate) struct Shared {
    pub ids: engine::Ids,
    pub events: async_channel::Sender<engine::Event>,
    /// Remembered "Allow" answers, per profile and site; never for private tabs.
    pub permissions: RefCell<permissions::Store>,
    pub zooms: RefCell<zoom::Zooms>,
    /// Per-Space browsing history; never the Private Space's.
    pub history: RefCell<history::History>,
    pub settings: RefCell<settings::Settings>,
    /// Installed web extensions, per Space; see `extensions.rs`.
    pub extensions: RefCell<extensions::Store>,
    pub icon_cache: favicon::DiskCache,
    pub store: session::Store,
    /// What the menu bar shows now; see `menu_bar.rs`.
    pub menus: RefCell<Option<menu_bar::MenuState>>,
    #[cfg(target_os = "macos")]
    pub termination: RefCell<Option<engine::TerminationGuard>>,
    /// The browser windows, the one used last at the end.
    open: RefCell<Vec<Open>>,
    keys: Cell<u64>,
    /// Each window's part of the session, as it last saved it.
    pieces: RefCell<HashMap<u64, Piece>>,
}

/// An open browser window.
#[derive(Clone)]
pub(crate) struct Open {
    pub key: u64,
    pub handle: AnyWindowHandle,
    pub browser: WeakEntity<Browser>,
    /// AppKit's number for it.
    pub number: isize,
    /// The one Space it shows; none for the main window, which has them all.
    pub space: Option<[u8; 16]>,
    /// Closed while others stayed open: only the main window, which comes
    /// back with its Spaces and tabs.
    pub hidden: bool,
    /// Its tabs, app windows' too, for the other windows to know of.
    tabs: Vec<u64>,
}

struct Piece {
    main: bool,
    frame: Option<engine::ScreenFrame>,
    session: Session,
}

impl Open {
    pub fn update<R>(
        &self,
        cx: &mut App,
        f: impl FnOnce(&mut Browser, &mut Window, &mut Context<Browser>) -> R,
    ) -> Option<R> {
        let browser = self.browser.upgrade()?;
        self.handle
            .update(cx, |_, window, cx| {
                browser.update(cx, |this, cx| f(this, window, cx))
            })
            .ok()
    }

    fn main(&self) -> bool {
        self.space.is_none()
    }
}

/// Which window an event is for.
enum Home {
    Tab(u64),
    Download(u64),
    /// The one showing a Space, the front one first.
    Space([u8; 16]),
    Window(isize),
    Front,
    Main,
}

impl Shared {
    pub fn new(
        store: session::Store,
        next_id: u64,
        events: async_channel::Sender<engine::Event>,
    ) -> Rc<Self> {
        let dir = store.dir();
        Rc::new(Self {
            ids: engine::Ids::new(Cell::new(next_id)),
            events,
            permissions: RefCell::new(permissions::Store::open(dir)),
            zooms: RefCell::new(zoom::Zooms::load(dir)),
            history: RefCell::new(history::History::new(dir)),
            settings: RefCell::new(settings::Settings::load(dir)),
            extensions: RefCell::new(extensions::Store::open(dir)),
            icon_cache: favicon::DiskCache::new(dir),
            menus: RefCell::new(None),
            #[cfg(target_os = "macos")]
            termination: RefCell::new(None),
            open: RefCell::new(Vec::new()),
            keys: Cell::new(0),
            pieces: RefCell::new(HashMap::new()),
            store,
        })
    }

    /// Every browser window, the one used last first.
    pub fn windows(&self) -> Vec<Open> {
        self.open.borrow().iter().rev().cloned().collect()
    }

    pub fn main(&self) -> Option<Open> {
        self.open.borrow().iter().find(|open| open.main()).cloned()
    }

    /// The one used last of those on screen.
    pub fn front(&self) -> Option<Open> {
        self.windows()
            .into_iter()
            .find(|open| !open.hidden)
            .or_else(|| self.main())
    }

    pub fn find(&self, key: u64) -> Option<Open> {
        self.open
            .borrow()
            .iter()
            .find(|open| open.key == key)
            .cloned()
    }

    fn others(&self, key: u64) -> Vec<Open> {
        self.windows()
            .into_iter()
            .filter(|open| open.key != key)
            .collect()
    }

    /// The window a tab is in, by what each last said of itself.
    pub fn holder(&self, tab: u64) -> Option<Open> {
        self.open
            .borrow()
            .iter()
            .find(|open| open.tabs.contains(&tab))
            .cloned()
    }

    fn change(&self, key: u64, f: impl FnOnce(&mut Open)) {
        if let Some(open) = self
            .open
            .borrow_mut()
            .iter_mut()
            .find(|open| open.key == key)
        {
            f(open);
        }
    }

    /// The window came to the front.
    fn raise(&self, key: u64) {
        let mut open = self.open.borrow_mut();
        if let Some(at) = open.iter().position(|open| open.key == key) {
            let raised = open.remove(at);
            open.push(raised);
        }
    }

    /// Keeps a window's part of the session.
    pub fn publish(&self, key: u64, frame: Option<engine::ScreenFrame>, session: Session) {
        if let Some(open) = self.find(key) {
            let piece = Piece {
                main: open.main(),
                frame,
                session,
            };
            self.pieces.borrow_mut().insert(key, piece);
        }
    }

    /// Writes the session: every window's part of it.
    pub fn save(&self) -> anyhow::Result<()> {
        let pieces = self.pieces.borrow();
        let Some(main) = pieces.values().find(|piece| piece.main) else {
            return Ok(());
        };
        // In the order they're stacked, so they come back that way.
        let extras = self
            .open
            .borrow()
            .iter()
            .filter_map(|open| pieces.get(&open.key))
            .filter(|piece| !piece.main)
            .map(|piece| (piece.frame, piece.session.clone()))
            .collect();
        self.store.save(&compose(main.session.clone(), extras))
    }

    /// Hands an event to the window it's about.
    pub fn deliver(self: &Rc<Self>, event: engine::Event, cx: &mut App) {
        use engine::Event::*;
        use engine::ExtensionEvent as Extension_;
        let home = match event {
            NavigationDecision { id, .. }
            | AppLink { id, .. }
            | Snapshot { id, .. }
            | FindMatches { id, .. }
            | MediaSession { id, .. }
            | Permission { id, .. }
            | NewTab { id, .. }
            | PageBecameDownload { id, .. }
            | Opened { opener: id, .. }
            | DownloadStarted { tab: id, .. }
            | Title(id, _)
            | MediaChanged(id)
            | PageTint(id, ..)
            | Painted(id)
            | Committed(id)
            | Loading(id, ..)
            | Closed(id)
            | OpenFiles(id, _) => Home::Tab(id),
            DownloadEnded { id, .. } => Home::Download(id),
            NativeClick(number, _) => Home::Window(number),
            QuitRequested | Notice(_) => Home::Front,
            Changed => {
                for open in self.windows() {
                    open.update(cx, |_, _, cx| cx.notify());
                }
                return;
            }
            Icon(key, bytes) => {
                for open in self.windows() {
                    let (key, bytes) = (key.clone(), bytes.clone());
                    open.update(cx, |this, _, cx| {
                        this.icon_arrived(key, bytes);
                        cx.notify();
                    });
                }
                return;
            }
            NotificationClicked(identifier) => {
                // The page hears the click either way; its tab comes forward.
                let tab = engine::notification_clicked(&identifier);
                cx.activate(true);
                match tab.and_then(|tab| Some((tab, self.window_with(&Home::Tab(tab), cx)?))) {
                    Some((tab, open)) => {
                        open.update(cx, |this, window, cx| this.show_tab(tab, window, cx));
                    }
                    None => {
                        if let Some(open) = self.front() {
                            open.update(cx, |_, window, _| window.activate_window());
                        }
                    }
                }
                return;
            }
            FingersLifted => {
                let shared = self.clone();
                cx.spawn(async move |cx| {
                    // WebKit reports what the page left unused a moment later.
                    cx.background_executor()
                        .timer(Duration::from_millis(60))
                        .await;
                    cx.update(|cx| {
                        if let Some((id, forward)) = engine::take_swipe()
                            && let Some(open) = shared.window_with(&Home::Tab(id), cx)
                        {
                            open.update(cx, |this, window, cx| {
                                this.swiped(id, forward, window, cx)
                            });
                        }
                    });
                })
                .detach();
                return;
            }
            Extension(ref event) => match event {
                Extension_::ActionsChanged | Extension_::Loaded { .. } => {
                    self.tell_extensions(event, cx);
                    return;
                }
                Extension_::OpenTab { space, .. }
                | Extension_::FocusSpace { space }
                | Extension_::Prompt { space, .. } => Home::Space(*space),
                Extension_::Navigate { tab, .. }
                | Extension_::Activate { tab }
                | Extension_::Close { tab } => Home::Tab(*tab),
                Extension_::Granted { .. } => Home::Main,
            },
        };
        if let Some(open) = self.window_with(&home, cx) {
            open.update(cx, |this, window, cx| this.event(event, window, cx));
        }
    }

    /// Every window draws extensions' buttons; the main one says what failed.
    fn tell_extensions(&self, event: &engine::ExtensionEvent, cx: &mut App) {
        use engine::ExtensionEvent::Loaded;
        for open in self.windows() {
            match event {
                Loaded {
                    space,
                    install,
                    error,
                } => {
                    if error.is_some() && !open.main() {
                        continue;
                    }
                    let event = Loaded {
                        space: *space,
                        install: install.clone(),
                        error: error.clone(),
                    };
                    open.update(cx, |this, window, cx| {
                        this.extension_event(event, window, cx)
                    });
                }
                _ => {
                    open.update(cx, |this, _, cx| {
                        this.refresh_extension_actions();
                        cx.notify();
                    });
                }
            }
        }
    }

    /// The window something is in. What none has goes to the main one, which
    /// answers for it as for a tab that has closed.
    fn window_with(&self, home: &Home, cx: &App) -> Option<Open> {
        let windows = self.windows();
        let holds = |open: &&Open, has: &dyn Fn(&Browser) -> bool| {
            open.browser
                .upgrade()
                .is_some_and(|browser| has(browser.read(cx)))
        };
        let found = match home {
            Home::Tab(id) => windows.iter().find(|open| {
                holds(open, &|this| {
                    this.all_tabs().any(|tab| tab.id == *id) || this.popups.contains_key(id)
                })
            }),
            Home::Download(id) => windows.iter().find(|open| {
                holds(open, &|this| {
                    this.downloads.iter().any(|download| download.id == *id)
                })
            }),
            Home::Space(space) => windows
                .iter()
                .filter(|open| !open.hidden)
                .find(|open| holds(open, &|this| this.current_space().id == *space))
                // The Private Space is one window's own.
                .or_else(|| {
                    windows.iter().find(|open| {
                        holds(open, &|this| {
                            this.spaces
                                .iter()
                                .any(|own| own.private && own.id == *space)
                        })
                    })
                }),
            Home::Window(number) => return windows.into_iter().find(|open| open.number == *number),
            Home::Front => return self.front(),
            Home::Main => None,
        };
        found.cloned().or_else(|| self.main())
    }

    /// An agent's request goes to the window with the tab it names.
    pub fn agent_command(&self, command: mcp::Command, cx: &mut App) {
        let tab = command.args["tab_id"].as_u64();
        let open = match tab {
            Some(tab) => self.window_with(&Home::Tab(tab), cx),
            None => self.front(),
        };
        if let Some(open) = open {
            open.update(cx, |this, window, cx| {
                this.agent_command(command, window, cx)
            });
        }
    }

    /// Web links from other apps, or files opened with Gradient from Finder.
    pub fn open_urls(&self, urls: Vec<String>, cx: &mut App) {
        let Some(front) = self.front() else {
            return;
        };
        front.update(cx, |this, window, cx| {
            for url in urls {
                if mcp::origin(&url).is_some() || model::is_file_url(&url) {
                    this.new_tab(url, false, window, cx);
                }
            }
        });
    }

    /// Tells every window's tabs to the extensions of the Spaces they're in.
    fn sync_extension_tabs(&self, cx: &App) {
        let browsers: Vec<Entity<Browser>> = self
            .windows()
            .iter()
            .filter_map(|open| open.browser.upgrade())
            .collect();
        let browsers: Vec<&Browser> = browsers.iter().map(|browser| browser.read(cx)).collect();
        let mut told = HashSet::new();
        for space in browsers.iter().flat_map(|this| &this.spaces) {
            if !told.insert(space.id) {
                continue;
            }
            // The front window's tab is the one in front.
            let active = browsers
                .iter()
                .find(|this| this.current_space().id == space.id)
                .or_else(|| {
                    browsers
                        .iter()
                        .find(|this| this.parked.contains_key(&space.id))
                })
                .and_then(|this| this.active_in(space.id));
            let tabs = browsers
                .iter()
                .flat_map(|this| this.extension_tabs(space.id));
            engine::sync_extension_tabs(space.id, tabs, active);
        }
    }
}

/// The session file's: the main window's Spaces, and the other windows with
/// something in them. Their app windows are their Space's.
fn compose(mut main: Session, extras: Vec<(Option<engine::ScreenFrame>, Session)>) -> Session {
    for (frame, piece) in extras {
        let Some(space) = piece.spaces.into_iter().next() else {
            continue;
        };
        let Some(home) = main.spaces.iter_mut().find(|home| home.id == space.id) else {
            continue;
        };
        home.apps.extend(space.apps);
        if space.tabs.iter().any(|tab| tab.url != START) {
            main.windows.push(SavedWindow {
                space: space.id,
                frame,
                layout: space.layout,
                folders: space.folders,
                tabs: space.tabs,
                active: space.active,
            });
        }
    }
    main
}

/// What a browser window opens with.
pub(crate) struct Start {
    pub main: bool,
    pub spaces: Vec<spaces::Space>,
    pub current: usize,
    pub tabs: Vec<Tab>,
    pub active: usize,
    pub parked: HashMap<[u8; 16], spaces::Parked>,
    /// App windows to reopen.
    pub apps: Vec<([u8; 16], model::SavedApp)>,
    pub notice: Option<String>,
    pub compact: bool,
    pub frame: Option<engine::ScreenFrame>,
}

/// Opens a browser window.
pub(crate) fn open(shared: &Rc<Shared>, start: Start, cx: &mut App) -> anyhow::Result<Open> {
    let shared = shared.clone();
    let frame = start
        .frame
        .map(|[x, y, width, height]| [x, y, width.max(880.), height.max(600.)]);
    let place = frame.and_then(engine::placement);
    let options = WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(match place {
            Some((_, bounds)) => bounds,
            None => Bounds::centered(None, size(px(1240.), px(820.)), cx),
        })),
        display_id: place.map(|(display, _)| display),
        window_min_size: Some(size(px(880.), px(600.))),
        titlebar: Some(TitlebarOptions {
            title: Some("Gradient".into()),
            appears_transparent: true,
            traffic_light_position: Some(ui::lights_at(ui::card_top())),
        }),
        // The shell draws its own titlebar: the toolbar and the sidebar's top
        // row move the window themselves, so controls inside the titlebar band
        // never start a native drag.
        app_owns_titlebar_drag: true,
        // GPUI draws transparently over the system sidebar material
        // (engine::install_backdrop); the page panel stays opaque.
        window_background: WindowBackgroundAppearance::Transparent,
        ..Default::default()
    };
    let registry = shared.clone();
    let (handle, _) = gpui::open_window(options, cx, move |window, cx| {
        cx.new(|cx| Browser::new(shared, start, window, cx))
    })?;
    // GPUI puts it a point off, which would add up from launch to launch.
    if let Some(frame) = frame
        && let Ok(go) = handle.update(cx, |_, window, _| engine::move_window(window, frame))
    {
        cx.spawn(async move |_| go()).detach();
    }
    let open = registry
        .windows()
        .into_iter()
        .find(|open| open.handle == handle);
    open.ok_or_else(|| anyhow::anyhow!("The window closed again."))
}

/// Opens the windows saved with the session, beside the main one.
pub(crate) fn reopen(shared: &Rc<Shared>, saved: Vec<SavedWindow>, cx: &mut App) {
    for saved in saved {
        let Some(home) = shared.main().and_then(|main| main.browser.upgrade()) else {
            return;
        };
        let start = home.read(cx).start_saved(saved);
        if let Some(start) = start
            && let Err(error) = open(shared, start, cx)
        {
            log::error!("A window didn’t reopen: {error}");
        }
    }
    // The main window stays in front, as it was opened.
    if let Some(main) = shared.main() {
        main.update(cx, |_, window, _| window.activate_window());
    }
}

/// A tab dragged clear of its list, and what follows the pointer meanwhile.
pub(crate) struct Torn {
    id: u64,
    ghost: Option<engine::Ghost>,
}

/// Whether the pointer has left the tab list, `width` across in the sidebar
/// or along the top of the window.
fn clear_of_list(
    arrangement: Arrangement,
    width: f32,
    at: Point<Pixels>,
    window: Size<Pixels>,
) -> bool {
    let (x, y) = (f32::from(at.x), f32::from(at.y));
    let (wide, high) = match arrangement {
        Arrangement::Top => (f32::from(window.width), ui::CONTROL_ZONE),
        _ => (width, f32::from(window.height)),
    };
    !(-LOOSE..=wide + LOOSE).contains(&x) || !(-LOOSE..=high + LOOSE).contains(&y)
}

/// Where a tab goes that leaves its window.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Destination {
    /// A window of its own, under the pointer if it was dragged there.
    New {
        dropped: Option<[f32; 2]>,
    },
    Window(u64),
}

impl Browser {
    /// Adds a window to the list as it opens. `None` for the main one's Space.
    pub(crate) fn enlist(
        shared: &Shared,
        space: Option<[u8; 16]>,
        window: &Window,
        cx: &Context<Self>,
    ) -> u64 {
        let key = shared.keys.get() + 1;
        shared.keys.set(key);
        shared.open.borrow_mut().push(Open {
            key,
            handle: window.window_handle(),
            browser: cx.weak_entity(),
            number: engine::window_number(window),
            space,
            hidden: false,
            tabs: Vec::new(),
        });
        key
    }

    pub(crate) fn is_main(&self) -> bool {
        self.main
    }

    /// Tells the other windows which tabs are here. Called on every render.
    pub(crate) fn publish_tabs(&self) {
        let tabs = self.all_tabs().map(|tab| tab.id).collect();
        self.shared.change(self.key, |open| open.tabs = tabs);
    }

    /// Names the window after its page, for the Window menu and Mission
    /// Control. A private page's title stays in the window.
    pub(crate) fn title_window(&mut self, window: &mut Window) {
        let title = match &self.tabs[self.active].saved.title {
            _ if self.current_space().private => "Private",
            title if title.is_empty() => "Gradient",
            title => title,
        };
        if self.titled != title {
            self.titled = title.to_owned();
            window.set_window_title(&self.titled);
        }
    }

    /// Whether the app holds as many tabs as it saves.
    pub(crate) fn full(&self) -> bool {
        let others = self.shared.others(self.key);
        self.all_tabs().count() + others.iter().map(|open| open.tabs.len()).sum::<usize>() >= 1000
    }

    /// Hands in this window's part of the session.
    pub(crate) fn publish_session(&self) {
        self.shared
            .publish(self.key, self.frame, self.session_snapshot());
    }

    /// The other windows a tab of this one can go to, by the tab they show.
    pub(crate) fn windows_for_tabs(&self, cx: &App) -> Vec<(u64, String)> {
        let space = self.current_space().id;
        self.shared
            .others(self.key)
            .iter()
            .filter(|open| !open.hidden && open.space.is_none_or(|own| own == space))
            .filter_map(|open| {
                let browser = open.browser.upgrade()?;
                let browser = browser.read(cx);
                let title = &browser.tabs[browser.active].saved.title;
                Some((open.key, title.chars().take(60).collect()))
            })
            .collect()
    }

    /// Runs `f` in every other window, once this update is done.
    pub(crate) fn tell_others(
        &self,
        cx: &mut App,
        f: impl Fn(&mut Browser, &mut Window, &mut Context<Browser>) + 'static,
    ) {
        let others = self.shared.others(self.key);
        if others.is_empty() {
            return;
        }
        cx.defer(move |cx| {
            for open in &others {
                open.update(cx, &f);
            }
        });
    }

    /// Runs `f` in the main window, once this update is done.
    pub(crate) fn tell_main(
        &self,
        cx: &mut App,
        f: impl FnOnce(&mut Browser, &mut Window, &mut Context<Browser>) + 'static,
    ) {
        if let Some(main) = self.shared.main() {
            cx.defer(move |cx| {
                main.update(cx, f);
            });
        }
    }

    /// Something every window shows changed (settings, permissions).
    pub(crate) fn refresh_others(&self, cx: &mut App) {
        self.tell_others(cx, |_, _, cx| cx.notify());
    }

    /// The other windows' browsers, for reading outside of drawing.
    pub(crate) fn other_browsers(&self) -> Vec<Entity<Browser>> {
        self.shared
            .others(self.key)
            .iter()
            .filter_map(|open| open.browser.upgrade())
            .collect()
    }

    /// Called on every render: extensions hear of every window's tabs. With
    /// one window its own are all there are.
    pub(crate) fn sync_extensions(&self, cx: &mut App) {
        if self.shared.others(self.key).is_empty() {
            for space in &self.spaces {
                let tabs = self.extension_tabs(space.id);
                engine::sync_extension_tabs(space.id, tabs, self.active_in(space.id));
            }
            return;
        }
        let shared = self.shared.clone();
        cx.defer(move |cx| shared.sync_extension_tabs(cx));
    }

    fn tabs_in(&self, space: [u8; 16]) -> (&[Tab], usize) {
        if space == self.current_space().id {
            (&self.tabs, self.active)
        } else {
            self.parked
                .get(&space)
                .map_or((&[], 0), |parked| (&parked.tabs, parked.active))
        }
    }

    fn active_in(&self, space: [u8; 16]) -> Option<u64> {
        let (tabs, active) = self.tabs_in(space);
        tabs.get(active).map(|tab| tab.id)
    }

    fn extension_tabs(&self, space: [u8; 16]) -> impl Iterator<Item = engine::ExtensionTab<'_>> {
        self.tabs_in(space)
            .0
            .iter()
            .map(|tab| engine::ExtensionTab {
                id: tab.id,
                page: tab.page.as_deref(),
                title: &tab.saved.title,
                url: (tab.saved.url != START).then_some(tab.saved.url.as_str()),
                loading: tab.loading,
            })
    }

    /// The window came forward or stepped back.
    pub(crate) fn activation_changed(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if window.is_window_active() {
            self.shared.raise(self.key);
            let number = engine::window_number(window);
            self.shared.change(self.key, |open| open.number = number);
            self.unhide(window, cx);
        }
        cx.notify();
    }

    /// The main window, closed while others stayed open, comes back: its
    /// pages went, so the one in front loads again.
    fn unhide(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let hidden = self.shared.find(self.key).is_some_and(|open| open.hidden);
        if hidden {
            self.shared.change(self.key, |open| open.hidden = false);
            self.activate(self.active, window, cx);
        }
    }

    pub(crate) fn show_window(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.unhide(window, cx);
        window.activate_window();
    }

    /// Brings a tab of this window to the front, and the window with it.
    pub(crate) fn show_tab(&mut self, id: u64, window: &mut Window, cx: &mut Context<Self>) {
        if self.app(id).is_some() {
            self.show_app(id, cx);
            return;
        }
        if let Some(space) = self.space_of(id) {
            self.switch_space(space, window, cx);
        }
        if let Some(index) = self.tabs.iter().position(|tab| tab.id == id) {
            self.activate(index, window, cx);
        }
        self.show_window(window, cx);
    }

    /// Brings a tab of another window to the front.
    pub(crate) fn show_elsewhere(&self, id: u64, cx: &mut App) {
        if let Some(open) = self.shared.holder(id).filter(|open| open.key != self.key) {
            cx.defer(move |cx| {
                open.update(cx, |this, window, cx| this.show_tab(id, window, cx));
            });
        }
    }

    /// A swipe on tab `id` that the page had no use for.
    fn swiped(&mut self, id: u64, forward: bool, window: &mut Window, cx: &mut Context<Self>) {
        let leaves = forward || self.back_to(self.active).is_some();
        if self.tabs[self.active].id == id && leaves {
            self.history(forward, window, cx);
        }
    }

    /// The Space this window's regular tabs are in.
    fn regular_space(&self) -> Option<&spaces::Space> {
        let current = self.current_space();
        if !current.private {
            return Some(current);
        }
        self.spaces
            .iter()
            .find(|space| Some(space.id) == self.before_private)
            .or_else(|| self.spaces.iter().find(|space| !space.private))
    }

    /// A window beside this one, in the same Space and layout.
    fn start_beside(
        &self,
        tabs: Vec<Tab>,
        folders: Vec<SavedFolder>,
        frame: Option<engine::ScreenFrame>,
    ) -> Option<Start> {
        let space = self.regular_space()?;
        Some(Start {
            main: false,
            spaces: vec![spaces::Space {
                id: space.id,
                name: space.name.clone(),
                color: space.color,
                private: false,
                layout: space.layout,
                folders,
            }],
            current: 0,
            tabs,
            active: 0,
            parked: HashMap::new(),
            apps: Vec::new(),
            notice: None,
            compact: self.compact,
            frame,
        })
    }

    /// A window saved with the session, if its Space is still here.
    fn start_saved(&self, saved: SavedWindow) -> Option<Start> {
        let home = saved.profile()?;
        let space = self
            .spaces
            .iter()
            .find(|space| space.id == home && !space.private)?;
        let mut next = self.ids.get();
        let (tabs, active) =
            spaces::restore_tabs(saved.tabs, saved.active, &saved.folders, &mut next);
        self.ids.set(next);
        Some(Start {
            main: false,
            spaces: vec![spaces::Space {
                id: space.id,
                name: space.name.clone(),
                color: space.color,
                private: false,
                layout: saved.layout,
                folders: saved.folders,
            }],
            current: 0,
            tabs,
            active,
            parked: HashMap::new(),
            apps: Vec::new(),
            notice: None,
            compact: self.compact,
            frame: saved.frame,
        })
    }

    /// ⌘N: a window with a blank tab, in this one's Space. While the main
    /// window is closed, that one comes back instead.
    pub(crate) fn new_window(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.shared.main().is_some_and(|main| main.hidden) {
            self.tell_main(cx, |main, window, cx| {
                main.show_window(window, cx);
                main.new_tab(START.into(), false, window, cx);
            });
            return;
        }
        let tab = Tab::new(engine::next_id(&self.ids), START.into(), false);
        let frame = engine::screen_frame(window).map(|[x, y, w, h]| [x + 24., y - 24., w, h]);
        if let Some(start) = self.start_beside(vec![tab], Vec::new(), frame) {
            self.open_beside(start, cx);
        }
    }

    fn open_beside(&self, start: Start, cx: &mut App) {
        let shared = self.shared.clone();
        cx.defer(move |cx| {
            if let Err(error) = open(&shared, start, cx) {
                log::error!("Opening a window: {error}");
                shared.deliver(
                    engine::Event::Notice(format!("Couldn’t open a window: {error}")),
                    cx,
                );
            }
        });
    }

    /// Whether a tab may go to a window of its own: not the only one of a
    /// window that shows nothing else, nor a private one, whose website data
    /// is its window's.
    pub(crate) fn may_leave(&self, index: usize) -> bool {
        let whole = index == 0 && folders::family_end(&self.tabs, 0) == self.tabs.len();
        !self.tabs[index].private && (self.main || !whole)
    }

    /// Moves a tab, its family with it, to another window. Its pages move
    /// live.
    pub(crate) fn send_tab(
        &mut self,
        id: u64,
        to: Destination,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(index) = self.tabs.iter().position(|tab| tab.id == id) else {
            return;
        };
        if self.tabs[index].private {
            self.notice = Some("Private tabs stay in the window they’re in.".into());
            cx.notify();
            return;
        }
        let space = self.current_space().id;
        // A window shows its own Space only; the main one has them all.
        let target = match to {
            Destination::Window(key) => self
                .shared
                .find(key)
                .filter(|open| open.key != self.key)
                .filter(|open| open.space.is_none_or(|own| own == space)),
            Destination::New { .. } => None,
        };
        let frame = engine::screen_frame(window).map(|[x, y, width, height]| match to {
            // The pointer holds the tab where it will be in the new window.
            Destination::New {
                dropped: Some([at_x, at_y]),
            } => {
                let (left, top) = match self.arrangement() {
                    Arrangement::Top => (200., 22.),
                    _ => (100., 112.),
                };
                [at_x - left, at_y + top - height, width, height]
            }
            _ => [x + 24., y - 24., width, height],
        });
        if target.is_none() && !self.may_leave(index) {
            // It's all this window has: the window itself moves.
            if let (Destination::New { dropped: Some(_) }, Some(frame)) = (to, frame) {
                let go = engine::move_window(window, frame);
                cx.spawn(async move |_, _| go()).detach();
            }
            return;
        }
        let tabs = self.lift(index);
        match target {
            Some(target) => cx.defer(move |cx| {
                target.update(cx, |this, window, cx| this.receive(space, tabs, window, cx));
            }),
            None => {
                if let Some(start) = self.start_beside(tabs, Vec::new(), frame) {
                    self.open_beside(start, cx);
                }
            }
        }
        if self.tabs.is_empty() {
            self.emptied(window, cx);
        } else {
            self.activate(self.active, window, cx);
        }
        self.save();
        cx.notify();
    }

    /// Takes a tab and its family out of the list, loose. What's left may be
    /// nothing; else `active` is the tab that takes over.
    fn lift(&mut self, index: usize) -> Vec<Tab> {
        let end = folders::family_end(&self.tabs, index);
        let (folder, parent) = (self.tabs[index].saved.folder, self.tabs[index].parent);
        if self
            .finding
            .is_some_and(|id| self.tabs[index..end].iter().any(|tab| tab.id == id))
        {
            self.end_find();
        }
        self.close_suggestions();
        let mut family: Vec<Tab> = self.tabs.drain(index..end).collect();
        family[0].parent = None;
        for tab in &mut family {
            tab.saved.folder = None;
        }
        if (index..end).contains(&self.active) {
            self.active = folders::after_closing(&self.tabs, index, parent, folder, None);
        } else if self.active >= end {
            self.active -= end - index;
        }
        family
    }

    /// Tabs from another window, the first of them to the front.
    fn receive(
        &mut self,
        space: [u8; 16],
        tabs: Vec<Tab>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (Some(at), Some(front)) = (
            self.spaces.iter().position(|own| own.id == space),
            tabs.first().map(|tab| tab.id),
        ) else {
            return;
        };
        self.switch_space(at, window, cx);
        for page in tabs.iter().filter_map(|tab| tab.page.as_ref()) {
            page.adopt(window, true);
        }
        // A lone blank tab gives way, as it does to a new one.
        let blank = self.tabs.len() == 1 && self.tabs[0].saved.url == START;
        let index = if blank {
            self.tabs.clear();
            self.active = 0;
            0
        } else {
            self.place(folders::Place::Fresh).index
        };
        self.tabs.splice(index..index, tabs);
        self.arrange_tabs();
        let index = self
            .tabs
            .iter()
            .position(|tab| tab.id == front)
            .unwrap_or(0);
        self.activate(index, window, cx);
        self.show_window(window, cx);
        self.save();
    }

    /// The last tab has gone. The main window goes on with a blank one, any
    /// other closes.
    pub(crate) fn emptied(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.main || self.current_space().private {
            self.new_tab(START.into(), false, window, cx);
        } else {
            self.dissolve(window, cx);
        }
    }

    /// The close button, or closing the last tab of a window that isn't the
    /// main one. Closing the only window on screen quits, as it always has.
    pub(crate) fn close_window(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let alone = self.shared.others(self.key).iter().all(|open| open.hidden);
        let action = if alone {
            lifecycle::Discard::Quit
        } else {
            let parked = self.parked.values().flat_map(|parked| &parked.tabs);
            lifecycle::Discard::CloseWindow {
                ids: self.tabs.iter().chain(parked).map(|tab| tab.id).collect(),
            }
        };
        self.request_discard(action, window, cx);
    }

    pub(crate) fn close_window_unchecked(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.main {
            self.dissolve(window, cx);
            return;
        }
        // Its Spaces and tabs stay for when it comes back; the pages rest.
        self.closing = true;
        self.leave_private(window, cx);
        self.closing = false;
        self.end_find();
        let parked = self
            .parked
            .values_mut()
            .flat_map(|parked| parked.tabs.iter_mut());
        for tab in self.tabs.iter_mut().chain(parked) {
            tab.rest();
        }
        self.shared.change(self.key, |open| open.hidden = true);
        let hide = engine::hide_window(window);
        cx.spawn(async move |_, _| hide()).detach();
        self.save();
        cx.notify();
    }

    /// Closes a window that isn't the main one, which takes over what's left:
    /// its tabs, to reopen; its app windows; its downloads.
    fn dissolve(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.closing {
            return;
        }
        self.closing = true;
        self.leave_private(window, cx);
        self.end_find();
        let space = self.current_space().id;
        let mut closed = std::mem::take(&mut self.closed);
        // Reopening starts with the last of them, and each goes on top.
        let blank = Tab::new(engine::next_id(&self.ids), START.into(), false);
        let tabs = std::mem::replace(&mut self.tabs, vec![blank]);
        self.active = 0;
        closed.extend(
            tabs.into_iter()
                .filter(|tab| tab.saved.url != START)
                .map(|tab| folders::Closed {
                    saved: SavedTab {
                        folder: None,
                        folded: false,
                        ..tab.saved
                    },
                    index: 0,
                    parent: None,
                }),
        );
        let (apps, downloads) = (
            std::mem::take(&mut self.apps),
            std::mem::take(&mut self.downloads),
        );
        self.shared
            .open
            .borrow_mut()
            .retain(|open| open.key != self.key);
        self.shared.pieces.borrow_mut().remove(&self.key);
        self.shared.menus.replace(None);
        let bare = self.shared.windows().iter().all(|open| open.hidden);
        self.tell_main(cx, move |main, window, cx| {
            main.take_over(space, closed, apps, downloads, window, cx);
            if bare {
                main.show_window(window, cx);
            }
        });
        window.remove_window();
    }

    fn take_over(
        &mut self,
        space: [u8; 16],
        closed: Vec<folders::Closed>,
        apps: Vec<apps::AppPage>,
        downloads: Vec<downloads::Download>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.current_space().id == space {
            closed
                .into_iter()
                .for_each(|closed| self.remember_closed(closed));
        } else if let Some(parked) = self.parked.get_mut(&space) {
            parked.closed.extend(closed);
            let extra = parked.closed.len().saturating_sub(folders::MAX_CLOSED);
            parked.closed.drain(..extra);
        }
        self.adopt_apps(apps, window, cx);
        self.adopt_downloads(downloads, cx);
        self.save();
        cx.notify();
    }

    /// A Space was deleted in the main window: this one showed it.
    pub(crate) fn space_deleted(
        &mut self,
        space: [u8; 16],
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.main || !self.spaces.iter().any(|own| own.id == space) {
            return;
        }
        // Nothing of it is kept.
        self.closing = true;
        self.leave_private(window, cx);
        self.closing = false;
        self.closed.clear();
        self.close_space_apps(space, cx);
        self.tabs.truncate(1);
        self.active = 0;
        self.tabs[0].rest();
        self.tabs[0].saved.url = START.into();
        self.dissolve(window, cx);
    }

    /// A Space was renamed or got another color in some window.
    pub(crate) fn announce_space(&self, index: usize, cx: &mut App) {
        let space = &self.spaces[index];
        let (id, name, color) = (space.id, space.name.clone(), space.color);
        self.tell_others(cx, move |this, _, cx| {
            if let Some(space) = this.spaces.iter_mut().find(|space| space.id == id) {
                (space.name, space.color) = (name.clone(), color);
                this.dirty = true;
                cx.notify();
            }
        });
    }

    /// The pointer moved with a tab: past the list, the tab comes loose and
    /// its page's picture follows; back over it, the tab is only being moved.
    pub(crate) fn tear(
        &mut self,
        event: &DragMoveEvent<ui::DraggedTab>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let dragged = event.drag(cx);
        let (id, veil) = (dragged.id, dragged.loose.clone());
        let [width, ..] = self.chrome.get();
        let away = clear_of_list(
            self.arrangement(),
            width,
            event.event.position,
            window.viewport_size(),
        );
        let Some(tab) = self.tabs.iter().find(|tab| tab.id == id) else {
            return;
        };
        let away = away && !tab.private;
        veil.set(away);
        if !away {
            if self.torn.take().is_some() {
                cx.notify();
            }
            return;
        }
        if let Some(torn) = &self.torn {
            if let Some(ghost) = &torn.ghost {
                ghost.follow();
            }
            return;
        }
        let at = self.tabs.iter().position(|tab| tab.id == id).unwrap_or(0);
        let more = folders::family_end(&self.tabs, at) - at - 1;
        let title = match more {
            0 => tab.saved.title.clone(),
            more => format!("{} and {more} more", tab.saved.title),
        };
        let p = ui::palette(self.dark);
        let ghost = engine::Ghost::new(&title, tab.page.as_deref(), p.selected, p.ink);
        self.dragging = Some(id);
        self.torn = Some(Torn { id, ghost });
        cx.notify();
    }

    /// The button came up while a tab was loose: over another window it joins
    /// that one, else it gets one of its own there.
    pub(crate) fn drop_torn(
        &mut self,
        at: Point<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(Torn { id, ghost }) = self.torn.take() else {
            return;
        };
        drop(ghost);
        self.dragging = None;
        let (at, under) = engine::window_under(window, at);
        let over = self
            .shared
            .others(self.key)
            .into_iter()
            .find(|open| !open.hidden && open.number == under);
        let to = match over {
            Some(open) if open.space.is_none_or(|own| own == self.current_space().id) => {
                Destination::Window(open.key)
            }
            _ => Destination::New { dropped: Some(at) },
        };
        self.send_tab(id, to, window, cx);
        cx.notify();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::SavedTab;

    fn tab(url: &str) -> SavedTab {
        SavedTab {
            url: url.into(),
            title: "Page".into(),
            ..Default::default()
        }
    }

    fn piece(space: [u8; 16], url: &str) -> Session {
        let mut session = Session::fresh(space);
        session.spaces[0].tabs = vec![tab(url)];
        session
    }

    #[core::prelude::v1::test]
    fn the_session_holds_every_window_with_something_in_it() {
        let mut beside = piece([7; 16], "https://example.com/");
        beside.spaces[0].apps.push(model::SavedApp {
            tab: tab("https://a.com/"),
            frame: None,
        });
        let frame = Some([1., 2., 900., 700.]);
        let session = compose(
            piece([7; 16], "https://main.com/"),
            vec![
                (frame, beside),
                (None, piece([7; 16], START)),
                // Its Space has just been deleted.
                (None, piece([9; 16], "https://b.com/")),
            ],
        );
        session.validate().unwrap();
        assert_eq!(session.spaces.len(), 1);
        assert_eq!(session.spaces[0].tabs[0].url, "https://main.com/");
        assert_eq!(session.spaces[0].apps.len(), 1);
        assert_eq!(session.windows.len(), 1);
        assert_eq!(session.windows[0].frame, frame);
        assert_eq!(session.windows[0].tabs[0].url, "https://example.com/");
    }

    #[core::prelude::v1::test]
    fn a_tab_comes_loose_only_well_clear_of_its_list() {
        let window = size(px(1200.), px(800.));
        let loose = |arrangement, x: f32, y: f32| {
            clear_of_list(arrangement, 248., point(px(x), px(y)), window)
        };
        // Along the sidebar, to its foot, and a little past its edge.
        assert!(!loose(Arrangement::Sidebar, 100., 790.));
        assert!(!loose(Arrangement::Sidebar, 260., 300.));
        assert!(loose(Arrangement::Sidebar, 300., 300.));
        assert!(loose(Arrangement::Sidebar, -40., 300.));
        assert!(loose(Arrangement::Sidebar, 100., 840.));
        // Along the strip, not down over the page.
        assert!(!loose(Arrangement::Top, 1100., 20.));
        assert!(!loose(Arrangement::Top, 600., 60.));
        assert!(loose(Arrangement::Top, 600., 120.));
        assert!(loose(Arrangement::Top, 600., -30.));
    }
}
