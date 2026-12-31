//! The small picture of a page that follows the pointer while its tab is
//! dragged out of a window. A window of its own, since a drag goes anywhere on
//! screen and native pages draw above everything GPUI does.
use block2::RcBlock;
use objc2::{MainThreadMarker, MainThreadOnly, msg_send, rc::Retained};
use objc2_app_kit::{
    NSBackingStoreType, NSColor, NSEvent, NSFloatingWindowLevel, NSFont, NSImage, NSImageScaling,
    NSImageView, NSLineBreakMode, NSTextField, NSView, NSWindow, NSWindowStyleMask,
};
use objc2_foundation::{NSError, NSNumber, NSPoint, NSRect, NSSize, NSString};
use objc2_web_kit::{WKSnapshotConfiguration, WKWebView};

const WIDTH: f64 = 240.;
const TITLE: f64 = 34.;
const PICTURE: f64 = 150.;
const RADIUS: f64 = 12.;

pub struct Ghost(Retained<NSWindow>);

fn color(rgb: u32) -> Retained<NSColor> {
    let part = |shift: u32| f64::from((rgb >> shift) & 0xff) / 255.;
    NSColor::colorWithSRGBRed_green_blue_alpha(part(16), part(8), part(0), 1.)
}

impl Ghost {
    /// At the pointer; the page's picture fills in when WebKit has it.
    pub fn new(title: &str, page: Option<&WKWebView>, ground: u32, ink: u32) -> Option<Self> {
        let mtm = MainThreadMarker::new()?;
        let picture = if page.is_some() { PICTURE } else { 0. };
        let frame = NSRect::new(NSPoint::new(0., 0.), NSSize::new(WIDTH, TITLE + picture));
        let window = unsafe {
            NSWindow::initWithContentRect_styleMask_backing_defer(
                NSWindow::alloc(mtm),
                frame,
                NSWindowStyleMask::Borderless,
                NSBackingStoreType::Buffered,
                false,
            )
        };
        // Rust keeps it; AppKit's default releases it once more on close.
        unsafe { window.setReleasedWhenClosed(false) };
        window.setOpaque(false);
        window.setBackgroundColor(Some(&NSColor::clearColor()));
        window.setHasShadow(true);
        window.setIgnoresMouseEvents(true);
        window.setLevel(NSFloatingWindowLevel);
        window.setAlphaValue(0.94);
        let card = NSView::initWithFrame(NSView::alloc(mtm), frame);
        card.setWantsLayer(true);
        if let Some(layer) = card.layer() {
            layer.setMasksToBounds(true);
            unsafe {
                let _: () = msg_send![&layer, setCornerRadius: RADIUS];
                let _: () = msg_send![&layer, setBackgroundColor: &*color(ground).CGColor()];
            }
        }
        let label = NSTextField::labelWithString(&NSString::from_str(title), mtm);
        label.setFont(Some(&NSFont::systemFontOfSize(13.)));
        label.setTextColor(Some(&color(ink)));
        label.setLineBreakMode(NSLineBreakMode::ByTruncatingTail);
        label.setFrame(NSRect::new(
            NSPoint::new(12., picture + (TITLE - 17.) / 2.),
            NSSize::new(WIDTH - 24., 17.),
        ));
        card.addSubview(&label);
        if let Some(page) = page {
            let view = NSImageView::initWithFrame(
                NSImageView::alloc(mtm),
                NSRect::new(NSPoint::new(0., 0.), NSSize::new(WIDTH, picture)),
            );
            view.setImageScaling(NSImageScaling::ScaleAxesIndependently);
            card.addSubview(&view);
            // The page's top, as much as fits the picture's shape.
            let bounds = page.bounds();
            let high = (bounds.size.width * PICTURE / WIDTH).min(bounds.size.height);
            let config = unsafe { WKSnapshotConfiguration::new(mtm) };
            unsafe {
                config.setRect(NSRect::new(
                    NSPoint::new(0., 0.),
                    NSSize::new(bounds.size.width, high),
                ));
                config.setSnapshotWidth(Some(&NSNumber::new_f64(WIDTH)));
            }
            let done = RcBlock::new(move |image: *mut NSImage, _: *mut NSError| {
                view.setImage(unsafe { image.as_ref() });
            });
            unsafe { page.takeSnapshotWithConfiguration_completionHandler(Some(&config), &done) };
        }
        window.setContentView(Some(&card));
        let ghost = Self(window);
        ghost.follow();
        ghost.0.orderFrontRegardless();
        Some(ghost)
    }

    /// Moves to the pointer, which holds it by its title.
    pub fn follow(&self) {
        let at = NSEvent::mouseLocation();
        let height = self.0.frame().size.height;
        self.0
            .setFrameOrigin(NSPoint::new(at.x - 40., at.y - height + TITLE / 2.));
    }
}

impl Drop for Ghost {
    fn drop(&mut self) {
        self.0.orderOut(None);
    }
}
