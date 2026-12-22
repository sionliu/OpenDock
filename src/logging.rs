//! Error + crash logging.
//!
//! - Runtime log:   `%APPDATA%\OpenDock\logs\opendock.log` (rotated at 2 MB)
//! - Crash reports: `%APPDATA%\OpenDock\logs\crash-<timestamp>.log`
//!
//! Captures both Rust panics (message, location, thread, backtrace) and
//! native faults via `SetUnhandledExceptionFilter` (exception code/address),
//! so problems on the user's machine can be traced after the fact.

use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::PathBuf;
use std::sync::{Mutex, OnceLock};

const MAX_LOG_BYTES: u64 = 2 * 1024 * 1024;

static LOCK: OnceLock<Mutex<()>> = OnceLock::new();
static STATE: OnceLock<State> = OnceLock::new();

struct State {
    dir: PathBuf,
    path: PathBuf,
}

pub fn version() -> &'static str {
    concat!("v", env!("CARGO_PKG_VERSION"))
}

fn logs_dir() -> PathBuf {
    let dir = std::env::var("APPDATA")
        .map(PathBuf::from)
        .unwrap_or_else(|_| PathBuf::from("."));
    dir.join("OpenDock").join("logs")
}

/// Timestamp `YYYY-MM-DD HH:MM:SS.mmm` in local time.
pub fn now_string() -> String {
    let st = unsafe { windows::Win32::System::SystemInformation::GetLocalTime() };
    format!(
        "{:04}-{:02}-{:02} {:02}:{:02}:{:02}.{:03}",
        st.wYear,
        st.wMonth,
        st.wDay,
        st.wHour,
        st.wMinute,
        st.wSecond,
        st.wMilliseconds
    )
}

/// Install the panic hook + native fault filter. Call before anything else.
pub fn init() {
    let dir = logs_dir();
    let _ = fs::create_dir_all(&dir);
    let path = dir.join("opendock.log");
    // Rotate when the previous run left a huge log.
    if let Ok(md) = fs::metadata(&path) {
        if md.len() > MAX_LOG_BYTES {
            let _ = fs::rename(&path, dir.join("opendock.old.log"));
        }
    }
    let _ = STATE.set(State { dir, path });
    LOCK.get_or_init(|| Mutex::new(()));

    // Rust panics.
    let default_hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let thread = std::thread::current();
        let thread_name = thread.name().unwrap_or("<unnamed>").to_string();
        let payload = if let Some(s) = info.payload().downcast_ref::<&str>() {
            (*s).to_string()
        } else if let Some(s) = info.payload().downcast_ref::<String>() {
            s.clone()
        } else {
            "<non-string panic payload>".to_string()
        };
        let loc = info
            .location()
            .map(|l| format!("{}:{}", l.file(), l.line()))
            .unwrap_or_else(|| "<unknown>".into());
        let bt = std::backtrace::Backtrace::force_capture();
        let text = format!(
            "==== CRASH: Rust panic ====\ntime:     {}\nversion:  {}\nthread:   {}\nlocation: {}\nmessage:  {}\nbacktrace:\n{}\n",
            now_string(),
            version(),
            thread_name,
            loc,
            payload,
            bt
        );
        crash_report(&text);
        default_hook(info);
    }));

    // Native faults (access violations and friends).
    unsafe {
        windows::Win32::System::Diagnostics::Debug::SetUnhandledExceptionFilter(Some(seh_filter));
    }
}

unsafe extern "system" fn seh_filter(
    exceptioninfo: *const windows::Win32::System::Diagnostics::Debug::EXCEPTION_POINTERS,
) -> i32 {
    let mut code = 0u32;
    let mut addr = 0usize;
    if !exceptioninfo.is_null() {
        let rec = (*exceptioninfo).ExceptionRecord;
        if !rec.is_null() {
            code = (*rec).ExceptionCode.0 as u32;
            addr = (*rec).ExceptionAddress as usize;
        }
    }
    let text = format!(
        "==== CRASH: native exception ====\ntime:    {}\nversion: {}\ncode:    0x{:08X}\naddress: 0x{:016X}\n",
        now_string(),
        version(),
        code,
        addr
    );
    crash_report(&text);
    // EXCEPTION_EXECUTE_HANDLER: let the process terminate.
    1
}

/// Write a full crash report to its own file and note it in the main log.
fn crash_report(text: &str) {
    let dir = STATE
        .get()
        .map(|s| s.dir.clone())
        .unwrap_or_else(logs_dir);
    let _ = fs::create_dir_all(&dir);
    let file = dir.join(format!("crash-{}.log", now_string().replace([':', ' ', '.'], "-")));
    let _ = fs::write(&file, text);
    write_line("CRASH", &format!("{} (report: {})", text.lines().next().unwrap_or(""), file.display()));
}

/// Append a line to the runtime log.
fn write_line(level: &str, msg: &str) {
    let Some(state) = STATE.get() else { return };
    let _guard = LOCK.get_or_init(|| Mutex::new(())).lock();
    // Rotation check is cheap at our write rate.
    if let Ok(md) = fs::metadata(&state.path) {
        if md.len() > MAX_LOG_BYTES {
            let _ = fs::rename(&state.path, state.dir.join("opendock.old.log"));
        }
    }
    if let Ok(mut f) = OpenOptions::new().create(true).append(true).open(&state.path) {
        let _ = writeln!(f, "[{}] [{}] {}", now_string(), level, msg);
    }
}

pub fn info(msg: &str) {
    write_line("INFO", msg);
}

pub fn warn(msg: &str) {
    write_line("WARN", msg);
}

pub fn error(msg: &str) {
    write_line("ERROR", msg);
}

/// Format a windows error code with context.
pub fn win_err(ctx: &str, code: i32) -> String {
    format!("{ctx} (hr=0x{code:08X})")
}
