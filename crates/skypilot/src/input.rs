use crate::actions::{AgentAction, MonitorRect};
use crate::safety::SafetyFlags;
use std::time::Duration;

#[cfg(windows)]
const AGENT_MAGIC: usize = 0x534B_5944;

#[cfg(windows)]
pub fn enable_per_monitor_dpi_v2() {
    use windows::Win32::UI::HiDpi::{
        SetProcessDpiAwarenessContext, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2,
    };
    unsafe {
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
    }
}

#[cfg(not(windows))]
pub fn enable_per_monitor_dpi_v2() {}

/// Spawns low-level safety hook thread (Esc x2 aborts, physical mouse move pauses).
#[cfg(windows)]
pub fn spawn_safety_hooks(flags: SafetyFlags, pause_on_mouse_move: bool) {
    use std::sync::atomic::{AtomicI32, AtomicU64, Ordering};
    use std::sync::OnceLock;
    use std::time::{SystemTime, UNIX_EPOCH};
    use windows::Win32::Foundation::{LPARAM, LRESULT, WPARAM};
    use windows::Win32::UI::Input::KeyboardAndMouse::VK_ESCAPE;
    use windows::Win32::UI::WindowsAndMessaging::{
        CallNextHookEx, DispatchMessageW, GetMessageW, SetWindowsHookExW, TranslateMessage,
        KBDLLHOOKSTRUCT, LLKHF_INJECTED, LLKHF_UP, LLMHF_INJECTED, MSG, MSLLHOOKSTRUCT,
        WH_KEYBOARD_LL, WH_MOUSE_LL, WM_KEYDOWN, WM_MOUSEMOVE, WM_SYSKEYDOWN,
    };

    static HOOK_FLAGS: OnceLock<SafetyFlags> = OnceLock::new();
    static PAUSE_MOUSE: OnceLock<bool> = OnceLock::new();
    static LAST_ESC_MS: AtomicU64 = AtomicU64::new(0);
    static LAST_MX: AtomicI32 = AtomicI32::new(i32::MIN);
    static LAST_MY: AtomicI32 = AtomicI32::new(i32::MIN);

    let _ = HOOK_FLAGS.set(flags);
    let _ = PAUSE_MOUSE.set(pause_on_mouse_move);

    fn now_ms() -> u64 {
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_millis() as u64)
            .unwrap_or(0)
    }

    unsafe extern "system" fn kb_proc(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
        if code >= 0 {
            let msg = wparam.0 as u32;
            if msg == WM_KEYDOWN || msg == WM_SYSKEYDOWN {
                let k = &*(lparam.0 as *const KBDLLHOOKSTRUCT);
                let injected = (k.flags.0 & LLKHF_INJECTED.0) != 0;
                let is_up = (k.flags.0 & LLKHF_UP.0) != 0;
                if !injected && !is_up && k.vkCode == VK_ESCAPE.0 as u32 {
                    let t = now_ms();
                    let prev = LAST_ESC_MS.swap(t, Ordering::AcqRel);
                    if prev > 0 && t.saturating_sub(prev) <= 400 {
                        if let Some(f) = HOOK_FLAGS.get() {
                            f.abort();
                        }
                        LAST_ESC_MS.store(0, Ordering::Release);
                    }
                }
            }
        }
        CallNextHookEx(None, code, wparam, lparam)
    }

    unsafe extern "system" fn mouse_proc(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
        if code >= 0 && wparam.0 as u32 == WM_MOUSEMOVE {
            if PAUSE_MOUSE.get().copied().unwrap_or(false) {
                let m = &*(lparam.0 as *const MSLLHOOKSTRUCT);
                let injected = (m.flags & LLMHF_INJECTED) != 0 || m.dwExtraInfo == AGENT_MAGIC;
                if !injected {
                    let px = LAST_MX.swap(m.pt.x, Ordering::AcqRel);
                    let py = LAST_MY.swap(m.pt.y, Ordering::AcqRel);
                    if px != i32::MIN && py != i32::MIN {
                        let dx = (m.pt.x - px).abs();
                        let dy = (m.pt.y - py).abs();
                        if dx >= 6 || dy >= 6 {
                            if let Some(f) = HOOK_FLAGS.get() {
                                if f.is_running() && !f.is_paused() {
                                    f.pause();
                                }
                            }
                        }
                    }
                }
            }
        }
        CallNextHookEx(None, code, wparam, lparam)
    }

    std::thread::spawn(move || unsafe {
        let _kb = SetWindowsHookExW(WH_KEYBOARD_LL, Some(kb_proc), None, 0);
        let _ms = SetWindowsHookExW(WH_MOUSE_LL, Some(mouse_proc), None, 0);
        let mut msg = MSG::default();
        while GetMessageW(&mut msg, None, 0, 0).as_bool() {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    });
}

