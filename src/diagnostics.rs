use std::backtrace::Backtrace;
use std::ffi::OsString;
use std::fs::OpenOptions;
use std::io::{self, Write};

pub const LOG_FILE: &str = "vz_error.log";

pub fn take_log_flag(args: &mut Vec<OsString>) -> bool {
    let mut enabled = false;
    let mut options = true;
    args.retain(|arg| {
        if options && arg == "--log" {
            enabled = true;
            return false;
        }
        if arg == "--" {
            options = false;
        }
        true
    });
    enabled
}

/// `--` より前に `--version` があるか。
pub fn has_version_flag(args: &[OsString]) -> bool {
    args.iter()
        .take_while(|arg| *arg != "--")
        .any(|arg| arg == "--version")
}

/// `vz --version` の表示（ウィンドウは開かない）。
pub fn print_version() {
    vz_platform::diagnostics::attach_parent_console();
    println!(
        "VZ Editor {} (build {})",
        env!("CARGO_PKG_VERSION"),
        env!("VZ_BUILD_AT")
    );
}

pub fn start() -> io::Result<()> {
    let file = OpenOptions::new()
        .create(true)
        .append(true)
        .open(LOG_FILE)?;
    vz_platform::diagnostics::redirect_stderr(file)?;
    eprintln!(
        "\n--- {} VZ Editor {} ({} {}, PID {}) ---",
        chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Secs, true),
        env!("CARGO_PKG_VERSION"),
        std::env::consts::OS,
        std::env::consts::ARCH,
        std::process::id(),
    );
    std::panic::set_hook(Box::new(|info| {
        let thread = std::thread::current();
        let name = thread.name().unwrap_or("<unnamed>");
        let backtrace = Backtrace::force_capture();
        // 書き込みに失敗しても、パニック処理中に再度パニックを起こさない。
        let _ = writeln!(io::stderr().lock(), "thread {name:?}: {info}\n{backtrace}");
    }));
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn removes_only_log_flags_before_separator() {
        let mut args = ["--tm", "--log", "a.txt", "--log", "--", "--log"]
            .map(OsString::from)
            .to_vec();
        assert!(take_log_flag(&mut args));
        assert_eq!(args, ["--tm", "a.txt", "--", "--log"]);
        assert!(!take_log_flag(&mut args));
    }

    #[test]
    fn version_flag_only_before_separator() {
        let args = |v: &[&str]| v.iter().map(OsString::from).collect::<Vec<_>>();
        assert!(has_version_flag(&args(&["--version"])));
        assert!(has_version_flag(&args(&["a.txt", "--version"])));
        assert!(!has_version_flag(&args(&["--", "--version"])));
        assert!(!has_version_flag(&args(&["a.txt"])));
    }
}
