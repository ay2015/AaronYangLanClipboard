#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

fn main() -> std::process::ExitCode {
    #[cfg(target_os = "windows")]
    if tauri::webview_version().is_err() {
        use windows::{
            Win32::UI::WindowsAndMessaging::{MB_ICONERROR, MB_OK, MessageBoxW},
            core::w,
        };
        unsafe {
            MessageBoxW(
                None,
                w!(
                    "无法启动 WebView2。请从 Microsoft 安装 Edge WebView2 Runtime 后重新打开工具箱。"
                ),
                w!("局域网剪贴板"),
                MB_OK | MB_ICONERROR,
            );
        }
        return std::process::ExitCode::FAILURE;
    }

    aaron_yang_lan_clipboard_lib::run();
    std::process::ExitCode::SUCCESS
}