#[cfg(not(windows))]
pub fn spawn_safety_hooks(_flags: SafetyFlags, _pause_on_mouse_move: bool) {}

#[cfg(windows)]
fn phys_to_virtual_norm(px: i32, py: i32) -> (i32, i32) {
    use windows::Win32::UI::WindowsAndMessaging::{
        GetSystemMetrics, SM_CXVIRTUALSCREEN, SM_CYVIRTUALSCREEN, SM_XVIRTUALSCREEN,
        SM_YVIRTUALSCREEN,
    };
    unsafe {
        let vx = GetSystemMetrics(SM_XVIRTUALSCREEN);
        let vy = GetSystemMetrics(SM_YVIRTUALSCREEN);
        let vw = GetSystemMetrics(SM_CXVIRTUALSCREEN).max(2);
        let vh = GetSystemMetrics(SM_CYVIRTUALSCREEN).max(2);
        let nx = (((px - vx) as f64) * 65535.0 / ((vw - 1) as f64)).round() as i32;
        let ny = (((py - vy) as f64) * 65535.0 / ((vh - 1) as f64)).round() as i32;
        (nx.clamp(0, 65535), ny.clamp(0, 65535))
    }
}

#[cfg(windows)]
fn send_mouse_abs(px: i32, py: i32, flags: windows::Win32::UI::Input::KeyboardAndMouse::MOUSE_EVENT_FLAGS, data: u32) -> Result<(), String> {
    use windows::Win32::UI::Input::KeyboardAndMouse::{
        SendInput, INPUT, INPUT_0, INPUT_MOUSE, MOUSEEVENTF_ABSOLUTE, MOUSEEVENTF_MOVE,
        MOUSEEVENTF_VIRTUALDESK, MOUSEINPUT,
    };
    let (nx, ny) = phys_to_virtual_norm(px, py);
    let inp = INPUT {
        r#type: INPUT_MOUSE,
        Anonymous: INPUT_0 {
            mi: MOUSEINPUT {
                dx: nx,
                dy: ny,
                mouseData: data,
                dwFlags: flags | MOUSEEVENTF_MOVE | MOUSEEVENTF_ABSOLUTE | MOUSEEVENTF_VIRTUALDESK,
                time: 0,
                dwExtraInfo: AGENT_MAGIC,
            },
        },
    };
    let sent = unsafe { SendInput(&[inp], std::mem::size_of::<INPUT>() as i32) };
    if sent != 1 {
        return Err("SendInput failed (target window may be elevated/UAC)".to_string());
    }
    Ok(())
}

#[cfg(windows)]
fn key_name_to_vk(name: &str) -> Option<u16> {
    use windows::Win32::UI::Input::KeyboardAndMouse::*;
    let s = name.trim().to_ascii_lowercase();
    let vk = match s.as_str() {
        "ctrl" | "control" => VK_CONTROL.0,
        "alt" => VK_MENU.0,
        "shift" => VK_SHIFT.0,
        "win" | "super" | "meta" => VK_LWIN.0,
        "enter" | "return" => VK_RETURN.0,
        "tab" => VK_TAB.0,
        "esc" | "escape" => VK_ESCAPE.0,
        "space" => VK_SPACE.0,
        "backspace" | "bksp" => VK_BACK.0,
        "del" | "delete" => VK_DELETE.0,
        "up" => VK_UP.0,
        "down" => VK_DOWN.0,
        "left" => VK_LEFT.0,
        "right" => VK_RIGHT.0,
        "home" => VK_HOME.0,
        "end" => VK_END.0,
        "pgup" | "pageup" => VK_PRIOR.0,
        "pgdn" | "pagedown" => VK_NEXT.0,
        "f1" => VK_F1.0, "f2" => VK_F2.0, "f3" => VK_F3.0, "f4" => VK_F4.0,
        "f5" => VK_F5.0, "f6" => VK_F6.0, "f7" => VK_F7.0, "f8" => VK_F8.0,
        "f9" => VK_F9.0, "f10" => VK_F10.0, "f11" => VK_F11.0, "f12" => VK_F12.0,
        _ if s.len() == 1 => {
            let ch = s.as_bytes()[0];
            if ch.is_ascii_alphanumeric() {
                ch.to_ascii_uppercase() as u16
            } else {
                return None;
            }
        }
        _ => return None,
    };
    Some(vk)
}

