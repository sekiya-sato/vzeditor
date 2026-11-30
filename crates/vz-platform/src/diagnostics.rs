use std::fs::File;
use std::io;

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
    use windows_sys::Win32::System::Console::{SetStdHandle, STD_ERROR_HANDLE};

    // SAFETY: ファイルのハンドルは呼び出し中有効で、成功後もプロセス終了まで保持する。
    if unsafe { SetStdHandle(STD_ERROR_HANDLE, file.as_raw_handle()) } == 0 {
        return Err(io::Error::last_os_error());
    }
    let _ = file.into_raw_handle();
    Ok(())
}
