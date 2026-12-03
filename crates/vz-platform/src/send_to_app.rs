//! 編集中のテキストを Claude Code / Codex のデスクトップアプリへ送る（Alt+C → C / X）。
//! GitHub Desktop には、表示中（カレント）のリポジトリの Push を指示する（Alt+C → P。Ctrl+P / Cmd+P を押す）。
//! Claude Code / Codex には新規セッションを指示できる（Alt+C → N / M。Ctrl+N / Cmd+N を押す）。
//! 送信キーを押さず貼り付けだけにもできる（Alt+C → V / B）。
//!
//! どちらのアプリにも外部から入力欄へ文字を渡す API が無いため、次の手順で送る。
//! 1. 修飾キー（Alt など）が離されるのを待つ（押したままだと Ctrl+V が Ctrl+Alt+V になる）
//! 2. 対象アプリのウィンドウを探して前面にする
//! 3. クリップボードに本文を入れて貼り付け（Ctrl+V / Cmd+V）、送信キーを押す
//!    （Claude Code は Enter、Codex は Ctrl+Enter。macOS の Codex は Cmd+Enter）
//! 4. 元のクリップボードを戻し、vz を前面に戻す
//!
//! アプリ内のフォーカスが入力欄にあることが前提（Electron は前面化時に直前のフォーカスへ戻る）。
//! 処理は待ち時間を含むため別スレッドで行い、結果をチャネルで返す。

use std::path::Path;
use std::sync::mpsc::{self, Receiver};
use std::thread;
use std::time::Duration;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SendTarget {
    /// Claude デスクトップアプリの Claude Code
    ClaudeCode,
    /// Codex デスクトップアプリ
    Codex,
    /// GitHub Desktop（本文は送らず、カレントリポジトリを Push する）
    GitHubDesktop,
    /// Claude Code の新規セッション（本文は送らず Ctrl+N を押す）
    ClaudeCodeNewSession,
    /// Codex の新規セッション（本文は送らず Ctrl+N を押す）
    CodexNewSession,
}

impl SendTarget {
    pub fn label(self) -> &'static str {
        match self {
            SendTarget::ClaudeCode | SendTarget::ClaudeCodeNewSession => "Claude Code",
            SendTarget::Codex | SendTarget::CodexNewSession => "Codex",
            SendTarget::GitHubDesktop => "GitHub Desktop",
        }
    }

    /// 本文を貼り付けて送る相手か（それ以外はショートカットキーを押すだけ）。
    pub fn sends_text(self) -> bool {
        matches!(self, SendTarget::ClaudeCode | SendTarget::Codex)
    }

    /// 本文を送らない相手で押すキー（Ctrl / Cmd と組み合わせる英小文字）と、その操作名。
    pub fn key_command(self) -> (char, &'static str) {
        match self {
            SendTarget::GitHubDesktop => ('p', "Push"),
            _ => ('n', "新規セッション"),
        }
    }

    /// 送信に修飾キーが要るか。Claude Code は Enter、Codex は Ctrl+Enter（macOS は Cmd+Enter）で送信する。
    pub fn submit_needs_modifier(self) -> bool {
        matches!(self, SendTarget::Codex)
    }

    /// macOS のアプリ名・Linux のウィンドウクラス名。
    #[cfg_attr(windows, allow(dead_code))]
    pub fn app_name(self) -> &'static str {
        match self {
            SendTarget::ClaudeCode | SendTarget::ClaudeCodeNewSession => "Claude",
            SendTarget::Codex | SendTarget::CodexNewSession => "Codex",
            SendTarget::GitHubDesktop => "GitHub Desktop",
        }
    }

    /// Windows で対象ウィンドウを持つ実行ファイルか（ファイル名と配置先で判定）。
    #[cfg_attr(not(windows), allow(dead_code))]
    pub fn matches_exe_path(self, path: &str) -> bool {
        let lower = path.replace('/', "\\").to_lowercase();
        let file = lower.rsplit('\\').next().unwrap_or("");
        match self {
            SendTarget::ClaudeCode | SendTarget::ClaudeCodeNewSession => file == "claude.exe",
            // Codex アプリの本体は OpenAI.Codex パッケージ内の ChatGPT.exe。
            // 同名の ChatGPT デスクトップアプリと区別するため配置先も見る。
            SendTarget::Codex | SendTarget::CodexNewSession => {
                file == "codex.exe" || (file == "chatgpt.exe" && lower.contains("openai.codex"))
            }
            // %LOCALAPPDATA%\GitHubDesktop\app-x.y.z\GitHubDesktop.exe
            SendTarget::GitHubDesktop => file == "githubdesktop.exe",
        }
    }
}

