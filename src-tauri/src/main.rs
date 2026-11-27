#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod browser_controls;
mod clipboard;
mod native;
mod shortcuts;

use anyhow::{Context, Result, ensure};
use ay_lan_clipboard_core::{GroupMode, Snapshot, Station};
use clipboard::{Content, SystemClipboard};
use serde::Serialize;
use shortcuts::Shortcuts;
use std::{
    collections::HashSet,
    net::{Ipv4Addr, SocketAddr},
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};
use tauri::{
    AppHandle, Emitter, Manager, State, WindowEvent,
    menu::{MenuBuilder, MenuItem},
    tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent},
};
use tauri_plugin_notification::NotificationExt;
use uuid::Uuid;

const APP_NAME: &str = "合肥庐阳区杨洋工具箱";
const DISCOVERY_PORT: u16 = 43729;
const SELECTION_LIFETIME: Duration = Duration::from_secs(60);

#[derive(Clone, Copy)]
enum Action {
    Publish,
    Paste,
    CopyLocal,
}

struct Desktop {
    station: Arc<Station>,
    shortcuts: Shortcuts,
    clipboard: SystemClipboard,
    clipboard_operation: tokio::sync::Mutex<()>,
    selection: Mutex<Option<Selection>>,
}

struct Selection {
    ticket: Uuid,
    group: Uuid,
    captured_at: Instant,
    capture: PublishContent,
}

struct PublishContent {
    content: Content,
    from_selection: bool,
}

