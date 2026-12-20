//! Where tabs go: tab folders, and the places tabs open in and close to.
//!
//! A Space's tab list reads in one order everywhere (sidebar, icons, strip,
//! ⌘1…⌘9): its folders' tabs first, folder by folder, then the loose ones.
//! `arrange` keeps it so; the rest of the shell only sees a list of tabs.
//!
//! A tab opens beside what opened it, in the same folder; with nothing to sit
//! beside, it opens next to the New Tab button. Closing one goes back where
//! you came from.
use crate::model::{FOLDER_NAME_MAX, MAX_FOLDERS, SavedFolder, SavedTab, START};
use crate::{Browser, Tab, engine, layout, lifecycle};
use gpui::component::native_menu::NativeMenu;
use gpui::{Action, App, Context, Pixels, Point, Window};

/// Where a new tab goes.
#[derive(Clone, Copy, Debug)]
pub(crate) enum Place {
    /// On its own: next to the New Tab button.
    Fresh,
    /// Below the tab it came from (an app window's page counts as none).
    After(u64),
    /// At the top of a folder.
    Folder(u32),
}

/// A closed tab, and where in the list it was.
pub(crate) struct Closed {
    pub saved: SavedTab,
    pub index: usize,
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
    let index = tabs.iter().position(|tab| tab.id == opener)?;
    let folder = tabs[index].saved.folder;
    let mut family = vec![opener];
    let mut position = index + 1;
    while let Some(tab) = tabs.get(position)
        && tab.saved.folder == folder
        && tab.opener.is_some_and(|parent| family.contains(&parent))
    {
        family.push(tab.id);
        position += 1;
    }
    Some(position)
}

/// Which tab comes to the front when the front one closes. `tabs` no longer
/// holds it; `index` is where it was.
///
/// The tab you were on before opening it, if you came straight from there;
/// else the next of the links opened alongside it, so a row of them can be
/// gone through; else the tab they came from; else the one that takes its
/// place, without leaving its folder for one next door.
pub(crate) fn after_closing(
    tabs: &[Tab],
    index: usize,
    opener: Option<u64>,
    folder: Option<u32>,
    came_from: Option<u64>,
) -> usize {
    let find = |id: u64| tabs.iter().position(|tab| tab.id == id);
    if let Some(back) = came_from.and_then(find) {
        return back;
    }
    if let Some(opener) = opener {
        if tabs.get(index).is_some_and(|next| next.opener == Some(opener)) {
            return index;
        }
        if let Some(opener) = find(opener) {
            return opener;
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

    /// Where a tab goes, and the folder it joins there.
    pub(crate) fn place(&self, place: Place) -> (usize, Option<u32>) {
        match place {
            Place::After(opener) => match child_position(&self.tabs, opener) {
                Some(position) => (position, self.tabs[position - 1].saved.folder),
                None => self.place(Place::Fresh),
            },
            Place::Folder(id) => match self.folder(id) {
                Some(_) => {
                    let first = self.tabs.iter().position(|tab| tab.saved.folder == Some(id));
                    (first.unwrap_or(loose_start(&self.tabs)), Some(id))
                }
                None => self.place(Place::Fresh),
            },
            // The strip's New Tab button is at its end, the sidebar's on top.
            Place::Fresh if self.arrangement() == layout::Arrangement::Top => {
                (self.tabs.len(), None)
            }
            Place::Fresh => (loose_start(&self.tabs), None),
        }
    }

    /// Whether a tab shows in the lists: a closed folder shows only the tab
    /// you're on.
    pub(crate) fn tab_shows(&self, index: usize) -> bool {
        index == self.active
            || self.tabs[index]
                .saved
                .folder
                .and_then(|id| self.folder(id))
                .is_none_or(|folder| folder.open)
    }

    /// Steps through the tabs on show, around the ends.
    pub(crate) fn step_tab(&mut self, forward: bool, window: &mut Window, cx: &mut Context<Self>) {
        let count = self.tabs.len();
        let step = if forward { 1 } else { count - 1 };
        let mut index = self.active;
        loop {
            index = (index + step) % count;
            if self.tab_shows(index) {
                break;
            }
        }
        self.activate(index, window, cx);
    }

    /// ⇧⌘T: the tab closed last, back where it was.
    pub(crate) fn reopen_tab(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(Closed { saved, index }) = self.closed.pop() else {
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
        self.tabs.insert(index.min(self.tabs.len()), tab);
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

    /// Moves a tab into a folder, at its end, or out among the loose ones, on
    /// top. It's no longer with the tab that opened it.
    pub(crate) fn move_to_folder(&mut self, tab: u64, folder: Option<u32>, cx: &mut Context<Self>) {
        let Some(from) = self.tabs.iter().position(|candidate| candidate.id == tab) else {
            return;
        };
        if self.tabs[from].saved.folder == folder {
            return;
        }
        let front = self.tabs[self.active].id;
        let mut moved = self.tabs.remove(from);
        moved.saved.folder = folder;
        moved.opener = None;
        match folder {
            Some(_) => self.tabs.push(moved),
            None => self.tabs.insert(0, moved),
        }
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

    /// Tabs as (id, folder, opener).
    fn tabs(list: &[(u64, Option<u32>, Option<u64>)]) -> Vec<Tab> {
        list.iter()
            .map(|&(id, folder, opener)| {
                let mut tab = Tab::new(id, "https://example.com/".into(), false);
                tab.saved.folder = folder;
                tab.opener = opener;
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

    #[core::prelude::v1::test]
    fn closing_a_folders_last_tab_stays_in_the_folder() {
        let list = tabs(&[(1, Some(1), None), (2, None, None)]);
        assert_eq!(after_closing(&list, 1, None, Some(1), None), 0);
        // With the folder empty there's nowhere in it to stay.
        let list = tabs(&[(2, None, None)]);
        assert_eq!(after_closing(&list, 0, None, Some(1), None), 0);
    }
}
