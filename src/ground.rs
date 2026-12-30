//! What reads on a page's color. The address bar and app windows' strips take
//! the page's own color, so their ink is chosen by contrast (WCAG's ratio),
//! not by whether the color looks light or dark.
use crate::ui::{luminance, palette};

/// The least contrast text may have.
const TEXT: f32 = 4.5;
/// Below this the shell's soft ink gives way to plain black or white.
const SOFT: f32 = 7.;
/// A toolbar button's icon at rest: enough to be seen on any page's color.
pub(crate) const ICON: f32 = 0.78;

/// A surface in a page's color, and the ink on it.
#[derive(Clone, Copy, PartialEq, Debug)]
pub(crate) struct Ground {
    pub color: u32,
    /// Its ink is light.
    pub over_dark: bool,
    pub ink: u32,
    /// Neither light nor dark: ink has the least room here.
    mid: bool,
}

impl Ground {
    pub(crate) fn on(color: u32) -> Self {
        let over_dark = contrast(0xffffff, color) > contrast(0x000000, color);
        let soft = palette(over_dark).ink;
        let mid = contrast(soft, color) < SOFT;
        let ink = match (mid, over_dark) {
            (false, _) => soft,
            (true, true) => 0xffffff,
            (true, false) => 0x000000,
        };
        Self { color, over_dark, ink, mid }
    }

    /// A field's fill, as a color and its opacity: a step towards the ink, or
    /// on a mid color away from it, for the text in the field to gain by.
    pub(crate) fn field(self) -> (u32, f32) {
        match (self.over_dark, self.mid) {
            (true, false) => (0xffffff, 0.07),
            (false, false) => (0x000000, 0.055),
            (true, true) => (0x000000, 0.16),
            (false, true) => (0xffffff, 0.24),
        }
    }

    /// How opaque quieter text in a field must be: `opacity`, or more where
    /// that wouldn't be readable.
    pub(crate) fn quiet(self, opacity: f32) -> f32 {
        let (fill, alpha) = self.field();
        let field = blend(fill, self.color, alpha);
        let mut opacity = opacity;
        while opacity < 1. && contrast(blend(self.ink, field, opacity), field) < TEXT {
            opacity += 0.05;
        }
        opacity.min(1.)
    }

    /// Whether `color` can be told apart here: as text, or as a line.
    pub(crate) fn shows_text(self, color: u32) -> bool {
        contrast(color, self.color) >= TEXT
    }

    pub(crate) fn shows_line(self, color: u32) -> bool {
        contrast(color, self.color) >= 3.
    }
}

fn contrast(a: u32, b: u32) -> f32 {
    let (a, b) = (luminance(a), luminance(b));
    (a.max(b) + 0.05) / (a.min(b) + 0.05)
}

/// `over` at `alpha` on `under`.
fn blend(over: u32, under: u32, alpha: f32) -> u32 {
    [16, 8, 0].into_iter().fold(0, |color, shift| {
        let channel = |color: u32| ((color >> shift) & 0xff) as f32;
        let mixed = channel(under) + (channel(over) - channel(under)) * alpha;
        color | ((mixed.round() as u32) << shift)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_fairly_light_page_gets_dark_ink() {
        // xkcd's blue, which had white text.
        let xkcd = Ground::on(0x96a8c8);
        assert!(!xkcd.over_dark);
        assert!(contrast(xkcd.ink, xkcd.color) > 7.);
        assert!(!Ground::on(0xffffff).over_dark);
        assert!(Ground::on(0x212328).over_dark);
    }

    #[test]
    fn everything_in_the_bar_reads_on_every_color() {
        let steps = || (0..=255u32).step_by(15);
        for color in steps().flat_map(|r| {
            steps().flat_map(move |g| steps().map(move |b| (r << 16) | (g << 8) | b))
        }) {
            let ground = Ground::on(color);
            let (fill, alpha) = ground.field();
            let field = blend(fill, color, alpha);
            let quiet = blend(ground.ink, field, ground.quiet(0.55));
            assert!(contrast(ground.ink, color) >= TEXT, "ink on {color:06x}");
            assert!(contrast(quiet, field) >= TEXT, "quiet text on {color:06x}");
            let icon = blend(ground.ink, color, ICON);
            assert!(contrast(icon, color) >= 3., "icons on {color:06x}");
        }
    }
}
