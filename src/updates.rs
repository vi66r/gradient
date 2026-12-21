//! Updates, through Sparkle 2 (sparkle-project.org).
//!
//! A release bundle carries `Contents/Frameworks/Sparkle.framework` and names
//! its feed (`SUFeedURL`) and the public half of the key that signs updates
//! (`SUPublicEDKey`) in Info.plist; see scripts/bundle-macos.sh. Sparkle checks
//! the feed once a day, shows its own window when there's an update, checks
//! the download's EdDSA signature and Apple code signature, and swaps the app
//! in place. Development builds and test copies have neither the framework
//! nor a feed, so they never look for updates.
//!
//! The framework is loaded at run time rather than linked, so `cargo run`
//! needs no Sparkle at all.

#[cfg(target_os = "macos")]
mod mac {
    use objc2::rc::{Allocated, Retained};
    use objc2::runtime::{AnyClass, AnyObject};
    use objc2::msg_send;
    use objc2_foundation::{NSBundle, NSString};
    use std::cell::RefCell;

    thread_local! {
        /// Sparkle's `SPUStandardUpdaterController`, alive for the app's life.
        static UPDATER: RefCell<Option<Retained<AnyObject>>> = const { RefCell::new(None) };
    }

    /// Starts the updater, if this bundle has one. Main thread, once.
    pub fn start() {
        if UPDATER.with_borrow(Option::is_some) {
            return;
        }
        let main = NSBundle::mainBundle();
        if main
            .objectForInfoDictionaryKey(&NSString::from_str("SUFeedURL"))
            .is_none()
        {
            return;
        }
        let Some(frameworks) = main.privateFrameworksPath() else {
            return;
        };
        let path = NSString::from_str(&format!("{frameworks}/Sparkle.framework"));
        let Some(sparkle) = NSBundle::bundleWithPath(&path) else {
            log::warn!("This bundle names an update feed but has no Sparkle.framework.");
            return;
        };
        // SAFETY: Sparkle's code is ours to run: it ships inside this signed
        // bundle, and loading it has no other side effects.
        if let Err(error) = unsafe { sparkle.loadAndReturnError() } {
            log::error!("Sparkle didn't load: {}", error.localizedDescription());
            return;
        }
        let Some(class) = AnyClass::get(c"SPUStandardUpdaterController") else {
            log::error!("Sparkle loaded without SPUStandardUpdaterController.");
            return;
        };
        // Starting it schedules the checks; problems show in Sparkle's own
        // window when you check by hand, and otherwise in the log.
        let controller: Option<Retained<AnyObject>> = unsafe {
            let allocated: Allocated<AnyObject> = msg_send![class, alloc];
            msg_send![
                allocated,
                initWithStartingUpdater: true,
                updaterDelegate: std::ptr::null::<AnyObject>(),
                userDriverDelegate: std::ptr::null::<AnyObject>()
            ]
        };
        UPDATER.set(controller);
    }

    /// Whether Gradient ▸ Check for Updates… has anything to do.
    pub fn available() -> bool {
        UPDATER.with_borrow(Option::is_some)
    }

    /// Gradient ▸ Check for Updates…: Sparkle's window, with what it finds.
    pub fn check() {
        UPDATER.with_borrow(|updater| {
            if let Some(updater) = updater {
                let _: () = unsafe {
                    msg_send![&**updater, checkForUpdates: std::ptr::null::<AnyObject>()]
                };
            }
        });
    }
}

#[cfg(target_os = "macos")]
pub use mac::{available, check, start};

#[cfg(not(target_os = "macos"))]
pub fn start() {}

#[cfg(not(target_os = "macos"))]
pub fn available() -> bool {
    false
}

#[cfg(not(target_os = "macos"))]
pub fn check() {}
