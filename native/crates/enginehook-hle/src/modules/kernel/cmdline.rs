use super::*;

pub(super) struct TitleArgv {
    pub(super) count: std::cell::UnsafeCell<i32>,
    pub(super) list: std::cell::UnsafeCell<*mut *mut c_char>,
}

unsafe impl Send for TitleArgv {}
unsafe impl Sync for TitleArgv {}

pub(super) fn title_argv(program: &str, args: &[String]) -> TitleArgv {
    let list: Vec<*mut c_char> = std::iter::once(program)
        .chain(args.iter().map(String::as_str))
        .filter_map(|a| std::ffi::CString::new(a).ok())
        .map(std::ffi::CString::into_raw)
        .collect();
    let count = list.len() as i32;
    let list: Box<[*mut c_char]> = list.into_iter().chain(Some(std::ptr::null_mut())).collect();
    TitleArgv {
        count: count.into(),
        list: Box::leak(list).as_mut_ptr().into(),
    }
}

pub(super) fn argv() -> &'static TitleArgv {
    static ARGV: std::sync::OnceLock<TitleArgv> = std::sync::OnceLock::new();
    ARGV.get_or_init(|| {
        let program = std::env::args_os().next().unwrap_or_default();
        let args = runtime::title_args();
        tracing::info!(args = %enginehook_contract::privacy::arguments(args), "the title's arguments");
        title_argv(&program.to_string_lossy(), args)
    })
}

pub extern "C" fn __p___argc() -> *mut i32 {
    argv().count.get()
}

pub extern "C" fn __p___argv() -> *mut *mut *mut c_char {
    argv().list.get()
}

pub(super) fn quote_arg(arg: &str, line: &mut String) {
    if !arg.is_empty() && !arg.contains([' ', '\t', '\n', '\x0b', '"']) {
        line.push_str(arg);
        return;
    }
    line.push('"');
    let mut slashes = 0;
    for c in arg.chars() {
        match c {
            '\\' => slashes += 1,
            '"' => {
                line.extend(std::iter::repeat_n('\\', slashes * 2 + 1));
                slashes = 0;
            }
            _ => {
                line.extend(std::iter::repeat_n('\\', slashes));
                slashes = 0;
            }
        }
        if c != '\\' {
            line.push(c);
        }
    }
    line.extend(std::iter::repeat_n('\\', slashes * 2));
    line.push('"');
}

pub(super) fn command_line(program: &str, args: &[String]) -> String {
    let mut line = if program.contains([' ', '\t']) {
        format!("\"{program}\"")
    } else {
        program.to_owned()
    };
    for arg in args {
        line.push(' ');
        quote_arg(arg, &mut line);
    }
    line
}

pub(super) fn title_command_line() -> &'static (std::ffi::CString, Vec<u16>) {
    static LINE: std::sync::OnceLock<(std::ffi::CString, Vec<u16>)> = std::sync::OnceLock::new();
    LINE.get_or_init(|| {
        let program = std::env::args_os().next().unwrap_or_default();
        let args = runtime::title_args();
        let line = command_line(&program.to_string_lossy(), args);
        tracing::info!(args = %enginehook_contract::privacy::arguments(args), "the title's command line");
        let wide: Vec<u16> = line.encode_utf16().chain(Some(0)).collect();
        (host::ansi(&wide), wide)
    })
}

pub extern "system" fn GetCommandLineA() -> *const c_char {
    title_command_line().0.as_ptr()
}

pub extern "system" fn GetCommandLineW() -> *const u16 {
    title_command_line().1.as_ptr()
}