#[cfg(windows)]
fn send_vk(vk: u16, up: bool) {
    use windows::Win32::UI::Input::KeyboardAndMouse::{
        SendInput, INPUT, INPUT_0, INPUT_KEYBOARD, KEYBDINPUT, KEYEVENTF_KEYUP, VIRTUAL_KEY,
    };
    let flags = if up { KEYEVENTF_KEYUP } else { Default::default() };
    let inp = INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT {
                wVk: VIRTUAL_KEY(vk),
                wScan: 0,
                dwFlags: flags,
                time: 0,
                dwExtraInfo: AGENT_MAGIC,
            },
        },
    };
    unsafe {
        let _ = SendInput(&[inp], std::mem::size_of::<INPUT>() as i32);
    }
}

#[cfg(windows)]
pub fn type_unicode_text(text: &str) -> Result<(), String> {
    use windows::Win32::UI::Input::KeyboardAndMouse::{
        SendInput, INPUT, INPUT_0, INPUT_KEYBOARD, KEYBDINPUT, KEYEVENTF_KEYUP, KEYEVENTF_UNICODE,
        VIRTUAL_KEY, VK_RETURN, VK_TAB,
    };

    // For long Arabic/Unicode passages, clipboard paste is faster and never drops characters
    if text.chars().count() > 140 {
        let mut cb = arboard::Clipboard::new().map_err(|e| format!("clipboard init: {e}"))?;
        let old = cb.get_text().ok();
        cb.set_text(text.to_string()).map_err(|e| format!("clipboard set: {e}"))?;
        send_vk(0x11, false); // VK_CONTROL
        send_vk(b'V' as u16, false);
        send_vk(b'V' as u16, true);
        send_vk(0x11, true);
        std::thread::sleep(Duration::from_millis(60));
        if let Some(prev) = old {
            let _ = cb.set_text(prev);
        }
        return Ok(());
    }

    let mut inputs: Vec<INPUT> = Vec::with_capacity(text.len() * 2);
    for ch in text.chars() {
        if ch == '\n' {
            inputs.push(INPUT {
                r#type: INPUT_KEYBOARD,
                Anonymous: INPUT_0 {
                    ki: KEYBDINPUT { wVk: VK_RETURN, wScan: 0, dwFlags: Default::default(), time: 0, dwExtraInfo: AGENT_MAGIC },
                },
            });
            inputs.push(INPUT {
                r#type: INPUT_KEYBOARD,
                Anonymous: INPUT_0 {
                    ki: KEYBDINPUT { wVk: VK_RETURN, wScan: 0, dwFlags: KEYEVENTF_KEYUP, time: 0, dwExtraInfo: AGENT_MAGIC },
                },
            });
            continue;
        }
        if ch == '\t' {
            inputs.push(INPUT {
                r#type: INPUT_KEYBOARD,
                Anonymous: INPUT_0 {
                    ki: KEYBDINPUT { wVk: VK_TAB, wScan: 0, dwFlags: Default::default(), time: 0, dwExtraInfo: AGENT_MAGIC },
                },
            });
            inputs.push(INPUT {
                r#type: INPUT_KEYBOARD,
                Anonymous: INPUT_0 {
                    ki: KEYBDINPUT { wVk: VK_TAB, wScan: 0, dwFlags: KEYEVENTF_KEYUP, time: 0, dwExtraInfo: AGENT_MAGIC },
                },
            });
            continue;
        }
        let mut buf = [0u16; 2];
        for &unit in ch.encode_utf16(&mut buf).iter() {
            inputs.push(INPUT {
                r#type: INPUT_KEYBOARD,
                Anonymous: INPUT_0 {
                    ki: KEYBDINPUT { wVk: VIRTUAL_KEY(0), wScan: unit, dwFlags: KEYEVENTF_UNICODE, time: 0, dwExtraInfo: AGENT_MAGIC },
                },
            });
            inputs.push(INPUT {
                r#type: INPUT_KEYBOARD,
                Anonymous: INPUT_0 {
                    ki: KEYBDINPUT { wVk: VIRTUAL_KEY(0), wScan: unit, dwFlags: KEYEVENTF_UNICODE | KEYEVENTF_KEYUP, time: 0, dwExtraInfo: AGENT_MAGIC },
                },
            });
        }
    }

    if !inputs.is_empty() {
        let sent = unsafe { SendInput(&inputs, std::mem::size_of::<INPUT>() as i32) };
        if sent < inputs.len() as u32 {
            return Err("Some keystrokes were blocked (UIPI/elevation)".to_string());
        }
    }
    Ok(())
}

