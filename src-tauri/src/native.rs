use anyhow::Result;
use std::time::{Duration, Instant};

#[derive(Clone, Copy, PartialEq, Eq)]
pub struct Focus(u64);

pub fn wayland() -> bool {
    cfg!(target_os = "linux")
        && (std::env::var("XDG_SESSION_TYPE")
            .is_ok_and(|kind| kind.eq_ignore_ascii_case("wayland"))
            || std::env::var_os("WAYLAND_DISPLAY").is_some())
}

pub async fn wait_for_modifiers() -> bool {
    let started = Instant::now();
    loop {
        if modifiers_released() {
            return true;
        }
        if started.elapsed() > Duration::from_millis(750) {
            return false;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

#[cfg(not(target_os = "windows"))]
pub fn send_chord(character: char) -> Result<()> {
    use enigo::{Direction, Enigo, Key, Keyboard, Settings};
    let mut keyboard = Enigo::new(&Settings {
        open_prompt_to_get_permissions: false,
        ..Default::default()
    })?;
    let modifier = if cfg!(target_os = "macos") {
        Key::Meta
    } else {
        Key::Control
    };
    keyboard.key(modifier, Direction::Press)?;
    let result = keyboard.key(Key::Unicode(character), Direction::Click);
    let release = keyboard.key(modifier, Direction::Release);
    result?;
    release?;
    Ok(())
}

#[cfg(target_os = "windows")]
pub fn send_chord(character: char) -> Result<()> {
    use windows::Win32::UI::Input::KeyboardAndMouse::{
        INPUT, INPUT_0, INPUT_KEYBOARD, KEYBD_EVENT_FLAGS, KEYBDINPUT, KEYEVENTF_KEYUP, SendInput,
        VIRTUAL_KEY, VK_CONTROL,
    };
    let key = VIRTUAL_KEY(character.to_ascii_uppercase() as u16);
    let event = |virtual_key, flags| INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT {
                wVk: virtual_key,
                dwFlags: flags,
                ..Default::default()
            },
        },
    };
    let events = [
        event(VK_CONTROL, KEYBD_EVENT_FLAGS(0)),
        event(key, KEYBD_EVENT_FLAGS(0)),
        event(key, KEYEVENTF_KEYUP),
        event(VK_CONTROL, KEYEVENTF_KEYUP),
    ];
    let size = std::mem::size_of::<INPUT>() as i32;
    let sent = unsafe { SendInput(&events, size) };
    if sent != events.len() as u32 {
        if sent > 0 {
            unsafe { SendInput(&events[2..], size) };
        }
        anyhow::bail!("Windows 未接受模拟按键")
    }
    Ok(())
}

pub fn copy_sequence() -> Option<u64> {
    #[cfg(target_os = "windows")]
    {
        Some(u64::from(unsafe {
            windows::Win32::System::DataExchange::GetClipboardSequenceNumber()
        }))
    }
    #[cfg(target_os = "macos")]
    {
        Some(objc2::rc::autoreleasepool(|_| {
            objc2_app_kit::NSPasteboard::generalPasteboard().changeCount() as u64
        }))
    }
    #[cfg(target_os = "linux")]
    {
        None
    }
}

#[cfg(target_os = "windows")]
mod platform {
    use super::Focus;
    use windows::Win32::UI::{
        Input::KeyboardAndMouse::{
            GetAsyncKeyState, VK_CONTROL, VK_LWIN, VK_MENU, VK_RBUTTON, VK_RWIN, VK_SHIFT,
        },
        WindowsAndMessaging::GetForegroundWindow,
    };

    pub fn foreground() -> Option<Focus> {
        let window = unsafe { GetForegroundWindow() };
        (!window.0.is_null()).then_some(Focus(window.0 as u64))
    }

    pub fn modifiers_released() -> bool {
        [VK_CONTROL, VK_SHIFT, VK_MENU, VK_LWIN, VK_RWIN]
            .iter()
            .all(|modifier| unsafe { GetAsyncKeyState(i32::from(modifier.0)) } >= 0)
    }

    pub fn right_down() -> Option<bool> {
        Some(unsafe { GetAsyncKeyState(i32::from(VK_RBUTTON.0)) } < 0)
    }
}

#[cfg(target_os = "macos")]
mod platform {
    use super::Focus;
    use objc2_app_kit::NSWorkspace;

    #[link(name = "CoreGraphics", kind = "framework")]
    unsafe extern "C" {
        fn CGEventSourceButtonState(state: i32, button: u32) -> bool;
        fn CGEventSourceFlagsState(state: i32) -> u64;
    }

    pub fn foreground() -> Option<Focus> {
        objc2::rc::autoreleasepool(|_| {
            let process = NSWorkspace::sharedWorkspace()
                .frontmostApplication()?
                .processIdentifier();
            (process > 0).then_some(Focus(process as u64))
        })
    }

    pub fn modifiers_released() -> bool {
        let flags = unsafe { CGEventSourceFlagsState(0) };
        flags & 0x1e0000 == 0
    }

    pub fn right_down() -> Option<bool> {
        Some(unsafe { CGEventSourceButtonState(0, 1) })
    }
}

#[cfg(target_os = "linux")]
mod platform {
    use super::{Focus, wayland};
    use std::sync::{Mutex, OnceLock};
    use x11rb::{
        connection::Connection,
        protocol::xproto::{ConnectionExt, KeyButMask},
        rust_connection::RustConnection,
    };

    fn x11<T>(use_connection: impl FnOnce(&RustConnection, u32) -> Option<T>) -> Option<T> {
        static DISPLAY: OnceLock<Mutex<Option<(RustConnection, u32)>>> = OnceLock::new();
        if wayland() {
            return None;
        }
        let mut display = DISPLAY.get_or_init(|| Mutex::new(None)).lock().ok()?;
        if display.is_none() {
            let (connection, screen) = x11rb::connect(None).ok()?;
            let root = connection.setup().roots.get(screen)?.root;
            *display = Some((connection, root));
        }
        let (connection, root) = display.as_ref()?;
        let result = use_connection(connection, *root);
        if result.is_none() {
            *display = None;
        }
        result
    }

    pub fn foreground() -> Option<Focus> {
        let focus =
            x11(|connection, _| Some(connection.get_input_focus().ok()?.reply().ok()?.focus))?;
        (focus > 1).then_some(Focus(u64::from(focus)))
    }

    fn pointer_mask() -> Option<KeyButMask> {
        x11(|connection, root| Some(connection.query_pointer(root).ok()?.reply().ok()?.mask))
    }

    pub fn modifiers_released() -> bool {
        let modifiers =
            KeyButMask::CONTROL | KeyButMask::SHIFT | KeyButMask::MOD1 | KeyButMask::MOD4;
        pointer_mask().is_some_and(|mask| (u16::from(mask) & u16::from(modifiers)) == 0)
    }

    pub fn right_down() -> Option<bool> {
        pointer_mask().map(|mask| (u16::from(mask) & u16::from(KeyButMask::BUTTON3)) != 0)
    }
}

pub use platform::{foreground, modifiers_released, right_down};
