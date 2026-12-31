//! The page's WebKit UI delegate, in front of Wry's: opens popups as Gradient
//! pages, closes them when they ask, and asks the user before a site uses the
//! camera, microphone, screen or location, or sends notifications. Wry's own handlers answer
//! synchronously and can't see the frame, so they can't prompt. It also makes
//! WebKit's context menu speak in tabs: Gradient has no "new window" for a
//! link to open in.
use crate::{engine::Event, permissions::Kind};
use async_channel::Sender;
use block2::Block;
use objc2::{
    DefinedClass, MainThreadMarker, MainThreadOnly, define_class, msg_send,
    rc::Retained,
    runtime::{AnyObject, Bool, NSObject, NSObjectProtocol, ProtocolObject, Sel},
};
use objc2_foundation::NSInteger;
use objc2_web_kit::{
    WKFrameInfo, WKMediaCaptureType, WKNavigationAction, WKNavigationType, WKPermissionDecision,
    WKSecurityOrigin, WKUIDelegate, WKWebView, WKWebViewConfiguration, WKWindowFeatures,
};
use objc2::Message;
use objc2_app_kit::{NSEvent, NSEventPhase, NSImage, NSMenu, NSMenuItem, NSUserInterfaceItemIdentification};
use objc2_foundation::{NSString, NSURL};
use std::{
    cell::{Cell, RefCell},
    rc::Rc,
};

/// `WKNavigationAction.buttonNumber` for the middle button. WebKit reports
/// a button mask (left 1, right 2, middle 4), not AppKit's button number.
pub const MIDDLE_BUTTON: NSInteger = 1 << 2;

/// A page WebKit wants opened from this one.
pub struct Opening {
    pub url: String,
    /// ⌘-click or middle-click without ⇧: open behind the current tab.
    pub background: bool,
}

/// Builds the opened page from WebKit's configuration (which carries the
/// opener's process, data store and `window.opener`) and returns its view.
pub type Open = Rc<dyn Fn(&WKWebViewConfiguration, Opening) -> Option<Retained<WKWebView>>>;

pub struct Policy {
    pub id: u64,
    pub events: Sender<Event>,
    pub open: Open,
    pub foreground: gpui::ForegroundExecutor,
}

pub struct Ivars {
    original: Retained<ProtocolObject<dyn WKUIDelegate>>,
    policy: Policy,
    /// The link under the pointer when the context menu opened, for its
    /// "Open Link in New Tab" items. A menu item only keeps a weak target, so
    /// the delegate itself (alive as long as the page) answers them.
    menu_link: RefCell<Option<String>>,
}

/// How far fingers go for a swipe to leave the page, in points.
const SWIPE_BACK: f64 = 90.;

thread_local! {
    /// The page being swiped, and how far, rightward positive. There is one
    /// trackpad and AppKit is on one thread.
    static SWIPE: Cell<(u64, f64)> = const { Cell::new((0, 0.)) };
}

/// The page a finished swipe leaves, and whether that is forward. See
/// `Page::swipe_out`.
pub fn take_swipe() -> Option<(u64, bool)> {
    let (id, travel) = SWIPE.with(|swipe| swipe.replace((0, 0.)));
    (travel.abs() >= SWIPE_BACK).then_some((id, travel < 0.))
}

/// WebKit's identifiers for its "… in New Window" context-menu items
/// (`WKMenuItemIdentifiers.h`).
const OPEN_LINK_IN_NEW_WINDOW: &str = "WKMenuItemIdentifierOpenLinkInNewWindow";
const OPENS_IN_NEW_WINDOW: [&str; 3] = [
    "WKMenuItemIdentifierOpenImageInNewWindow",
    "WKMenuItemIdentifierOpenMediaInNewWindow",
    "WKMenuItemIdentifierOpenFrameInNewWindow",
];

/// WebKit's decision handler, answered exactly once: dropping it denies, so a
/// closed tab or an undelivered prompt never leaves a request hanging.
struct Pending(Option<Box<dyn FnOnce(bool)>>);
impl Pending {
    fn answer(mut self, allow: bool) {
        if let Some(handler) = self.0.take() {
            handler(allow);
        }
    }
}
impl Drop for Pending {
    fn drop(&mut self) {
        if let Some(handler) = self.0.take() {
            handler(false);
        }
    }
}

/// `WKDisplayCapturePermissionDecision` (SPI): deny, or show the system's
/// screen picker.
const DISPLAY_DENY: NSInteger = 0;
const DISPLAY_SCREEN_PROMPT: NSInteger = 1;

