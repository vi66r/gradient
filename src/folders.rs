//! Where tabs go: tab folders, and the places tabs open in and close to.
//!
//! A Space's tab list reads in one order everywhere (sidebar, icons, strip,
//! ⌘1…⌘9): its folders' tabs first, folder by folder, then the loose ones.
//! `arrange` keeps it so; the rest of the shell only sees a list of tabs.
//!
//! A tab opened from another is nested under it (its `parent`), right below
//! it and in the same folder, so links group themselves. Nesting is one level
//! deep: what a nested tab opens joins it, beside it. A tab and those nested
//! under it, its family, stand together in the list and move as one; folding
//! the tab puts the rest out of sight. With nothing to sit beside, a tab opens
//! next to the New Tab button. Closing one goes back where you came from, and
//! leaves the tabs nested under it on their own.
use crate::model::{FOLDER_NAME_MAX, MAX_FOLDERS, SavedFolder, SavedTab, START};
use crate::{Browser, Tab, engine, layout, lifecycle};
use gpui::component::native_menu::NativeMenu;
use gpui::{Action, App, Context, Pixels, Point, Window};

/// Where a new tab goes.
#[derive(Clone, Copy, Debug)]
pub(crate) enum Place {
    /// On its own: next to the New Tab button.
    Fresh,
    /// Nested under the tab it came from, or beside it if that's nested
    /// itself (an app window's page counts as none).
    Under(u64),
    /// Below a tab and those nested under it, at the same level.
    Beside(u64),
    /// At the top of a folder.
    Folder(u32),
}

/// Where that is in the list: what the tab joins there.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Spot {
    pub index: usize,
    pub folder: Option<u32>,
    pub parent: Option<u64>,
}

/// A closed tab, and where in the list it was.
pub(crate) struct Closed {
    pub saved: SavedTab,
    pub index: usize,
    pub parent: Option<u64>,
}

/// How many closed tabs a Space keeps to reopen.
pub(crate) const MAX_CLOSED: usize = 20;

/// How a tab stands in the lists.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Standing {
    /// Whether it's nested under another.
    pub inside: bool,
    /// How many are nested under it.
    pub nested: usize,
    /// False while its folder is closed or a tab above it folded. The tab
    /// you're on always shows.
    pub shows: bool,
}

/// Commands from a folder's menu.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Deserialize)]
pub(crate) enum FolderCommand {
    NewTab,
    Rename,
    MoveUp,
    MoveDown,
    CloseTabs,
    /// The folder goes; its tabs stay.
    Remove,
}

#[derive(Clone, PartialEq, serde::Deserialize, Action)]
#[action(namespace = browser, no_json)]
pub(crate) struct FolderMenu {
    pub folder: u32,
    pub command: FolderCommand,
}

/// Puts the tabs in their folders' order, loose ones last, each group as it
/// was. A folder that's gone leaves its tabs loose.
pub(crate) fn arrange(tabs: &mut [Tab], folders: &[SavedFolder]) {
    let rank = |folder: Option<u32>| {
        folder.and_then(|id| folders.iter().position(|folder| folder.id == id))
    };
    for tab in tabs.iter_mut() {
        if rank(tab.saved.folder).is_none() {
            tab.saved.folder = None;
        }
    }
    tabs.sort_by_key(|tab| rank(tab.saved.folder).unwrap_or(usize::MAX));
    tidy(tabs);
}

/// The tab each tab is nested under, by index: always one that isn't nested
/// itself, the first of the family its `parent` is in. A tab counts as nested
/// only while it stands with that family, in the same folder; one that was
/// moved off on its own is on its own.
pub(crate) fn parents(tabs: &[Tab]) -> Vec<Option<usize>> {
    // Where the family of the tab before begins.
    let mut first = 0;
    tabs.iter()
        .enumerate()
        .map(|(index, tab)| {
            let inside = tab.saved.folder == tabs[first].saved.folder
                && tab.parent.is_some_and(|id| tabs[first..index].iter().any(|tab| tab.id == id));
            if !inside {
                first = index;
            }
            inside.then_some(first)
        })
        .collect()
}