/// 送信結果（成功時は案内文、失敗時は理由）。
pub type SendResult = Result<String, String>;

/// 送る本文を作る（末尾の空白・改行を除く）。空白だけなら None。
pub fn prepare_text(mut text: String) -> Option<String> {
    let trimmed = text.trim_end_matches(['\n', '\r', ' ', '\t']);
    if trimmed.trim().is_empty() {
        return None;
    }
    // 末尾の空白・改行だけを切り詰める（コピーし直さない）
    let len = trimmed.len();
    text.truncate(len);
    Some(text)
}

/// 本文の前にファイルの場所（`絶対パス:開始行-終了行`）を置き、本文をコードブロックで囲む。
/// `path` が None（無題）なら `(無題)`、`lines`（1 始まり、両端を含む）が None なら行番号を付けない。
pub fn format_with_location(
    path: Option<&Path>,
    lines: Option<(usize, usize)>,
    text: &str,
) -> String {
    let mut out = match path {
        // Windows の正規化パス（\\?\C:\...）は普通の形へ戻す
        Some(p) => {
            let shown = p.to_string_lossy();
            shown.strip_prefix(r"\\?\").unwrap_or(&shown).to_string()
        }
        None => "(無題)".to_string(),
    };
    match lines {
        Some((start, end)) if start == end => out.push_str(&format!(":{start}")),
        Some((start, end)) => out.push_str(&format!(":{start}-{end}")),
        None => {}
    }
    // 本文中の ``` より長い囲みにする
    let longest = text
        .lines()
        .map(|l| l.trim_start().chars().take_while(|&c| c == '`').count())
        .max()
        .unwrap_or(0);
    let fence = "`".repeat(longest.max(2) + 1);
    let lang = path
        .and_then(|p| p.extension())
        .map(|e| e.to_string_lossy().to_lowercase())
        .unwrap_or_default();
    out.push_str(&format!("\n{fence}{lang}\n{text}\n{fence}"));
    out
}

/// 別スレッドで送信する。`submit` が false なら貼り付けだけで送信キーは押さない。
pub fn spawn_send(target: SendTarget, text: String, submit: bool) -> Receiver<SendResult> {
    let (tx, rx) = mpsc::channel();
    thread::spawn(move || {
        let _ = tx.send(platform::send(target, &text, submit));
    });
    rx
}

fn sleep_ms(ms: u64) {
    thread::sleep(Duration::from_millis(ms));
}

/// 本文を送らない相手へキーを押せたときの案内。
fn command_sent(target: SendTarget) -> String {
    let label = target.label();
    let (_, name) = target.key_command();
    format!("{label} へ {name} を指示しました（結果は {label} で確認してください）")
}

/// 本文を送れた（`submit` が false なら貼り付けた）ときの案内。
fn text_sent(target: SendTarget, text: &str, submit: bool) -> String {
    let label = target.label();
    let count = text.chars().count();
    if submit {
        format!("{label} へ送信しました（{count} 文字）")
    } else {
        format!("{label} へ貼り付けました（{count} 文字。送信は {label} で行ってください）")
    }
}

// ---------------------------------------------------------------- Windows

#[cfg(windows)]
mod platform {
    use super::{command_sent, sleep_ms, text_sent, SendResult, SendTarget};
    use windows_sys::Win32::Foundation::{CloseHandle, BOOL, HWND, LPARAM};
    use windows_sys::Win32::System::Threading::{
        AttachThreadInput, GetCurrentThreadId, OpenProcess, QueryFullProcessImageNameW,
        PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION,
    };
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
        GetAsyncKeyState, SendInput, INPUT, INPUT_0, INPUT_KEYBOARD, KEYBDINPUT, KEYEVENTF_KEYUP,
        VIRTUAL_KEY, VK_CONTROL, VK_LWIN, VK_MENU, VK_RETURN, VK_RWIN, VK_SHIFT, VK_V,
    };
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        BringWindowToTop, EnumWindows, GetForegroundWindow, GetWindow, GetWindowTextLengthW,
        GetWindowThreadProcessId, IsIconic, IsWindowVisible, SetForegroundWindow, ShowWindow,
        GW_OWNER, SW_RESTORE,
    };

    struct FindCtx {
        target: SendTarget,
        found: HWND,
    }

    fn exe_path_of_window(hwnd: HWND) -> Option<String> {
        let mut pid: u32 = 0;
        unsafe { GetWindowThreadProcessId(hwnd, &mut pid) };
        if pid == 0 {
            return None;
        }
        unsafe {
            let h = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
            if h.is_null() {
                return None;
            }
            let mut buf = [0u16; 1024];
            let mut len = buf.len() as u32;
            let ok = QueryFullProcessImageNameW(h, PROCESS_NAME_WIN32, buf.as_mut_ptr(), &mut len);
            CloseHandle(h);
            if ok == 0 {
                return None;
            }
            Some(String::from_utf16_lossy(&buf[..len as usize]))
        }
    }

    unsafe extern "system" fn enum_proc(hwnd: HWND, lparam: LPARAM) -> BOOL {
        let ctx = &mut *(lparam as *mut FindCtx);
        // 表示中・所有者なし・タイトルありのトップレベルウィンドウだけを見る
        if IsWindowVisible(hwnd) == 0
            || !GetWindow(hwnd, GW_OWNER).is_null()
            || GetWindowTextLengthW(hwnd) == 0
        {
            return 1;
        }
        if let Some(path) = exe_path_of_window(hwnd) {
            if ctx.target.matches_exe_path(&path) {
                ctx.found = hwnd;
                return 0; // 列挙を止める
            }
        }
        1
    }

    fn find_window(target: SendTarget) -> Option<HWND> {
        let mut ctx = FindCtx {
            target,
            found: std::ptr::null_mut(),
        };
        unsafe { EnumWindows(Some(enum_proc), &mut ctx as *mut FindCtx as LPARAM) };
        (!ctx.found.is_null()).then_some(ctx.found)
    }

    fn key_down(vk: VIRTUAL_KEY) -> bool {
        unsafe { (GetAsyncKeyState(vk as i32) as u16 & 0x8000) != 0 }
    }

    /// Alt / Ctrl / Shift / Win と英字キーがすべて離されるまで待つ（最大 3 秒）。
    /// 2打目（Alt+C → M など）の英字を押したまま Ctrl を送ると、キーリピートで Ctrl+M などが届くため英字も待つ。
    fn wait_modifiers_released() -> bool {
        for _ in 0..150 {
            let modifier_down = [VK_MENU, VK_CONTROL, VK_SHIFT, VK_LWIN, VK_RWIN]
                .iter()
                .any(|&vk| key_down(vk));
            // 英字の仮想キーコードは 'A'〜'Z' の ASCII コードと同じ
            let letter_down = (b'A'..=b'Z').any(|c| key_down(c as VIRTUAL_KEY));
            if !modifier_down && !letter_down {
                return true;
            }
            sleep_ms(20);
        }
        false
    }

    /// Ctrl を押しながら `vk` を押して離す入力列。
    fn ctrl_chord(vk: VIRTUAL_KEY) -> [INPUT; 4] {
        [
            key_input(VK_CONTROL, false),
            key_input(vk, false),
            key_input(vk, true),
            key_input(VK_CONTROL, true),
        ]
    }

    fn key_input(vk: VIRTUAL_KEY, up: bool) -> INPUT {
        INPUT {
            r#type: INPUT_KEYBOARD,
            Anonymous: INPUT_0 {
                ki: KEYBDINPUT {
                    wVk: vk,
                    wScan: 0,
                    dwFlags: if up { KEYEVENTF_KEYUP } else { 0 },
                    time: 0,
                    dwExtraInfo: 0,
                },
            },
        }
    }

    fn send_keys(inputs: &[INPUT]) -> bool {
        let sent = unsafe {
            SendInput(
                inputs.len() as u32,
                inputs.as_ptr(),
                std::mem::size_of::<INPUT>() as i32,
            )
        };
        sent as usize == inputs.len()
    }

    /// ウィンドウを前面にする。通常の SetForegroundWindow が拒否された場合は
    /// 現在の前面ウィンドウの入力スレッドに一時的に接続して再試行する。
    fn activate(hwnd: HWND) -> bool {
        unsafe {
            if IsIconic(hwnd) != 0 {
                ShowWindow(hwnd, SW_RESTORE);
            }
            if SetForegroundWindow(hwnd) == 0 {
                let fg = GetForegroundWindow();
                let fg_thread = GetWindowThreadProcessId(fg, std::ptr::null_mut());
                let me = GetCurrentThreadId();
                AttachThreadInput(me, fg_thread, 1);
                BringWindowToTop(hwnd);
                SetForegroundWindow(hwnd);
                AttachThreadInput(me, fg_thread, 0);
            }
        }
        for _ in 0..25 {
            if unsafe { GetForegroundWindow() } == hwnd {
                return true;
            }
            sleep_ms(20);
        }
        false
    }

    /// 対象を前面にして Ctrl+英字を押す（GitHub Desktop は Ctrl+P = Push、Claude Code / Codex は Ctrl+N = 新規セッション）。
    fn press_command(target: SendTarget) -> SendResult {
        let label = target.label();
        let (letter, name) = target.key_command();
        // 英字の仮想キーコードは大文字の ASCII コードと同じ
        let vk = letter.to_ascii_uppercase() as VIRTUAL_KEY;
        let vz_hwnd = unsafe { GetForegroundWindow() };
        if !wait_modifiers_released() {
            return Err("Alt などのキーが押されたままのため中止しました".to_string());
        }
        let Some(hwnd) = find_window(target) else {
            return Err(format!(
                "{label} が見つかりません（起動しているか確認してください）"
            ));
        };
        if !activate(hwnd) {
            return Err(format!("{label} のウィンドウを前面にできませんでした"));
        }
        sleep_ms(250);
        let ok = unsafe { GetForegroundWindow() } == hwnd && send_keys(&ctrl_chord(vk));
        sleep_ms(300);
        if !vz_hwnd.is_null() {
            activate(vz_hwnd);
        }
        if ok {
            Ok(command_sent(target))
        } else {
            Err(format!("{label} へ {name} のキーを送れませんでした"))
        }
    }

    pub fn send(target: SendTarget, text: &str, submit: bool) -> SendResult {
        if !target.sends_text() {
            return press_command(target);
        }
        let label = target.label();
        let vz_hwnd = unsafe { GetForegroundWindow() };

        if !wait_modifiers_released() {
            return Err("Alt などのキーが押されたままのため送信を中止しました".to_string());
        }
        let Some(hwnd) = find_window(target) else {
            return Err(format!(
                "{label} のアプリが見つかりません（起動しているか確認してください）"
            ));
        };

        let mut clipboard =
            arboard::Clipboard::new().map_err(|e| format!("クリップボードを開けません: {e}"))?;
        let saved = clipboard.get_text().ok();
        clipboard
            .set_text(text)
            .map_err(|e| format!("クリップボードに書き込めません: {e}"))?;

        let restore = |clipboard: &mut arboard::Clipboard| {
            if let Some(old) = &saved {
                let _ = clipboard.set_text(old.as_str());
            }
        };

        if !activate(hwnd) {
            restore(&mut clipboard);
            return Err(format!("{label} のウィンドウを前面にできませんでした"));
        }
        // Electron が入力欄へフォーカスを戻すのを待つ
        sleep_ms(250);

        let ok_paste = send_keys(&ctrl_chord(VK_V));
        // 貼り付けの反映を待ってから送信
        sleep_ms(400);
        // 貼り付けだけ（submit = false）なら送信キーは押さない
        let ok_enter = ok_paste
            && (!submit
                || unsafe { GetForegroundWindow() } == hwnd
                    && if target.submit_needs_modifier() {
                        // Codex: Ctrl+Enter
                        send_keys(&ctrl_chord(VK_RETURN))
                    } else {
                        send_keys(&[key_input(VK_RETURN, false), key_input(VK_RETURN, true)])
                    });
        sleep_ms(300);

        restore(&mut clipboard);
        if !vz_hwnd.is_null() {
            activate(vz_hwnd);
        }

        if !ok_paste {
            return Err(format!("{label} への貼り付けに失敗しました"));
        }
        if !ok_enter {
            return Err(format!(
                "{label} へ貼り付けましたが、途中でウィンドウが切り替わったため送信していません"
            ));
        }
        Ok(text_sent(target, text, submit))
    }
}

