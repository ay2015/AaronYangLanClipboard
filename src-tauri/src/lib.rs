#[cfg(target_os = "android")]
mod android;
#[cfg(target_os = "windows")]
mod autostart;
#[cfg(desktop)]
mod browser_controls;
#[cfg(desktop)]
mod clipboard;
#[cfg(desktop)]
mod native;
#[cfg(desktop)]
mod shortcuts;

#[cfg(desktop)]
use anyhow::Context;
use anyhow::{Result, ensure};
use ay_lan_clipboard_core::{GroupMode, HistoryDeletion, HistoryEntry, Item, Snapshot, Station};
#[cfg(desktop)]
use clipboard::{Content, SystemClipboard};
use serde::Serialize;
#[cfg(desktop)]
use shortcuts::Shortcuts;
#[cfg(desktop)]
use std::{
    collections::HashSet,
    sync::Mutex,
    time::{Duration, Instant},
};
use std::{
    net::{IpAddr, Ipv4Addr, SocketAddr, UdpSocket},
    sync::Arc,
};
use tauri::{AppHandle, Manager, State};
#[cfg(desktop)]
use tauri::{
    Emitter, WindowEvent,
    menu::{MenuBuilder, MenuItem},
    tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent},
};
#[cfg(desktop)]
use tauri_plugin_notification::NotificationExt;
use uuid::Uuid;

#[cfg(desktop)]
const APP_NAME: &str = "合肥庐阳区杨洋工具箱";
const DISCOVERY_PORT: u16 = 43729;
#[cfg(desktop)]
const SELECTION_LIFETIME: Duration = Duration::from_secs(60);

#[derive(Clone, Copy)]
enum Action {
    Publish,
    Paste,
    CopyLocal,
}

struct AppState {
    station: Arc<Station>,
    #[cfg(desktop)]
    shortcuts: Shortcuts,
    #[cfg(desktop)]
    clipboard: SystemClipboard,
    clipboard_operation: tokio::sync::Mutex<()>,
    #[cfg(desktop)]
    selection: Mutex<Option<Selection>>,
}

#[cfg(desktop)]
struct Selection {
    ticket: Uuid,
    group: Uuid,
    captured_at: Instant,
    capture: PublishContent,
}

#[cfg(desktop)]
struct PublishContent {
    content: Content,
    from_selection: bool,
}

#[cfg(desktop)]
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

#[cfg(desktop)]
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
    #[cfg(desktop)]
    shortcuts: shortcuts::Status,
    addresses: Vec<SocketAddr>,
    local_ips: Vec<Ipv4Addr>,
}

#[cfg(desktop)]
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
fn workspace(desktop: State<'_, AppState>) -> Workspace {
    let addresses = desktop.station.addresses();
    Workspace {
        station: desktop.station.snapshot(),
        #[cfg(desktop)]
        shortcuts: desktop.shortcuts.status(),
        local_ips: local_ips(&addresses),
        addresses,
    }
}

fn local_ips(addresses: &[SocketAddr]) -> Vec<Ipv4Addr> {
    let mut ips: Vec<_> = addresses
        .iter()
        .filter_map(|address| match address.ip() {
            IpAddr::V4(ip) if !ip.is_loopback() => Some(ip),
            _ => None,
        })
        .collect();
    if ips.len() > 1 {
        // Ask the OS which interface the default route uses without sending a packet.
        let preferred = UdpSocket::bind((Ipv4Addr::UNSPECIFIED, 0))
            .and_then(|socket| {
                socket.connect((Ipv4Addr::new(192, 0, 2, 1), 9))?;
                socket.local_addr()
            })
            .ok()
            .map(|address| address.ip());
        ips.sort_by_key(|&ip| (ip.is_link_local(), preferred != Some(IpAddr::V4(ip)), ip));
        ips.dedup();
    }
    ips
}

#[tauri::command]
fn set_device_name(desktop: State<'_, AppState>, name: Option<String>) -> CommandResult<()> {
    command(desktop.station.set_device_name(name))
}

