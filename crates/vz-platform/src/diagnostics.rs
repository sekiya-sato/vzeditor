use std::fs::File;
use std::io;

/// 標準出力が無ければ（Windows の GUI アプリとして起動した場合）起動元のコンソールにつなぐ。
/// リダイレクト先がある場合や、コンソールの無い親から起動した場合は何もしない。
#[cfg(windows)]
pub fn attach_parent_console() {
    use windows_sys::Win32::System::Console::{
        ATTACH_PARENT_PROCESS, AttachConsole, GetStdHandle, STD_OUTPUT_HANDLE,
    };

    // SAFETY: 標準ハンドルの取得と親コンソールへの接続だけで、ポインタは渡さない。
    unsafe {
        if GetStdHandle(STD_OUTPUT_HANDLE).is_null() {
            AttachConsole(ATTACH_PARENT_PROCESS);
        }
    }
}

/// Windows 以外は起動元の端末の標準出力をそのまま使う。
#[cfg(not(windows))]
pub fn attach_parent_console() {}

/// 以降のプロセスの標準エラー出力をファイルに送る。起動時に一度だけ呼ぶ。
#[cfg(unix)]
pub fn redirect_stderr(file: File) -> io::Result<()> {
    use std::os::fd::{AsRawFd, IntoRawFd};

    if file.as_raw_fd() == 2 {
        // 標準エラーが閉じていた場合、開いたファイル自体を fd 2 として残す。
        let _ = file.into_raw_fd();
        return Ok(());
    }
    Ok(rustix::stdio::dup2_stderr(file)?)
}

/// 以降のプロセスの標準エラー出力をファイルに送る。起動時に一度だけ呼ぶ。
#[cfg(windows)]
pub fn redirect_stderr(file: File) -> io::Result<()> {
    use std::os::windows::io::{AsRawHandle, IntoRawHandle};
    use windows_sys::Win32::System::Console::{STD_ERROR_HANDLE, SetStdHandle};

    // SAFETY: ファイルのハンドルは呼び出し中有効で、成功後もプロセス終了まで保持する。
    if unsafe { SetStdHandle(STD_ERROR_HANDLE, file.as_raw_handle()) } == 0 {
        return Err(io::Error::last_os_error());
    }
    let _ = file.into_raw_handle();
    Ok(())
}
