use crate::{Action, AppState, CommandResult, command, write_clipboard};
use anyhow::{Context, Result, ensure};
use ay_lan_clipboard_core::{Item, ItemKind, MAX_IMAGE_BYTES};
use image::{ImageFormat, ImageReader, Limits};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    io::Cursor,
    path::{Path, PathBuf},
};
use tauri::{
    AppHandle, Emitter, Manager, Wry,
    ipc::Channel,
    plugin::{Builder, PluginHandle, TauriPlugin},
};
use uuid::Uuid;

struct ClipboardBridge(PluginHandle<Wry>);

pub fn init() -> TauriPlugin<Wry> {
    Builder::new("android-clipboard")
        .setup(|app, api| {
            let clipboard = api
                .register_android_plugin("com.aaronyang.lanclipboard", "AndroidClipboardPlugin")?;
            app.manage(ClipboardBridge(clipboard));
            let app = app.clone();
            tauri::async_runtime::spawn(async move {
                let notify = app.clone();
                let channel =
                    Channel::<bool>::new(move |_| notify.emit("android-shares-changed", ()));
                let bridge = app.state::<ClipboardBridge>();
                if let Err(error) = bridge
                    .0
                    .run_mobile_plugin_async::<()>("watchShares", json!({ "channel": channel }))
                    .await
                {
                    eprintln!("无法监听 Android 分享：{error}");
                }
            });
            Ok(())
        })
        .build()
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct Captured {
    text: Option<String>,
    paths: Vec<PathBuf>,
    image: bool,
    cancelled: bool,
}

enum CaptureSource {
    Clipboard,
    Picker,
    Share { id: Uuid, group: Uuid },
}

pub async fn operate(app: &AppHandle, action: Action) -> Result<String> {
    if matches!(action, Action::Publish) {
        return publish(app, CaptureSource::Clipboard).await;
    }
    let state = app.state::<AppState>();
    let _operation = state
        .clipboard_operation
        .try_lock()
        .context("请等待上一次剪贴板操作完成")?;
    let group = state.station.active_id().context("请先选择当前剪贴组")?;
    let item = match action {
        Action::CopyLocal => state.station.local_clipboard(group).await?,
        Action::Paste => {
            let item = state.station.fetch(group).await?;
            let _ = app.emit("clipboard-history-changed", ());
            item
        }
        Action::Publish => unreachable!("publish is handled above"),
    };
    if item.kind == ItemKind::Folders {
        return Ok("已收取内容。请到历史记录保存文件夹。".into());
    }
    write_clipboard(app, item, Some(group)).await?;
    Ok("已取到剪贴板，可到其他应用粘贴。".into())
}

#[tauri::command]
pub async fn publish_files(app: AppHandle) -> CommandResult<String> {
    command(publish(&app, CaptureSource::Picker).await)
}

#[tauri::command]
pub async fn pending_android_share(app: AppHandle) -> CommandResult<Option<Uuid>> {
    let bridge = app.state::<ClipboardBridge>();
    command(
        bridge
            .0
            .run_mobile_plugin_async("pendingShare", ())
            .await
            .map_err(Into::into),
    )
}

#[tauri::command]
pub async fn publish_android_share(
    app: AppHandle,
    id: Uuid,
    group_id: Uuid,
) -> CommandResult<String> {
    command(
        publish(
            &app,
            CaptureSource::Share {
                id,
                group: group_id,
            },
        )
        .await,
    )
}

#[tauri::command]
pub async fn discard_android_share(app: AppHandle, id: Uuid) -> CommandResult<()> {
    let state = app.state::<AppState>();
    let _operation = command(
        state
            .clipboard_operation
            .try_lock()
            .context("请等待上一次剪贴板操作完成"),
    )?;
    command(finish_share(&app, id).await)
}

async fn finish_share(app: &AppHandle, id: Uuid) -> Result<()> {
    let bridge = app.state::<ClipboardBridge>();
    bridge
        .0
        .run_mobile_plugin_async::<()>("finishShare", json!({ "id": id }))
        .await?;
    Ok(())
}

async fn publish(app: &AppHandle, source: CaptureSource) -> Result<String> {
    let state = app.state::<AppState>();
    let _operation = state
        .clipboard_operation
        .try_lock()
        .context("请等待上一次剪贴板操作完成")?;
    let station = &state.station;
    let group = match source {
        CaptureSource::Share { group, .. } => group,
        _ => station.active_id().context("请先选择当前剪贴组")?,
    };
    station.check_publish(group).await?;
    let cache = app.path().app_cache_dir()?;
    tokio::fs::create_dir_all(&cache).await?;
    // Android exposes the same app directory through /data/data and /data/user/<id>.
    let cache = tokio::fs::canonicalize(cache).await?;
    let inbox = tempfile::Builder::new()
        .prefix("clipboard-")
        .tempdir_in(cache)?;
    let (method, args) = match source {
        CaptureSource::Clipboard => ("read", json!({ "directory": inbox.path() })),
        CaptureSource::Picker => ("pick", json!({ "directory": inbox.path() })),
        CaptureSource::Share { id, .. } => {
            ("readShare", json!({ "directory": inbox.path(), "id": id }))
        }
    };
    let bridge = app.state::<ClipboardBridge>();
    let captured: Captured = bridge.0.run_mobile_plugin_async(method, args).await?;
    if captured.cancelled {
        return Ok("已取消选择".into());
    }
    ensure!(
        captured
            .paths
            .iter()
            .all(|path| path.starts_with(inbox.path())),
        "无法读取选中的文件"
    );
    let item = if captured.image {
        let path = captured.paths.into_iter().next().context("无法读取图片")?;
        let (bytes, width, height) =
            tauri::async_runtime::spawn_blocking(move || normalize_image(&path)).await??;
        station.store().image(bytes, width, height).await?
    } else if !captured.paths.is_empty() {
        station.store().files(captured.paths).await?
    } else {
        station
            .store()
            .text(captured.text.context("剪贴板中没有可共享的内容")?)
            .await?
    };
    station.publish(group, item).await?;
    if let CaptureSource::Share { id, .. } = source {
        finish_share(app, id).await?;
    }
    Ok("已发布到当前小组".into())
}

fn normalize_image(path: &Path) -> Result<(Vec<u8>, u32, u32)> {
    let bytes = std::fs::metadata(path)?.len();
    ensure!(bytes <= MAX_IMAGE_BYTES, "单张图片不超过 128 MiB");
    let open = || ImageReader::open(path)?.with_guessed_format();
    let reader = open()?;
    let png = reader.format() == Some(ImageFormat::Png);
    let (width, height) = reader.into_dimensions()?;
    ensure!(
        width > 0 && height > 0 && u64::from(width) * u64::from(height) <= 32 * 1024 * 1024,
        "单张图片最多 3200 万像素"
    );
    if png {
        return Ok((std::fs::read(path)?, width, height));
    }
    let mut reader = open()?;
    let mut limits = Limits::default();
    limits.max_image_width = Some(width);
    limits.max_image_height = Some(height);
    limits.max_alloc = Some(192 * 1024 * 1024);
    reader.limits(limits);
    let mut output = Cursor::new(Vec::new());
    reader.decode()?.write_to(&mut output, ImageFormat::Png)?;
    Ok((output.into_inner(), width, height))
}

pub async fn write(app: &AppHandle, item: &Item) -> Result<()> {
    let state = app.state::<AppState>();
    let store = state.station.store();
    let args = match item.kind {
        ItemKind::Text => {
            let text = tokio::fs::read_to_string(store.part_path(item, 0)?).await?;
            return write_text(app, text).await;
        }
        ItemKind::Image | ItemKind::Files => {
            let paths: Vec<_> = (0..item.parts.len())
                .map(|index| store.part_path(item, index))
                .collect::<Result<_>>()?;
            json!({ "paths": paths, "image": item.kind == ItemKind::Image })
        }
        ItemKind::Folders => anyhow::bail!("请在历史记录里保存文件夹"),
    };
    write_content(app, args).await
}

pub async fn write_text(app: &AppHandle, text: String) -> Result<()> {
    write_content(app, json!({ "text": text })).await
}

async fn write_content(app: &AppHandle, args: Value) -> Result<()> {
    let bridge = app.state::<ClipboardBridge>();
    bridge
        .0
        .run_mobile_plugin_async::<()>("write", args)
        .await?;
    Ok(())
}

#[tauri::command]
pub async fn history_file_action(
    app: AppHandle,
    id: Uuid,
    index: usize,
    action: String,
) -> CommandResult<String> {
    let state = app.state::<AppState>();
    let _operation = state
        .clipboard_operation
        .try_lock()
        .map_err(|_| "请等待上一次剪贴板操作完成".to_owned())?;
    let item = command(state.station.history_content(id).await)?;
    let part = item.parts.get(index).ok_or("找不到这份文件")?;
    if item.kind == ItemKind::Text
        || !matches!(action.as_str(), "open" | "save" | "share" | "install")
        || (part.folder && action != "save")
        || (action == "install" && !part.name.to_ascii_lowercase().ends_with(".apk"))
    {
        return Err("此内容不支持该操作".into());
    }
    let path = command(state.station.store().part_path(&item, index))?;
    let bridge = app.state::<ClipboardBridge>();
    let result: std::result::Result<String, _> = bridge
        .0
        .run_mobile_plugin_async("fileAction", json!({ "path": path, "action": action }))
        .await;
    result.map_err(|error| error.to_string())
}