// ---------------------------------------------------------------- macOS

#[cfg(target_os = "macos")]
mod platform {
    use super::{command_sent, sleep_ms, text_sent, SendResult, SendTarget};
    use std::process::Command;

    /// vz を前面に戻す。
    fn activate_self() {
        let pid = std::process::id();
        let _ = osascript(&format!(
            "tell application \"System Events\" to set frontmost of (first process whose unix id is {pid}) to true"
        ));
    }

    fn osascript(script: &str) -> Result<(), String> {
        let out = Command::new("osascript")
            .args(["-e", script])
            .output()
            .map_err(|e| format!("osascript を実行できません: {e}"))?;
        if out.status.success() {
            Ok(())
        } else {
            Err(String::from_utf8_lossy(&out.stderr).trim().to_string())
        }
    }

    pub fn send(target: SendTarget, text: &str, submit: bool) -> SendResult {
        let label = target.label();
        let app = target.app_name();
        // Option キーなどが離されるのを少し待つ
        sleep_ms(300);

        if !target.sends_text() {
            // GitHub Desktop: Cmd+P（Repository → Push）、Claude Code / Codex: Cmd+N（新規セッション）
            let (letter, name) = target.key_command();
            let result = osascript(&format!(
                "tell application \"{app}\" to activate\n\
                 delay 0.3\n\
                 tell application \"System Events\" to keystroke \"{letter}\" using command down"
            ));
            sleep_ms(300);
            activate_self();
            return match result {
                Ok(()) => Ok(command_sent(target)),
                Err(e) => Err(format!(
                    "{label} へ {name} を指示できませんでした（アプリの起動と、アクセシビリティ許可を確認してください）: {e}"
                )),
            };
        }

        let mut clipboard =
            arboard::Clipboard::new().map_err(|e| format!("クリップボードを開けません: {e}"))?;
        let saved = clipboard.get_text().ok();
        clipboard
            .set_text(text)
            .map_err(|e| format!("クリップボードに書き込めません: {e}"))?;

        // 貼り付けと Enter には「アクセシビリティ」の許可が必要。Codex は Cmd+Enter で送信する
        let submit_key = if !submit {
            ""
        } else if target.submit_needs_modifier() {
            "key code 36 using command down"
        } else {
            "key code 36"
        };
        let script = format!(
            "tell application \"{app}\" to activate\n\
             delay 0.3\n\
             tell application \"System Events\"\n\
             keystroke \"v\" using command down\n\
             delay 0.4\n\
             {submit_key}\n\
             end tell"
        );
        let result = osascript(&script);
        sleep_ms(300);
        if let Some(old) = saved {
            let _ = clipboard.set_text(old);
        }
        activate_self();
        match result {
            Ok(()) => Ok(text_sent(target, text, submit)),
            Err(e) => Err(format!(
                "{label} へ送信できませんでした（アプリの起動と、システム設定のアクセシビリティ許可を確認してください）: {e}"
            )),
        }
    }
}

