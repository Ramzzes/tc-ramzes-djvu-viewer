//! The toolbar: a child window above the pages.

use std::cell::{Cell, RefCell};
use std::ffi::c_void;
use std::mem::{offset_of, size_of, transmute, zeroed};
use std::ptr::null_mut;

use windows_sys::Win32::Foundation::{HINSTANCE, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows_sys::Win32::Graphics::Gdi::{
    ClientToScreen, DC_BRUSH, DT_CENTER, DT_NOPREFIX, DT_SINGLELINE, DT_VCENTER, GetStockObject,
    HDC, SetBkColor, SetDCBrushColor, SetTextColor,
};
use windows_sys::Win32::UI::Controls::{
    EM_LIMITTEXT, EM_SETCUEBANNER, EM_SETSEL, ICC_BAR_CLASSES, INITCOMMONCONTROLSEX,
    InitCommonControlsEx, TOOLTIPS_CLASSW, TTF_IDISHWND, TTF_SUBCLASS, TTM_ADDTOOLW, TTM_DELTOOLW,
    TTS_ALWAYSTIP, TTS_NOPREFIX, TTTOOLINFOW, WM_MOUSELEAVE,
};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
    EnableWindow, GetFocus, ReleaseCapture, SetCapture, SetFocus, TME_LEAVE, TRACKMOUSEEVENT,
    TrackMouseEvent, VIRTUAL_KEY, VK_ESCAPE, VK_F3, VK_F11, VK_RETURN, VK_SHIFT,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CallWindowProcW, CreateWindowExW, DLGC_WANTALLKEYS, DefWindowProcW, DestroyWindow,
    EN_KILLFOCUS, ES_AUTOHSCROLL, ES_CENTER, ES_NUMBER, GWLP_USERDATA, GWLP_WNDPROC, GetParent,
    GetWindowLongPtrW, GetWindowTextW, PostMessageW, SW_HIDE, SW_SHOWNA, SWP_NOACTIVATE,
    SWP_NOZORDER, SendMessageW, SetWindowLongPtrW, SetWindowPos, SetWindowTextW, ShowWindow,
    WM_CAPTURECHANGED, WM_CHAR, WM_COMMAND, WM_CTLCOLOREDIT, WM_CTLCOLORSTATIC, WM_ERASEBKGND,
    WM_GETDLGCODE, WM_KEYDOWN, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MOUSEMOVE, WM_PAINT,
    WM_PRINTCLIENT, WM_SETFOCUS, WM_SETFONT, WM_SIZE, WNDPROC, WS_CHILD, WS_CLIPCHILDREN,
    WS_DISABLED, WS_POPUP, WS_VISIBLE,
};
use windows_sys::w;

use crate::gdi::{self, Font, Palette, wide};
use crate::icons::Icon;
use crate::lang::strings;
use crate::layout::typed_zoom;
use crate::menu::Look;
use crate::view::{View, is_down, with_view};
use crate::{guard, point_of};

pub const CLASS_NAME: *const u16 = w!("TCRamzesDjvuViewerBar");

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Command {
    First,
    Previous,
    Next,
    Last,
    ZoomOut,
    ZoomIn,
    Actual,
    Width,
    Height,
    WholePage,
    Ribbon,
    Pair,
    Thumbnails,
    Outline,
    FindNext,
    FindPrevious,
    Back,
    Forward,
    TurnLeft,
    TurnRight,
    Select,
    Info,
    About,
    Settings,
    FullScreen,
    /// The menu, if some buttons have no room.
    More,
}

/// What the toolbar shows.
#[derive(Clone, PartialEq, Default)]
pub struct State {
    /// Number of the current page, from 1, and how many there are. Both are 0
    /// while there is no document.
    pub page: usize,
    pub pages: usize,
    pub percent: u32,
    /// The buttons that are switched on.
    pub active: Vec<Command>,
    pub at_start: bool,
    pub at_end: bool,
    pub has_text: bool,
    pub has_outline: bool,
    pub can_go_back: bool,
    pub can_go_forward: bool,
    /// How far the search is.
    pub found: String,
}

#[derive(Clone, Copy, PartialEq)]
enum Kind {
    Button(Command),
    PageField,
    PageCount,
    PercentField,
    Separator,
    /// The room that the others leave.
    Space,
    SearchField,
    Found,
}

