use super::{
    Arc, Context, Deserialize, HashSet, Item, Publication, Result, Saved, Serialize, Station, Uuid,
    ensure, now,
};

#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HistoryEntry {
    pub id: Uuid,
    pub group_id: Uuid,
    pub group_name: String,
    pub publisher: String,
    pub received_at: u64,
    pub item: Item,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct HistoryDeletion {
    pub removed: usize,
    pub retained_copies: usize,
    pub pending_cleanup: bool,
}

pub(super) fn is_empty(entries: &[HistoryEntry]) -> bool {
    entries.is_empty()
}

impl Saved {
    pub(super) fn protected_items(&self) -> HashSet<Uuid> {
        self.groups
            .values()
            .flat_map(|state| {
                state
                    .latest
                    .iter()
                    .chain(state.local_copy.iter())
                    .chain(state.staged.as_ref().and_then(|stage| stage.item.as_ref()))
            })
            .map(|publication| publication.item.id)
            .chain(self.history.iter().map(|entry| entry.item.id))
            .collect()
    }
}

impl Station {
    pub fn history(&self) -> Vec<HistoryEntry> {
        self.saved
            .lock()
            .unwrap()
            .history
            .iter()
            .rev()
            .cloned()
            .collect()
    }

    pub async fn history_content(&self, id: Uuid) -> Result<Item> {
        let item = self
            .saved
            .lock()
            .unwrap()
            .history
            .iter()
            .find(|entry| entry.id == id)
            .map(|entry| entry.item.clone())
            .context("这条历史记录已删除")?;
        self.store
            .verify_parts(&item)
            .await
            .context("历史内容已不存在")?;
        Ok(item)
    }

    pub(super) fn record_receipt(
        &self,
        id: Uuid,
        publication: Publication,
        remote: bool,
    ) -> Result<()> {
        let item_id = publication.item.id;
        let same_item = |entry: &HistoryEntry| entry.group_id == id && entry.item.id == item_id;
        let display_name = {
            let saved = self.saved.lock().unwrap();
            ensure!(saved.active == Some(id), "当前小组已切换，请重新取用");
            let group = Self::joined_group(&saved, id)?;
            let previous = saved.history.iter().find(|entry| same_item(entry));
            let publisher = publication
                .publisher
                .as_deref()
                .unwrap_or_else(|| group.journal.leader());
            let identity = &saved.identity.device;
            let reported_name = if publisher == identity.id {
                Some(identity.name.as_str())
            } else {
                publication.publisher_display_name()
            };
            let name = reported_name
                .map(str::to_owned)
                .or_else(|| previous.map(|entry| entry.publisher.clone()))
                .or_else(|| {
                    group.journal.device(publisher).map(|device| {
                        Self::view_device(device, identity, &self.local.lock().unwrap(), false).name
                    })
                })
                .unwrap_or_else(|| "小组设备".to_owned());
            if (!remote || group.local_copy.as_ref() == Some(&publication))
                && previous.is_some_and(|entry| entry.publisher == name)
            {
                return Ok(());
            }
            name
        };
        self.edit(|saved| {
            ensure!(saved.active == Some(id), "当前小组已切换，请重新取用");
            let group = Self::joined_group(saved, id)?;
            if let Some(index) = saved.history.iter().position(same_item) {
                if saved.history[index].publisher != display_name {
                    Arc::make_mut(&mut saved.history)[index].publisher = display_name;
                }
            } else {
                let entry = HistoryEntry {
                    id: Uuid::new_v4(),
                    group_id: id,
                    group_name: group.name().to_owned(),
                    publisher: display_name,
                    received_at: now(),
                    item: publication.item.clone(),
                };
                Arc::make_mut(&mut saved.history).push(entry);
            }
            if remote {
                Self::group_mut(saved, id)?.local_copy = Some(publication);
            }
            Ok(())
        })
    }

    pub async fn delete_history(&self, ids: Vec<Uuid>) -> Result<HistoryDeletion> {
        let ids: HashSet<_> = ids.into_iter().collect();
        self.remove_history_entries(move |entry| ids.contains(&entry.id))
            .await
    }

    pub async fn clear_history(&self) -> Result<HistoryDeletion> {
        self.remove_history_entries(|_| true).await
    }

    async fn remove_history_entries(
        &self,
        should_remove: impl Fn(&HistoryEntry) -> bool,
    ) -> Result<HistoryDeletion> {
        let _receipts = self.receipts.lock().await;
        let (removed, retained_copies, unreferenced) = self.edit(|saved| {
            let before = saved.history.len();
            let mut items = HashSet::new();
            Arc::make_mut(&mut saved.history).retain(|entry| {
                if should_remove(entry) {
                    items.insert(entry.item.id);
                    return false;
                }
                true
            });
            let removed = before - saved.history.len();
            let retained: HashSet<_> = saved.history.iter().map(|entry| entry.item.id).collect();
            for state in saved.groups.values_mut() {
                if state.local_copy.as_ref().is_some_and(|publication| {
                    items.contains(&publication.item.id) && !retained.contains(&publication.item.id)
                }) {
                    state.local_copy = None;
                }
            }
            let protected = saved.protected_items();
            let affected_copies = items.len();
            items.retain(|id| !protected.contains(id));
            Ok((removed, affected_copies - items.len(), items))
        })?;
        let mut pending_cleanup = false;
        for id in unreferenced {
            if self.store.remove(id).await.is_err() {
                pending_cleanup = true;
            }
        }
        Ok(HistoryDeletion {
            removed,
            retained_copies,
            pending_cleanup,
        })
    }
}
