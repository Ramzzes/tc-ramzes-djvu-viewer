//! Keeps the DLL in memory while its code runs, and no longer.
//!
//! Total Commander unloads the plugin before it installs another version of it.
//! At that time a worker thread can still be busy with a page of a window that
//! is closed already. So every thread holds the DLL until it ends. As soon as
//! nobody holds it, its file can be replaced.

use std::io;
use std::mem::{size_of, zeroed};
use std::ptr::{null, null_mut};
use std::sync::{Mutex, PoisonError};

use windows_sys::Win32::Foundation::{
    CloseHandle, ERROR_CLASS_ALREADY_EXISTS, FreeLibrary, GetLastError, HMODULE,
};
use windows_sys::Win32::System::LibraryLoader::{
    FreeLibraryAndExitThread, GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS,
    GET_MODULE_HANDLE_EX_FLAG_UNCHANGED_REFCOUNT, GetModuleHandleExW,
};
use windows_sys::Win32::System::Threading::{CreateThread, STACK_SIZE_PARAM_IS_A_RESERVATION};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    IDC_ARROW, LoadCursorW, RegisterClassExW, UnregisterClassW, WNDCLASSEXW, WNDPROC,
};

use crate::guard;

/// What threads of the standard library get.
const STACK: usize = 2 << 20;

/// The handle of the DLL, null on failure. With `hold`, the DLL stays in memory
/// until the handle is given to `FreeLibrary`.
fn find(hold: bool) -> HMODULE {
    /// Any address inside this DLL.
    static ANCHOR: u8 = 0;
    let flags = match hold {
        true => 0,
        false => GET_MODULE_HANDLE_EX_FLAG_UNCHANGED_REFCOUNT,
    };
    let mut module = null_mut();
    // SAFETY: the address belongs to this module.
    let found = unsafe {
        let address = (&raw const ANCHOR).cast();
        let flags = flags | GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS;
        GetModuleHandleExW(flags, address, &mut module)
    };
    if found == 0 { null_mut() } else { module }
}

pub fn handle() -> HMODULE {
    find(false)
}

/// What a new thread gets.
struct Start {
    module: HMODULE,
    body: Box<dyn FnOnce() + Send>,
}

/// Runs `body` in a thread of its own that holds the DLL. The threads of the
/// standard library cannot do that: they return into the DLL at their end.
pub fn spawn(body: impl FnOnce() + Send + 'static) -> io::Result<()> {
    let module = find(true);
    if module.is_null() {
        return Err(io::Error::last_os_error());
    }
    let body = Box::new(body);
    let start = Box::into_raw(Box::new(Start { module, body }));
    // SAFETY: the thread takes over the box.
    unsafe {
        let flags = STACK_SIZE_PARAM_IS_A_RESERVATION;
        let thread = CreateThread(null(), STACK, Some(run), start.cast(), flags, null_mut());
        if thread.is_null() {
            let error = io::Error::last_os_error();
            drop(Box::from_raw(start));
            FreeLibrary(module);
            return Err(error);
        }
        CloseHandle(thread);
    }
    Ok(())
}

unsafe extern "system" fn run(start: *mut std::ffi::c_void) -> u32 {
    // SAFETY: `spawn` passes the box.
    let Start { module, body } = *unsafe { Box::from_raw(start.cast::<Start>()) };
    // Drops all that belongs to the thread.
    guard((), body);
    // SAFETY: does not return, so the code may be gone.
    unsafe { FreeLibraryAndExitThread(module, 0) }
}

/// The window classes of the DLL. They exist while there is a window that has
/// one of these.
pub struct Classes(());

pub type Class = (*const u16, WNDPROC);

/// How many `Classes` there are.
static USERS: Mutex<usize> = Mutex::new(0);

impl Classes {
    pub fn register(classes: &[Class]) -> Option<Self> {
        let mut users = USERS.lock().unwrap_or_else(PoisonError::into_inner);
        if *users == 0 {
            // Windows keeps the classes of a DLL that is gone. Another version of
            // it at the same address would get the old window procedures.
            unregister(classes);
            for &(name, procedure) in classes {
                // SAFETY: the class is complete and its strings are constants.
                unsafe {
                    let class = WNDCLASSEXW {
                        cbSize: size_of::<WNDCLASSEXW>() as u32,
                        lpfnWndProc: procedure,
                        hInstance: handle(),
                        hCursor: LoadCursorW(null_mut(), IDC_ARROW),
                        lpszClassName: name,
                        ..zeroed()
                    };
                    if RegisterClassExW(&class) == 0 && GetLastError() != ERROR_CLASS_ALREADY_EXISTS
                    {
                        return None;
                    }
                }
            }
        }
        *users += 1;
        Some(Self(()))
    }
}

impl Drop for Classes {
    fn drop(&mut self) {
        let mut users = USERS.lock().unwrap_or_else(PoisonError::into_inner);
        *users -= 1;
    }
}

/// Removes the classes if there is no window left.
pub fn clean_up(classes: &[Class]) {
    let users = USERS.lock().unwrap_or_else(PoisonError::into_inner);
    if *users == 0 {
        unregister(classes);
    }
}

fn unregister(classes: &[Class]) {
    for &(name, _) in classes {
        // SAFETY: fails if the class does not exist or still has windows.
        unsafe { UnregisterClassW(name, handle()) };
    }
}