/// The toolbar from left to right, in groups. The last group is at the right
/// edge. The numbers tell what to leave out in a narrow window, the lowest
/// first: these are buttons that a key can replace.
const GROUPS: [&[(Kind, u8)]; 11] = [
    &[
        (Kind::Button(Command::Thumbnails), 10),
        (Kind::Button(Command::Outline), 10),
    ],
    &[
        (Kind::Button(Command::First), 1),
        (Kind::Button(Command::Previous), 13),
        (Kind::PageField, 15),
        (Kind::PageCount, 14),
        (Kind::Button(Command::Next), 13),
        (Kind::Button(Command::Last), 1),
    ],
    &[
        (Kind::Button(Command::Back), 2),
        (Kind::Button(Command::Forward), 2),
    ],
    &[
        (Kind::Button(Command::ZoomOut), 4),
        (Kind::PercentField, 7),
        (Kind::Button(Command::ZoomIn), 4),
    ],
    &[
        (Kind::Button(Command::Actual), 9),
        (Kind::Button(Command::Width), 9),
        (Kind::Button(Command::Height), 9),
    ],
    &[
        (Kind::Button(Command::WholePage), 8),
        (Kind::Button(Command::Ribbon), 8),
    ],
    &[
        (Kind::Button(Command::FullScreen), 3),
        (Kind::Button(Command::Pair), 8),
    ],
    &[
        (Kind::Button(Command::TurnLeft), 5),
        (Kind::Button(Command::TurnRight), 5),
    ],
    &[(Kind::Button(Command::Select), 11)],
    &[
        (Kind::SearchField, 12),
        (Kind::Button(Command::FindPrevious), 12),
        (Kind::Button(Command::FindNext), 12),
        (Kind::Found, 12),
    ],
    &[
        (Kind::Button(Command::Settings), 0),
        (Kind::Button(Command::Info), 6),
        (Kind::Button(Command::About), 0),
    ],
];

struct Item {
    kind: Kind,
    area: RECT,
}

pub struct Bar {
    window: HWND,
    /// Number of the page.
    field: HWND,
    percent: HWND,
    search: HWND,
    tips: HWND,
    dpi: Cell<u32>,
    /// Side of the pictures on the buttons, at 96 dpi.
    icons: Cell<i32>,
    font: RefCell<Font>,
    /// For the button that has text instead of a picture.
    button_font: RefCell<Font>,
    items: RefCell<Vec<Item>>,
    state: RefCell<State>,
    /// Whether Lister fills the screen, if it can.
    full_screen: Cell<Option<bool>>,
    hover: Cell<Option<Command>>,
    pressed: Cell<Option<Command>>,
}

impl Command {
    /// Arrows and signs need less room than the other pictures.
    fn is_narrow(self) -> bool {
        matches!(
            self,
            Self::First
                | Self::Previous
                | Self::Next
                | Self::Last
                | Self::Back
                | Self::Forward
                | Self::ZoomOut
                | Self::ZoomIn
                | Self::FindNext
                | Self::FindPrevious
                | Self::More
        )
    }

    fn icon(self) -> Option<Icon> {
        Some(match self {
            Self::First => Icon::First,
            Self::Previous => Icon::Previous,
            Self::Next => Icon::Next,
            Self::Last => Icon::Last,
            Self::ZoomOut => Icon::ZoomOut,
            Self::ZoomIn => Icon::ZoomIn,
            Self::Width => Icon::Width,
            Self::Height => Icon::Height,
            Self::WholePage => Icon::Page,
            Self::Ribbon => Icon::Ribbon,
            Self::Pair => Icon::Pair,
            Self::Thumbnails => Icon::Thumbnails,
            Self::Outline => Icon::Outline,
            Self::FindNext => Icon::Down,
            Self::FindPrevious => Icon::Up,
            Self::Back => Icon::Back,
            Self::Forward => Icon::Forward,
            Self::TurnLeft => Icon::TurnLeft,
            Self::TurnRight => Icon::TurnRight,
            Self::Select => Icon::Select,
            Self::Info => Icon::Info,
            Self::About => Icon::About,
            Self::Settings => Icon::Settings,
            Self::FullScreen => Icon::FullScreen,
            Self::More => Icon::More,
            Self::Actual => return None,
        })
    }

    /// What it does, with its key in brackets.
    pub fn name(self) -> &'static str {
        let text = strings();
        match self {
            Self::First => text.first_page,
            Self::Previous => text.previous_page,
            Self::Next => text.next_page,
            Self::Last => text.last_page,
            Self::ZoomOut => text.zoom_out,
            Self::ZoomIn => text.zoom_in,
            Self::Actual => text.actual_size,
            Self::Width => text.fit_width,
            Self::Height => text.fit_height,
            Self::WholePage => text.whole_page,
            Self::Ribbon => text.ribbon,
            Self::Pair => text.pair,
            Self::Thumbnails => text.thumbnails,
            Self::Outline => text.outline,
            Self::Select => text.select,
            Self::Info => text.info,
            Self::About => text.about,
            Self::Settings => text.settings,
            Self::FullScreen => text.full_screen,
            Self::More => text.more,
            Self::Back => text.back,
            Self::Forward => text.forward,
            Self::TurnLeft => text.turn_left,
            Self::TurnRight => text.turn_right,
            Self::FindNext => text.find_next,
            Self::FindPrevious => text.find_previous,
        }
    }

    /// The same, or why it does not work now.
    fn hint(self, state: &State, full_screen: Option<bool>) -> &'static str {
        let text = strings();
        match self {
            Self::Outline if state.pages > 0 && !state.has_outline => text.no_outline,
            Self::FindNext | Self::FindPrevious if state.lacks_text() => text.no_text,
            Self::Select if state.lacks_text() => text.nothing_to_select,
            Self::FullScreen if full_screen.is_none() => text.no_full_screen,
            Self::FullScreen if full_screen == Some(true) => text.leave_full_screen,
            command => command.name(),
        }
    }
}

