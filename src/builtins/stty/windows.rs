use super::*;
#[cfg(windows)]
use crate::win32_ffi::sys_handle;
#[cfg(windows)]
use windows_sys::Win32::Foundation::{CloseHandle, INVALID_HANDLE_VALUE};
#[cfg(windows)]
use windows_sys::Win32::Storage::FileSystem::CreateFileW;
#[cfg(windows)]
use windows_sys::Win32::System::Console::{
    GetConsoleMode, GetConsoleScreenBufferInfo, SetConsoleMode, SetConsoleScreenBufferSize,
    SetConsoleWindowInfo, CONSOLE_SCREEN_BUFFER_INFO, COORD, SMALL_RECT,
};

#[cfg(windows)]
const ENABLE_PROCESSED_INPUT: u32 = 0x0001;
#[cfg(windows)]
const ENABLE_LINE_INPUT: u32 = 0x0002;
#[cfg(windows)]
const ENABLE_ECHO_INPUT: u32 = 0x0004;
#[cfg(windows)]
const CONSOLE_RAW_MASK: u32 = ENABLE_LINE_INPUT | ENABLE_ECHO_INPUT | ENABLE_PROCESSED_INPUT;
#[cfg(windows)]
const CONSOLE_CANONICAL_MASK: u32 = ENABLE_LINE_INPUT | ENABLE_ECHO_INPUT | ENABLE_PROCESSED_INPUT;

// ---------------------------------------------------------------------
// Windows console-mode face
// ---------------------------------------------------------------------

#[cfg(windows)]
pub(super) fn stty_windows(invocation: &Invocation) -> IdentityToolOutput {
    let mut out = IdentityToolOutput {
        status: 0,
        stdout: Vec::new(),
        stderr: Vec::new(),
    };
    let handle = crate::fd::process_std_handle(0);
    if handle == -1 || handle == 0 || !crate::fd::is_console_handle(handle) {
        return enotty_output();
    }

    // Display faces: -g, and -a / bare `stty` (the WinuxCmd applet shows
    // the full dump for a bare invocation too).
    if invocation.save {
        if let Err(()) = save_console_mode(handle, &mut out.stdout) {
            return enotty_output();
        }
        return out;
    }
    if invocation.all || invocation.settings.is_empty() {
        if let Err(()) = display_all_windows(handle, &mut out.stdout) {
            return enotty_output();
        }
        return out;
    }

    for setting in &invocation.settings {
        let outcome = match setting {
            Setting::Raw => set_console_mode_bits(handle, CONSOLE_RAW_MASK, false),
            Setting::Cooked | Setting::Sane => {
                set_console_mode_bits(handle, CONSOLE_CANONICAL_MASK, true)
            }
            Setting::Echo(true) => {
                // The console couples ECHO to LINE: enabling ECHO on a raw
                // terminal restores canonical input with it.
                set_console_mode_bits(handle, ENABLE_LINE_INPUT, true).and(set_console_mode_bits(
                    handle,
                    ENABLE_ECHO_INPUT,
                    true,
                ))
            }
            Setting::Echo(false) => set_console_mode_bits(handle, ENABLE_ECHO_INPUT, false),
            Setting::Icanon(value) => set_console_mode_bits(handle, ENABLE_LINE_INPUT, *value),
            Setting::Isig(value) => set_console_mode_bits(handle, ENABLE_PROCESSED_INPUT, *value),
            Setting::Size => stty_size(&mut out.stdout),
            Setting::Speed => {
                // The console has no baud rate; report the nominal speed
                // the bundled applet reports (WinuxCmd #1430 family) as a
                // value rather than silence.
                out.stdout.extend_from_slice(b"38400\n");
                Ok(())
            }
            Setting::Rows(None) => stty_dimension(&mut out.stdout, true),
            Setting::Cols(None) => stty_dimension(&mut out.stdout, false),
            Setting::Rows(Some(token)) => match integer_arg(token) {
                Some(rows) => console_resize(Some(rows), None),
                None => return diagnostic_output(&invalid_integer_diagnostic(token)),
            },
            Setting::Cols(Some(token)) => match integer_arg(token) {
                Some(cols) => console_resize(None, Some(cols)),
                None => return diagnostic_output(&invalid_integer_diagnostic(token)),
            },
            // Validated by the checking pass (GNU string_to_baud table);
            // the console has no baud rate to set, so like the WinuxCmd
            // applet the value is accepted and ignored.
            Setting::Baud(_) => Ok(()),
            Setting::Invalid(_) => Ok(()), // unreachable: checking pass ran
        };
        if outcome.is_err() {
            return enotty_output();
        }
    }
    out
}

#[cfg(windows)]
fn set_console_mode_bits(handle: isize, mask: u32, set: bool) -> Result<(), ()> {
    let handle = sys_handle(handle);
    let mut mode: u32 = 0;
    if unsafe { GetConsoleMode(handle, &mut mode) } == 0 {
        return Err(());
    }
    let updated = if set { mode | mask } else { mode & !mask };
    if unsafe { SetConsoleMode(handle, updated) } == 0 {
        return Err(());
    }
    Ok(())
}

