//! 修飾キーの現在の状態（ウィンドウのフォーカスに関係なく OS から読む）。
//!
//! 起動時の Shift（前回の状態の復元）と、OS の閉じる要求が Alt+Shift+F4 によるものかの判定に使う。
//! 読めない OS では `None` を返し、呼び出し側が egui の修飾キーで判定する。

/// Shift が押されているか。
#[cfg(windows)]
pub fn shift_held() -> Option<bool> {
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::VK_SHIFT;
    Some(key_down(VK_SHIFT))
}

/// Alt と Shift が両方押されているか。
#[cfg(windows)]
pub fn alt_shift_held() -> Option<bool> {
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::{VK_MENU, VK_SHIFT};
    Some(key_down(VK_MENU) && key_down(VK_SHIFT))
}

/// 「^」が Shift なしで打てる独立したキーか（JIS 配列）。egui は「^」を知らず、
/// US 配列の「=」と同じキーとして渡すため、配列で見分ける。
#[cfg(windows)]
pub fn has_caret_key() -> bool {
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::{VkKeyScanW, VK_OEM_7};
    // SAFETY: 引数は文字コードだけで、ポインタを渡さない
    let scan = unsafe { VkKeyScanW(u16::from(b'^')) };
    // 上位バイトは修飾キー。0 なら Shift なしで打てる
    scan == VK_OEM_7 as i16
}

/// Windows 以外では配列を調べない。
#[cfg(not(windows))]
pub fn has_caret_key() -> bool {
    false
}

#[cfg(windows)]
fn key_down(vk: u16) -> bool {
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::GetAsyncKeyState;
    // SAFETY: 引数は仮想キーコードだけで、ポインタを渡さない
    let state = unsafe { GetAsyncKeyState(i32::from(vk)) };
    // 最上位ビットが立っていれば押されている
    state < 0
}

/// IME が処理したキー（`VK_PROCESSKEY`）の WM_KEYDOWN は、IME の変換（TranslateMessage）だけ行い
/// ウィンドウへ配送しない。winit 0.30 は IME 処理済みのキーも通知し、egui-winit 0.31 が物理キー
/// （Enter・Space・矢印など）として渡すため、確定の Enter などが操作キーとして実行されてしまう。
/// winit のメッセージフック（`with_msg_hook`）に渡す。`true` なら処理済み。
#[cfg(windows)]
pub fn filter_ime_processed_key(msg: *const core::ffi::c_void) -> bool {
    use windows_sys::Win32::UI::Input::Ime::ImmGetVirtualKey;
    use windows_sys::Win32::UI::WindowsAndMessaging::{TranslateMessage, MSG};

    if msg.is_null() {
        return false;
    }
    // SAFETY: winit がメッセージループで取り出した MSG へのポインタを渡す
    let msg = unsafe { &*msg.cast::<MSG>() };
    if !is_ime_processed_keydown(msg.message, msg.wParam) || !is_winit_window(msg.hwnd) {
        return false;
    }
    // SAFETY: 引数は受け取ったメッセージのウィンドウだけ。TranslateMessage より前に元のキーを読む
    let original = unsafe { ImmGetVirtualKey(msg.hwnd) };
    if is_modifier_key(original) {
        // 修飾キーは winit の修飾状態の追跡に必要なので通常どおり配送する
        return false;
    }
    // SAFETY: 有効な MSG を渡す。IME への変換要求だけで、配送はしない
    unsafe { TranslateMessage(msg) };
    true
}

/// IME が処理した WM_KEYDOWN か。
#[cfg(windows)]
fn is_ime_processed_keydown(message: u32, wparam: usize) -> bool {
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::VK_PROCESSKEY;
    use windows_sys::Win32::UI::WindowsAndMessaging::WM_KEYDOWN;
    message == WM_KEYDOWN && wparam == usize::from(VK_PROCESSKEY)
}

