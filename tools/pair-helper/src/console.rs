//! The terminal: colors for the QR code, and (Windows) keeping a
//! double-clicked window open long enough to read why the helper stopped.

use std::io::{self, IsTerminal, Write};

/// Whether stdout takes ANSI colors. Windows consoles need them turned on.
pub fn colors() -> bool {
    io::stdout().is_terminal() && enable_colors()
}

#[cfg(windows)]
fn enable_colors() -> bool {
    use windows_sys::Win32::System::Console::{
        ENABLE_VIRTUAL_TERMINAL_PROCESSING, GetConsoleMode, GetStdHandle, STD_OUTPUT_HANDLE,
        SetConsoleMode,
    };
    // SAFETY: plain console calls on our own stdout handle.
    unsafe {
        let out = GetStdHandle(STD_OUTPUT_HANDLE);
        let mut mode = 0;
        if GetConsoleMode(out, &mut mode) == 0 {
            return false;
        }
        mode & ENABLE_VIRTUAL_TERMINAL_PROCESSING != 0
            || SetConsoleMode(out, mode | ENABLE_VIRTUAL_TERMINAL_PROCESSING) != 0
    }
}

#[cfg(not(windows))]
fn enable_colors() -> bool {
    true
}

/// Started by a double-click: the console window is ours alone, and
/// closes as soon as we exit.
#[cfg(windows)]
fn own_window() -> bool {
    let mut ids = [0u32; 2];
    // SAFETY: room for two process IDs; we only want the count.
    unsafe { windows_sys::Win32::System::Console::GetConsoleProcessList(ids.as_mut_ptr(), 2) == 1 }
}

#[cfg(not(windows))]
fn own_window() -> bool {
    false
}

/// Prints `msg` and exits; a double-clicked window waits for Enter first.
pub fn fail(msg: impl AsRef<str>) -> ! {
    eprintln!("{}", msg.as_ref());
    if own_window() {
        eprint!("Press Enter to close this window.");
        let _ = io::stderr().flush();
        let _ = io::stdin().read_line(&mut String::new());
    }
    std::process::exit(1)
}