impl PublishContent {
    fn choose(prior: Result<Option<Content>>, copied: Option<Content>) -> Result<Self> {
        if let Some(content) = copied.filter(Content::has_selection) {
            return Ok(Self {
                content,
                from_selection: true,
            });
        }
        let content = prior?.context("剪贴板中没有可共享的文本、图片、文件或文件夹")?;
        Ok(Self {
            content,
            from_selection: false,
        })
    }
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct QuickMenu {
    group_id: Option<Uuid>,
    selection: Option<Uuid>,
    from_selection: bool,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Workspace {
    #[serde(flatten)]
    station: Snapshot,
    shortcuts: shortcuts::Status,
}

#[derive(Clone, Serialize)]
struct Feedback {
    message: String,
    error: bool,
}

type CommandResult<T> = std::result::Result<T, String>;

fn command<T>(result: Result<T>) -> CommandResult<T> {
    result.map_err(|error| error.to_string())
}

#[tauri::command]
fn workspace(desktop: State<'_, Desktop>) -> Workspace {
    Workspace {
        station: desktop.station.snapshot(),
        shortcuts: desktop.shortcuts.status(),
    }
}

#[tauri::command]
fn set_device_name(desktop: State<'_, Desktop>, name: Option<String>) -> CommandResult<()> {
    command(desktop.station.set_device_name(name))
}

#[tauri::command]
async fn create_group(
    desktop: State<'_, Desktop>,
    name: String,
    code: String,
    mode: Option<GroupMode>,
) -> CommandResult<Uuid> {
    command(
        desktop
            .station
            .create_group(name, code, mode.unwrap_or(GroupMode::Free))
            .await,
    )
}

#[tauri::command]
async fn join_group(
    desktop: State<'_, Desktop>,
    group_id: Uuid,
    leader_id: String,
    code: String,
) -> CommandResult<Uuid> {
    command(desktop.station.join_nearby(group_id, leader_id, code).await)
}

#[tauri::command]
async fn join_by_address(
    desktop: State<'_, Desktop>,
    name: String,
    address: String,
    code: String,
) -> CommandResult<Uuid> {
    let address = address.trim();
    let address = address
        .parse::<SocketAddr>()
        .or_else(|_| {
            address
                .parse::<Ipv4Addr>()
                .map(|ip| SocketAddr::from((ip, DISCOVERY_PORT)))
        })
        .map_err(|_| "请输入管理员设备的 IPv4 地址或 IP:端口".to_owned())?;
    if !address.is_ipv4() || address.port() == 0 {
        return Err("请输入有效的 IPv4 地址和端口".into());
    }
    command(desktop.station.join_at(name, address, code).await)
}

#[tauri::command]
fn switch_group(desktop: State<'_, Desktop>, group_id: Uuid) -> CommandResult<()> {
    let _clipboard = desktop
        .clipboard_operation
        .try_lock()
        .map_err(|_| "请等待上一次剪贴板操作完成".to_owned())?;
    command(desktop.station.select_group(group_id))?;
    *desktop.selection.lock().unwrap() = None;
    Ok(())
}

#[tauri::command]
async fn set_admission(
    desktop: State<'_, Desktop>,
    group_id: Uuid,
    open: bool,
    code: String,
) -> CommandResult<()> {
    command(desktop.station.set_admission(group_id, open, code).await)
}

#[tauri::command]
async fn rename_group(
    desktop: State<'_, Desktop>,
    group_id: Uuid,
    name: String,
) -> CommandResult<()> {
    command(desktop.station.rename_group(group_id, name).await)
}

#[tauri::command]
async fn set_group_mode(
    desktop: State<'_, Desktop>,
    group_id: Uuid,
    mode: GroupMode,
) -> CommandResult<()> {
    command(desktop.station.set_group_mode(group_id, mode).await)
}

#[tauri::command]
async fn leave_group(desktop: State<'_, Desktop>, group_id: Uuid) -> CommandResult<()> {
    let _clipboard = desktop
        .clipboard_operation
        .try_lock()
        .map_err(|_| "请等待上一次剪贴板操作完成".to_owned())?;
    command(desktop.station.leave_group(group_id).await)?;
    let mut selection = desktop.selection.lock().unwrap();
    if selection
        .as_ref()
        .is_some_and(|selected| selected.group == group_id)
    {
        *selection = None;
    }
    Ok(())
}

#[tauri::command]
async fn remove_member(
    desktop: State<'_, Desktop>,
    group_id: Uuid,
    device: String,
) -> CommandResult<()> {
    command(desktop.station.remove_member(group_id, device).await)
}

#[tauri::command]
async fn allow_rejoin(
    desktop: State<'_, Desktop>,
    group_id: Uuid,
    device: String,
) -> CommandResult<()> {
    command(desktop.station.allow_rejoin(group_id, device).await)
}

#[tauri::command]
async fn request_handoff(desktop: State<'_, Desktop>, group_id: Uuid) -> CommandResult<()> {
    command(desktop.station.request_handoff(group_id).await)
}

#[tauri::command]
async fn cancel_handoff(desktop: State<'_, Desktop>, group_id: Uuid) -> CommandResult<()> {
    command(desktop.station.cancel_handoff(group_id).await)
}

#[tauri::command]
async fn resolve_handoff(
    desktop: State<'_, Desktop>,
    group_id: Uuid,
    ticket: Uuid,
    approve: bool,
) -> CommandResult<()> {
    command(
        desktop
            .station
            .resolve_handoff(group_id, ticket, approve)
            .await,
    )
}

#[tauri::command]
async fn set_auto_handoff(desktop: State<'_, Desktop>, enabled: bool) -> CommandResult<()> {
    command(desktop.station.auto_handoff(enabled).await)
}

#[tauri::command]
async fn refresh_devices(desktop: State<'_, Desktop>) -> CommandResult<()> {
    desktop.station.refresh().await;
    Ok(())
}

#[tauri::command]
fn dismiss_notice(desktop: State<'_, Desktop>, id: Uuid) {
    desktop.station.dismiss_notice(id);
}

#[tauri::command]
async fn save_shortcuts(app: AppHandle, copy: String, paste: String) -> CommandResult<()> {
    tauri::async_runtime::spawn_blocking(move || {
        command(app.state::<Desktop>().shortcuts.update(&app, copy, paste))
    })
    .await
    .map_err(|error| error.to_string())?
}

#[tauri::command]
async fn save_gesture(
    desktop: State<'_, Desktop>,
    enabled: bool,
    hold_ms: u32,
) -> CommandResult<()> {
    command(desktop.shortcuts.update_gesture(enabled, hold_ms))
}

#[tauri::command]
async fn publish_clipboard(app: AppHandle) -> CommandResult<String> {
    command(operate(&app, Action::Publish, None).await)
}

#[tauri::command]
async fn take_clipboard(app: AppHandle) -> CommandResult<String> {
    command(operate(&app, Action::Paste, None).await)
}

#[tauri::command]
async fn copy_local_clipboard(app: AppHandle) -> CommandResult<String> {
    command(operate(&app, Action::CopyLocal, None).await)
}

#[tauri::command]
async fn publish_selection(desktop: State<'_, Desktop>, ticket: Uuid) -> CommandResult<String> {
    let _clipboard = desktop
        .clipboard_operation
        .try_lock()
        .map_err(|_| "请等待上一次剪贴板操作完成".to_owned())?;
    let selection = {
        let mut stored = desktop.selection.lock().unwrap();
        if !stored
            .as_ref()
            .is_some_and(|selection| selection.ticket == ticket)
        {
            return Err("待发布内容已失效，请重新长按右键".into());
        }
        stored.take().unwrap()
    };
    if selection.captured_at.elapsed() > SELECTION_LIFETIME {
        return Err("待发布内容已过期，请重新长按右键".into());
    }
    command(desktop.station.check_publish(selection.group).await)?;
    let item = command(
        selection
            .capture
            .content
            .store(desktop.station.store())
            .await,
    )?;
    command(desktop.station.publish(selection.group, item).await)?;
    Ok(if selection.capture.from_selection {
        "已发布选中内容到当前小组"
    } else {
        "已发布剪贴板内容到当前小组"
    }
    .into())
}

#[tauri::command]
fn discard_selection(desktop: State<'_, Desktop>, ticket: Uuid) {
    let mut selection = desktop.selection.lock().unwrap();
    if selection
        .as_ref()
        .is_some_and(|selection| selection.ticket == ticket)
    {
        *selection = None;
    }
}

async fn read_clipboard(app: &AppHandle) -> Result<Option<Content>> {
    let app = app.clone();
    tauri::async_runtime::spawn_blocking(move || app.state::<Desktop>().clipboard.read()).await?
}

async fn capture_for_publish(
    app: &AppHandle,
    focus: Option<native::Focus>,
) -> Result<PublishContent> {
    let Some(focus) = focus else {
        return PublishContent::choose(read_clipboard(app).await, None);
    };
    if native::foreground() != Some(focus) || !native::wait_for_modifiers().await {
        return PublishContent::choose(read_clipboard(app).await, None);
    }

    // A simulated copy can clear the clipboard even when there is no selection.
    let before_read = native::copy_sequence();
    let mut prior = read_clipboard(app).await;
    let before_copy = native::copy_sequence();
    if before_read != before_copy || prior.is_err() {
        prior = read_clipboard(app).await;
    }
    if native::copy_sequence() != before_copy
        || native::foreground() != Some(focus)
        || native::send_chord('c').is_err()
    {
        return PublishContent::choose(prior, None);
    }

    let (copied, blank_sequence) = read_selection(
        app,
        focus,
        before_copy,
        prior.as_ref().ok().and_then(Option::as_ref),
    )
    .await;
    let capture = PublishContent::choose(prior, copied)?;
    if let Some(sequence) = blank_sequence
        && !capture.from_selection
    {
        let app = app.clone();
        return Ok(tauri::async_runtime::spawn_blocking(move || {
            if native::copy_sequence() == Some(sequence) && native::foreground() == Some(focus) {
                let _ = app.state::<Desktop>().clipboard.restore(&capture.content);
            }
            capture
        })
        .await?);
    }
    Ok(capture)
}

async fn read_selection(
    app: &AppHandle,
    focus: native::Focus,
    before: Option<u64>,
    prior: Option<&Content>,
) -> (Option<Content>, Option<u64>) {
    if let Some(before) = before {
        let mut blank_sequence = None;
        for _ in 0..18 {
            tokio::time::sleep(Duration::from_millis(30)).await;
            if native::foreground() != Some(focus) {
                return (None, None);
            }
            let Some(sequence) = native::copy_sequence().filter(|sequence| *sequence != before)
            else {
                continue;
            };
            if Some(sequence) != blank_sequence {
                tokio::time::sleep(Duration::from_millis(35)).await;
            }
            let copied = read_clipboard(app).await;
            if native::foreground() != Some(focus) {
                return (None, None);
            }
            if native::copy_sequence() == Some(sequence)
                && let Ok(copied) = copied
            {
                if copied.is_some() {
                    return (copied, Some(sequence));
                }
                blank_sequence = Some(sequence);
            }
        }
        return (None, blank_sequence);
    }
    tokio::time::sleep(Duration::from_millis(260)).await;
    if native::foreground() != Some(focus) {
        return (None, None);
    }
    let copied = read_clipboard(app).await.ok().flatten();
    (copied.filter(|content| prior != Some(content)), None)
}

async fn operate(app: &AppHandle, action: Action, focus: Option<native::Focus>) -> Result<String> {
    let desktop = app.state::<Desktop>();
    let _operation = desktop
        .clipboard_operation
        .try_lock()
        .context("请等待上一次剪贴板操作完成")?;
    let station = &desktop.station;
    let group = station.active_id().context("请先选择当前剪贴组")?;
    match action {
        Action::Publish => {
            station.check_publish(group).await?;
            let content = capture_for_publish(app, focus).await?.content;
            let item = content.store(station.store()).await?;
            station.publish(group, item).await?;
            Ok("已发布到当前小组".into())
        }
        Action::Paste | Action::CopyLocal => {
            let local = matches!(action, Action::CopyLocal);
            let item = if local {
                station.local_clipboard(group).await?
            } else {
                station.fetch(group).await?
            };
            let cache = station.store().clone();
            let write_app = app.clone();
            tauri::async_runtime::spawn_blocking(move || {
                let desktop = write_app.state::<Desktop>();
                ensure!(
                    desktop.station.active_id() == Some(group),
                    "当前小组已变更，请重新取用"
                );
                desktop.clipboard.write(&cache, &item)
            })
            .await??;
            if local {
                return Ok("已将本地副本复制到剪贴板".into());
            }
            if focus.is_some()
                && native::wait_for_modifiers().await
                && native::foreground() == focus
                && native::send_chord('v').is_ok()
            {
                return Ok("已粘贴共享剪贴板".into());
            }
            if focus.is_some() {
                return Ok("已取到本机剪贴板。请在目标窗口使用系统粘贴。".into());
            }
            Ok("已取到本机剪贴板".into())
        }
    }
}

fn from_shortcut(app: &AppHandle, shortcut: u32) {
    if let Some(desktop) = app.try_state::<Desktop>()
        && let Some(action) = desktop.shortcuts.action(shortcut)
    {
        dispatch(app, action, native::foreground());
    }
}

fn dispatch(app: &AppHandle, action: Action, focus: Option<native::Focus>) {
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        let (message, error) = match operate(&app, action, focus).await {
            Ok(message) => (message, false),
            Err(error) => (error.to_string(), true),
        };
        let _ = app.emit(
            "clipboard-feedback",
            Feedback {
                message: message.clone(),
                error,
            },
        );
        if error
            && !app
                .get_webview_window("main")
                .is_some_and(|window| window.is_visible().unwrap_or(false))
        {
            let _ = app
                .notification()
                .builder()
                .title(APP_NAME)
                .body(message)
                .show();
        }
    });
}