fn decision(handler: &Block<dyn Fn(WKPermissionDecision)>) -> Pending {
    let handler = handler.copy();
    Pending(Some(Box::new(move |allow| {
        handler.call((if allow {
            WKPermissionDecision::Grant
        } else {
            WKPermissionDecision::Deny
        },))
    })))
}

define_class!(
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[ivars = Ivars]
    pub struct Site;
    unsafe impl NSObjectProtocol for Site {
        #[unsafe(method(respondsToSelector:))]
        fn responds(&self, selector: Sel) -> bool {
            let own: bool = unsafe { msg_send![super(self), respondsToSelector: selector] };
            own || self.ivars().original.respondsToSelector(selector)
        }
    }
    unsafe impl WKUIDelegate for Site {
        // `method_id` returns the view retained, as WebKit expects; its body
        // must end in the value (no early `return`).
        #[unsafe(method_id(webView:createWebViewWithConfiguration:forNavigationAction:windowFeatures:))]
        unsafe fn create(&self, _view: &WKWebView, configuration: &WKWebViewConfiguration, action: &WKNavigationAction, _features: &WKWindowFeatures) -> Option<Retained<WKWebView>> {
            // The opener's navigation policy already admitted this URL (app
            // links and files never get here); an empty one is a script
            // writing into a blank window.
            let url = unsafe { action.request().URL() }.and_then(|url| url.absoluteString()).map(|url| url.to_string()).filter(|url| !url.is_empty()).unwrap_or_else(|| "about:blank".into());
            let kind = unsafe { action.navigationType() };
            let link = kind == WKNavigationType::LinkActivated;
            let modifiers = unsafe { action.modifierFlags() };
            let background = link
                && (modifiers.contains(objc2_app_kit::NSEventModifierFlags::Command) || unsafe { action.buttonNumber() } == MIDDLE_BUTTON)
                && !modifiers.contains(objc2_app_kit::NSEventModifierFlags::Shift);
            if crate::model::allowed_navigation(&url) {
                (self.ivars().policy.open)(configuration, Opening { url, background })
            } else {
                None
            }
        }

        #[unsafe(method(webViewDidClose:))]
        unsafe fn did_close(&self, _view: &WKWebView) {
            // WebKit lets a script close only a window a script opened, or
            // one with no history to lose, as Safari and Chrome do.
            let _ = self.ivars().policy.events.try_send(Event::Closed(self.ivars().policy.id));
        }

        #[unsafe(method(webView:requestMediaCapturePermissionForOrigin:initiatedByFrame:type:decisionHandler:))]
        unsafe fn media(&self, view: &WKWebView, origin: &WKSecurityOrigin, frame: &WKFrameInfo, kind: WKMediaCaptureType, handler: &Block<dyn Fn(WKPermissionDecision)>) {
            let kinds = match kind {
                WKMediaCaptureType::Camera => vec![Kind::Camera],
                WKMediaCaptureType::Microphone => vec![Kind::Microphone],
                WKMediaCaptureType::CameraAndMicrophone => vec![Kind::Camera, Kind::Microphone],
                _ => Vec::new(),
            };
            self.ask(view, origin, Some(frame), kinds, decision(handler));
        }
    }
    impl Site {
        // WebKit SPI (WKUIDelegatePrivate), as Safari uses: without it, WebKit
        // denies geolocation and screen capture outright.
        #[unsafe(method(_webView:requestGeolocationPermissionForOrigin:initiatedByFrame:decisionHandler:))]
        unsafe fn location(&self, view: &WKWebView, origin: &WKSecurityOrigin, frame: &WKFrameInfo, handler: &Block<dyn Fn(WKPermissionDecision)>) {
            self.ask(view, origin, Some(frame), vec![Kind::Location], decision(handler));
        }

        #[unsafe(method(_webView:requestDisplayCapturePermissionForOrigin:initiatedByFrame:withSystemAudio:decisionHandler:))]
        unsafe fn display(&self, view: &WKWebView, origin: &WKSecurityOrigin, frame: &WKFrameInfo, _audio: Bool, handler: &Block<dyn Fn(NSInteger)>) {
            let handler = handler.copy();
            let pending = Pending(Some(Box::new(move |allow| {
                handler.call((if allow { DISPLAY_SCREEN_PROMPT } else { DISPLAY_DENY },))
            })));
            self.ask(view, origin, Some(frame), vec![Kind::Screen], pending);
        }

        // Only persistent stores get here; WebKit denies private tabs itself.
        #[unsafe(method(_webView:requestNotificationPermissionForSecurityOrigin:decisionHandler:))]
        unsafe fn notifications(&self, view: &WKWebView, origin: &WKSecurityOrigin, handler: &Block<dyn Fn(Bool)>) {
            let handler = handler.copy();
            let pending = Pending(Some(Box::new(move |allow| handler.call((Bool::new(allow),)))));
            self.ask(view, origin, None, vec![Kind::Notifications], pending);
        }

        // WebKit SPI (WKUIDelegatePrivate), as Safari uses to shape its menu.
        // "Open Link in New Window" becomes New Tab and Background Tab, sent
        // the way ⌘-click sends them; the image, video and frame items keep
        // WebKit's action (it reaches `create` and opens a tab) under a name
        // that says so.
        #[unsafe(method_id(_webView:contextMenu:forElement:))]
        unsafe fn context_menu(&self, view: &WKWebView, menu: &NSMenu, element: &AnyObject) -> Retained<NSMenu> {
            self.adapt_menu(view, menu, element);
            menu.retain()
        }

        // WebKit SPI (WKUIDelegatePrivate): sideways swipes the page itself
        // has no use for, while `Page::swipe_out` hands them over.
        #[unsafe(method(_webView:didNotHandleWheelEvent:))]
        unsafe fn unhandled_wheel(&self, view: &WKWebView, event: &NSEvent) {
            self.follow_swipe(view, event);
        }

        #[unsafe(method(gradientOpenLinkInNewTab:))]
        fn open_link_in_new_tab(&self, _sender: Option<&AnyObject>) {
            self.open_menu_link(false);
        }

        #[unsafe(method(gradientOpenLinkInBackgroundTab:))]
        fn open_link_in_background_tab(&self, _sender: Option<&AnyObject>) {
            self.open_menu_link(true);
        }

        #[unsafe(method(forwardingTargetForSelector:))]
        fn forward(&self, _selector: Sel) -> *const AnyObject { &*self.ivars().original as *const _ as *const AnyObject }
    }
);

