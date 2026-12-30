//! The menu with everything that the toolbar has, and some more. A narrow window
//! leaves buttons out, the menu never does.

use std::ptr::null;

use windows_sys::Win32::Foundation::{HWND, POINT};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, CreatePopupMenu, DestroyMenu, HMENU, MF_CHECKED, MF_GRAYED, MF_POPUP,
    MF_SEPARATOR, MF_STRING, TPM_NONOTIFY, TPM_RETURNCMD, TPM_RIGHTALIGN, TPM_RIGHTBUTTON,
    TrackPopupMenuEx,
};

use crate::gdi::wide;
use crate::lang::strings;
use crate::toolbar::Command;

/// What an entry of the menu does.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Action {
    Copy,
    SelectAll,
    Button(Command),
}

/// How an entry looks now.
#[derive(Clone, Copy)]
pub struct Look {
    pub enabled: bool,
    pub checked: bool,
}

enum Entry {
    Action(Action),
    Line,
    Group(&'static str, &'static [Command]),
}

/// Where the menu opens, on the screen.
#[derive(Clone, Copy)]
pub enum Place {
    At(POINT),
    /// To the left of this point.
    LeftOf(POINT),
}

pub struct Menu {
    menu: HMENU,
    /// Their numbers in the menu start from 1.
    actions: Vec<Action>,
}

impl Menu {
    /// Asks `look` about every entry.
    pub fn new(look: impl Fn(Action) -> Look) -> Option<Self> {
        use Command::{
            About, Actual, Back, First, Forward, FullScreen, Height, Info, Last, Next, Outline,
            Pair, Previous, Ribbon, Select, Settings, Thumbnails, TurnLeft, TurnRight, WholePage,
            Width, ZoomIn, ZoomOut,
        };
        let text = strings();
        let button = |command| Entry::Action(Action::Button(command));
        let entries = [
            Entry::Action(Action::Copy),
            Entry::Action(Action::SelectAll),
            button(Select),
            Entry::Line,
            button(Back),
            button(Forward),
            Entry::Group(text.menu_go_to, &[First, Previous, Next, Last]),
            Entry::Line,
            Entry::Group(text.menu_zoom, &[ZoomIn, ZoomOut, Actual, Width, Height]),
            Entry::Group(
                text.menu_view,
                &[WholePage, Ribbon, Pair, TurnLeft, TurnRight],
            ),
            button(Thumbnails),
            button(Outline),
            button(FullScreen),
            Entry::Line,
            button(Settings),
            button(Info),
            button(About),
        ];
        let mut all = Self {
            menu: new_menu()?,
            actions: Vec::new(),
        };
        for entry in entries {
            match entry {
                Entry::Action(action) => all.add(all.menu, action, look(action)),
                // SAFETY: the menu exists.
                Entry::Line => _ = unsafe { AppendMenuW(all.menu, MF_SEPARATOR, 0, null()) },
                Entry::Group(name, commands) => {
                    let group = new_menu()?;
                    let name = wide(name);
                    // From here on it belongs to the menu around it.
                    // SAFETY: both menus exist, the text is zero-terminated.
                    unsafe { AppendMenuW(all.menu, MF_POPUP, group as usize, name.as_ptr()) };
                    for &command in commands {
                        let action = Action::Button(command);
                        all.add(group, action, look(action));
                    }
                }
            }
        }
        Some(all)
    }

    fn add(&mut self, menu: HMENU, action: Action, look: Look) {
        self.actions.push(action);
        let mut flags = MF_STRING;
        if !look.enabled {
            flags |= MF_GRAYED;
        }
        if look.checked {
            flags |= MF_CHECKED;
        }
        let label = wide(&label(action));
        // SAFETY: the menu exists, the text is zero-terminated.
        unsafe { AppendMenuW(menu, flags, self.actions.len(), label.as_ptr()) };
    }

    /// Waits until the user has chosen something or closed the menu. Other
    /// windows of this thread get messages meanwhile.
    pub fn choose(&self, owner: HWND, place: Place) -> Option<Action> {
        let (point, side) = match place {
            Place::At(point) => (point, 0),
            Place::LeftOf(point) => (point, TPM_RIGHTALIGN),
        };
        let flags = TPM_RETURNCMD | TPM_NONOTIFY | TPM_RIGHTBUTTON | side;
        // SAFETY: the menu lives as long as `self`.
        let number = unsafe { TrackPopupMenuEx(self.menu, flags, point.x, point.y, owner, null()) };
        let index = usize::try_from(number).ok()?.checked_sub(1)?;
        self.actions.get(index).copied()
    }
}

impl Drop for Menu {
    fn drop(&mut self) {
        // SAFETY: the menu exists. Its groups go together with it.
        unsafe { DestroyMenu(self.menu) };
    }
}

fn new_menu() -> Option<HMENU> {
    // SAFETY: no memory is involved.
    let menu = unsafe { CreatePopupMenu() };
    (!menu.is_null()).then_some(menu)
}

/// The text of an entry, with its key after a tab.
fn label(action: Action) -> String {
    let text = strings();
    let hint = match action {
        Action::Copy => text.menu_copy,
        Action::SelectAll => text.menu_select_all,
        // The hints of these buttons say more than a menu needs.
        Action::Button(Command::Select) => text.menu_select,
        Action::Button(Command::Back) => text.menu_back,
        Action::Button(Command::Forward) => text.menu_forward,
        Action::Button(Command::Actual) => text.menu_actual,
        Action::Button(command) => command.name(),
    };
    match hint
        .strip_suffix(')')
        .and_then(|hint| hint.rsplit_once(" ("))
    {
        Some((name, key)) => format!("{name}\t{key}"),
        None => hint.into(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_stand_after_a_tab() {
        let button = |command| label(Action::Button(command));
        assert!(button(Command::FullScreen).ends_with("\tF11"));
        assert!(button(Command::Next).ends_with("\tCtrl+Page Down"));
        assert!(label(Action::Copy).ends_with("\tCtrl+C"));
        assert!(!button(Command::Pair).contains(['\t', '(']));
        assert!(!button(Command::Actual).contains('\t'));
    }

    #[test]
    fn every_entry_can_be_built() {
        let menu = Menu::new(|action| Look {
            enabled: action != Action::Copy,
            checked: action == Action::Button(Command::Pair),
        });
        let menu = menu.expect("a menu");
        assert_eq!(menu.actions.len(), 25);
        let mut seen = menu.actions.clone();
        seen.dedup();
        assert_eq!(seen.len(), menu.actions.len());
    }
}