/// The buttons that the test host presses, by letters of its own.
#[cfg(feature = "selftest")]
pub fn test_command(letter: u8) -> Option<Command> {
    Some(match letter {
        b'E' => Command::WholePage,
        b'H' => Command::Actual,
        b'M' => Command::Width,
        b'V' => Command::Height,
        b'R' => Command::Ribbon,
        b'D' => Command::Pair,
        b'T' => Command::Thumbnails,
        b'B' => Command::Outline,
        b'J' => Command::TurnLeft,
        b'K' => Command::TurnRight,
        b'S' => Command::Select,
        b'I' => Command::Info,
        b'A' => Command::About,
        b'O' => Command::Settings,
        _ => return None,
    })
}

impl State {
    fn enabled(&self, command: Command) -> bool {
        matches!(command, Command::About | Command::Settings | Command::More)
            || self.pages > 0
                && match command {
                    Command::First | Command::Previous => !self.at_start,
                    Command::Next | Command::Last => !self.at_end,
                    Command::Outline => self.has_outline,
                    Command::FindNext | Command::FindPrevious | Command::Select => self.has_text,
                    Command::Back => self.can_go_back,
                    Command::Forward => self.can_go_forward,
                    _ => true,
                }
    }

    fn lacks_text(&self) -> bool {
        self.pages > 0 && !self.has_text
    }
}

impl Bar {
    /// Creates the toolbar in `parent`. Its class must be registered.
    pub fn new(parent: HWND, instance: HINSTANCE, dpi: u32) -> Option<Self> {
        // SAFETY: the classes exist, the strings are constants.
        unsafe {
            let window = CreateWindowExW(
                0,
                CLASS_NAME,
                null_mut(),
                WS_CHILD | WS_VISIBLE | WS_CLIPCHILDREN,
                0,
                0,
                0,
                0,
                parent,
                null_mut(),
                instance,
                null_mut(),
            );
            if window.is_null() {
                return None;
            }
            let edit = |style: i32, limit: usize| {
                let field = CreateWindowExW(
                    0,
                    w!("EDIT"),
                    null_mut(),
                    WS_CHILD | WS_VISIBLE | WS_DISABLED | style as u32,
                    0,
                    0,
                    0,
                    0,
                    window,
                    null_mut(),
                    instance,
                    null_mut(),
                );
                if field.is_null() {
                    return None;
                }
                SendMessageW(field, EM_LIMITTEXT, limit, 0);
                let original = GetWindowLongPtrW(field, GWLP_WNDPROC);
                SetWindowLongPtrW(field, GWLP_USERDATA, original);
                SetWindowLongPtrW(field, GWLP_WNDPROC, field_proc as *const () as _);
                Some(field)
            };
            let field = edit(ES_NUMBER | ES_CENTER, 6)?;
            let percent = edit(ES_CENTER, 8)?;
            let search = edit(ES_AUTOHSCROLL, 200)?;

            // Hints are a comfort: the toolbar works without them.
            let classes = INITCOMMONCONTROLSEX {
                dwSize: size_of::<INITCOMMONCONTROLSEX>() as u32,
                dwICC: ICC_BAR_CLASSES,
            };
            InitCommonControlsEx(&classes);
            let tips = CreateWindowExW(
                0,
                TOOLTIPS_CLASSW,
                null_mut(),
                WS_POPUP | TTS_ALWAYSTIP | TTS_NOPREFIX,
                0,
                0,
                0,
                0,
                window,
                null_mut(),
                instance,
                null_mut(),
            );
            let bar = Self {
                window,
                field,
                percent,
                search,
                tips,
                dpi: Cell::new(dpi),
                icons: Cell::new(ICON),
                font: RefCell::new(Font::message(dpi)),
                button_font: RefCell::new(Font::message(dpi)),
                items: RefCell::default(),
                state: RefCell::default(),
                full_screen: Cell::new(None),
                hover: Cell::new(None),
                pressed: Cell::new(None),
            };
            bar.set_language();
            Some(bar)
        }
    }