impl Site {
    fn follow_swipe(&self, view: &WKWebView, event: &NSEvent) {
        let phase = event.phase();
        // While WebKit follows swipes itself, this has none to follow; and
        // after the fingers lift, what still scrolls is no swipe.
        if phase.is_empty() || unsafe { view.allowsBackForwardNavigationGestures() } {
            return;
        }
        let id = self.ivars().policy.id;
        let (x, y) = (event.scrollingDeltaX(), event.scrollingDeltaY());
        SWIPE.with(|swipe| {
            let (page, travel) = swipe.get();
            let so_far = if page != id || phase.contains(NSEventPhase::Began) { 0. } else { travel };
            let x = if x.abs() > y.abs() { x } else { 0. };
            swipe.set((id, so_far + x));
        });
    }

    fn adapt_menu(&self, view: &WKWebView, menu: &NSMenu, element: &AnyObject) {
        let link = link_under_pointer(element).filter(|url| link_may_open(view, url));
        *self.ivars().menu_link.borrow_mut() = link.clone();
        let mtm = MainThreadMarker::new().unwrap();
        let items = menu.itemArray();
        for index in (0..items.count()).rev() {
            let item = items.objectAtIndex(index);
            let identifier = item.identifier().map(|id| id.to_string()).unwrap_or_default();
            // Without the link (the SPI changed), WebKit's own item stays,
            // renamed: its action reaches `create` and opens a tab anyway.
            if identifier == OPEN_LINK_IN_NEW_WINDOW && link.is_some() {
                menu.removeItemAtIndex(index as NSInteger);
                let background = self.menu_item(mtm, "Open Link in Background Tab", "square.on.square", objc2::sel!(gradientOpenLinkInBackgroundTab:));
                let foreground = self.menu_item(mtm, "Open Link in New Tab", "plus.square.on.square", objc2::sel!(gradientOpenLinkInNewTab:));
                menu.insertItem_atIndex(&background, index as NSInteger);
                menu.insertItem_atIndex(&foreground, index as NSInteger);
            } else if identifier == OPEN_LINK_IN_NEW_WINDOW || OPENS_IN_NEW_WINDOW.contains(&identifier.as_str()) {
                let title = item.title().to_string().replace("New Window", "New Tab");
                item.setTitle(&NSString::from_str(&title));
            }
        }
    }