#[cfg(windows)]
fn is_modifier_key(vk: u32) -> bool {
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
        VK_CONTROL, VK_LCONTROL, VK_LMENU, VK_LSHIFT, VK_LWIN, VK_MENU, VK_RCONTROL, VK_RMENU,
        VK_RSHIFT, VK_RWIN, VK_SHIFT,
    };
    [
        VK_SHIFT,
        VK_LSHIFT,
        VK_RSHIFT,
        VK_CONTROL,
        VK_LCONTROL,
        VK_RCONTROL,
        VK_MENU,
        VK_LMENU,
        VK_RMENU,
        VK_LWIN,
        VK_RWIN,
    ]
    .iter()
    .any(|&m| u32::from(m) == vk)
}

/// winit が作るウィンドウ（既定のクラス名 "Window Class"）か。ダイアログなど他のウィンドウは対象外。
#[cfg(windows)]
fn is_winit_window(hwnd: windows_sys::Win32::Foundation::HWND) -> bool {
    use windows_sys::Win32::UI::WindowsAndMessaging::GetClassNameW;
    let mut buf = [0u16; 32];
    // SAFETY: 出力先は長さを渡した固定長の配列
    let len = unsafe { GetClassNameW(hwnd, buf.as_mut_ptr(), buf.len() as i32) };
    let len = usize::try_from(len).unwrap_or(0);
    buf[..len].iter().copied().eq("Window Class".encode_utf16())
}

#[cfg(target_os = "macos")]
mod mac {
    /// kCGEventSourceStateCombinedSessionState
    pub const COMBINED_SESSION_STATE: i32 = 0;
    /// kCGEventFlagMaskShift
    pub const FLAG_SHIFT: u64 = 0x0002_0000;
    /// kCGEventFlagMaskAlternate（Option）
    pub const FLAG_ALTERNATE: u64 = 0x0008_0000;

    #[link(name = "CoreGraphics", kind = "framework")]
    extern "C" {
        pub fn CGEventSourceFlagsState(state_id: i32) -> u64;
    }

    pub fn flags() -> u64 {
        // SAFETY: 引数は列挙値だけで、戻り値はビットフラグ
        unsafe { CGEventSourceFlagsState(COMBINED_SESSION_STATE) }
    }
}

/// Shift が押されているか。
#[cfg(target_os = "macos")]
pub fn shift_held() -> Option<bool> {
    Some(mac::flags() & mac::FLAG_SHIFT != 0)
}

/// Option（Alt）と Shift が両方押されているか。
#[cfg(target_os = "macos")]
pub fn alt_shift_held() -> Option<bool> {
    let f = mac::flags();
    Some(f & mac::FLAG_SHIFT != 0 && f & mac::FLAG_ALTERNATE != 0)
}

/// Linux など: フォーカスの無い状態ではキーを読めない（Wayland）ため判定しない。
#[cfg(not(any(windows, target_os = "macos")))]
pub fn shift_held() -> Option<bool> {
    None
}

#[cfg(not(any(windows, target_os = "macos")))]
pub fn alt_shift_held() -> Option<bool> {
    None
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
        VK_A, VK_LSHIFT, VK_PROCESSKEY, VK_RETURN, VK_SHIFT, VK_SPACE,
    };
    use windows_sys::Win32::UI::WindowsAndMessaging::{WM_CHAR, WM_KEYDOWN, WM_KEYUP};

    #[test]
    fn test_ime_processed_keydown_only() {
        let process = usize::from(VK_PROCESSKEY);
        assert!(is_ime_processed_keydown(WM_KEYDOWN, process));
        assert!(!is_ime_processed_keydown(WM_KEYUP, process));
        assert!(!is_ime_processed_keydown(WM_CHAR, process));
        assert!(!is_ime_processed_keydown(
            WM_KEYDOWN,
            usize::from(VK_RETURN)
        ));
    }

    #[test]
    fn test_modifier_keys_are_not_filtered() {
        assert!(is_modifier_key(u32::from(VK_SHIFT)));
        assert!(is_modifier_key(u32::from(VK_LSHIFT)));
        assert!(!is_modifier_key(u32::from(VK_RETURN)));
        assert!(!is_modifier_key(u32::from(VK_SPACE)));
        assert!(!is_modifier_key(u32::from(VK_A)));
    }

    #[test]
    fn test_null_message_is_not_handled() {
        assert!(!filter_ime_processed_key(core::ptr::null()));
    }
}
