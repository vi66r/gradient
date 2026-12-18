use gpui::{AssetSource, Result, SharedString};
use std::borrow::Cow;

gpui::assets::icon_assets!(
    ExtraIcons,
    [
        Terminal,
        Check,
        Code,
        Compass,
        Box,
        X,
        Lock,
        Moon,
        ArrowLeft,
        ArrowUpRight,
        Bot,
        LoaderCircle,
        LockKeyhole,
        CloudOff,
        Search,
        Info,
        Play,
        Pause,
        Volume2,
        VolumeX,
        SkipBack,
        SkipForward,
        Download,
        AppWindow,
        Puzzle,
        Clock,
        Eraser,
        Trash,
        RotateCcw
    ]
);

/// Pop a tab out into its own window: two square corners turned 45°,
/// pointing apart (<>).
pub const POP_OUT: &str = "icons/browser-pop-out.svg";
/// Return a page to the browser window: the corners pointing together (><).
pub const POP_IN: &str = "icons/browser-pop-in.svg";

const POP_OUT_SVG: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M14 4h6v6"/><path d="M10 20H4v-6"/></svg>"#;
const POP_IN_SVG: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M14 4v6h6"/><path d="M10 20v-6H4"/></svg>"#;

/// Tabs along the top: a window with its top band marked.
pub const TABS_ON_TOP: &str = "icons/browser-tabs-top.svg";
/// Tabs in the sidebar: a window with its left column marked.
pub const TABS_IN_SIDEBAR: &str = "icons/browser-tabs-side.svg";
/// More page actions.
pub const MORE: &str = "icons/browser-more.svg";

const TABS_ON_TOP_SVG: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><rect x="3" y="4" width="18" height="16" rx="2"/><path d="M3 9h18"/></svg>"#;
const TABS_IN_SIDEBAR_SVG: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><rect x="3" y="4" width="18" height="16" rx="2"/><path d="M9 4v16"/></svg>"#;
const MORE_SVG: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24" fill="currentColor"><circle cx="5" cy="12" r="1.8"/><circle cx="12" cy="12" r="1.8"/><circle cx="19" cy="12" r="1.8"/></svg>"#;

pub struct Assets;
impl AssetSource for Assets {
    fn load(&self, path: &str) -> Result<Option<Cow<'static, [u8]>>> {
        match path {
            POP_OUT => return Ok(Some(Cow::Borrowed(POP_OUT_SVG.as_bytes()))),
            POP_IN => return Ok(Some(Cow::Borrowed(POP_IN_SVG.as_bytes()))),
            TABS_ON_TOP => return Ok(Some(Cow::Borrowed(TABS_ON_TOP_SVG.as_bytes()))),
            TABS_IN_SIDEBAR => return Ok(Some(Cow::Borrowed(TABS_IN_SIDEBAR_SVG.as_bytes()))),
            MORE => return Ok(Some(Cow::Borrowed(MORE_SVG.as_bytes()))),
            _ => {}
        }
        if let Some(bytes) = ExtraIcons.load(path)? {
            return Ok(Some(bytes));
        }
        gpui::assets::Assets.load(path)
    }
    fn list(&self, path: &str) -> Result<Vec<SharedString>> {
        let mut paths = gpui::assets::Assets.list(path)?;
        paths.extend(ExtraIcons.list(path)?);
        Ok(paths)
    }
}
