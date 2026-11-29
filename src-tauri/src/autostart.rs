use crate::{CommandResult, command};
use anyhow::{Context, Result, ensure};
use std::{ffi::OsString, os::windows::ffi::OsStrExt};
use tauri::AppHandle;
use windows::{
    Win32::{
        Foundation::{ERROR_FILE_NOT_FOUND, ERROR_PATH_NOT_FOUND},
        System::Registry::{
            HKEY_CURRENT_USER, REG_SZ, RRF_RT_REG_SZ, RegDeleteKeyValueW, RegGetValueW,
            RegSetKeyValueW,
        },
    },
    core::{HSTRING, PCWSTR, w},
};

const RUN_KEY: PCWSTR = w!("Software\\Microsoft\\Windows\\CurrentVersion\\Run");

#[tauri::command]
pub fn autostart_enabled(app: AppHandle) -> CommandResult<bool> {
    // The NSIS uninstaller cleans up its product-name entry on uninstall.
    let product = HSTRING::from(app.package_info().name.as_str());
    let mut bytes = 0;
    let status = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            RUN_KEY,
            PCWSTR(product.as_ptr()),
            RRF_RT_REG_SZ,
            None,
            None,
            Some(&mut bytes),
        )
    };
    match status {
        ERROR_FILE_NOT_FOUND | ERROR_PATH_NOT_FOUND => Ok(false),
        status => command(
            status
                .ok()
                .context("无法读取 Windows 开机自启动设置")
                .map(|()| true),
        ),
    }
}

#[tauri::command]
pub fn set_autostart_enabled(app: AppHandle, enabled: bool) -> CommandResult<()> {
    let product = HSTRING::from(app.package_info().name.as_str());
    let name = PCWSTR(product.as_ptr());
    if enabled {
        command(register(name))
    } else {
        let status = unsafe { RegDeleteKeyValueW(HKEY_CURRENT_USER, RUN_KEY, name) };
        match status {
            ERROR_FILE_NOT_FOUND | ERROR_PATH_NOT_FOUND => Ok(()),
            status => command(status.ok().context("无法移除 Windows 开机启动项")),
        }
    }
}

fn register(name: PCWSTR) -> Result<()> {
    let executable = std::env::current_exe().context("无法获取工具箱的安装路径")?;
    let mut line = OsString::from("\"");
    line.push(executable);
    line.push("\" --tray");
    let mut data: Vec<u16> = line.encode_wide().collect();
    ensure!(
        data.len() <= 260,
        "安装路径过长，无法登记 Windows 开机启动项"
    );
    data.push(0);
    let bytes = (data.len() * size_of::<u16>()) as u32;
    unsafe {
        RegSetKeyValueW(
            HKEY_CURRENT_USER,
            RUN_KEY,
            name,
            REG_SZ.0,
            Some(data.as_ptr().cast()),
            bytes,
        )
    }
    .ok()
    .context("无法登记 Windows 开机启动项")
}