    pub fn window(&self) -> HWND {
        self.window
    }

    pub fn set_dpi(&self, dpi: u32) {
        self.dpi.set(dpi);
        // The fields use the old font until they get the new one.
        let old = self.font.replace(Font::message(dpi));
        self.set_icons(self.icons.get());
        drop(old);
    }

    /// Takes over the texts of another language.
    pub fn set_language(&self) {
        let cue = wide(strings().search);
        // SAFETY: the text is zero-terminated, and the field copies it.
        unsafe { SendMessageW(self.search, EM_SETCUEBANNER, 1, cue.as_ptr() as LPARAM) };
        gdi::redraw(self.search);
        self.arrange();
    }

    /// Another size of the pictures, at 96 dpi. The buttons grow with them.
    pub fn set_icons(&self, size: i32) {
        self.icons.set(size);
        let dpi = self.dpi.get() * size as u32 / ICON as u32;
        self.button_font.replace(Font::message(dpi));
        self.arrange();
    }

    /// `length` pixels of a screen with 96 dpi.
    fn unit(&self, length: i32) -> i32 {
        length * self.dpi.get() as i32 / 96
    }

    /// The same for the buttons: `length` belongs to pictures of the usual size.
    fn button_unit(&self, length: i32) -> i32 {
        self.unit(length * self.icons.get()) / ICON
    }

    /// Height of the fields.
    fn field_height(&self) -> i32 {
        let (_, text) = self.font.borrow().measure(self.window, "0");
        self.unit(28).max(text + self.unit(8))
    }

    pub fn height(&self) -> i32 {
        (self.button_unit(28).max(self.field_height())) + self.unit(8)
    }

    /// Places the buttons from left to right.
    pub fn arrange(&self) {
        let window = gdi::client_rect(self.window).right;
        let state = self.state.borrow();
        let font = self.font.borrow();
        let measure = |text: &str| font.measure(self.window, text).0;
        let digits = state.pages.to_string().len().max(3);
        let button = self.button_unit(28);
        let field = self.field_height();
        let (space, start) = (self.unit(1), self.unit(3));
        let shortest = self.unit(80);
        let found = measure(&state.found).max(measure("00 / 00")) + self.unit(8);
        // Without a search its place is empty, and the buttons need it more.
        let has_found = state.has_text && !state.found.is_empty();
        let width = |kind: Kind| match kind {
            Kind::Button(Command::Actual) => {
                let font = self.button_font.borrow();
                font.measure(self.window, ACTUAL_SIZE).0 + self.button_unit(10)
            }
            Kind::Button(command) if command.is_narrow() => self.button_unit(20),
            Kind::Button(_) => self.button_unit(24),
            Kind::PageField => measure(&"0".repeat(digits)) + self.unit(12),
            Kind::PageCount => measure(&page_count(state.pages)) + self.unit(8),
            Kind::PercentField => measure("0000%") + self.unit(8),
            Kind::Separator => self.unit(5),
            Kind::Space => self.unit(8),
            Kind::SearchField => shortest,
            Kind::Found if has_found => found,
            Kind::Found => 0,
        };
        // Leave out more and more until the rest fits.
        let mut kinds: Vec<(Kind, i32)> = Vec::new();
        let mut free = 0;
        let last = GROUPS
            .iter()
            .copied()
            .flatten()
            .map(|(_, rank)| *rank)
            .max();
        for least in 0..=last.unwrap_or(0) + 1 {
            kinds.clear();
            let mut all = GROUPS.iter().copied().flatten();
            let is_short = all.any(|(_, rank)| *rank < least);
            for (number, group) in GROUPS.iter().enumerate() {
                let is_last = number + 1 == GROUPS.len();
                let before = match is_last {
                    true => Kind::Space,
                    false => Kind::Separator,
                };
                let group = group.iter().filter(|(_, rank)| *rank >= least);
                let more = (is_last && is_short).then_some(Kind::Button(Command::More));
                let mut group = group.map(|&(kind, _)| kind).chain(more).peekable();
                if (is_last || !kinds.is_empty()) && group.peek().is_some() {
                    kinds.push((before, width(before)));
                }
                kinds.extend(group.map(|kind| (kind, width(kind))));
            }
            let used: i32 = kinds.iter().map(|(_, width)| width + space).sum();
            free = window - start * 2 - used;
            if free >= 0 {
                break;
            }
        }

        let height = self.height();
        let mut x = start;
        let mut items = Vec::new();
        // In a wide window it is kept free, so that nothing moves when a search
        // starts.
        let is_kept = state.has_text && !has_found;
        let is_kept = is_kept && kinds.iter().any(|(kind, _)| *kind == Kind::Found);
        let kept = if is_kept { free.clamp(0, found) } else { 0 };
        free -= kept;
        for (kind, mut width) in kinds {
            if kind == Kind::SearchField {
                let more = free.clamp(0, self.unit(220) - shortest);
                (width, free) = (width + more, free - more);
            } else if kind == Kind::Found {
                width += kept;
            } else if kind == Kind::Space {
                width += free.max(0);
            }
            let tall = match kind {
                Kind::PageField | Kind::PercentField | Kind::SearchField => field,
                _ => button,
            };
            let area = RECT {
                left: x,
                top: (height - tall) / 2,
                right: x + width,
                bottom: (height + tall) / 2,
            };
            items.push(Item { kind, area });
            x = area.right + space;
        }
        drop(state);

        let text = font.measure(self.window, "0").1;
        for (field, kind, icon) in [
            (self.field, Kind::PageField, 0),
            (self.percent, Kind::PercentField, 0),
            (self.search, Kind::SearchField, self.unit(24)),
        ] {
            let area = items.iter().find(|item| item.kind == kind);
            let area = area.map(|item| item.area);
            // The field itself has no border, the toolbar draws it around.
            let border = self.unit(1).max(1);
            let place = area.unwrap_or_default();
            // SAFETY: the windows belong to this thread.
            unsafe {
                SendMessageW(field, WM_SETFONT, font.handle() as usize, 0);
                SetWindowPos(
                    field,
                    null_mut(),
                    place.left + border + icon,
                    (height - text) / 2,
                    (place.right - place.left - 2 * border - icon).max(0),
                    text,
                    SWP_NOZORDER | SWP_NOACTIVATE,
                );
                ShowWindow(field, if area.is_some() { SW_SHOWNA } else { SW_HIDE });
            }
        }
        // SAFETY: as above.
        unsafe { SendMessageW(self.tips, WM_SETFONT, font.handle() as usize, 0) };
        self.set_hints(&items);
        self.items.replace(items);
        self.redraw();
    }