    /// A menu item this delegate answers, with an SF Symbol like WebKit's
    /// own items carry on macOS 26.
    fn menu_item(&self, mtm: MainThreadMarker, title: &str, symbol: &str, action: Sel) -> Retained<NSMenuItem> {
        let item = unsafe {
            NSMenuItem::initWithTitle_action_keyEquivalent(
                NSMenuItem::alloc(mtm),
                &NSString::from_str(title),
                Some(action),
                &NSString::from_str(""),
            )
        };
        unsafe { item.setTarget(Some(self)) };
        let image = NSImage::imageWithSystemSymbolName_accessibilityDescription(&NSString::from_str(symbol), None);
        item.setImage(image.as_deref());
        item
    }

    fn open_menu_link(&self, background: bool) {
        let Some(url) = self.ivars().menu_link.borrow_mut().take() else {
            return;
        };
        let policy = &self.ivars().policy;
        let _ = policy.events.try_send(Event::NewTab {
            id: policy.id,
            url,
            background,
        });
    }

    /// Only the tab's own site may ask. WebKit names the top page's origin
    /// even for an embedded frame's device request, so the frame's own origin
    /// must match too: a frame from elsewhere is denied without a prompt. A
    /// notification request names its own document's origin and no frame.
    fn ask(
        &self,
        view: &WKWebView,
        origin: &WKSecurityOrigin,
        frame: Option<&WKFrameInfo>,
        kinds: Vec<Kind>,
        pending: Pending,
    ) {
        let policy = &self.ivars().policy;
        let site_of = |origin: &WKSecurityOrigin| {
            let (protocol, host, port) = unsafe {
                (
                    origin.protocol().to_string(),
                    origin.host().to_string(),
                    origin.port(),
                )
            };
            u16::try_from(port)
                .ok()
                .and_then(|port| crate::permissions::site(&protocol, &host, port))
        };
        let page = unsafe { view.URL() }
            .and_then(|url| url.absoluteString())
            .and_then(|url| url::Url::parse(&url.to_string()).ok())
            .map(|url| url.origin().ascii_serialization());
        let framed = frame.map(|frame| site_of(&*unsafe { frame.securityOrigin() }));
        let Some(site) = site_of(origin).filter(|site| {
            page.as_ref() == Some(site) && framed.is_none_or(|framed| framed.as_ref() == Some(site))
        }) else {
            return;
        };
        if kinds.is_empty() {
            return;
        }
        let (reply, answer) = async_channel::bounded(1);
        let event = Event::Permission {
            id: policy.id,
            site,
            kinds,
            reply,
        };
        if policy.events.try_send(event).is_err() {
            return;
        }
        policy
            .foreground
            .spawn(async move {
                let allow = answer.recv().await == Ok(true);
                pending.answer(allow);
            })
            .detach();
    }

    pub fn install(view: &WKWebView, policy: Policy) -> Retained<Self> {
        let mtm = MainThreadMarker::new().unwrap();
        unsafe {
            let object = Self::alloc(mtm).set_ivars(Ivars {
                original: view.UIDelegate().expect("Wry installs a UI delegate"),
                policy,
                menu_link: RefCell::new(None),
            });
            let delegate: Retained<Self> = msg_send![super(object), init];
            view.setUIDelegate(Some(ProtocolObject::from_ref(&*delegate)));
            delegate
        }
    }
}

/// The link a context menu was opened on, from WebKit's element info
/// (`_WKContextMenuElementInfo.hitTestResult.absoluteLinkURL`, SPI). `None`
/// when WebKit lacks either selector or there is no link.
fn link_under_pointer(element: &AnyObject) -> Option<String> {
    unsafe {
        let has: bool = msg_send![element, respondsToSelector: objc2::sel!(hitTestResult)];
        if !has {
            return None;
        }
        let result: Option<Retained<AnyObject>> = msg_send![element, hitTestResult];
        let result = result?;
        let has: bool = msg_send![&*result, respondsToSelector: objc2::sel!(absoluteLinkURL)];
        if !has {
            return None;
        }
        let url: Option<Retained<NSURL>> = msg_send![&*result, absoluteLinkURL];
        url?.absoluteString().map(|url| url.to_string())
    }
}

/// What ⌘-click would allow: a web address, or a local file only from a
/// local page.
fn link_may_open(view: &WKWebView, url: &str) -> bool {
    if url.is_empty() || url == "about:blank" || !crate::model::allowed_navigation(url) {
        return false;
    }
    if !crate::model::is_file_url(url) {
        return true;
    }
    let page = unsafe { view.URL() }
        .and_then(|url| url.absoluteString())
        .map(|url| url.to_string());
    crate::model::file_navigation_allowed(url, false, page.as_deref())
}