#[cfg(windows)]
pub fn execute_action(action: &AgentAction, mon: MonitorRect, speed_ms: u64) -> Result<(), String> {
    use windows::Win32::UI::Input::KeyboardAndMouse::{
        MOUSEEVENTF_LEFTDOWN, MOUSEEVENTF_LEFTUP, MOUSEEVENTF_MIDDLEDOWN, MOUSEEVENTF_MIDDLEUP,
        MOUSEEVENTF_RIGHTDOWN, MOUSEEVENTF_RIGHTUP, MOUSEEVENTF_WHEEL,
    };

    let pause = Duration::from_millis(speed_ms.clamp(10, 800));

    match action {
        AgentAction::Move { x, y } => {
            let (px, py) = mon.norm_to_phys(*x, *y)?;
            send_mouse_abs(px, py, Default::default(), 0)?;
            std::thread::sleep(pause);
        }
        AgentAction::Click { x, y, button, modifiers } => {
            let (px, py) = mon.norm_to_phys(*x, *y)?;
            let mod_vks: Vec<u16> = modifiers.iter().filter_map(|m| key_name_to_vk(m)).collect();
            for &vk in &mod_vks { send_vk(vk, false); }
            let (down, up) = if button == "middle" {
                (MOUSEEVENTF_MIDDLEDOWN, MOUSEEVENTF_MIDDLEUP)
            } else {
                (MOUSEEVENTF_LEFTDOWN, MOUSEEVENTF_LEFTUP)
            };
            send_mouse_abs(px, py, down, 0)?;
            std::thread::sleep(Duration::from_millis(25));
            send_mouse_abs(px, py, up, 0)?;
            for &vk in mod_vks.iter().rev() { send_vk(vk, true); }
            std::thread::sleep(pause);
        }
        AgentAction::DoubleClick { x, y } => {
            let (px, py) = mon.norm_to_phys(*x, *y)?;
            send_mouse_abs(px, py, MOUSEEVENTF_LEFTDOWN, 0)?;
            send_mouse_abs(px, py, MOUSEEVENTF_LEFTUP, 0)?;
            std::thread::sleep(Duration::from_millis(55));
            send_mouse_abs(px, py, MOUSEEVENTF_LEFTDOWN, 0)?;
            send_mouse_abs(px, py, MOUSEEVENTF_LEFTUP, 0)?;
            std::thread::sleep(pause);
        }
        AgentAction::RightClick { x, y } => {
            let (px, py) = mon.norm_to_phys(*x, *y)?;
            send_mouse_abs(px, py, MOUSEEVENTF_RIGHTDOWN, 0)?;
            std::thread::sleep(Duration::from_millis(25));
            send_mouse_abs(px, py, MOUSEEVENTF_RIGHTUP, 0)?;
            std::thread::sleep(pause);
        }
        AgentAction::Drag { x1, y1, x2, y2 } => {
            let (sx, sy) = mon.norm_to_phys(*x1, *y1)?;
            let (ex, ey) = mon.norm_to_phys(*x2, *y2)?;
            send_mouse_abs(sx, sy, MOUSEEVENTF_LEFTDOWN, 0)?;
            std::thread::sleep(Duration::from_millis(60));
            send_mouse_abs(ex, ey, Default::default(), 0)?;
            std::thread::sleep(Duration::from_millis(60));
            send_mouse_abs(ex, ey, MOUSEEVENTF_LEFTUP, 0)?;
            std::thread::sleep(pause);
        }
        AgentAction::Scroll { x, y, delta_y, .. } => {
            let (px, py) = mon.norm_to_phys(*x, *y)?;
            send_mouse_abs(px, py, MOUSEEVENTF_WHEEL, (*delta_y) as u32)?;
            std::thread::sleep(pause);
        }
        AgentAction::TypeText { text } => {
            type_unicode_text(text)?;
            std::thread::sleep(pause);
        }
        AgentAction::Hotkey { keys } => {
            let vks: Vec<u16> = keys.iter().filter_map(|k| key_name_to_vk(k)).collect();
            if vks.is_empty() {
                return Err(format!("Unknown hotkey keys: {keys:?}"));
            }
            for &vk in &vks { send_vk(vk, false); }
            std::thread::sleep(Duration::from_millis(30));
            for &vk in vks.iter().rev() { send_vk(vk, true); }
            std::thread::sleep(pause);
        }
        AgentAction::Wait { ms } => {
            std::thread::sleep(Duration::from_millis((*ms).min(10_000)));
        }
        AgentAction::Annotate { .. } | AgentAction::AskConfirm { .. } | AgentAction::Done { .. } => {}
    }
    Ok(())
}

#[cfg(not(windows))]
pub fn execute_action(_action: &AgentAction, _mon: MonitorRect, _speed_ms: u64) -> Result<(), String> {
    Err("Input injection is only supported on Windows builds".to_string())
}
