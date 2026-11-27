#[cfg(target_os = "linux")]
use crate::native;
use anyhow::{Context, Result, ensure};
use ay_lan_clipboard_core::{Item, ItemKind, MAX_IMAGE_BYTES, Store};
use clipboard_rs::{
    Clipboard, ClipboardContext, ContentFormat,
    common::{RustImage, RustImageData},
};
use image::{DynamicImage, ImageFormat, ImageReader, Limits};
use std::{
    io::Cursor,
    path::{Path, PathBuf},
    sync::Mutex,
};

#[derive(Default)]
pub struct SystemClipboard {
    // X11 clipboard data stays available while its owning connection is alive.
    native: Mutex<Option<ClipboardContext>>,
}

#[derive(PartialEq)]
pub enum Content {
    Text(String),
    Image(Vec<u8>, u32, u32),
    Files(Vec<PathBuf>),
}

impl Content {
    pub fn has_selection(&self) -> bool {
        !matches!(self, Self::Text(text) if text.trim().is_empty())
    }

    pub fn fits_preview(&self) -> bool {
        match self {
            Self::Text(text) => text.len() <= 4 * 1024 * 1024,
            Self::Image(bytes, _, _) => bytes.len() as u64 <= MAX_IMAGE_BYTES,
            Self::Files(paths) => paths.len() <= 128,
        }
    }

    pub async fn store(self, store: &Store) -> Result<Item> {
        match self {
            Self::Text(text) => store.text(text).await,
            Self::Image(bytes, width, height) => store.image(bytes, width, height).await,
            Self::Files(paths) => store.files(paths).await,
        }
    }
}

impl SystemClipboard {
    pub fn read(&self) -> Result<Option<Content>> {
        #[cfg(target_os = "linux")]
        if native::wayland() {
            return match wayland::read() {
                Ok(Some(content)) => Ok(Some(content)),
                Ok(None) => self.read_native(),
                Err(error) => self.read_native().context(error.to_string()),
            };
        }
        self.read_native()
    }

    fn read_native(&self) -> Result<Option<Content>> {
        self.with_native(|clipboard| {
            if clipboard.has(ContentFormat::Files) {
                let paths: Vec<_> = convert(clipboard.get_files())?
                    .iter()
                    .filter_map(|path| clipboard_path(path))
                    .collect();
                if !paths.is_empty() {
                    return Ok(Some(Content::Files(paths)));
                }
            }
            let mut blank_text = None;
            if clipboard.has(ContentFormat::Text) {
                let text = convert(clipboard.get_text())?;
                if !text.trim().is_empty() {
                    return Ok(Some(Content::Text(text)));
                }
                blank_text = Some(text).filter(|text| !text.is_empty());
            }
            if clipboard.has(ContentFormat::Image) {
                let image = convert(clipboard.get_image())?;
                let (width, height) = image.get_size();
                check_dimensions(width, height)?;
                let png = convert(image.to_png())?;
                return Ok(Some(Content::Image(
                    png.get_bytes().to_vec(),
                    width,
                    height,
                )));
            }
            Ok(blank_text.map(Content::Text))
        })
    }

    pub fn write(&self, store: &Store, item: &Item) -> Result<()> {
        match item.kind {
            ItemKind::Text => self.write_text(std::fs::read_to_string(store.part_path(item, 0)?)?),
            ItemKind::Image => {
                self.write_png(&std::fs::read(store.part_path(item, 0)?)?, item.dimensions)
            }
            ItemKind::Files | ItemKind::Folders => {
                let files: Vec<_> = (0..item.parts.len())
                    .map(|index| store.part_path(item, index))
                    .collect::<Result<_>>()?;
                self.write_paths(&files)
            }
        }
    }

    pub fn restore(&self, content: &Content) -> Result<()> {
        match content {
            Content::Text(text) => self.write_text(text.clone()),
            Content::Image(bytes, width, height) => self.write_png(bytes, Some([*width, *height])),
            Content::Files(files) => self.write_paths(files),
        }
    }

    fn write_png(&self, bytes: &[u8], dimensions: Option<[u32; 2]>) -> Result<()> {
        let image = decode_png(bytes)?;
        ensure!(
            dimensions == Some([image.width(), image.height()]),
            "图片与共享记录的尺寸不符"
        );
        #[cfg(target_os = "linux")]
        if native::wayland() && wayland::write_bytes(bytes.to_vec(), "image/png").is_ok() {
            return Ok(());
        }
        self.with_native(|clipboard| {
            convert(clipboard.set_image(RustImageData::from_dynamic_image(image)))
        })
    }

    fn write_paths(&self, files: &[PathBuf]) -> Result<()> {
        #[cfg(target_os = "linux")]
        if native::wayland() && wayland::write_files(files).is_ok() {
            return Ok(());
        }
        let paths: Vec<_> = files
            .iter()
            .map(|path| {
                path.to_str()
                    .map(str::to_owned)
                    .context("系统剪贴板无法表示此文件名")
            })
            .collect::<Result<_>>()?;
        self.with_native(|clipboard| convert(clipboard.set_files(paths)))
    }