fn command_line_action(arguments: impl IntoIterator<Item = String>) -> Option<Action> {
    arguments
        .into_iter()
        .find_map(|argument| match argument.as_str() {
            "--publish" => Some(Action::Publish),
            "--take" => Some(Action::Paste),
            _ => None,
        })
}

fn show(app: &AppHandle) {
    if let Some(window) = app.get_webview_window("main") {
        let _ = window.unminimize();
        let _ = window.show();
        let _ = window.set_focus();
    }
}

fn create_tray(app: &AppHandle) -> tauri::Result<()> {
    let menu = MenuBuilder::new(app)
        .item(&MenuItem::with_id(
            app,
            "open",
            "打开工具箱",
            true,
            None::<&str>,
        )?)
        .separator()
        .item(&MenuItem::with_id(
            app,
            "publish",
            "发布当前剪贴板",
            true,
            None::<&str>,
        )?)
        .item(&MenuItem::with_id(
            app,
            "paste",
            "取到本机剪贴板",
            true,
            None::<&str>,
        )?)
        .separator()
        .item(&MenuItem::with_id(app, "quit", "退出", true, None::<&str>)?)
        .build()?;
    let mut tray = TrayIconBuilder::with_id("lan-clipboard")
        .tooltip(APP_NAME)
        .menu(&menu)
        .show_menu_on_left_click(false)
        .on_menu_event(|app, event| match event.id().as_ref() {
            "open" => show(app),
            "publish" => dispatch(app, Action::Publish, None),
            "paste" => dispatch(app, Action::Paste, None),
            "quit" => {
                app.state::<Desktop>().station.stop_discovery();
                app.exit(0);
            }
            _ => {}
        })
        .on_tray_icon_event(|tray, event| {
            if let TrayIconEvent::Click {
                button: MouseButton::Left,
                button_state: MouseButtonState::Up,
                ..
            } = event
            {
                show(tray.app_handle());
            }
        });
    if let Some(icon) = app.default_window_icon() {
        tray = tray.icon(icon.clone());
    }
    tray.build(app)?;
    Ok(())
}