/// Where the family of the tab at `index` ends: past the last tab nested
/// under it.
pub(crate) fn family_end(tabs: &[Tab], index: usize) -> usize {
    let parents = parents(tabs);
    (index + 1..tabs.len())
        .find(|&next| parents[next].is_none_or(|parent| parent < index))
        .unwrap_or(tabs.len())
}

/// How every tab stands, `active` in front.
pub(crate) fn standings(tabs: &[Tab], folders: &[SavedFolder], active: usize) -> Vec<Standing> {
    let parents = parents(tabs);
    let mut standings: Vec<Standing> = Vec::with_capacity(tabs.len());
    for (index, tab) in tabs.iter().enumerate() {
        let standing = match parents[index] {
            Some(parent) => {
                let above = &standings[parent];
                // Its parent may show only for being in front.
                let folded = tabs[parent].saved.folded;
                Standing { inside: true, nested: 0, shows: above.shows && !folded }
            }
            None => {
                let folder = folders.iter().find(|folder| Some(folder.id) == tab.saved.folder);
                Standing { inside: false, nested: 0, shows: folder.is_none_or(|folder| folder.open) }
            }
        };
        standings.push(standing);
        if let Some(parent) = parents[index] {
            standings[parent].nested += 1;
        }
    }
    if let Some(front) = standings.get_mut(active) {
        front.shows = true;
    }
    standings
}

/// Forgets nesting that no longer holds, and folds with nothing in them.
fn tidy(tabs: &mut [Tab]) {
    let parents = parents(tabs);
    for index in 0..tabs.len() {
        tabs[index].parent = parents[index].map(|parent| tabs[parent].id);
        // Its first nested tab would stand right below it.
        if parents.get(index + 1).copied().flatten() != Some(index) {
            tabs[index].saved.folded = false;
        }
    }
}

/// Before the tabs in `gone` leave the list: the ones nested under them are
/// on their own.
pub(crate) fn bequeath(tabs: &mut [Tab], gone: &[u64]) {
    let heirs: Vec<Option<u64>> = parents(tabs)
        .iter()
        .map(|parent| parent.map(|at| tabs[at].id).filter(|id| !gone.contains(id)))
        .collect();
    for (tab, heir) in tabs.iter_mut().zip(heirs) {
        tab.parent = heir;
    }
}

/// How deep each tab is nested, 0 or 1, for the session file.
pub(crate) fn levels(tabs: &[Tab]) -> Vec<u16> {
    parents(tabs).iter().map(|parent| u16::from(parent.is_some())).collect()
}

/// Nests restored tabs again by their saved levels: each with the nearest
/// tab above it that's less deep.
pub(crate) fn nest(tabs: &mut [Tab]) {
    let mut line: Vec<(u16, u64)> = Vec::new();
    for tab in tabs.iter_mut() {
        line.retain(|(level, _)| *level < tab.saved.level);
        tab.parent = line.last().map(|(_, id)| *id);
        line.push((tab.saved.level, tab.id));
    }
    tidy(tabs);
}

/// The nearest place at or after `index` that's between two families.
fn seam(tabs: &[Tab], index: usize) -> usize {
    let parents = parents(tabs);
    (index..tabs.len()).find(|&at| parents[at].is_none()).unwrap_or(tabs.len())
}

/// Where a tab that comes back goes, and what it's nested under there: where
/// it was, if the family it was in is still around that place, else clear of
/// the ones that are.
pub(crate) fn way_back(tabs: &[Tab], index: usize, parent: Option<u64>) -> (usize, Option<u64>) {
    let index = index.min(tabs.len());
    let parent = parent.filter(|&parent| {
        let at = tabs.iter().position(|tab| tab.id == parent);
        at.is_some_and(|at| (at + 1..=family_end(tabs, at)).contains(&index))
    });
    let index = if parent.is_some() { index } else { seam(tabs, index) };
    (index, parent)
}