// ---------------------------------------------------------------- Linux (X11, xdotool + xclip)

#[cfg(not(any(windows, target_os = "macos")))]
mod platform {
    use super::{command_sent, sleep_ms, text_sent, SendResult, SendTarget};
    use std::io::Write;
    use std::process::{Command, Stdio};

    fn run(cmd: &str, args: &[&str]) -> Result<String, String> {
        let out = Command::new(cmd)
            .args(args)
            .output()
            .map_err(|e| format!("{cmd} を実行できません: {e}"))?;
        if out.status.success() {
            Ok(String::from_utf8_lossy(&out.stdout).trim().to_string())
        } else {
            Err(format!("{cmd} が失敗しました"))
        }
    }

    fn set_clipboard(text: &str) -> Result<(), String> {
        let mut child = Command::new("xclip")
            .args(["-selection", "clipboard"])
            .stdin(Stdio::piped())
            .spawn()
            .map_err(|e| format!("xclip を実行できません: {e}"))?;
        if let Some(stdin) = child.stdin.as_mut() {
            stdin
                .write_all(text.as_bytes())
                .map_err(|e| format!("xclip へ書き込めません: {e}"))?;
        }
        drop(child.stdin.take());
        // xclip は選択を保持するため常駐する。終了は待たない
        Ok(())
    }