    fn set_hints(&self, items: &[Item]) {
        if self.tips.is_null() {
            return;
        }
        let state = self.state.borrow();
        let tool = |flags, id, rect, text: *mut u16| TTTOOLINFOW {
            // Without the last field, which old common controls refuse.
            cbSize: offset_of!(TTTOOLINFOW, lpReserved) as u32,
            uFlags: flags,
            hwnd: self.window,
            uId: id,
            rect,
            lpszText: text,
            // SAFETY: the other fields may be zero.
            ..unsafe { zeroed() }
        };
        let send = |message, tool: &TTTOOLINFOW| {
            // SAFETY: the control copies what it needs.
            unsafe { SendMessageW(self.tips, message, 0, &raw const *tool as LPARAM) };
        };
        let old = 0..GROUPS.iter().map(|group| group.len() + 2).sum();
        for id in old.chain([self.field, self.percent, self.search].map(|field| field as usize)) {
            send(TTM_DELTOOLW, &tool(0, id, RECT::default(), null_mut()));
        }
        for (index, item) in items.iter().enumerate() {
            let (hint, field) = match item.kind {
                Kind::Button(command) => (command.hint(&state, self.full_screen.get()), null_mut()),
                Kind::PageField => (strings().page_number, self.field),
                Kind::PercentField => (strings().percent, self.percent),
                // The mouse goes through a field that is switched off.
                Kind::SearchField if state.lacks_text() => (strings().no_text, null_mut()),
                Kind::SearchField => (strings().search_hint, self.search),
                _ => continue,
            };
            let mut hint = wide(hint);
            let (id, flags) = match field.is_null() {
                true => (index, TTF_SUBCLASS),
                false => (field as usize, TTF_SUBCLASS | TTF_IDISHWND),
            };
            send(TTM_ADDTOOLW, &tool(flags, id, item.area, hint.as_mut_ptr()));
        }
    }

    /// Shows another state.
    pub fn set_state(&self, state: State) {
        if *self.state.borrow() == state {
            return;
        }
        let old = self.state.replace(state);
        let (page, percent, other_width) = {
            let state = self.state.borrow();
            // SAFETY: the windows belong to this thread.
            unsafe {
                EnableWindow(self.field, (state.pages > 0).into());
                EnableWindow(self.percent, (state.pages > 0).into());
                EnableWindow(self.search, state.has_text.into());
            }
            let look = |state: &State| (state.pages, state.has_text, state.has_outline);
            let found = old.found.len() != state.found.len();
            let other_width = look(&old) != look(&state) || found;
            (state.page, state.percent, other_width)
        };
        if other_width {
            self.arrange();
        }
        // Do not write over what the user is typing.
        // SAFETY: no memory is involved.
        let focus = unsafe { GetFocus() };
        if old.page != page && focus != self.field {
            self.show_page_number();
        }
        if (old.percent != percent || old.pages == 0) && focus != self.percent {
            self.show_percent();
        }
        self.redraw();
    }