fn watch_gesture(app: AppHandle) {
    tauri::async_runtime::spawn(async move {
        let mut held = None::<(Instant, Option<native::Focus>)>;
        let mut triggered = false;
        loop {
            let duration = app.state::<Desktop>().shortcuts.gesture();
            let Some(duration) = duration else {
                held = None;
                triggered = false;
                tokio::time::sleep(Duration::from_millis(400)).await;
                continue;
            };
            if native::right_down() == Some(true) {
                let (started, focus) =
                    *held.get_or_insert_with(|| (Instant::now(), native::foreground()));
                if !triggered && started.elapsed() >= Duration::from_millis(u64::from(duration)) {
                    triggered = true;
                    open_gesture(&app, focus).await;
                }
            } else {
                held = None;
                triggered = false;
            }
            tokio::time::sleep(Duration::from_millis(45)).await;
        }
    });
}

async fn open_gesture(app: &AppHandle, focus: Option<native::Focus>) {
    let desktop = app.state::<Desktop>();
    let group_id = desktop.station.active_id();
    let selection = if let Some(group) = group_id
        && desktop.station.can_publish(group)
        && let Ok(_operation) = desktop.clipboard_operation.try_lock()
        && let Ok(capture) = capture_for_publish(app, focus).await
        && capture.content.fits_preview()
        && desktop.station.can_publish(group)
    {
        Some(Selection {
            ticket: Uuid::new_v4(),
            group,
            captured_at: Instant::now(),
            capture,
        })
    } else {
        None
    };
    let ticket = selection.as_ref().map(|selection| selection.ticket);
    let from_selection = selection
        .as_ref()
        .is_some_and(|selection| selection.capture.from_selection);
    *desktop.selection.lock().unwrap() = selection;
    if let Some(ticket) = ticket {
        let app = app.clone();
        tauri::async_runtime::spawn(async move {
            tokio::time::sleep(SELECTION_LIFETIME).await;
            discard_selection(app.state::<Desktop>(), ticket);
        });
    }
    show(app);
    let _ = app.emit(
        "clipboard-gesture",
        QuickMenu {
            group_id,
            selection: ticket,
            from_selection,
        },
    );
}