#[tauri::command]
async fn create_group(
    desktop: State<'_, AppState>,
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
    desktop: State<'_, AppState>,
    group_id: Uuid,
    leader_id: String,
    code: String,
) -> CommandResult<Uuid> {
    command(desktop.station.join_nearby(group_id, leader_id, code).await)
}

#[tauri::command]
async fn join_by_address(
    desktop: State<'_, AppState>,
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
fn switch_group(desktop: State<'_, AppState>, group_id: Uuid) -> CommandResult<()> {
    let _clipboard = desktop
        .clipboard_operation
        .try_lock()
        .map_err(|_| "请等待上一次剪贴板操作完成".to_owned())?;
    command(desktop.station.select_group(group_id))?;
    #[cfg(desktop)]
    {
        *desktop.selection.lock().unwrap() = None;
    }
    Ok(())
}

#[tauri::command]
async fn set_admission(
    desktop: State<'_, AppState>,
    group_id: Uuid,
    open: bool,
    code: String,
) -> CommandResult<()> {
    command(desktop.station.set_admission(group_id, open, code).await)
}

#[tauri::command]
async fn rename_group(
    desktop: State<'_, AppState>,
    group_id: Uuid,
    name: String,
) -> CommandResult<()> {
    command(desktop.station.rename_group(group_id, name).await)
}

#[tauri::command]
async fn set_group_mode(
    desktop: State<'_, AppState>,
    group_id: Uuid,
    mode: GroupMode,
) -> CommandResult<()> {
    command(desktop.station.set_group_mode(group_id, mode).await)
}

#[tauri::command]
async fn leave_group(desktop: State<'_, AppState>, group_id: Uuid) -> CommandResult<()> {
    let _clipboard = desktop
        .clipboard_operation
        .try_lock()
        .map_err(|_| "请等待上一次剪贴板操作完成".to_owned())?;
    command(desktop.station.leave_group(group_id).await)?;
    #[cfg(desktop)]
    {
        let mut selection = desktop.selection.lock().unwrap();
        if selection
            .as_ref()
            .is_some_and(|selected| selected.group == group_id)
        {
            *selection = None;
        }
    }
    let station = desktop.station.clone();
    tauri::async_runtime::spawn(async move {
        tokio::join!(station.refresh(), station.rescan_nearby());
    });
    Ok(())
}

#[tauri::command]
async fn remove_member(
    desktop: State<'_, AppState>,
    group_id: Uuid,
    device: String,
) -> CommandResult<()> {
    command(desktop.station.remove_member(group_id, device).await)
}

#[tauri::command]
async fn allow_rejoin(
    desktop: State<'_, AppState>,
    group_id: Uuid,
    device: String,
) -> CommandResult<()> {
    command(desktop.station.allow_rejoin(group_id, device).await)
}

#[tauri::command]
async fn request_handoff(desktop: State<'_, AppState>, group_id: Uuid) -> CommandResult<()> {
    command(desktop.station.request_handoff(group_id).await)
}

#[tauri::command]
async fn cancel_handoff(desktop: State<'_, AppState>, group_id: Uuid) -> CommandResult<()> {
    command(desktop.station.cancel_handoff(group_id).await)
}

#[tauri::command]
async fn resolve_handoff(
    desktop: State<'_, AppState>,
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
async fn set_auto_handoff(desktop: State<'_, AppState>, enabled: bool) -> CommandResult<()> {
    command(desktop.station.auto_handoff(enabled).await)
}

#[tauri::command]
async fn refresh_devices(desktop: State<'_, AppState>) -> CommandResult<()> {
    tokio::join!(desktop.station.refresh(), desktop.station.rescan_nearby());
    Ok(())
}

#[tauri::command]
fn dismiss_notice(desktop: State<'_, AppState>, id: Uuid) {
    desktop.station.dismiss_notice(id);
}

#[cfg(desktop)]
#[tauri::command]
async fn save_shortcuts(app: AppHandle, copy: String, paste: String) -> CommandResult<()> {
    tauri::async_runtime::spawn_blocking(move || {
        command(app.state::<AppState>().shortcuts.update(&app, copy, paste))
    })
    .await
    .map_err(|error| error.to_string())?
}

#[cfg(desktop)]
#[tauri::command]
async fn save_gesture(
    desktop: State<'_, AppState>,
    enabled: bool,
    hold_ms: u32,
) -> CommandResult<()> {
    command(desktop.shortcuts.update_gesture(enabled, hold_ms))
}

#[tauri::command]
async fn publish_clipboard(app: AppHandle) -> CommandResult<String> {
    command(clipboard_action(&app, Action::Publish).await)
}

#[tauri::command]
async fn take_clipboard(app: AppHandle) -> CommandResult<String> {
    command(clipboard_action(&app, Action::Paste).await)
}

#[tauri::command]
async fn copy_local_clipboard(app: AppHandle) -> CommandResult<String> {
    command(clipboard_action(&app, Action::CopyLocal).await)
}

async fn clipboard_action(app: &AppHandle, action: Action) -> Result<String> {
    #[cfg(desktop)]
    return operate(app, action, None).await;
    #[cfg(target_os = "android")]
    return android::operate(app, action).await;
}

#[tauri::command]
fn clipboard_history(state: State<'_, AppState>) -> Vec<HistoryEntry> {
    state.station.history()
}

#[tauri::command]
async fn delete_clipboard_history(
    state: State<'_, AppState>,
    ids: Vec<Uuid>,
) -> CommandResult<HistoryDeletion> {
    let _operation = state
        .clipboard_operation
        .try_lock()
        .map_err(|_| "请等待上一次剪贴板操作完成".to_owned())?;
    command(state.station.delete_history(ids).await)
}

#[tauri::command]
async fn clear_clipboard_history(state: State<'_, AppState>) -> CommandResult<HistoryDeletion> {
    let _operation = state
        .clipboard_operation
        .try_lock()
        .map_err(|_| "请等待上一次剪贴板操作完成".to_owned())?;
    command(state.station.clear_history().await)
}

#[tauri::command]
async fn copy_history(app: AppHandle, id: Uuid) -> CommandResult<String> {
    let state = app.state::<AppState>();
    let _operation = state
        .clipboard_operation
        .try_lock()
        .map_err(|_| "请等待上一次剪贴板操作完成".to_owned())?;
    let item = command(state.station.history_content(id).await)?;
    command(write_clipboard(&app, item, None).await)?;
    Ok("已复制到本机剪贴板".into())
}

#[tauri::command]
async fn copy_device_ip(app: AppHandle, ip: Ipv4Addr) -> CommandResult<()> {
    let state = app.state::<AppState>();
    let _operation = state
        .clipboard_operation
        .try_lock()
        .map_err(|_| "请等待上一次剪贴板操作完成".to_owned())?;
    if ip.is_loopback()
        || !state
            .station
            .addresses()
            .iter()
            .any(|address| address.ip() == IpAddr::V4(ip))
    {
        return Err("本机 IP 已变更，请复制当前显示的地址".into());
    }
    let text = ip.to_string();
    #[cfg(desktop)]
    {
        let app = app.clone();
        command(
            tauri::async_runtime::spawn_blocking(move || {
                app.state::<AppState>().clipboard.write_text(text)
            })
            .await
            .map_err(|error| error.to_string())?,
        )?;
    }
    #[cfg(target_os = "android")]
    command(android::write_text(&app, text).await)?;
    Ok(())
}

async fn write_clipboard(app: &AppHandle, item: Item, expected_group: Option<Uuid>) -> Result<()> {
    let state = app.state::<AppState>();
    ensure!(
        expected_group.is_none() || state.station.active_id() == expected_group,
        "当前小组已变更，请重新取用"
    );
    #[cfg(desktop)]
    {
        let cache = state.station.store().clone();
        let app = app.clone();
        tauri::async_runtime::spawn_blocking(move || {
            app.state::<AppState>().clipboard.write(&cache, &item)
        })
        .await?
    }
    #[cfg(target_os = "android")]
    {
        android::write(app, &item).await
    }
}

#[cfg(desktop)]
#[tauri::command]
async fn publish_selection(desktop: State<'_, AppState>, ticket: Uuid) -> CommandResult<String> {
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

#[cfg(desktop)]
#[tauri::command]
fn discard_selection(desktop: State<'_, AppState>, ticket: Uuid) {
    let mut selection = desktop.selection.lock().unwrap();
    if selection
        .as_ref()
        .is_some_and(|selection| selection.ticket == ticket)
    {
        *selection = None;
    }
}

#[cfg(desktop)]
async fn read_clipboard(app: &AppHandle) -> Result<Option<Content>> {
    let app = app.clone();
    tauri::async_runtime::spawn_blocking(move || app.state::<AppState>().clipboard.read()).await?
}

#[cfg(desktop)]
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
                let _ = app.state::<AppState>().clipboard.restore(&capture.content);
            }
            capture
        })
        .await?);
    }
    Ok(capture)
}