    /// Tells whether Lister fills the screen, or `None` if it cannot.
    pub fn set_full_screen(&self, full_screen: Option<bool>) {
        if self.full_screen.replace(full_screen) != full_screen {
            self.set_hints(&self.items.borrow());
            self.redraw();
        }
    }

    fn enabled(&self, state: &State, command: Command) -> bool {
        match command {
            Command::FullScreen => self.full_screen.get().is_some(),
            command => state.enabled(command),
        }
    }

    /// How a command looks in the menu.
    pub fn look(&self, command: Command) -> Look {
        let state = self.state.borrow();
        let enabled = self.enabled(&state, command);
        let checked = enabled && self.active(&state, command);
        Look { enabled, checked }
    }

    fn active(&self, state: &State, command: Command) -> bool {
        let full_screen = command == Command::FullScreen && self.full_screen.get() == Some(true);
        state.active.contains(&command) || full_screen
    }

    /// Where the menu of the last button opens: its lower right corner on the
    /// screen.
    pub fn menu_corner(&self) -> Option<POINT> {
        let items = self.items.borrow();
        let button = Kind::Button(Command::More);
        let area = items.iter().find(|item| item.kind == button)?.area;
        let mut corner = POINT {
            x: area.right,
            y: area.bottom,
        };
        // SAFETY: `corner` is writable.
        unsafe { ClientToScreen(self.window, &mut corner) };
        Some(corner)
    }

    /// Whether the user is busy with the toolbar.
    pub fn is_in_use(&self) -> bool {
        // SAFETY: no memory is involved.
        let focus = unsafe { GetFocus() };
        self.pressed.get().is_some() || [self.field, self.percent, self.search].contains(&focus)
    }

    pub fn redraw(&self) {
        gdi::redraw(self.window);
    }

    fn show_page_number(&self) {
        let text = match self.state.borrow().page {
            0 => String::new(),
            page => page.to_string(),
        };
        // SAFETY: the text is zero-terminated.
        unsafe { SetWindowTextW(self.field, wide(&text).as_ptr()) };
    }

    fn show_percent(&self) {
        let text = match &*self.state.borrow() {
            State { pages: 0, .. } => String::new(),
            State { percent, .. } => format!("{percent}%"),
        };
        // SAFETY: the text is zero-terminated.
        unsafe { SetWindowTextW(self.percent, wide(&text).as_ptr()) };
    }

    /// Moves the keyboard to the page number.
    pub fn edit_page_number(&self) {
        // SAFETY: the window belongs to this thread.
        unsafe { SetFocus(self.field) };
    }

    /// Moves the keyboard to the search field. Returns whether there is one.
    pub fn edit_search(&self) -> bool {
        let items = self.items.borrow();
        let shown = items.iter().any(|item| item.kind == Kind::SearchField);
        if !shown || !self.state.borrow().has_text {
            return false;
        }
        drop(items);
        // SAFETY: the window belongs to this thread.
        unsafe { SetFocus(self.search) };
        true
    }

    /// The text to search for.
    pub fn search_text(&self) -> String {
        typed(self.search)
    }

    pub fn set_search_text(&self, text: &str) {
        // SAFETY: the text is zero-terminated.
        unsafe { SetWindowTextW(self.search, wide(text).as_ptr()) };
    }

    /// The enabled button at a point.
    fn button_at(&self, (x, y): (i32, i32)) -> Option<Command> {
        let items = self.items.borrow();
        let hit = items.iter().find(|item| {
            let area = item.area;
            (area.left..area.right).contains(&x) && (area.top..area.bottom).contains(&y)
        })?;
        match hit.kind {
            Kind::Button(command) if self.enabled(&self.state.borrow(), command) => Some(command),
            _ => None,
        }
    }

