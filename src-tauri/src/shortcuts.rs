use crate::{Action, native};
use anyhow::{Result, bail, ensure};
use ay_lan_clipboard_core::write_config;
use serde::{Deserialize, Serialize};
use std::{path::PathBuf, str::FromStr, sync::Mutex};
use tauri::AppHandle;
use tauri_plugin_global_shortcut::{Code, GlobalShortcutExt, Modifiers, Shortcut, ShortcutState};

#[derive(Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Preferences {
    pub copy_key: String,
    pub paste_key: String,
    pub gesture_enabled: bool,
    pub hold_ms: u32,
}

impl Default for Preferences {
    fn default() -> Self {
        let modifiers = if cfg!(target_os = "macos") {
            "Super+Alt+Shift"
        } else {
            "Ctrl+Alt+Shift"
        };
        Self {
            copy_key: format!("{modifiers}+F9"),
            paste_key: format!("{modifiers}+F10"),
            gesture_enabled: false,
            hold_ms: 2000,
        }
    }
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Status {
    pub preferences: Preferences,
    pub available: bool,
    pub gesture_available: bool,
    pub copy_registered: bool,
    pub paste_registered: bool,
    pub warning: Option<String>,
}

struct Registered {
    status: Status,
    copy: Option<Shortcut>,
    paste: Option<Shortcut>,
}

pub struct Shortcuts {
    path: PathBuf,
    changes: Mutex<()>,
    current: Mutex<Registered>,
}

impl Shortcuts {
    pub fn load(path: PathBuf) -> Self {
        let preferences = std::fs::read(&path)
            .ok()
            .and_then(|data| serde_json::from_slice(&data).ok())
            .unwrap_or_default();
        Self {
            path,
            changes: Mutex::new(()),
            current: Mutex::new(Registered {
                status: Status {
                    preferences,
                    available: false,
                    gesture_available: native::right_down().is_some(),
                    copy_registered: false,
                    paste_registered: false,
                    warning: None,
                },
                copy: None,
                paste: None,
            }),
        }
    }

    pub fn install(&self, app: &AppHandle) {
        if native::wayland() {
            self.current.lock().unwrap().status.warning =
                Some("Wayland 下请用托盘菜单或窗口按钮操作剪贴板。".into());
            return;
        }
        let result = app.plugin(
            tauri_plugin_global_shortcut::Builder::new()
                .with_handler(|app, shortcut, event| {
                    if event.state() == ShortcutState::Released {
                        crate::from_shortcut(app, shortcut.id());
                    }
                })
                .build(),
        );
        if let Err(error) = result {
            self.current.lock().unwrap().status.warning =
                Some(format!("系统快捷键不可用。{error}"));
            return;
        }
        let preferences = self.status().preferences;
        let install = |input: &str| -> Result<Shortcut> {
            let shortcut = parse(input)?;
            app.global_shortcut().register(shortcut)?;
            Ok(shortcut)
        };
        let copy = install(&preferences.copy_key);
        let paste = install(&preferences.paste_key);
        let mut current = self.current.lock().unwrap();
        current.status.available = true;
        current.status.warning = if copy.is_err() || paste.is_err() {
            Some("至少一组快捷键未注册。请换一组组合键，也可以使用托盘。".into())
        } else {
            None
        };
        current.copy = copy.ok();
        current.paste = paste.ok();
        current.status.copy_registered = current.copy.is_some();
        current.status.paste_registered = current.paste.is_some();
    }

    pub fn status(&self) -> Status {
        self.current.lock().unwrap().status.clone()
    }

    pub fn gesture(&self) -> Option<u32> {
        let current = self.current.lock().unwrap();
        let status = &current.status;
        (status.gesture_available && status.preferences.gesture_enabled)
            .then_some(status.preferences.hold_ms.clamp(500, 5000))
    }

    pub fn action(&self, id: u32) -> Option<Action> {
        let current = self.current.lock().unwrap();
        if current.copy.is_some_and(|shortcut| shortcut.id() == id) {
            Some(Action::Publish)
        } else if current.paste.is_some_and(|shortcut| shortcut.id() == id) {
            Some(Action::Paste)
        } else {
            None
        }
    }

    pub fn update(&self, app: &AppHandle, copy: String, paste: String) -> Result<()> {
        let _change = self.changes.lock().unwrap();
        let (copy_key, paste_key) = (parse(&copy)?, parse(&paste)?);
        ensure!(copy_key != paste_key, "复制和粘贴需要不同的快捷键");
        let (mut status, previous) = {
            let current = self.current.lock().unwrap();
            (current.status.clone(), [current.copy, current.paste])
        };
        ensure!(status.available, "当前桌面环境请使用托盘或窗口按钮");
        let desired = [copy_key, paste_key];
        let manager = app.global_shortcut();
        let mut added = Vec::new();
        for shortcut in desired {
            if previous.contains(&Some(shortcut)) {
                continue;
            }
            if manager.register(shortcut).is_err() {
                for registered in added {
                    let _ = manager.unregister(registered);
                }
                bail!("系统拒绝注册 {shortcut}。请检查是否有程序占用，并换一组组合键。");
            }
            added.push(shortcut);
        }
        status.preferences.copy_key = copy_key.to_string();
        status.preferences.paste_key = paste_key.to_string();
        if let Err(error) = write_config(&self.path, &status.preferences) {
            for shortcut in added {
                let _ = manager.unregister(shortcut);
            }
            return Err(error);
        }
        for shortcut in previous
            .into_iter()
            .flatten()
            .filter(|old| !desired.contains(old))
        {
            let _ = manager.unregister(shortcut);
        }
        status.copy_registered = true;
        status.paste_registered = true;
        status.warning = None;
        *self.current.lock().unwrap() = Registered {
            status,
            copy: Some(copy_key),
            paste: Some(paste_key),
        };
        Ok(())
    }

    pub fn update_gesture(&self, enabled: bool, hold_ms: u32) -> Result<()> {
        ensure!(
            (500..=5000).contains(&hold_ms),
            "长按时间需要在 0.5–5 秒之间"
        );
        let _change = self.changes.lock().unwrap();
        let mut current = self.current.lock().unwrap();
        ensure!(
            !enabled || current.status.gesture_available,
            "当前桌面环境无法读取系统鼠标状态"
        );
        let mut preferences = current.status.preferences.clone();
        preferences.gesture_enabled = enabled;
        preferences.hold_ms = hold_ms;
        write_config(&self.path, &preferences)?;
        current.status.preferences = preferences;
        Ok(())
    }
}

fn parse(input: &str) -> Result<Shortcut> {
    let shortcut =
        Shortcut::from_str(input.trim()).map_err(|_| anyhow::anyhow!("请录入有效的组合键"))?;
    ensure!(
        shortcut
            .mods
            .intersects(Modifiers::CONTROL | Modifiers::ALT | Modifiers::SUPER),
        "快捷键需要包含 Ctrl、Alt 或 Win / Command"
    );
    let native = if cfg!(target_os = "macos") {
        Modifiers::SUPER
    } else {
        Modifiers::CONTROL
    };
    ensure!(
        shortcut.mods != native || !matches!(shortcut.key, Code::KeyC | Code::KeyV),
        "请为局域网操作另设一组快捷键，保留系统的复制粘贴组合键"
    );
    Ok(shortcut)
}

#[cfg(test)]
mod tests {
    use super::parse;

    #[test]
    fn modifier_order_does_not_change_the_binding() {
        assert_eq!(
            parse("Ctrl+Shift+Alt+C").unwrap(),
            parse("Ctrl+Alt+Shift+C").unwrap()
        );
    }
}