fn watch_handoff(app: AppHandle) {
    tauri::async_runtime::spawn(async move {
        let mut seen = HashSet::new();
        loop {
            let snapshot = app.state::<Desktop>().station.snapshot();
            let hidden = !app
                .get_webview_window("main")
                .is_some_and(|window| window.is_visible().unwrap_or(false));
            let incoming: Vec<_> = snapshot
                .incoming
                .iter()
                .filter(|request| !snapshot.auto_handoff || request.problem.is_some())
                .collect();
            if hidden {
                for request in &incoming {
                    if !seen.contains(&request.ticket) {
                        let _ = app
                            .notification()
                            .builder()
                            .title(APP_NAME)
                            .body(format!(
                                "「{}」请求成为「{}」的{}",
                                request.device_name,
                                request.group_name,
                                request.mode.authority_label()
                            ))
                            .show();
                    }
                }
            }
            seen = incoming.iter().map(|request| request.ticket).collect();
            tokio::time::sleep(Duration::from_secs(1)).await;
        }
    });
}

fn main() {
    tauri::Builder::default()
        .plugin(tauri_plugin_single_instance::init(|app, args, _| {
            if let Some(action) = command_line_action(args.into_iter().skip(1)) {
                dispatch(app, action, None);
            } else {
                show(app);
            }
        }))
        .plugin(tauri_plugin_notification::init())
        .setup(|app| {
            let directory = app.path().app_local_data_dir()?;
            let name = hostname::get()
                .ok()
                .map(|name| name.to_string_lossy().into_owned())
                .filter(|name| !name.trim().is_empty())
                .unwrap_or_else(|| "我的设备".into());
            let name = name
                .chars()
                .filter(|character| !character.is_control())
                .take(48)
                .collect();
            let station = tauri::async_runtime::block_on(Station::start(
                &directory,
                name,
                DISCOVERY_PORT,
                true,
            ))?;
            app.manage(Desktop {
                station,
                shortcuts: Shortcuts::load(directory.join("shortcuts.json")),
                clipboard: SystemClipboard::default(),
                clipboard_operation: tokio::sync::Mutex::new(()),
                selection: Mutex::new(None),
            });
            if let Some(window) = app.get_webview_window("main") {
                browser_controls::apply(&window)?;
            }
            app.state::<Desktop>().shortcuts.install(app.handle());
            let action = command_line_action(std::env::args().skip(1));
            if create_tray(app.handle()).is_ok()
                && let Some(window) = app.get_webview_window("main")
            {
                let view = window.clone();
                window.on_window_event(move |event| {
                    if let WindowEvent::CloseRequested { api, .. } = event {
                        api.prevent_close();
                        let _ = view.hide();
                    }
                });
                if action.is_some() || std::env::args().any(|argument| argument == "--tray") {
                    window.hide()?;
                }
            }
            watch_gesture(app.handle().clone());
            watch_handoff(app.handle().clone());
            if let Some(action) = action {
                dispatch(app.handle(), action, None);
            }
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            workspace,
            set_device_name,
            create_group,
            join_group,
            join_by_address,
            switch_group,
            set_admission,
            set_group_mode,
            rename_group,
            leave_group,
            remove_member,
            allow_rejoin,
            request_handoff,
            cancel_handoff,
            resolve_handoff,
            set_auto_handoff,
            refresh_devices,
            dismiss_notice,
            save_shortcuts,
            save_gesture,
            publish_clipboard,
            take_clipboard,
            copy_local_clipboard,
            publish_selection,
            discard_selection,
        ])
        .run(tauri::generate_context!())
        .expect("启动合肥庐阳区杨洋工具箱失败");
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn empty_or_blank_copy_uses_the_screenshot_captured_before_copying() {
        for copy in [
            None,
            Some(Content::Text(String::new())),
            Some(Content::Text(" \t\r\n\u{3000}".into())),
        ] {
            let screenshot = || Content::Image(vec![1, 2, 3], 640, 480);
            let captured = PublishContent::choose(Ok(Some(screenshot())), copy).unwrap();
            assert!(!captured.from_selection);
            assert!(captured.content == screenshot());
        }
    }

    #[test]
    fn meaningful_selection_is_published_with_its_original_spacing() {
        let previous = Content::Image(vec![1, 2, 3], 640, 480);
        let selected = || Content::Text("  selected text\n".into());
        let captured = PublishContent::choose(Ok(Some(previous)), Some(selected())).unwrap();
        assert!(captured.from_selection);
        assert!(captured.content == selected());
    }
}