    fn paint(&self, dc: HDC, palette: &Palette) {
        let window = gdi::client_rect(self.window);
        let state = self.state.borrow();
        let line = DT_SINGLELINE | DT_VCENTER | DT_NOPREFIX;
        let border = self.unit(1).max(1);
        gdi::fill(dc, window, palette.bar);
        let edge = RECT {
            top: window.bottom - border,
            ..window
        };
        gdi::fill(dc, edge, palette.border);

        let items = self.items.borrow();
        self.font.borrow().with(dc, || {
            for Item { kind, area } in items.iter() {
                match *kind {
                    Kind::SearchField => {
                        let (field, color) = match state.has_text {
                            true => (palette.field, palette.field_text),
                            false => (palette.bar, palette.disabled),
                        };
                        gdi::fill(dc, *area, field);
                        let edge = match state.has_text {
                            true => palette.border,
                            false => palette.active,
                        };
                        gdi::frame(dc, *area, border, edge);
                        let size = self.unit(14);
                        let corner = (
                            area.left + self.unit(6),
                            (area.top + area.bottom - size) / 2,
                        );
                        let values = Icon::Search.coverage(size as u32);
                        gdi::mask(dc, corner, size as u32, values, color, field);
                    }
                    Kind::Found => {
                        gdi::text(dc, *area, &state.found, line | DT_CENTER, palette.text);
                    }
                    Kind::Button(command) => self.paint_button(dc, palette, &state, command, *area),
                    Kind::PageField | Kind::PercentField => {
                        gdi::fill(dc, *area, palette.field);
                        gdi::frame(dc, *area, border, palette.border);
                    }
                    Kind::PageCount => {
                        let count = page_count(state.pages);
                        gdi::text(dc, *area, &count, line | DT_CENTER, palette.text);
                    }
                    Kind::Space => {}
                    Kind::Separator => {
                        let middle = (area.left + area.right) / 2;
                        let rule = RECT {
                            left: middle,
                            right: middle + border,
                            top: area.top + self.unit(4),
                            bottom: area.bottom - self.unit(4),
                        };
                        gdi::fill(dc, rule, palette.active);
                    }
                }
            }
        });
    }

    fn paint_button(
        &self,
        dc: HDC,
        palette: &Palette,
        state: &State,
        command: Command,
        area: RECT,
    ) {
        let enabled = self.enabled(state, command);
        let active = enabled && self.active(state, command);
        let hover = enabled && self.hover.get() == Some(command);
        let pressed = hover && self.pressed.get() == Some(command);
        let background = match (active || pressed, hover) {
            (true, _) => palette.active,
            (_, true) => palette.hover,
            _ => palette.bar,
        };
        gdi::fill(dc, area, background);
        let color = match enabled {
            true => palette.text,
            false => palette.disabled,
        };
        match command.icon() {
            Some(icon) => {
                let size = self.button_unit(ICON);
                let corner = (
                    (area.left + area.right - size) / 2,
                    (area.top + area.bottom - size) / 2,
                );
                let values = icon.coverage(size as u32);
                gdi::mask(dc, corner, size as u32, values, color, background);
            }
            None => {
                let format = DT_SINGLELINE | DT_VCENTER | DT_CENTER | DT_NOPREFIX;
                self.button_font
                    .borrow()
                    .with(dc, || gdi::text(dc, area, ACTUAL_SIZE, format, color));
            }
        }
    }
}

impl Drop for Bar {
    fn drop(&mut self) {
        // The hints belong to the window of Lister, which can stay for the next
        // file. The other windows go together with the toolbar.
        // SAFETY: the window belongs to this thread or is null.
        unsafe { DestroyWindow(self.tips) };
    }
}

const ACTUAL_SIZE: &str = "1:1";
/// The usual side of the pictures, at 96 dpi.
const ICON: i32 = 16;

/// The text of a field.
fn typed(field: HWND) -> String {
    let mut text = [0u16; 256];
    // SAFETY: the length matches the buffer.
    let length = unsafe { GetWindowTextW(field, text.as_mut_ptr(), text.len() as i32) };
    String::from_utf16_lossy(&text[..length.max(0) as usize])
}

fn page_count(pages: usize) -> String {
    match pages {
        0 => "/".into(),
        pages => format!("/ {pages}"),
    }
}

pub unsafe extern "system" fn bar_proc(
    window: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    let handled = guard(None, || {
        // SAFETY: the parent is the frame.
        let frame = unsafe { GetParent(window) };
        with_view(frame, |view| {
            handle_bar(view, view.bar()?, message, wparam, lparam)
        })?
    });
    // SAFETY: the arguments come from Windows.
    handled.unwrap_or_else(|| unsafe { DefWindowProcW(window, message, wparam, lparam) })
}