#[cfg(windows)]
fn get_console_mode(handle: isize) -> Result<u32, ()> {
    let mut mode: u32 = 0;
    if unsafe { GetConsoleMode(sys_handle(handle), &mut mode) } == 0 {
        return Err(());
    }
    Ok(mode)
}

/// `-g`, Windows face: the honest console state is the stdin console mode
/// DWORD, printed as one lowercase hex field. This is NOT GNU termios
/// gfmt (the console keeps no c_cc model) and nothing reads it back yet.
#[cfg(windows)]
fn save_console_mode(handle: isize, stdout: &mut Vec<u8>) -> Result<(), ()> {
    let mode = get_console_mode(handle)?;
    stdout.extend_from_slice(format!("{mode:x}\n").as_bytes());
    Ok(())
}

/// `-a` / bare `stty`, Windows face: the owner-approved WinuxCmd stty.cpp
/// dump shape — GNU-default control characters, the min line and the
/// icrnl/echo/echok/echoctl/echoke flags driven by the stdin console
/// mode, fixed output-flag line, and REAL CONOUT$ geometry on the speed
/// line (the one substitution for the applet's hardcoded 50x120).
#[cfg(windows)]
fn display_all_windows(handle: isize, stdout: &mut Vec<u8>) -> Result<(), ()> {
    let mode = get_console_mode(handle)?;
    let (rows, cols) = console_window_rows_cols()?;
    let processed = mode & ENABLE_PROCESSED_INPUT != 0;
    let echo = mode & ENABLE_ECHO_INPUT != 0;
    let line = mode & ENABLE_LINE_INPUT != 0;

    // GNU-default control characters (the console has no c_cc model).
    stdout.extend_from_slice(
        b"intr = ^C; quit = ^\\; erase = ^?; kill = ^U; eof = ^D; eol = <undef>; \
eol2 = <undef>; swtch = <undef>; start = ^Q; stop = ^S; susp = ^Z; rprnt = ^R; \
werase = ^W; lnext = ^V; discard = ^O;\n",
    );
    stdout.extend_from_slice(format!("min = {}; time = 0;\n", u32::from(processed)).as_bytes());
    stdout.extend_from_slice(
        format!("speed 38400 baud; rows {rows}; columns {cols}; line = 0;\n").as_bytes(),
    );
    // Input flags: PROCESSED_INPUT carries ignbrk/icrnl in the applet's
    // mapping; the rest of the line is the GNU-sane negatives.
    let input_line: &[u8] = if processed {
        b" -ignbrk -brkint -parmrk -istrip -inlcr -igncr icrnl -ixon -ixoff -iuclc -ixany -imaxbel -iutf8\n"
    } else {
        b" ignbrk -brkint -parmrk -istrip -inlcr -igncr -icrnl -ixon -ixoff -iuclc -ixany -imaxbel -iutf8\n"
    };
    stdout.extend_from_slice(input_line);
    stdout.extend_from_slice(
        b" -opost -olcuc -ocrnl -onlcr -onocr -onlret -ofill -ofdel nl0 cr0 tab0 bs0 vt0 ff0\n",
    );
    // Local flags: ECHO_INPUT carries echo/echoctl/echoke, LINE_INPUT
    // carries echok.
    let mut local = String::new();
    local.push_str(if echo { " echo" } else { " -echo" });
    local.push_str(" -echoe");
    local.push_str(if line { " echok" } else { " -echok" });
    local.push_str(" -echonl -noflsh -tostop");
    local.push_str(if echo { " echoctl" } else { " -echoctl" });
    local.push_str(" -echoprt");
    local.push_str(if echo { " echoke" } else { " -echoke" });
    local.push_str(" -flusho -extproc\n");
    stdout.extend_from_slice(local.as_bytes());
    // The applet's summary line (its authors treat the console as
    // non-canonical for dump purposes; owner-approved verbatim).
    stdout.extend_from_slice(b"sane -icanon\n");
    Ok(())
}

/// Open CONOUT$ and return the screen-buffer info, shared by the geometry
/// query and the window-size setting.
#[cfg(windows)]
fn console_screen_buffer_info() -> Result<CONSOLE_SCREEN_BUFFER_INFO, ()> {
    const GENERIC_READ: u32 = 0x8000_0000;
    const GENERIC_WRITE: u32 = 0x4000_0000;
    const FILE_SHARE_READ: u32 = 0x1;
    const FILE_SHARE_WRITE: u32 = 0x2;
    const OPEN_EXISTING: u32 = 3;
    let mut wide: Vec<u16> = "CONOUT$\0".encode_utf16().collect();
    let console_out = unsafe {
        CreateFileW(
            wide.as_mut_ptr(),
            GENERIC_READ | GENERIC_WRITE,
            FILE_SHARE_READ | FILE_SHARE_WRITE,
            std::ptr::null(),
            OPEN_EXISTING,
            0,
            std::ptr::null_mut(),
        )
    };
    if console_out.is_null() || console_out == INVALID_HANDLE_VALUE {
        return Err(());
    }
    let mut info = CONSOLE_SCREEN_BUFFER_INFO::default();
    let ok = unsafe { GetConsoleScreenBufferInfo(console_out, &mut info) };
    unsafe {
        CloseHandle(console_out);
    }
    if ok == 0 {
        return Err(());
    }
    Ok(info)
}

