mod folder;

use crate::{
    now,
    wire::{CHUNK, CONTROL_LIMIT, Wire},
};
use anyhow::{Context, Result, bail, ensure};
use folder::{FolderManifest, ensure_shareable, reserve_bytes};
use serde::{Deserialize, Serialize};
use std::{
    path::{Path, PathBuf},
    time::Duration,
};
use tempfile::TempDir;
use tokio::{
    fs,
    io::{AsyncReadExt, AsyncWriteExt, BufReader, BufWriter},
};
use uuid::Uuid;

pub const MAX_IMAGE_BYTES: u64 = 128 * 1024 * 1024;
const MAX_TEXT_BYTES: u64 = 4 * 1024 * 1024;
pub(crate) const MAX_FILE_BYTES: u64 = 4 * 1024 * 1024 * 1024;
const MAX_FILES: usize = 128;
const DISK_BUFFER: usize = 1024 * 1024;
const CACHE_LIFETIME: Duration = Duration::from_secs(24 * 60 * 60);

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum ItemKind {
    Text,
    Image,
    Files,
    Folders,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
pub struct Part {
    pub name: String,
    pub bytes: u64,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub folder: bool,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct Item {
    pub id: Uuid,
    pub kind: ItemKind,
    pub created_at: u64,
    pub preview: String,
    pub dimensions: Option<[u32; 2]>,
    pub parts: Vec<Part>,
}

impl Item {
    pub(crate) fn validate(&self) -> Result<()> {
        ensure!(
            self.parts.iter().any(|part| part.folder) == (self.kind == ItemKind::Folders),
            "共享文件夹记录无效"
        );
        match self.kind {
            ItemKind::Text => ensure!(
                self.parts.len() == 1 && self.parts[0].bytes <= MAX_TEXT_BYTES,
                "单次共享的文本不超过 4 MiB"
            ),
            ItemKind::Image => {
                ensure!(
                    self.parts.len() == 1 && self.parts[0].bytes <= MAX_IMAGE_BYTES,
                    "单次共享的图片不超过 128 MiB"
                );
                ensure!(
                    self.dimensions.is_some_and(|[w, h]| {
                        w > 0 && h > 0 && u64::from(w) * u64::from(h) <= 32 * 1024 * 1024
                    }),
                    "图片尺寸无效，单张图最多 3200 万像素"
                );
            }
            ItemKind::Files | ItemKind::Folders => ensure!(
                (1..=MAX_FILES).contains(&self.parts.len()) && self.fits_file_limit(MAX_FILE_BYTES),
                "单次最多选择 128 个文件或文件夹，合计不超过 4 GiB（4096 MiB）"
            ),
        }
        ensure!(
            self.preview.chars().count() <= 600
                && self
                    .parts
                    .iter()
                    .all(|part| part.name == safe_name(&part.name)),
            "剪贴板内容的文件名或预览格式无效"
        );
        Ok(())
    }

    pub(crate) fn fits_file_limit(&self, limit: u64) -> bool {
        !matches!(self.kind, ItemKind::Files | ItemKind::Folders)
            || self
                .parts
                .iter()
                .try_fold(limit, |remaining, part| remaining.checked_sub(part.bytes))
                .is_some()
    }
}

#[derive(Clone)]
pub struct Store {
    directory: PathBuf,
}

impl Store {
    pub(crate) async fn open(directory: PathBuf) -> Result<Self> {
        fs::create_dir_all(&directory).await?;
        Ok(Self { directory })
    }

    pub fn part_path(&self, item: &Item, index: usize) -> Result<PathBuf> {
        item.validate()?;
        let part = item.parts.get(index).context("剪贴板文件索引无效")?;
        Ok(Self::part_in(
            &self.directory.join(item.id.to_string()),
            index,
            part,
        ))
    }

    pub(crate) async fn verify_parts(&self, item: &Item) -> Result<()> {
        item.validate()?;
        let directory = self.directory.join(item.id.to_string());
        for (index, part) in item.parts.iter().enumerate() {
            let path = Self::part_in(&directory, index, part);
            if part.folder {
                Self::verify_entry(&path, None).await?;
                let manifest =
                    FolderManifest::load(&Self::folder_manifest(&directory, index), part.bytes)
                        .await?;
                for entry in manifest.0 {
                    Self::verify_entry(&path.join(entry.path), entry.bytes).await?;
                }
            } else {
                Self::verify_entry(&path, Some(part.bytes)).await?;
            }
        }
        Ok(())
    }

    async fn verify_entry(path: &Path, bytes: Option<u64>) -> Result<()> {
        let metadata = fs::symlink_metadata(path)
            .await
            .context("本地剪贴板副本缺失，请联网后重新取用")?;
        ensure_shareable(&metadata)?;
        let intact = match bytes {
            Some(bytes) => metadata.is_file() && metadata.len() == bytes,
            None => metadata.is_dir(),
        };
        ensure!(intact, "本地剪贴板副本不完整，请联网后重新取用");
        Ok(())
    }

    pub async fn text(&self, text: String) -> Result<Item> {
        ensure!(!text.is_empty(), "剪贴板中没有文本");
        let preview = text.chars().take(600).collect();
        self.single(
            ItemKind::Text,
            "text.txt",
            preview,
            None,
            &text.into_bytes(),
        )
        .await
    }

    pub async fn image(&self, image: Vec<u8>, width: u32, height: u32) -> Result<Item> {
        self.single(
            ItemKind::Image,
            "image.png",
            String::new(),
            Some([width, height]),
            &image,
        )
        .await
    }

    pub async fn files(&self, paths: Vec<PathBuf>) -> Result<Item> {
        ensure!(
            !paths.is_empty() && paths.len() <= MAX_FILES,
            "请选择 1–128 个文件或文件夹"
        );
        let mut parts = Vec::with_capacity(paths.len());
        let mut manifests = Vec::with_capacity(paths.len());
        let mut remaining = MAX_FILE_BYTES;
        for path in &paths {
            let metadata = fs::symlink_metadata(path)
                .await
                .context("无法读取剪贴板中的文件或文件夹")?;
            ensure_shareable(&metadata)?;
            let name = safe_name(
                &path
                    .file_name()
                    .context("无法读取文件名")?
                    .to_string_lossy(),
            );
            let before = remaining;
            let manifest = if metadata.is_dir() {
                Some(FolderManifest::scan(path, &mut remaining).await?)
            } else {
                reserve_bytes(&mut remaining, metadata.len())?;
                None
            };
            let bytes = before - remaining;
            if let Some(manifest) = &manifest {
                manifest.validate(bytes)?;
            }
            parts.push(Part {
                name,
                bytes,
                folder: manifest.is_some(),
            });
            manifests.push(manifest);
        }
        let kind = if parts.iter().any(|part| part.folder) {
            ItemKind::Folders
        } else {
            ItemKind::Files
        };
        let item = Item {
            id: Uuid::new_v4(),
            kind,
            created_at: now(),
            preview: String::new(),
            dimensions: None,
            parts,
        };
        item.validate()?;
        let temporary = tempfile::tempdir_in(&self.directory)?;
        for (index, ((path, part), manifest)) in paths
            .into_iter()
            .zip(&item.parts)
            .zip(manifests)
            .enumerate()
        {
            fs::create_dir(temporary.path().join(index.to_string())).await?;
            let destination = Self::part_in(temporary.path(), index, part);
            if let Some(manifest) = manifest {
                fs::create_dir(&destination).await?;
                for entry in &manifest.0 {
                    let source = path.join(&entry.path);
                    let target = destination.join(&entry.path);
                    if let Some(bytes) = entry.bytes {
                        Self::snapshot_file(&source, &target, bytes).await?;
                    } else {
                        let metadata = fs::symlink_metadata(source).await?;
                        ensure_shareable(&metadata)?;
                        ensure!(metadata.is_dir(), "复制期间文件夹发生变化，请重试");
                        fs::create_dir(&target).await?;
                    }
                }
                manifest
                    .save(&Self::folder_manifest(temporary.path(), index))
                    .await?;
            } else {
                Self::snapshot_file(&path, &destination, part.bytes).await?;
            }
        }
        self.finish(&item, temporary).await?;
        Ok(item)
    }

    async fn single(
        &self,
        kind: ItemKind,
        name: &str,
        preview: String,
        dimensions: Option<[u32; 2]>,
        bytes: &[u8],
    ) -> Result<Item> {
        let item = Item {
            id: Uuid::new_v4(),
            kind,
            created_at: now(),
            preview,
            dimensions,
            parts: vec![Part {
                name: name.to_owned(),
                bytes: bytes.len() as u64,
                folder: false,
            }],
        };
        item.validate()?;
        let temporary = tempfile::tempdir_in(&self.directory)?;
        let mut output = Self::create_part(temporary.path(), 0, &item.parts[0]).await?;
        output.write_all(bytes).await?;
        output.sync_all().await?;
        drop(output);
        self.finish(&item, temporary).await?;
        Ok(item)
    }

    pub(crate) async fn send(&self, item: &Item, wire: &mut Wire) -> Result<()> {
        item.validate()?;
        let mut buffer = vec![0; CHUNK];
        let directory = self.directory.join(item.id.to_string());
        for (index, part) in item.parts.iter().enumerate() {
            let path = Self::part_in(&directory, index, part);
            if part.folder {
                let manifest =
                    FolderManifest::load(&Self::folder_manifest(&directory, index), part.bytes)
                        .await?;
                wire.send(&manifest).await?;
                for entry in manifest.0 {
                    if let Some(bytes) = entry.bytes {
                        Self::send_file(&path.join(entry.path), bytes, wire, &mut buffer).await?;
                    }
                }
            } else {
                Self::send_file(&path, part.bytes, wire, &mut buffer).await?;
            }
        }
        Ok(())
    }

    pub(crate) async fn receive(&self, item: &Item, wire: &mut Wire) -> Result<()> {
        item.validate()?;
        let temporary = tempfile::tempdir_in(&self.directory)?;
        let mut buffer = vec![0; CHUNK];
        for (index, part) in item.parts.iter().enumerate() {
            fs::create_dir(temporary.path().join(index.to_string())).await?;
            let path = Self::part_in(temporary.path(), index, part);
            if part.folder {
                let manifest: FolderManifest = wire.receive().await?;
                manifest.validate(part.bytes)?;
                fs::create_dir(&path).await?;
                for entry in &manifest.0 {
                    let target = path.join(&entry.path);
                    if let Some(bytes) = entry.bytes {
                        Self::receive_file(&target, bytes, wire, &mut buffer).await?;
                    } else {
                        fs::create_dir(&target).await?;
                    }
                }
                manifest
                    .save(&Self::folder_manifest(temporary.path(), index))
                    .await?;
            } else {
                Self::receive_file(&path, part.bytes, wire, &mut buffer).await?;
            }
        }
        self.finish(item, temporary).await
    }

    async fn snapshot_file(source: &Path, target: &Path, bytes: u64) -> Result<()> {
        let metadata = fs::symlink_metadata(source).await?;
        ensure_shareable(&metadata)?;
        ensure!(
            metadata.is_file() && metadata.len() == bytes,
            "复制期间文件发生变化，请重试"
        );
        let input = fs::File::open(source).await?.take(bytes + 1);
        let mut input =
            BufReader::with_capacity((bytes + 1).min(DISK_BUFFER as u64) as usize, input);
        let mut output = fs::File::create_new(target).await?;
        ensure!(
            tokio::io::copy_buf(&mut input, &mut output).await? == bytes,
            "复制期间文件发生变化，请重试"
        );
        output.sync_all().await?;
        Ok(())
    }

    async fn send_file(
        path: &Path,
        mut remaining: u64,
        wire: &mut Wire,
        buffer: &mut [u8],
    ) -> Result<()> {
        let input = fs::File::open(path).await?;
        let mut input =
            BufReader::with_capacity(remaining.clamp(1, DISK_BUFFER as u64) as usize, input);
        while remaining > 0 {
            let count = remaining.min(CHUNK as u64) as usize;
            input.read_exact(&mut buffer[..count]).await?;
            wire.write_packet(&buffer[..count]).await?;
            remaining -= count as u64;
        }
        Ok(())
    }

    async fn receive_file(
        path: &Path,
        mut remaining: u64,
        wire: &mut Wire,
        buffer: &mut [u8],
    ) -> Result<()> {
        let output = fs::File::create_new(path).await?;
        let mut output =
            BufWriter::with_capacity(remaining.clamp(1, DISK_BUFFER as u64) as usize, output);
        while remaining > 0 {
            let capacity = remaining.min(CHUNK as u64) as usize;
            let size = wire.read_packet(&mut buffer[..capacity]).await?;
            output.write_all(&buffer[..size]).await?;
            remaining -= size as u64;
        }
        output.flush().await?;
        output.into_inner().sync_all().await?;
        Ok(())
    }

    pub(crate) async fn remove(&self, id: Uuid) -> Result<()> {
        match fs::remove_dir_all(self.directory.join(id.to_string())).await {
            Ok(()) => Ok(()),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(error) => Err(error.into()),
        }
    }

    pub(crate) async fn prune(&self, protected: &std::collections::HashSet<Uuid>) -> Result<()> {
        let mut children = fs::read_dir(&self.directory).await?;
        while let Some(entry) = children.next_entry().await? {
            let id = Uuid::parse_str(&entry.file_name().to_string_lossy()).ok();
            if id.is_some_and(|id| protected.contains(&id)) || !entry.file_type().await?.is_dir() {
                continue;
            }
            let expired = entry
                .metadata()
                .await?
                .modified()?
                .elapsed()
                .is_ok_and(|elapsed| elapsed > CACHE_LIFETIME);
            if expired {
                let _ = fs::remove_dir_all(entry.path()).await;
            }
        }
        Ok(())
    }

    fn part_in(directory: &Path, index: usize, part: &Part) -> PathBuf {
        directory.join(index.to_string()).join(&part.name)
    }

    fn folder_manifest(directory: &Path, index: usize) -> PathBuf {
        directory.join(format!("{index}.folder.json"))
    }

    async fn create_part(directory: &Path, index: usize, part: &Part) -> Result<fs::File> {
        fs::create_dir(directory.join(index.to_string())).await?;
        Ok(fs::File::create(Self::part_in(directory, index, part)).await?)
    }

    async fn finish(&self, item: &Item, temporary: TempDir) -> Result<()> {
        crate::write_config(&temporary.path().join("manifest.json"), item)?;
        let destination = self.directory.join(item.id.to_string());
        match fs::rename(temporary.path(), &destination).await {
            Ok(()) => {
                #[cfg(unix)]
                fs::File::open(&self.directory).await?.sync_all().await?;
                Ok(())
            }
            Err(error) => {
                if let Ok(stored) = fs::read(destination.join("manifest.json")).await {
                    let existing: Item = serde_json::from_slice(&stored)?;
                    ensure!(existing == *item, "剪贴板内容版本冲突");
                    return Ok(());
                }
                bail!(error)
            }
        }
    }
}

fn safe_name(name: &str) -> String {
    let mut sanitized = String::new();
    for character in name.chars() {
        let character = if character.is_control() || "<>:\"/\\|?*".contains(character) {
            '_'
        } else {
            character
        };
        if sanitized.len() + character.len_utf8() > 180 {
            break;
        }
        sanitized.push(character);
    }
    let clean = sanitized.trim().trim_end_matches(['.', ' ']);
    if clean.is_empty() {
        return "file".to_owned();
    }
    let stem = clean
        .split('.')
        .next()
        .unwrap_or_default()
        .trim_end()
        .to_ascii_uppercase();
    if matches!(
        stem.as_str(),
        "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$"
    ) || (stem.starts_with("COM") || stem.starts_with("LPT"))
        && stem.chars().skip(3).count() == 1
        && stem.ends_with(|c: char| c.is_ascii_digit() || matches!(c, '¹' | '²' | '³'))
    {
        return safe_name(&format!("_{clean}"));
    }
    clean.to_owned()
}