/// Moves a dragged tab, its family with it, to `over`'s place once the
/// pointer has crossed that tab's middle, so a small move doesn't make the two
/// bounce. It joins the folder and the family it's dragged into the midst of;
/// at a family's end it joins only the one it was in when the drag began
/// (`home`). Says whether anything moved.
pub(crate) fn drag_over(
    tabs: &mut Vec<Tab>,
    dragged: u64,
    home: Option<u64>,
    over: u64,
    lower_half: bool,
) -> bool {
    // Each names the tab it's nested under, whichever moves.
    tidy(tabs);
    let position = |id| tabs.iter().position(|tab: &Tab| tab.id == id);
    let (Some(from), Some(to)) = (position(dragged), position(over)) else {
        return false;
    };
    let end = family_end(tabs, from);
    if (from..end).contains(&to) || (to >= end) != lower_half {
        return false;
    }
    let folder = tabs[to].saved.folder;
    // What a folded tab hides is passed along with it.
    let past = if tabs[to].saved.folded { family_end(tabs, to) } else { to + 1 };
    let mut family: Vec<Tab> = tabs.drain(from..end).collect();
    let at = if to >= end { past - family.len() } else { to };
    let next = parents(tabs).get(at).copied().flatten().map(|parent| tabs[parent].id);
    let home = home.filter(|&id| {
        tabs.iter()
            .position(|tab| tab.id == id)
            .is_some_and(|index| family_end(tabs, index) == at && tabs[index].saved.folder == folder)
    });
    for tab in &mut family {
        tab.saved.folder = folder;
    }
    family[0].parent = next.or(home);
    tabs.splice(at..at, family);
    tidy(tabs);
    true
}

/// Where the loose tabs start.
pub(crate) fn loose_start(tabs: &[Tab]) -> usize {
    tabs.iter()
        .position(|tab| tab.saved.folder.is_none())
        .unwrap_or(tabs.len())
}

/// Where a tab `opener` opens goes: right below it, after the tabs it opened
/// before (and theirs), so links opened in a row keep their order. None when
/// the opener isn't in this list (an app window).
pub(crate) fn child_position(tabs: &[Tab], opener: u64) -> Option<usize> {
    let parents = parents(tabs);
    let index = tabs.iter().position(|tab| tab.id == opener)?;
    let Some(first) = parents[index] else {
        return Some(family_end(tabs, index));
    };
    // Its own stand beside it, not under it.
    let mut end = index + 1;
    while end < tabs.len()
        && parents[end] == Some(first)
        && tabs[end].opener.is_some_and(|id| tabs[index..end].iter().any(|tab| tab.id == id))
    {
        end += 1;
    }
    Some(end)
}

/// Which tab comes to the front when the front one closes. `tabs` no longer
/// holds it; `index` is where it was.
///
/// The tab you were on before opening it, if you came straight from there;
/// else the next of the links opened alongside it, so a row of them can be
/// gone through; else the tab they're nested under; else the one that takes
/// its place, without leaving its folder for one next door.
pub(crate) fn after_closing(
    tabs: &[Tab],
    index: usize,
    parent: Option<u64>,
    folder: Option<u32>,
    came_from: Option<u64>,
) -> usize {
    let find = |id: u64| tabs.iter().position(|tab| tab.id == id);
    if let Some(back) = came_from.and_then(find) {
        return back;
    }
    if let Some(parent) = parent {
        if tabs.get(index).is_some_and(|next| next.parent == Some(parent)) {
            return index;
        }
        if let Some(parent) = find(parent) {
            return parent;
        }
    }
    let same = |index: usize| tabs.get(index).is_some_and(|tab| tab.saved.folder == folder);
    if !same(index) && index > 0 && same(index - 1) {
        return index - 1;
    }
    index.min(tabs.len().saturating_sub(1))
}

impl Browser {
    pub(crate) fn folders(&self) -> &[SavedFolder] {
        &self.current_space().folders
    }

    pub(crate) fn folder(&self, id: u32) -> Option<&SavedFolder> {
        self.folders().iter().find(|folder| folder.id == id)
    }

    fn folder_mut(&mut self, id: u32) -> Option<&mut SavedFolder> {
        let space = self.space;
        self.spaces[space].folders.iter_mut().find(|folder| folder.id == id)
    }

