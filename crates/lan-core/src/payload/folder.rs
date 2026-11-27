use super::{CONTROL_LIMIT, safe_name};
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use std::{collections::HashSet, fs::Metadata, path::Path};
use tokio::{
    fs,
    io::{AsyncReadExt, AsyncWriteExt},
};

#[derive(Serialize, Deserialize)]
pub(super) struct FolderEntry {
    pub path: String,
    pub bytes: Option<u64>,
}

#[derive(Serialize, Deserialize)]
#[serde(transparent)]
pub(super) struct FolderManifest(pub Vec<FolderEntry>);

impl FolderManifest {
    pub async fn scan(root: &Path, remaining: &mut u64) -> Result<Self> {
        let mut entries = Vec::new();
        let mut pending = vec![String::new()];
        let mut manifest_size = 2;
        while let Some(parent) = pending.pop() {
            let directory = root.join(&parent);
            let metadata = fs::symlink_metadata(&directory).await?;
            ensure_shareable(&metadata)?;
            let mut children = fs::read_dir(directory)
                .await
                .context("无法读取共享文件夹")?;
            while let Some(child) = children.next_entry().await? {
                let filename = child
                    .file_name()
                    .into_string()
                    .ok()
                    .context("文件夹包含无法识别的文件名")?;
                ensure!(
                    filename == safe_name(&filename),
                    "文件夹包含跨设备不支持的名称「{filename}」"
                );
                let path = if parent.is_empty() {
                    filename
                } else {
                    format!("{parent}/{filename}")
                };
                let metadata = fs::symlink_metadata(child.path()).await?;
                ensure_shareable(&metadata)?;
                let bytes = if metadata.is_dir() {
                    pending.push(path.clone());
                    None
                } else {
                    let bytes = metadata.len();
                    reserve_bytes(remaining, bytes)?;
                    Some(bytes)
                };
                let entry = FolderEntry { path, bytes };
                manifest_size +=
                    serde_json::to_vec(&entry)?.len() + usize::from(!entries.is_empty());
                ensure!(
                    manifest_size <= CONTROL_LIMIT,
                    "文件夹的目录清单太大，请分批共享"
                );
                entries.push(entry);
            }
        }
        Ok(Self(entries))
    }

    pub fn validate(&self, mut remaining: u64) -> Result<()> {
        let mut directories = HashSet::from([""]);
        let mut paths = HashSet::new();
        for entry in &self.0 {
            let parent = entry.path.rsplit_once('/').map_or("", |(parent, _)| parent);
            ensure!(
                entry.path.split('/').all(|name| name == safe_name(name))
                    && directories.contains(parent)
                    && paths.insert(entry.path.to_lowercase()),
                "文件夹中有无效或重复的路径"
            );
            if let Some(bytes) = entry.bytes {
                remaining = remaining
                    .checked_sub(bytes)
                    .context("文件夹内容大小与共享记录不符")?;
            } else {
                directories.insert(entry.path.as_str());
            }
        }
        ensure!(remaining == 0, "文件夹内容大小与共享记录不符");
        Ok(())
    }

    pub async fn load(path: &Path, bytes: u64) -> Result<Self> {
        let mut input = fs::File::open(path).await?.take((CONTROL_LIMIT + 1) as u64);
        let mut data = Vec::new();
        input.read_to_end(&mut data).await?;
        ensure!(data.len() <= CONTROL_LIMIT, "文件夹的目录清单太大");
        let manifest: Self = serde_json::from_slice(&data)?;
        manifest.validate(bytes)?;
        Ok(manifest)
    }

    pub async fn save(&self, path: &Path) -> Result<()> {
        let data = serde_json::to_vec(self)?;
        let mut output = fs::File::create_new(path).await?;
        output.write_all(&data).await?;
        output.flush().await?;
        output.sync_all().await?;
        Ok(())
    }
}

pub(super) fn reserve_bytes(remaining: &mut u64, bytes: u64) -> Result<()> {
    *remaining = remaining
        .checked_sub(bytes)
        .context("单次共享内容合计不超过 4 GiB（4096 MiB）")?;
    Ok(())
}

pub(super) fn ensure_shareable(metadata: &Metadata) -> Result<()> {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x400;
        ensure!(
            metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT == 0,
            "共享内容包含链接、联接点或其他重解析文件"
        );
    }
    ensure!(
        metadata.is_file() || metadata.is_dir(),
        "仅支持普通文件和文件夹"
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn requires_safe_unique_paths_and_declared_parent_directories() {
        for contents in [
            r#"[{"path":"../outside","bytes":1}]"#,
            r#"[{"path":"C:/outside","bytes":1}]"#,
            r#"[{"path":"undeclared/child","bytes":1}]"#,
            r#"[{"path":"file","bytes":0},{"path":"file/child","bytes":1}]"#,
            r#"[{"path":"file","bytes":0},{"path":"FILE","bytes":1}]"#,
            r#"[{"path":"file","bytes":2}]"#,
        ] {
            let manifest: FolderManifest = serde_json::from_str(contents).unwrap();
            assert!(manifest.validate(1).is_err(), "{contents}");
        }
    }
}