    pub fn write_text(&self, text: String) -> Result<()> {
        #[cfg(target_os = "linux")]
        if native::wayland()
            && wayland::write_bytes(text.as_bytes().to_vec(), "text/plain;charset=utf-8").is_ok()
        {
            return Ok(());
        }
        self.with_native(|clipboard| convert(clipboard.set_text(text)))
    }

    fn with_native<T>(&self, operation: impl FnOnce(&ClipboardContext) -> Result<T>) -> Result<T> {
        let mut clipboard = self.native.lock().unwrap();
        if clipboard.is_none() {
            *clipboard = Some(convert(ClipboardContext::new()).context("无法访问系统剪贴板")?);
        }
        operation(clipboard.as_ref().unwrap())
    }
}

fn check_dimensions(width: u32, height: u32) -> Result<()> {
    ensure!(
        width > 0 && height > 0 && u64::from(width) * u64::from(height) <= 32 * 1024 * 1024,
        "单张图最多 3200 万像素"
    );
    Ok(())
}

fn decode_png(bytes: &[u8]) -> Result<DynamicImage> {
    ensure!(bytes.len() as u64 <= MAX_IMAGE_BYTES, "图片超过大小限制");
    let reader = ImageReader::with_format(Cursor::new(bytes), ImageFormat::Png);
    let (width, height) = reader.into_dimensions()?;
    check_dimensions(width, height)?;
    let mut reader = ImageReader::with_format(Cursor::new(bytes), ImageFormat::Png);
    let mut limits = Limits::default();
    limits.max_image_width = Some(width);
    limits.max_image_height = Some(height);
    limits.max_alloc = Some(256 * 1024 * 1024);
    reader.limits(limits);
    Ok(reader.decode()?)
}

fn clipboard_path(value: &str) -> Option<PathBuf> {
    if value.starts_with("file://") {
        return url::Url::parse(value).ok()?.to_file_path().ok();
    }
    let path = Path::new(value);
    path.is_absolute().then(|| path.to_path_buf())
}

fn convert<T, E: std::fmt::Display>(value: Result<T, E>) -> Result<T> {
    value.map_err(|error| anyhow::anyhow!(error.to_string()))
}

#[cfg(target_os = "linux")]
mod wayland {
    use super::*;
    use std::io::Read;
    use wl_clipboard_rs::{
        copy::{MimeSource, MimeType as OfferMime, Options, Source},
        paste::{ClipboardType, Error, MimeType, Seat, get_contents},
    };

    pub fn read() -> Result<Option<Content>> {
        if let Some(bytes) = get(MimeType::Specific("text/uri-list"), 256 * 1024)? {
            let files: Vec<_> = String::from_utf8(bytes)?
                .lines()
                .filter_map(clipboard_path)
                .collect();
            if !files.is_empty() {
                return Ok(Some(Content::Files(files)));
            }
        }
        let mut blank_text = None;
        if let Some(bytes) = get(MimeType::Text, 4 * 1024 * 1024)?
            && !bytes.is_empty()
        {
            let text = String::from_utf8(bytes)?;
            if !text.trim().is_empty() {
                return Ok(Some(Content::Text(text)));
            }
            blank_text = Some(text);
        }
        if let Some(bytes) = get(MimeType::Specific("image/png"), MAX_IMAGE_BYTES)? {
            let (width, height) = ImageReader::with_format(Cursor::new(&bytes), ImageFormat::Png)
                .into_dimensions()?;
            check_dimensions(width, height)?;
            return Ok(Some(Content::Image(bytes, width, height)));
        }
        Ok(blank_text.map(Content::Text))
    }

    fn get(mime: MimeType<'_>, limit: u64) -> Result<Option<Vec<u8>>> {
        match get_contents(ClipboardType::Regular, Seat::Unspecified, mime) {
            Ok((pipe, _)) => {
                let mut bytes = Vec::new();
                pipe.take(limit + 1).read_to_end(&mut bytes)?;
                ensure!(bytes.len() as u64 <= limit, "剪贴板内容超过大小限制");
                Ok(Some(bytes))
            }
            Err(Error::NoMimeType | Error::ClipboardEmpty) => Ok(None),
            Err(error) => Err(anyhow::anyhow!("Wayland 剪贴板不可用。{error}")),
        }
    }

    pub fn write_bytes(bytes: Vec<u8>, mime: &str) -> Result<()> {
        let mime = if mime.starts_with("text/plain") {
            OfferMime::Text
        } else {
            OfferMime::Specific(mime.into())
        };
        Ok(Options::new().copy(Source::Bytes(bytes.into_boxed_slice()), mime)?)
    }

    pub fn write_files(files: &[PathBuf]) -> Result<()> {
        let paths = files
            .iter()
            .map(|path| {
                url::Url::from_file_path(path)
                    .map(|uri| uri.to_string())
                    .map_err(|()| anyhow::anyhow!("文件路径无效"))
            })
            .collect::<Result<Vec<_>>>()?;
        let offer = |mime: &str, data: String| MimeSource {
            source: Source::Bytes(data.into_bytes().into_boxed_slice()),
            mime_type: OfferMime::Specific(mime.to_owned()),
        };
        Ok(Options::new().copy_multi(vec![
            offer("text/uri-list", paths.join("\r\n") + "\r\n"),
            offer(
                "x-special/gnome-copied-files",
                format!("copy\n{}", paths.join("\n")),
            ),
        ])?)
    }
}
