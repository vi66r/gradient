//! The page card's glow while its tab is shared with agents: an accent
//! hairline along the card's edge and a soft halo off it, breathing faintly
//! and as strong on every side and corner. Core Animation draws and animates
//! it beside the page, so the pulse costs the app nothing; GPUI would have to
//! redraw the window for every frame of it.
use objc2::{
    DefinedClass, MainThreadMarker, MainThreadOnly, define_class, msg_send,
    rc::Retained,
    runtime::{AnyClass, AnyObject},
};
use objc2_app_kit::{NSAutoresizingMaskOptions, NSBezierPath, NSColor, NSView};
use objc2_foundation::{NSNumber, NSPoint, NSRect, NSSize, NSString};
use std::cell::Cell;

/// How far the glow's view reaches beyond the card.
const REACH: f64 = 24.;
/// The halo's strength, softness, and how far off the edge it's at half of
/// that strength. It fades out within the card's margin, the least room any
/// side has: reaching further, it would be cut off by the window on three
/// sides and not on the fourth.
const HALO: f32 = 0.8;
const SOFT: f64 = 2.6;
const SPREAD: f64 = 3.;
/// One breath, in and out.
const BREATH: f64 = 2.4;

define_class!(
    #[unsafe(super(NSView))]
    #[thread_kind = MainThreadOnly]
    #[ivars = Cell<Option<Shape>>]
    pub struct Glow;

    impl Glow {
        /// Purely visual: clicks, scrolls and hovers reach what's beneath.
        #[unsafe(method(hitTest:))]
        fn hit_test(&self, _point: NSPoint) -> *mut NSView {
            std::ptr::null_mut()
        }

        /// AppKit resizes the glow with its window, in the same step as the
        /// page; what's drawn follows at once.
        #[unsafe(method(setFrameSize:))]
        fn set_frame_size(&self, size: NSSize) {
            let _: () = unsafe { msg_send![super(self), setFrameSize: size] };
            self.draw();
        }
    }
);

fn class(name: &std::ffi::CStr) -> &'static AnyClass {
    AnyClass::get(name).expect("QuartzCore is linked by AppKit")
}

/// The shape of what glows.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Shape {
    /// Whether it stands clear of the window's edges, inside a hairline
    /// border: the halo falls outward, onto the margin. If not, there's no
    /// margin to fall on, and it falls inward over the page's own edge.
    pub floating: bool,
    /// Its corners' radii, outside the border.
    pub top: f64,
    pub bottom: f64,
}

/// A rectangle with one radius for its top corners and one for its bottom.
fn rounded(rect: NSRect, top: f64, bottom: f64) -> Retained<NSBezierPath> {
    let (left, low) = (rect.origin.x, rect.origin.y);
    let (right, high) = (left + rect.size.width, low + rect.size.height);
    let limit = rect.size.width.min(rect.size.height).max(0.) / 2.;
    let (top, bottom) = (top.clamp(0., limit), bottom.clamp(0., limit));
    let path = NSBezierPath::bezierPath();
    path.moveToPoint(NSPoint::new(left + bottom, low));
    for (corner, next, radius) in [
        ((right, low), (right, high), bottom),
        ((right, high), (left, high), top),
        ((left, high), (left, low), top),
        ((left, low), (right, low), bottom),
    ] {
        let (corner, next) = (NSPoint::new(corner.0, corner.1), NSPoint::new(next.0, next.1));
        path.appendBezierPathWithArcFromPoint_toPoint_radius(corner, next, radius);
    }
    path.closePath();
    path
}

/// `rect` less `x` at each side, `low` at its bottom and `high` at its top.
fn trimmed(rect: NSRect, x: f64, low: f64, high: f64) -> NSRect {
    NSRect::new(
        NSPoint::new(rect.origin.x + x, rect.origin.y + low),
        NSSize::new(rect.size.width - 2. * x, rect.size.height - low - high),
    )
}

impl Glow {
    /// A glow in `color` (`0xRRGGBB`); it breathes unless `pulse` is off
    /// (Reduce Motion).
    pub fn new(mtm: MainThreadMarker, color: u32, pulse: bool) -> Retained<Self> {
        let view = Self::alloc(mtm).set_ivars(Cell::new(None));
        let view: Retained<Self> = unsafe { msg_send![super(view), initWithFrame: NSRect::ZERO] };
        view.setWantsLayer(true);
        view.setAutoresizingMask(
            NSAutoresizingMaskOptions::ViewWidthSizable
                | NSAutoresizingMaskOptions::ViewHeightSizable,
        );
        let channel = |shift: u32| f64::from((color >> shift) & 0xff) / 255.;
        let accent =
            NSColor::colorWithSRGBRed_green_blue_alpha(channel(16), channel(8), channel(0), 1.);
        let edge = accent.colorWithAlphaComponent(0.8);
        unsafe {
            let root: *mut AnyObject = msg_send![&view, layer];
            let halo: Retained<AnyObject> = msg_send![class(c"CALayer"), layer];
            let _: () = msg_send![&halo, setShadowColor: &*accent.CGColor()];
            let _: () = msg_send![&halo, setShadowOpacity: HALO];
            let _: () = msg_send![&halo, setShadowRadius: SOFT];
            let _: () = msg_send![&halo, setShadowOffset: NSSize::ZERO];
            let line: Retained<AnyObject> = msg_send![class(c"CAShapeLayer"), layer];
            let _: () = msg_send![&line, setFillColor: std::ptr::null::<AnyObject>()];
            let _: () = msg_send![&line, setStrokeColor: &*edge.CGColor()];
            let _: () = msg_send![&line, setLineWidth: 1f64];
            let mask: Retained<AnyObject> = msg_send![class(c"CAShapeLayer"), layer];
            let _: () = msg_send![&mask, setFillRule: &*NSString::from_str("even-odd")];
            let _: () = msg_send![root, addSublayer: &*halo];
            let _: () = msg_send![root, addSublayer: &*line];
            let _: () = msg_send![root, setMask: &*mask];
            if pulse {
                let key = NSString::from_str("opacity");
                let breath: *mut AnyObject =
                    msg_send![class(c"CABasicAnimation"), animationWithKeyPath: &*key];
                let _: () = msg_send![breath, setFromValue: &*NSNumber::new_f64(1.)];
                let _: () = msg_send![breath, setToValue: &*NSNumber::new_f64(0.7)];
                let _: () = msg_send![breath, setDuration: BREATH / 2.];
                let _: () = msg_send![breath, setAutoreverses: true];
                let _: () = msg_send![breath, setRepeatCount: f32::INFINITY];
                let ease = objc2_quartz_core::CAMediaTimingFunction::functionWithControlPoints(
                    0.42, 0., 0.58, 1.,
                );
                let _: () = msg_send![breath, setTimingFunction: &*ease];
                let _: () = msg_send![root, addAnimation: breath, forKey: &*key];
            }
        }
        view
    }

