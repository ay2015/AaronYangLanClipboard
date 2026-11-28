mod group;
mod payload;
mod station;
mod wire;

pub use group::Device;
pub use payload::{Item, ItemKind, MAX_IMAGE_BYTES, Store};
pub use station::{
    Admission, Discovery, GroupMode, GroupSummary, GroupView, HandoffRequest, HistoryDeletion,
    HistoryEntry, NearbyGroup, Notice, Snapshot, Station,
};

use anyhow::Result;
use serde::Serialize;
use std::{
    io::Write,
    path::Path,
    time::{SystemTime, UNIX_EPOCH},
};
use tempfile::NamedTempFile;

pub fn write_config(path: &Path, value: &impl Serialize) -> Result<()> {
    let directory = path
        .parent()
        .ok_or_else(|| anyhow::anyhow!("配置目录无效"))?;
    let mut file = NamedTempFile::new_in(directory)?;
    serde_json::to_writer_pretty(&mut file, value)?;
    file.write_all(b"\n")?;
    file.as_file().sync_all()?;
    file.persist(path)?;
    #[cfg(unix)]
    std::fs::File::open(directory)?.sync_all()?;
    Ok(())
}

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64
}