/// (rows, cols) of the console window, queried on a fresh `CONOUT$`
/// handle — the reserved console-output device name and the documented
/// screen-buffer handle. niubash#535: this once opened `"CONOUT"`, a
/// plain relative file name rather than the reserved device, so the
/// open failed on every console and the size face reported the
/// non-terminal diagnostic even in a real terminal.
#[cfg(windows)]
fn console_window_rows_cols() -> Result<(u32, u32), ()> {
    let info = console_screen_buffer_info()?;
    let rows = info.srWindow.Bottom as u16 as u32 - info.srWindow.Top as u16 as u32 + 1;
    let cols = info.srWindow.Right as u16 as u32 - info.srWindow.Left as u16 as u32 + 1;
    Ok((rows, cols))
}

/// GNU set_window_size (stty.c:1751): patch only the dimension(s) given.
/// The console needs the screen buffer to grow around the window before
/// the window can grow into it, so the buffer is grown (never shrunk —
/// the cursor must stay inside it) first and the window is set second;
/// a later `stty size` reads the window and reflects the setting.
#[cfg(windows)]
fn console_resize(rows: Option<u32>, cols: Option<u32>) -> Result<(), ()> {
    const GENERIC_READ: u32 = 0x8000_0000;
    const GENERIC_WRITE: u32 = 0x4000_0000;
    const FILE_SHARE_READ: u32 = 0x1;
    const FILE_SHARE_WRITE: u32 = 0x2;
    const OPEN_EXISTING: u32 = 3;
    let mut wide: Vec<u16> = "CONOUT$\0".encode_utf16().collect();
    let console_out = unsafe {
        CreateFileW(
            wide.as_mut_ptr(),
            GENERIC_READ | GENERIC_WRITE,
            FILE_SHARE_READ | FILE_SHARE_WRITE,
            std::ptr::null(),
            OPEN_EXISTING,
            0,
            std::ptr::null_mut(),
        )
    };
    if console_out.is_null() || console_out == INVALID_HANDLE_VALUE {
        return Err(());
    }
    let mut info = CONSOLE_SCREEN_BUFFER_INFO::default();
    if unsafe { GetConsoleScreenBufferInfo(console_out, &mut info) } == 0 {
        unsafe {
            CloseHandle(console_out);
        }
        return Err(());
    }
    let cur_rows = info.srWindow.Bottom as u16 as u32 - info.srWindow.Top as u16 as u32 + 1;
    let cur_cols = info.srWindow.Right as u16 as u32 - info.srWindow.Left as u16 as u32 + 1;
    let new_rows = rows.unwrap_or(cur_rows).min(u16::MAX as u32);
    let new_cols = cols.unwrap_or(cur_cols).min(u16::MAX as u32);
    // Grow the buffer around the requested window; never shrink it (the
    // cursor must stay inside).
    let buf_x = (info.dwSize.X as u16).max(new_cols as u16);
    let buf_y = (info.dwSize.Y as u16).max(new_rows as u16);
    if (buf_x != (info.dwSize.X as u16) || buf_y != (info.dwSize.Y as u16))
        && unsafe {
            SetConsoleScreenBufferSize(
                console_out,
                COORD {
                    X: buf_x as i16,
                    Y: buf_y as i16,
                },
            )
        } == 0
    {
        unsafe {
            CloseHandle(console_out);
        }
        return Err(());
    }
    let window = SMALL_RECT {
        Left: 0,
        Top: 0,
        Right: new_cols.min(buf_x as u32).saturating_sub(1) as u16 as i16,
        Bottom: new_rows.min(buf_y as u32).saturating_sub(1) as u16 as i16,
    };
    let ok = unsafe { SetConsoleWindowInfo(console_out, 1, &window) };
    unsafe {
        CloseHandle(console_out);
    }
    if ok == 0 {
        return Err(());
    }
    Ok(())
}

#[cfg(windows)]
fn stty_size(stdout: &mut Vec<u8>) -> Result<(), ()> {
    let (rows, cols) = console_window_rows_cols()?;
    stdout.extend_from_slice(format!("{rows} {cols}\n").as_bytes());
    Ok(())
}

#[cfg(windows)]
fn stty_dimension(stdout: &mut Vec<u8>, rows: bool) -> Result<(), ()> {
    let (row_count, col_count) = console_window_rows_cols()?;
    let value = if rows { row_count } else { col_count };
    stdout.extend_from_slice(format!("{value}\n").as_bytes());
    Ok(())
}