    pub fn send(target: SendTarget, text: &str, submit: bool) -> SendResult {
        let label = target.label();
        if std::env::var_os("WAYLAND_DISPLAY").is_some() && std::env::var_os("DISPLAY").is_none() {
            return Err(
                "Wayland では送信に対応していません（X11 と xdotool が必要です）".to_string(),
            );
        }
        sleep_ms(300);
        let me = run("xdotool", &["getactivewindow"]).ok();
        let win = run(
            "xdotool",
            &["search", "--onlyvisible", "--class", target.app_name()],
        )
        .ok()
        .and_then(|s| s.lines().next().map(str::to_string))
        .ok_or_else(|| format!("{label} のウィンドウが見つかりません（xdotool が必要です）"))?;

        if !target.sends_text() {
            // GitHub Desktop: Ctrl+P（Repository → Push）、Claude Code / Codex: Ctrl+N（新規セッション）
            let (letter, _) = target.key_command();
            run("xdotool", &["windowactivate", "--sync", &win])?;
            sleep_ms(250);
            let combo = format!("ctrl+{letter}");
            run("xdotool", &["key", "--clearmodifiers", combo.as_str()])?;
            sleep_ms(300);
            if let Some(me) = me {
                let _ = run("xdotool", &["windowactivate", &me]);
            }
            return Ok(command_sent(target));
        }

        let saved = run("xclip", &["-o", "-selection", "clipboard"]).ok();
        set_clipboard(text)?;
        run("xdotool", &["windowactivate", "--sync", &win])?;
        sleep_ms(250);
        run("xdotool", &["key", "--clearmodifiers", "ctrl+v"])?;
        sleep_ms(400);
        if submit {
            let submit_key = if target.submit_needs_modifier() {
                "ctrl+Return" // Codex
            } else {
                "Return"
            };
            run("xdotool", &["key", "--clearmodifiers", submit_key])?;
        }
        sleep_ms(300);
        if let Some(old) = saved {
            let _ = set_clipboard(&old);
        }
        if let Some(me) = me {
            let _ = run("xdotool", &["windowactivate", &me]);
        }
        Ok(text_sent(target, text, submit))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_matches_exe_path() {
        let claude =
            r"C:\Program Files\WindowsApps\Claude_6.28899.6.0_x64__pzs8sxrjxfjjc\app\Claude.exe";
        let codex = r"C:\Program Files\WindowsApps\OpenAI.Codex_26.1117.4957.0_x64__2p2nqsd0c76g0\app\ChatGPT.exe";
        let chatgpt =
            r"C:\Program Files\WindowsApps\OpenAI.ChatGPT-Desktop_1.0.0.0_x64__x\app\ChatGPT.exe";
        assert!(SendTarget::ClaudeCode.matches_exe_path(claude));
        assert!(!SendTarget::ClaudeCode.matches_exe_path(codex));
        assert!(SendTarget::Codex.matches_exe_path(codex));
        assert!(!SendTarget::Codex.matches_exe_path(claude));
        // 同名の ChatGPT デスクトップアプリには送らない
        assert!(!SendTarget::Codex.matches_exe_path(chatgpt));
        let ghd = r"C:\Users\u\AppData\Local\GitHubDesktop\app-3.5.4\GitHubDesktop.exe";
        assert!(SendTarget::GitHubDesktop.matches_exe_path(ghd));
        assert!(!SendTarget::GitHubDesktop.matches_exe_path(claude));
        assert!(!SendTarget::ClaudeCode.matches_exe_path(ghd));
        assert!(!SendTarget::GitHubDesktop.sends_text());
        assert!(SendTarget::ClaudeCode.sends_text() && SendTarget::Codex.sends_text());
        // 新規セッションは本文を送らず、同じアプリへ Ctrl+N を押す
        assert!(SendTarget::ClaudeCodeNewSession.matches_exe_path(claude));
        assert!(!SendTarget::ClaudeCodeNewSession.matches_exe_path(codex));
        assert!(SendTarget::CodexNewSession.matches_exe_path(codex));
        assert!(!SendTarget::CodexNewSession.matches_exe_path(chatgpt));
        assert!(!SendTarget::ClaudeCodeNewSession.sends_text());
        assert!(!SendTarget::CodexNewSession.sends_text());
        assert_eq!(SendTarget::ClaudeCodeNewSession.key_command().0, 'n');
        assert_eq!(SendTarget::CodexNewSession.key_command().0, 'n');
        assert_eq!(SendTarget::GitHubDesktop.key_command().0, 'p');
        assert_eq!(SendTarget::CodexNewSession.label(), "Codex");
        // 送信キー: Claude Code は Enter、Codex は Ctrl+Enter
        assert!(!SendTarget::ClaudeCode.submit_needs_modifier());
        assert!(SendTarget::Codex.submit_needs_modifier());
    }

    #[test]
    fn test_prepare_text() {
        assert_eq!(prepare_text("\n  ".to_string()), None);
        assert_eq!(
            prepare_text("一行目\n二行目\n\n".to_string()),
            Some("一行目\n二行目".to_string())
        );
    }

    #[test]
    fn test_format_with_location() {
        assert_eq!(
            format_with_location(
                Some(Path::new(r"\\?\C:\src\Main.RS")),
                Some((10, 20)),
                "fn a() {}"
            ),
            "C:\\src\\Main.RS:10-20\n```rs\nfn a() {}\n```"
        );
        assert_eq!(
            format_with_location(Some(Path::new("/tmp/a")), Some((3, 3)), "x"),
            "/tmp/a:3\n```\nx\n```"
        );
        // 本文に ``` があれば囲みを長くする。無題で行番号なし
        assert_eq!(
            format_with_location(None, None, "```md\nok\n```"),
            "(無題)\n````\n```md\nok\n```\n````"
        );
    }
}