    /// Puts the list in order again after a change, the front tab staying in
    /// front.
    pub(crate) fn arrange_tabs(&mut self) {
        let front = self.tabs.get(self.active).map(|tab| tab.id);
        arrange(&mut self.tabs, &self.spaces[self.space].folders);
        if let Some(index) = front.and_then(|id| self.tabs.iter().position(|tab| tab.id == id)) {
            self.active = index;
        }
    }

    /// Where a tab goes, and what it joins there.
    pub(crate) fn place(&self, place: Place) -> Spot {
        let loose = |index| Spot { index, folder: None, parent: None };
        match place {
            Place::Under(id) | Place::Beside(id) => {
                let Some(at) = self.tabs.iter().position(|tab| tab.id == id) else {
                    return self.place(Place::Fresh);
                };
                let own = parents(&self.tabs)[at].map(|parent| self.tabs[parent].id);
                let (index, parent) = match place {
                    Place::Under(_) => (child_position(&self.tabs, id), own.or(Some(id))),
                    _ => (Some(family_end(&self.tabs, at)), own),
                };
                Spot { index: index.unwrap_or(at + 1), folder: self.tabs[at].saved.folder, parent }
            }
            Place::Folder(id) => match self.folder(id) {
                Some(_) => {
                    let first = self.tabs.iter().position(|tab| tab.saved.folder == Some(id));
                    Spot { folder: Some(id), ..loose(first.unwrap_or(loose_start(&self.tabs))) }
                }
                None => self.place(Place::Fresh),
            },
            // The strip's New Tab button is at its end, the sidebar's on top.
            Place::Fresh if self.arrangement() == layout::Arrangement::Top => loose(self.tabs.len()),
            Place::Fresh => loose(loose_start(&self.tabs)),
        }
    }

    /// Puts a new tab in its place.
    pub(crate) fn insert_tab(&mut self, mut tab: Tab, spot: Spot) {
        tab.saved.folder = spot.folder;
        tab.parent = spot.parent;
        // Its parent's first: a fold left from earlier ones would hide it.
        if let Some(at) = spot.index.checked_sub(1)
            && spot.parent == Some(self.tabs[at].id)
        {
            self.tabs[at].saved.folded = false;
        }
        self.tabs.insert(spot.index, tab);
    }

    /// How every tab stands in the lists.
    pub(crate) fn standings(&self) -> Vec<Standing> {
        standings(&self.tabs, self.folders(), self.active)
    }

    /// Shows or puts away the tabs nested under one.
    pub(crate) fn toggle_fold(&mut self, id: u64, cx: &mut Context<Self>) {
        if let Some(tab) = self.tabs.iter_mut().find(|tab| tab.id == id) {
            tab.saved.folded = !tab.saved.folded;
            self.save();
            cx.notify();
        }
    }

    /// Steps through the tabs on show, around the ends.
    pub(crate) fn step_tab(&mut self, forward: bool, window: &mut Window, cx: &mut Context<Self>) {
        let standings = self.standings();
        let count = self.tabs.len();
        let step = if forward { 1 } else { count - 1 };
        let mut index = self.active;
        loop {
            index = (index + step) % count;
            if standings[index].shows {
                break;
            }
        }
        self.activate(index, window, cx);
    }

    /// ⇧⌘T: the tab closed last, back where it was.
    pub(crate) fn reopen_tab(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(Closed { saved, index, parent }) = self.closed.pop() else {
            return;
        };
        let before = self.ids.get();
        self.new_tab(saved.url, false, window, cx);
        // The tab limit can keep it away; then nothing moves.
        if self.ids.get() == before {
            return;
        }
        let id = self.tabs[self.active].id;
        let mut tab = self.tabs.remove(self.active);
        tab.saved.folder = saved.folder;
        tab.saved.title = saved.title;
        let (index, parent) = way_back(&self.tabs, index, parent);
        tab.parent = parent;
        self.tabs.insert(index, tab);
        self.active = self.tabs.iter().position(|tab| tab.id == id).unwrap_or(0);
        self.arrange_tabs();
        self.save();
        cx.notify();
    }