#[cfg(desktop)]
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

#[cfg(desktop)]
async fn operate(app: &AppHandle, action: Action, focus: Option<native::Focus>) -> Result<String> {
    let desktop = app.state::<AppState>();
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
            if !local {
                let _ = app.emit("clipboard-history-changed", ());
            }
            write_clipboard(app, item, Some(group)).await?;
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

#[cfg(desktop)]
fn from_shortcut(app: &AppHandle, shortcut: u32) {
    if let Some(desktop) = app.try_state::<AppState>()
        && let Some(action) = desktop.shortcuts.action(shortcut)
    {
        dispatch(app, action, native::foreground());
    }
}

#[cfg(desktop)]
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

#[cfg(desktop)]
enum DesktopLaunch {
    Tray,
    Clipboard(Action),
}

#[cfg(desktop)]
fn desktop_launch(arguments: impl IntoIterator<Item = String>) -> Option<DesktopLaunch> {
    let mut start_in_tray = false;
    for argument in arguments {
        match argument.as_str() {
            "--publish" => return Some(DesktopLaunch::Clipboard(Action::Publish)),
            "--take" => return Some(DesktopLaunch::Clipboard(Action::Paste)),
            "--tray" => start_in_tray = true,
            _ => {}
        }
    }
    start_in_tray.then_some(DesktopLaunch::Tray)
}

#[cfg(desktop)]
fn show(app: &AppHandle) {
    if let Some(window) = app.get_webview_window("main") {
        let _ = window.unminimize();
        let _ = window.show();
        let _ = window.set_focus();
    }
}

#[cfg(desktop)]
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
                app.state::<AppState>().station.stop_discovery();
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

#[cfg(desktop)]
fn watch_gesture(app: AppHandle) {
    tauri::async_runtime::spawn(async move {
        let mut held = None::<(Instant, Option<native::Focus>)>;
        let mut triggered = false;
        loop {
            let duration = app.state::<AppState>().shortcuts.gesture();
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

#[cfg(desktop)]
async fn open_gesture(app: &AppHandle, focus: Option<native::Focus>) {
    let desktop = app.state::<AppState>();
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
            discard_selection(app.state::<AppState>(), ticket);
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

#[cfg(desktop)]
fn watch_handoff(app: AppHandle) {
    tauri::async_runtime::spawn(async move {
        let mut seen = HashSet::new();
        loop {
            let snapshot = app.state::<AppState>().station.snapshot();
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

#[cfg_attr(target_os = "android", tauri::mobile_entry_point)]
pub fn run() {
    let context = tauri::generate_context!();
    #[cfg(desktop)]
    let (context, launch) = {
        let mut context = context;
        let launch = desktop_launch(std::env::args().skip(1));
        if launch.is_some()
            && let Some(window) = context
                .config_mut()
                .app
                .windows
                .iter_mut()
                .find(|window| window.label == "main")
        {
            window.visible = false;
            window.focus = false;
        }
        (context, launch)
    };

    let builder = tauri::Builder::default();
    #[cfg(desktop)]
    let builder = builder
        .plugin(tauri_plugin_single_instance::init(
            |app, args, _| match desktop_launch(args.into_iter().skip(1)) {
                Some(DesktopLaunch::Clipboard(action)) => dispatch(app, action, None),
                Some(DesktopLaunch::Tray) => {}
                None => show(app),
            },
        ))
        .plugin(tauri_plugin_notification::init());
    #[cfg(target_os = "android")]
    let builder = builder.plugin(android::init());

    let builder = builder.setup(move |app| {
        let directory = app.path().app_local_data_dir()?;
        #[cfg(target_os = "android")]
        let directory = directory.join("files");
        #[cfg(desktop)]
        let name = hostname::get()
            .ok()
            .map(|name| name.to_string_lossy().into_owned())
            .filter(|name| !name.trim().is_empty())
            .unwrap_or_else(|| "我的设备".into())
            .chars()
            .filter(|character| !character.is_control())
            .take(48)
            .collect();
        #[cfg(target_os = "android")]
        let name = "Android 设备".to_owned();
        let station =
            tauri::async_runtime::block_on(Station::start(&directory, name, DISCOVERY_PORT, true))?;
        app.manage(AppState {
            station,
            #[cfg(desktop)]
            shortcuts: Shortcuts::load(directory.join("shortcuts.json")),
            #[cfg(desktop)]
            clipboard: SystemClipboard::default(),
            clipboard_operation: tokio::sync::Mutex::new(()),
            #[cfg(desktop)]
            selection: Mutex::new(None),
        });
        #[cfg(desktop)]
        setup_desktop(app, launch)?;
        Ok(())
    });

    macro_rules! commands {
        ($( $(#[$attribute:meta])* $extra:path),* $(,)?) => { tauri::generate_handler![
            workspace,
            set_device_name,
            copy_device_ip,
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
            publish_clipboard,
            take_clipboard,
            copy_local_clipboard,
            clipboard_history,
            delete_clipboard_history,
            clear_clipboard_history,
            copy_history,
            $($(#[$attribute])* $extra),*
        ] };
    }
    #[cfg(desktop)]
    let builder = builder.invoke_handler(commands![
        save_shortcuts,
        save_gesture,
        publish_selection,
        discard_selection,
        #[cfg(target_os = "windows")]
        autostart::autostart_enabled,
        #[cfg(target_os = "windows")]
        autostart::set_autostart_enabled
    ]);
    #[cfg(target_os = "android")]
    let builder = builder.invoke_handler(commands![
        android::publish_files,
        android::history_file_action,
        android::pending_android_share,
        android::publish_android_share,
        android::discard_android_share
    ]);

    builder.run(context).expect("启动合肥庐阳区杨洋工具箱失败");
}

#[cfg(desktop)]
fn setup_desktop(app: &mut tauri::App, launch: Option<DesktopLaunch>) -> tauri::Result<()> {
    if let Some(window) = app.get_webview_window("main") {
        browser_controls::apply(&window)?;
    }
    app.state::<AppState>().shortcuts.install(app.handle());
    match create_tray(app.handle()) {
        Ok(()) => {
            if let Some(window) = app.get_webview_window("main") {
                let view = window.clone();
                window.on_window_event(move |event| {
                    if let WindowEvent::CloseRequested { api, .. } = event {
                        api.prevent_close();
                        let _ = view.hide();
                    }
                });
            }
        }
        Err(_) if launch.is_some() => show(app.handle()),
        Err(_) => {}
    }
    watch_gesture(app.handle().clone());
    watch_handoff(app.handle().clone());
    if let Some(DesktopLaunch::Clipboard(action)) = launch {
        dispatch(app.handle(), action, None);
    }
    Ok(())
}

#[cfg(all(test, desktop))]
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