fn handle_bar(
    view: &View,
    bar: &Bar,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> Option<LRESULT> {
    match message {
        WM_PAINT => gdi::paint(bar.window, |dc| bar.paint(dc, &view.palette())),
        WM_PRINTCLIENT => bar.paint(wparam as *mut c_void, &view.palette()),
        WM_ERASEBKGND => return Some(1),
        WM_SIZE => bar.arrange(),
        WM_MOUSEMOVE => {
            let hover = bar.button_at(point_of(lparam));
            if bar.hover.replace(hover) != hover {
                bar.redraw();
            }
            let mut track = TRACKMOUSEEVENT {
                cbSize: size_of::<TRACKMOUSEEVENT>() as u32,
                dwFlags: TME_LEAVE,
                hwndTrack: bar.window,
                dwHoverTime: 0,
            };
            // SAFETY: the structure is complete.
            unsafe { TrackMouseEvent(&mut track) };
        }
        WM_MOUSELEAVE => {
            bar.hover.set(None);
            bar.redraw();
        }
        WM_LBUTTONDOWN => {
            // Takes the focus back from the page number.
            view.take_focus();
            let button = bar.button_at(point_of(lparam));
            bar.pressed.set(button);
            bar.hover.set(button);
            if button.is_some() {
                // SAFETY: the window belongs to this thread.
                unsafe { SetCapture(bar.window) };
            }
            bar.redraw();
        }
        WM_LBUTTONUP => {
            let pressed = bar.pressed.take();
            // SAFETY: as above.
            unsafe { ReleaseCapture() };
            bar.redraw();
            if let Some(command) = pressed
                && bar.button_at(point_of(lparam)) == Some(command)
            {
                view.command(command);
            }
        }
        WM_CAPTURECHANGED => {
            bar.pressed.set(None);
            bar.redraw();
        }
        WM_COMMAND if (wparam >> 16) as u32 == EN_KILLFOCUS && lparam == bar.field as LPARAM => {
            bar.show_page_number();
        }
        WM_COMMAND if (wparam >> 16) as u32 == EN_KILLFOCUS && lparam == bar.percent as LPARAM => {
            bar.show_percent();
        }
        // The second one comes from fields that are switched off.
        WM_CTLCOLOREDIT | WM_CTLCOLORSTATIC => {
            let (dc, palette) = (wparam as HDC, view.palette());
            let (text, field) = match message {
                WM_CTLCOLOREDIT => (palette.field_text, palette.field),
                _ if lparam == bar.search as LPARAM => (palette.disabled, palette.bar),
                _ => (palette.disabled, palette.field),
            };
            // SAFETY: Windows passes the device context of the field.
            return Some(unsafe {
                SetTextColor(dc, text);
                SetBkColor(dc, field);
                SetDCBrushColor(dc, field);
                GetStockObject(DC_BRUSH) as LRESULT
            });
        }
        _ => return None,
    }
    Some(0)
}

/// Window procedure of the fields: Enter goes to the page or to the next match,
/// Esc returns to the document instead of closing Lister.
unsafe extern "system" fn field_proc(
    window: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    // SAFETY: the original procedure was stored by `Bar::new`.
    let original = || unsafe {
        let procedure = GetWindowLongPtrW(window, GWLP_USERDATA) as *const c_void;
        let procedure = transmute::<*const c_void, WNDPROC>(procedure);
        CallWindowProcW(procedure, window, message, wparam, lparam)
    };
    let handled = guard(None, || {
        match message {
            WM_GETDLGCODE => return Some(DLGC_WANTALLKEYS as LRESULT),
            WM_KEYDOWN if wparam as VIRTUAL_KEY == VK_F11 => {
                // SAFETY: the parents are the toolbar and the frame.
                let frame = unsafe { GetParent(GetParent(window)) };
                return with_view(frame, |view| view.key(VK_F11))?.then_some(0);
            }
            // These would beep.
            WM_CHAR if matches!(wparam, 9 | 13 | 27) => return Some(0),
            WM_SETFOCUS => {
                // Later than the click that brought the focus here.
                // SAFETY: the window belongs to this thread.
                unsafe { PostMessageW(window, EM_SETSEL, 0, -1) };
                return None;
            }
            WM_KEYDOWN if matches!(wparam as VIRTUAL_KEY, VK_RETURN | VK_ESCAPE | VK_F3) => {}
            _ => return None,
        }
        // SAFETY: the parents are the toolbar and the frame.
        let frame = unsafe { GetParent(GetParent(window)) };
        with_view(frame, |view| {
            let Some(bar) = view.bar() else {
                return;
            };
            let enter = wparam as VIRTUAL_KEY == VK_RETURN;
            if window == bar.search || wparam as VIRTUAL_KEY == VK_F3 {
                match wparam as VIRTUAL_KEY {
                    // The keyboard stays here for the next match.
                    VK_RETURN | VK_F3 => view.find_typed(!is_down(VK_SHIFT)),
                    _ => {
                        view.stop_search();
                        view.take_focus();
                    }
                }
                return;
            }
            if window == bar.percent {
                let zoom = typed_zoom(&typed(bar.percent));
                view.take_focus();
                if let (true, Some(zoom)) = (enter, zoom) {
                    view.set_zoom(zoom, None);
                }
                // Also after nonsense and after Esc.
                bar.show_percent();
                return;
            }
            let number = typed(bar.field).trim().parse::<usize>();
            view.take_focus();
            if let (true, Ok(number)) = (enter, number) {
                view.jump(number.saturating_sub(1));
            }
        });
        Some(0)
    });
    handled.unwrap_or_else(original)
}