    /// Makes a folder, with a tab in it or empty, and asks for its name.
    pub(crate) fn new_folder(&mut self, tab: Option<u64>, window: &mut Window, cx: &mut Context<Self>) {
        let folders = &mut self.spaces[self.space].folders;
        if folders.len() >= MAX_FOLDERS {
            self.notice = Some(format!("A Space keeps at most {MAX_FOLDERS} folders."));
            cx.notify();
            return;
        }
        let id = folders.iter().map(|folder| folder.id).max().unwrap_or(0) + 1;
        folders.push(SavedFolder { id, name: "New Folder".into(), open: true });
        match tab {
            Some(tab) => self.move_to_folder(tab, Some(id), cx),
            None => self.arrange_tabs(),
        }
        self.begin_folder_rename(id, window, cx);
        self.save();
    }

    pub(crate) fn toggle_folder(&mut self, id: u32, cx: &mut Context<Self>) {
        if let Some(folder) = self.folder_mut(id) {
            folder.open = !folder.open;
            self.save();
            cx.notify();
        }
    }

    /// Moves a tab, its family with it, into a folder, at its end, or out
    /// among the loose ones, on top. It leaves the tab it was nested under.
    pub(crate) fn move_to_folder(&mut self, tab: u64, folder: Option<u32>, cx: &mut Context<Self>) {
        let Some(from) = self.tabs.iter().position(|candidate| candidate.id == tab) else {
            return;
        };
        if self.tabs[from].saved.folder == folder && self.tabs[from].parent.is_none() {
            return;
        }
        let front = self.tabs[self.active].id;
        let end = family_end(&self.tabs, from);
        let mut family: Vec<Tab> = self.tabs.drain(from..end).collect();
        family[0].parent = None;
        for tab in &mut family {
            tab.saved.folder = folder;
        }
        let at = if folder.is_some() { self.tabs.len() } else { 0 };
        self.tabs.splice(at..at, family);
        self.active = self.tabs.iter().position(|tab| tab.id == front).unwrap_or(0);
        self.arrange_tabs();
        self.save();
        cx.notify();
    }

    /// Takes a tab, its family with it, out of the one it's nested under: to
    /// right below that family.
    pub(crate) fn unnest(&mut self, id: u64, cx: &mut Context<Self>) {
        let Some(from) = self.tabs.iter().position(|tab| tab.id == id) else {
            return;
        };
        let front = self.tabs[self.active].id;
        let end = family_end(&self.tabs, from);
        let mut family: Vec<Tab> = self.tabs.drain(from..end).collect();
        family[0].parent = None;
        let at = seam(&self.tabs, from);
        self.tabs.splice(at..at, family);
        self.active = self.tabs.iter().position(|tab| tab.id == front).unwrap_or(0);
        self.arrange_tabs();
        self.save();
        cx.notify();
    }

    pub(crate) fn begin_folder_rename(&mut self, id: u32, window: &mut Window, cx: &mut Context<Self>) {
        let Some(name) = self.folder(id).map(|folder| folder.name.clone()) else {
            return;
        };
        // The name is edited where it shows, which the icons have no room for.
        if self.arrangement() == layout::Arrangement::Classic {
            self.toggle_sidebar(window, cx);
        }
        if let Some(page) = &self.tabs[self.active].page {
            let _ = page.raw.focus_parent();
        }
        engine::focus_shell(window);
        self.folder_name.update(cx, |input, cx| {
            input.set_value(name, window, cx);
            input.focus(window, cx);
            input.select_all(window, cx);
        });
        self.renaming_folder = Some(id);
        cx.notify();
    }

    pub(crate) fn finish_folder_rename(&mut self, commit: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(id) = self.renaming_folder.take() else {
            return;
        };
        let name: String = self.folder_name.read(cx).value().trim().chars().take(FOLDER_NAME_MAX).collect();
        if commit
            && !name.is_empty()
            && let Some(folder) = self.folder_mut(id)
        {
            folder.name = name;
            self.save();
        }
        window.focus(&self.focus, cx);
        cx.notify();
    }