    fn sublayers(
        &self,
    ) -> Option<(
        Retained<AnyObject>,
        Retained<AnyObject>,
        Retained<AnyObject>,
    )> {
        unsafe {
            let root: *mut AnyObject = msg_send![self, layer];
            let root = root.as_ref()?;
            let layers: Retained<objc2_foundation::NSArray<AnyObject>> = msg_send![root, sublayers];
            let mask: Option<Retained<AnyObject>> = msg_send![root, mask];
            Some((layers.objectAtIndex(0), layers.objectAtIndex(1), mask?))
        }
    }

    /// Fits the glow around `inside`, what the card's border holds (its bar
    /// and the page), in the superview's coordinates.
    pub fn place(&self, inside: NSRect, shape: Shape) {
        if self.fits(inside, shape) {
            return;
        }
        self.ivars().set(Some(shape));
        self.setFrame(trimmed(inside, -REACH, -REACH, -REACH));
        self.draw();
    }

    /// Whether it's already in place around `inside`; see `place`.
    pub fn fits(&self, inside: NSRect, shape: Shape) -> bool {
        self.frame() == trimmed(inside, -REACH, -REACH, -REACH)
            && self.ivars().get() == Some(shape)
    }

    /// Shapes the layers for the view's size.
    fn draw(&self) {
        let Some(Shape { floating, top, bottom }) = self.ivars().get() else {
            return;
        };
        let Some((halo, line, mask)) = self.sublayers() else {
            return;
        };
        // Local and unflipped: the top is the high edge.
        let bounds = self.bounds();
        let inside = trimmed(bounds, REACH, REACH, REACH);
        let ground = NSBezierPath::bezierPathWithRect(bounds);
        // What casts the halo, and where it may show.
        let (card, source, shown) = if floating {
            let card = trimmed(inside, -1., -1., -1.);
            ground.appendBezierPath(&rounded(inside, top - 1., bottom - 1.));
            let wide = trimmed(card, -SPREAD, -SPREAD, -SPREAD);
            (card, rounded(wide, top + SPREAD, bottom + SPREAD), ground)
        } else {
            // Everything around it, wound the other way round the hole.
            let narrow = trimmed(inside, SPREAD, SPREAD, SPREAD);
            let hole = rounded(narrow, top - SPREAD, bottom - SPREAD);
            ground.appendBezierPath(&hole.bezierPathByReversingPath());
            (inside, ground, rounded(inside, top, bottom))
        };
        let edge = rounded(trimmed(card, 0.5, 0.5, 0.5), top - 0.5, bottom - 0.5);
        unsafe {
            // Sizes change with the window: no implicit animation.
            let _: () = msg_send![class(c"CATransaction"), begin];
            let _: () = msg_send![class(c"CATransaction"), setDisableActions: true];
            let _: () = msg_send![&*halo, setFrame: bounds];
            let _: () = msg_send![&*halo, setShadowPath: &*source.CGPath()];
            let _: () = msg_send![&*line, setFrame: bounds];
            let _: () = msg_send![&*line, setPath: &*edge.CGPath()];
            let _: () = msg_send![&*mask, setFrame: bounds];
            let _: () = msg_send![&*mask, setPath: &*shown.CGPath()];
            let _: () = msg_send![class(c"CATransaction"), commit];
        }
    }

    /// An agent acted in the tab: the halo flares up for a moment.
    pub fn flare(&self) {
        let Some((halo, ..)) = self.sublayers() else {
            return;
        };
        unsafe {
            let ease = objc2_quartz_core::CAMediaTimingFunction::functionWithControlPoints(
                0.33, 1., 0.68, 1.,
            );
            for (key, from, to) in [
                ("shadowOpacity", 1., f64::from(HALO)),
                ("shadowRadius", 2. * SOFT, SOFT),
            ] {
                let key = NSString::from_str(key);
                let flare: *mut AnyObject =
                    msg_send![class(c"CABasicAnimation"), animationWithKeyPath: &*key];
                let _: () = msg_send![flare, setFromValue: &*NSNumber::new_f64(from)];
                let _: () = msg_send![flare, setToValue: &*NSNumber::new_f64(to)];
                let _: () = msg_send![flare, setDuration: 0.9f64];
                let _: () = msg_send![flare, setTimingFunction: &*ease];
                let _: () = msg_send![&*halo, addAnimation: flare, forKey: &*key];
            }
        }
    }
}