    pub(crate) fn folder_menu(&self, id: u32, position: Point<Pixels>, window: &mut Window, cx: &mut App) {
        use FolderCommand::*;
        let Some(index) = self.folders().iter().position(|folder| folder.id == id) else {
            return;
        };
        let count = self.tabs.iter().filter(|tab| tab.saved.folder == Some(id)).count();
        let item = |command| Box::new(FolderMenu { folder: id, command }) as Box<dyn Action>;
        NativeMenu::new()
            .menu("New Tab in Folder", item(NewTab))
            .menu("Rename…", item(Rename))
            .separator()
            .menu_with_disabled("Move Up", index == 0, item(MoveUp))
            .menu_with_disabled("Move Down", index + 1 == self.folders().len(), item(MoveDown))
            .separator()
            .menu_with_disabled("Close Its Tabs", count == 0, item(CloseTabs))
            .menu(if count == 0 { "Remove Folder" } else { "Remove Folder, Keep Tabs" }, item(Remove))
            .show(position, window, cx);
    }

    pub(crate) fn folder_command(&mut self, action: &FolderMenu, window: &mut Window, cx: &mut Context<Self>) {
        let id = action.folder;
        let Some(index) = self.folders().iter().position(|folder| folder.id == id) else {
            return;
        };
        match action.command {
            FolderCommand::NewTab => {
                if let Some(folder) = self.folder_mut(id) {
                    folder.open = true;
                }
                let private = self.current_space().private;
                self.new_tab_at(Place::Folder(id), None, START.into(), private, window, cx);
            }
            FolderCommand::Rename => self.begin_folder_rename(id, window, cx),
            FolderCommand::MoveUp | FolderCommand::MoveDown => {
                let to = match action.command {
                    FolderCommand::MoveUp => index.checked_sub(1),
                    _ => Some(index + 1).filter(|to| *to < self.folders().len()),
                };
                if let Some(to) = to {
                    self.spaces[self.space].folders.swap(index, to);
                    self.arrange_tabs();
                    self.save();
                }
            }
            FolderCommand::CloseTabs => {
                let inside = |tab: &&Tab| tab.saved.folder == Some(id);
                let ids: Vec<u64> = self.tabs.iter().filter(inside).map(|tab| tab.id).collect();
                // The nearest tab outside takes over if the front one closes.
                let keep = (0..self.tabs.len())
                    .filter(|&at| self.tabs[at].saved.folder != Some(id))
                    .min_by_key(|&at| at.abs_diff(self.active))
                    .map_or(0, |at| self.tabs[at].id);
                if !ids.is_empty() {
                    self.request_discard(lifecycle::Discard::CloseTabs { keep, ids }, window, cx);
                }
            }
            FolderCommand::Remove => {
                self.spaces[self.space].folders.remove(index);
                self.arrange_tabs();
                self.save();
            }
        }
        cx.notify();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Tabs as (id, folder, the one it's nested under).
    fn tabs(list: &[(u64, Option<u32>, Option<u64>)]) -> Vec<Tab> {
        list.iter()
            .map(|&(id, folder, parent)| {
                let mut tab = Tab::new(id, "https://example.com/".into(), false);
                tab.saved.folder = folder;
                tab.parent = parent;
                tab
            })
            .collect()
    }

    fn ids(tabs: &[Tab]) -> Vec<u64> {
        tabs.iter().map(|tab| tab.id).collect()
    }

    fn folder(id: u32) -> SavedFolder {
        SavedFolder { id, name: format!("Folder {id}"), open: true }
    }

    #[core::prelude::v1::test]
    fn tabs_stand_in_their_folders_order_with_loose_ones_last() {
        let mut list = tabs(&[
            (1, None, None),
            (2, Some(7), None),
            (3, Some(4), None),
            (4, None, None),
            (5, Some(7), None),
            (6, Some(99), None),
        ]);
        arrange(&mut list, &[folder(4), folder(7)]);
        assert_eq!(ids(&list), [3, 2, 5, 1, 4, 6]);
        // Its folder is gone, so it's loose.
        assert_eq!(list[5].saved.folder, None);
        assert_eq!(loose_start(&list), 3);
    }

    #[core::prelude::v1::test]
    fn links_open_below_their_tab_and_stay_in_its_folder() {
        let list = tabs(&[
            (1, Some(1), None),
            (2, Some(1), Some(1)),
            // Opened from the folder's tab, then moved out of it.
            (3, None, Some(1)),
            (4, None, None),
        ]);
        assert_eq!(child_position(&list, 1), Some(2));
        assert_eq!(child_position(&list, 4), Some(4));
        assert_eq!(child_position(&list, 9), None);
    }

    #[core::prelude::v1::test]
    fn closing_a_tab_goes_back_where_you_came_from() {
        // A new tab, opened from 3 and closed again.
        let list = tabs(&[(1, None, None), (2, None, None), (3, None, None)]);
        assert_eq!(after_closing(&list, 0, None, None, Some(3)), 2);
        // Otherwise the next one takes its place, or the last.
        assert_eq!(after_closing(&list, 1, None, None, None), 1);
        assert_eq!(after_closing(&list, 3, None, None, None), 2);
    }

    #[core::prelude::v1::test]
    fn closing_a_row_of_links_goes_through_them_then_back() {
        // 1 opened 2, 3 and 4; 2 has closed, then 3 and 4 do.
        let list = tabs(&[(1, None, None), (3, None, Some(1)), (4, None, Some(1)), (5, None, None)]);
        assert_eq!(after_closing(&list, 1, Some(1), None, None), 1);
        let list = tabs(&[(1, None, None), (5, None, None)]);
        assert_eq!(after_closing(&list, 1, Some(1), None, None), 0);
    }

    /// 1 opened 2 and 4, 2 opened 3, which stands beside it; 5 is on its own.
    fn family() -> Vec<Tab> {
        tabs(&[
            (1, None, None),
            (2, None, Some(1)),
            (3, None, Some(2)),
            (4, None, Some(1)),
            (5, None, None),
        ])
    }

    fn nesting(tabs: &[Tab]) -> Vec<(u64, u16)> {
        ids(tabs).into_iter().zip(levels(tabs)).collect()
    }

    #[core::prelude::v1::test]
    fn tabs_nest_under_the_one_that_opened_them() {
        let list = family();
        assert_eq!(nesting(&list), [(1, 0), (2, 1), (3, 1), (4, 1), (5, 0)]);
        assert_eq!(family_end(&list, 0), 4);
        assert_eq!(family_end(&list, 1), 2);
        assert_eq!(family_end(&list, 4), 5);
        // One that stands elsewhere is on its own.
        let apart = tabs(&[(1, None, None), (5, None, None), (2, None, Some(1))]);
        assert_eq!(nesting(&apart), [(1, 0), (5, 0), (2, 0)]);
    }

    #[core::prelude::v1::test]
    fn folding_a_tab_hides_its_family_but_for_the_one_in_front() {
        let mut list = family();
        list[0].saved.folded = true;
        let shows = |list: &[Tab], active| -> Vec<bool> {
            standings(list, &[], active).iter().map(|tab| tab.shows).collect()
        };
        assert_eq!(shows(&list, 4), [true, false, false, false, true]);
        assert_eq!(shows(&list, 1), [true, true, false, false, true]);
        let nested: Vec<usize> = standings(&list, &[], 0).iter().map(|tab| tab.nested).collect();
        assert_eq!(nested, [3, 0, 0, 0, 0]);
        // A closed folder hides them all.
        for tab in &mut list {
            tab.saved.folder = Some(1);
            tab.saved.folded = false;
        }
        let closed = SavedFolder { open: false, ..folder(1) };
        assert!(standings(&list, &[closed], 9).iter().all(|tab| !tab.shows));
    }

    #[core::prelude::v1::test]
    fn closing_a_tab_leaves_those_nested_under_it_on_their_own() {
        let mut list = family();
        bequeath(&mut list, &[2]);
        list.remove(1);
        assert_eq!(nesting(&list), [(1, 0), (3, 1), (4, 1), (5, 0)]);
        let mut list = family();
        bequeath(&mut list, &[1, 2]);
        list.drain(0..2);
        assert_eq!(nesting(&list), [(3, 0), (4, 0), (5, 0)]);
    }

    #[core::prelude::v1::test]
    fn nesting_survives_the_session_file() {
        let mut list = family();
        for (tab, level) in list.iter_mut().zip(levels(&family())) {
            tab.saved.level = level;
            tab.parent = None;
        }
        nest(&mut list);
        assert_eq!(nesting(&list), nesting(&family()));
        // Levels a file got wrong still make a tree.
        list[0].saved.level = 9;
        list[1].saved.level = 4;
        list[2].saved.level = 700;
        nest(&mut list);
        assert_eq!(nesting(&list), [(1, 0), (2, 0), (3, 1), (4, 0), (5, 0)]);
        // One from before nesting was one level deep.
        for (tab, level) in list.iter_mut().zip([0, 1, 2, 3, 0]) {
            tab.saved.level = level;
        }
        nest(&mut list);
        assert_eq!(nesting(&list), nesting(&family()));
    }

    #[core::prelude::v1::test]
    fn what_a_nested_tab_opens_follows_it_in_order() {
        let mut list = family();
        list[2].opener = Some(2);
        // After 3, which 2 opened, and before 4, which it didn't.
        assert_eq!(child_position(&list, 2), Some(3));
        assert_eq!(child_position(&list, 3), Some(3));
        assert_eq!(child_position(&list, 1), Some(4));
    }

    #[core::prelude::v1::test]
    fn a_dragged_tab_takes_its_family_and_joins_where_it_lands() {
        // Below 5, all four, still nested as they were.
        let mut list = family();
        assert!(drag_over(&mut list, 1, None, 5, true));
        assert_eq!(nesting(&list), [(5, 0), (1, 0), (2, 1), (3, 1), (4, 1)]);
        // Not before the pointer is past its middle, nor onto its own family.
        assert!(!drag_over(&mut list, 1, None, 5, true));
        assert!(!drag_over(&mut list, 1, None, 3, true));
        // Into the midst of a family joins it.
        let mut list = family();
        assert!(drag_over(&mut list, 5, None, 4, false));
        assert_eq!(nesting(&list), [(1, 0), (2, 1), (3, 1), (5, 1), (4, 1)]);
        // Past its end is outside it again.
        assert!(drag_over(&mut list, 5, None, 4, true));
        assert_eq!(nesting(&list), nesting(&family()));
    }

    #[core::prelude::v1::test]
    fn a_nested_tab_can_be_dragged_last_in_its_family_or_out_of_it() {
        let mut list = family();
        assert!(drag_over(&mut list, 2, Some(1), 4, true));
        assert_eq!(nesting(&list), [(1, 0), (3, 1), (4, 1), (2, 1), (5, 0)]);
        assert!(drag_over(&mut list, 2, Some(1), 5, true));
        assert_eq!(nesting(&list), [(1, 0), (3, 1), (4, 1), (5, 0), (2, 0)]);
    }

    #[core::prelude::v1::test]
    fn dragging_past_a_folded_tab_goes_past_what_it_hides() {
        let mut list = tabs(&[(6, None, None)]);
        list.extend(family());
        list[1].saved.folded = true;
        assert!(drag_over(&mut list, 6, None, 1, true));
        assert_eq!(nesting(&list), [(1, 0), (2, 1), (3, 1), (4, 1), (6, 0), (5, 0)]);
    }

    #[core::prelude::v1::test]
    fn a_tab_that_comes_back_never_splits_a_family() {
        // 4 again, under 1.
        let mut list = family();
        list.remove(3);
        assert_eq!(way_back(&list, 3, Some(1)), (3, Some(1)));
        // One that was between 1 and 2 before 1 opened 2.
        assert_eq!(way_back(&family(), 1, None), (4, None));
        assert_eq!(way_back(&family(), 9, Some(8)), (5, None));
    }

    #[core::prelude::v1::test]
    fn closing_a_folders_last_tab_stays_in_the_folder() {
        let list = tabs(&[(1, Some(1), None), (2, None, None)]);
        assert_eq!(after_closing(&list, 1, None, Some(1), None), 0);
        // With the folder empty there's nowhere in it to stay.
        let list = tabs(&[(2, None, None)]);
        assert_eq!(after_closing(&list, 0, None, Some(1), None), 0);
    }
}
