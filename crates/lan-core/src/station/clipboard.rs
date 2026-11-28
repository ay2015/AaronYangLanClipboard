use super::{
    Context, Device, FILE_TRANSFER_LIFETIME, GroupMode, GroupState, Item, ItemKind, Publication,
    RPC_LIFETIME, Result, Saved, Station, Uuid, Wire, bail, ensure, rpc, timeout, validate_name,
};
use std::{sync::atomic::Ordering, time::Duration};

pub(super) fn transfer_lifetime(kind: ItemKind) -> Duration {
    if matches!(kind, ItemKind::Files | ItemKind::Folders) {
        FILE_TRANSFER_LIFETIME
    } else {
        RPC_LIFETIME
    }
}

impl GroupState {
    pub(super) fn accepts_publication(&self, device_id: &str) -> bool {
        !self.leaving
            && (self.journal.leader() == device_id
                || self.mode == GroupMode::Free && self.journal.has(device_id))
    }

    fn record_publication(&mut self, publication: Publication, order: u64) -> Result<()> {
        ensure!(
            order > self.publication_order,
            "已有更新的发布，或小组模式已切换"
        );
        self.latest = Some(publication);
        self.publication_order = order;
        Ok(())
    }
}

impl Station {
    pub fn can_publish(&self, id: Uuid) -> bool {
        let saved = self.saved.lock().unwrap();
        saved.active == Some(id)
            && Self::joined_group(&saved, id)
                .is_ok_and(|group| group.accepts_publication(&saved.identity.device.id))
    }

    pub async fn check_publish(&self, id: Uuid) -> Result<()> {
        ensure!(self.active_id() == Some(id), "请先选择要发布的小组");
        if !self.can_publish(id) {
            self.refresh_group(id).await;
        }
        Self::publishing_group(&self.saved.lock().unwrap(), id)?;
        Ok(())
    }

    fn publishing_group(saved: &Saved, id: Uuid) -> Result<&GroupState> {
        ensure!(saved.active == Some(id), "当前小组已切换，请重新发布");
        let group = Self::joined_group(saved, id)?;
        ensure!(
            group.accepts_publication(&saved.identity.device.id),
            "当前是主设备模式，只有主设备可以发布"
        );
        Ok(group)
    }

    pub(super) fn next_publication_order(&self) -> u64 {
        self.publish_sequence.fetch_add(1, Ordering::Relaxed)
    }

    pub async fn publish(&self, id: Uuid, item: Item) -> Result<()> {
        item.validate()?;
        ensure!(self.active_id() == Some(id), "请先选择要发布的小组");
        self.refresh_group(id).await;
        let saved = self.read();
        let state = Self::publishing_group(&saved, id)?;
        if state.journal.leader() == saved.identity.device.id {
            let _operation = self.operation(id).await?;
            return self.edit(|saved| {
                ensure!(saved.active == Some(id), "当前小组已切换，请重新发布");
                Self::leader_group(saved, id)?;
                let publication = Publication::from_device(item, &saved.identity.device);
                Self::group_mut(saved, id)?
                    .record_publication(publication, self.next_publication_order())
            });
        }

        let leader = state
            .journal
            .device(state.journal.leader())
            .context("找不到小组管理员设备")?;
        if item.kind == ItemKind::Folders {
            let local = self.local.lock().unwrap();
            let remote = local
                .groups
                .get(&id)
                .and_then(|group| group.remote.as_ref());
            ensure!(
                !remote
                    .is_some_and(|remote| remote.leader == leader.id && !remote.supports_folders),
                "小组管理设备需要升级到支持共享文件夹的版本"
            );
        }
        let mut wire = timeout(RPC_LIFETIME, async {
            let mut wire = self
                .connect(&saved.identity, leader)
                .await
                .context("无法连接小组管理员设备")?;
            self.call(
                &mut wire,
                rpc::Request::Publish {
                    group: id,
                    item: item.clone(),
                    publisher_name: Some(saved.identity.device.name.clone()),
                },
            )
            .await?
            .expect_ok()?;
            Ok::<_, anyhow::Error>(wire)
        })
        .await
        .context("等待小组响应超时，请重试")??;
        timeout(transfer_lifetime(item.kind), async {
            self.store.send(&item, &mut wire).await?;
            self.reply(&mut wire).await?.expect_ok()
        })
        .await
        .context("发布剪贴板内容超时，请重试")??;

        self.remember_local_copy(id, item, &saved.identity.device)
            .context("已发布到小组，本地副本保存失败")?;
        self.refresh_group(id).await;
        Ok(())
    }

    pub(super) async fn accept_publication(
        &self,
        wire: &mut Wire,
        id: Uuid,
        mut item: Item,
        publisher_name: Option<String>,
    ) -> Result<()> {
        item.validate()?;
        let (order, membership, handoff) = {
            let _operation = self.operation(id).await?;
            let saved = self.read();
            let state = Self::leader_group(&saved, id)?;
            ensure!(
                state.mode == GroupMode::Free,
                "当前是主设备模式，只有主设备可以发布"
            );
            let membership = state
                .journal
                .admission_revision(&wire.peer)
                .context("本机已离开此小组")?;
            let handoff = state.journal.last_handoff().map(|(_, _, ticket)| ticket);
            (self.next_publication_order(), membership, handoff)
        };

        // Each upload gets a new cache identity on the device that serves it to the group.
        item.id = Uuid::new_v4();
        wire.send(&rpc::Reply::Ok).await?;
        self.store.receive(&item, wire).await?;

        let _operation = self.operation(id).await?;
        self.edit(|saved| {
            let state = Self::leader_group(saved, id)?;
            ensure!(
                state.mode == GroupMode::Free
                    && state.journal.last_handoff().map(|(_, _, ticket)| ticket) == handoff,
                "小组模式或管理员已切换，请重新发布"
            );
            ensure!(
                state.journal.admission_revision(&wire.peer) == Some(membership),
                "本机的组员身份已变更，请重新加入后发布"
            );
            let publication = Publication {
                item,
                publisher: Some(wire.peer.clone()),
                publisher_name: publisher_name.filter(|name| validate_name(name).is_ok()),
            };
            Self::group_mut(saved, id)?.record_publication(publication, order)
        })
    }

    pub async fn fetch(&self, id: Uuid) -> Result<Item> {
        let _receipts = self.receipts.lock().await;
        ensure!(self.active_id() == Some(id), "请先切换到要取用的小组");
        self.refresh_group(id).await;
        let saved = self.read();
        let state = Self::joined_group(&saved, id)?;
        let journal = &state.journal;
        let is_local_leader = journal.leader() == saved.identity.device.id;
        let publication = if is_local_leader {
            state.latest.clone().context("当前小组还没有共享内容")?
        } else {
            let leader = journal
                .device(journal.leader())
                .context("找不到小组协调设备")?;
            let (mut wire, publication) = timeout(RPC_LIFETIME, async {
                let mut wire = self.connect(&saved.identity, leader).await?;
                let rpc::Reply::Clipboard {
                    item,
                    publisher,
                    publisher_name,
                } = self
                    .call(&mut wire, rpc::Request::Fetch { group: id })
                    .await?
                else {
                    bail!("未收到共享内容");
                };
                let publication = Publication {
                    item,
                    publisher: publisher.or_else(|| Some(leader.id.clone())),
                    publisher_name,
                };
                Ok::<_, anyhow::Error>((wire, publication))
            })
            .await
            .context("等待小组响应超时，请重试")??;
            timeout(
                transfer_lifetime(publication.item.kind),
                self.store.receive(&publication.item, &mut wire),
            )
            .await
            .context("获取剪贴板内容超时，请重试")??;
            publication
        };
        let item = publication.item.clone();
        self.record_receipt(id, publication, !is_local_leader)?;
        Ok(item)
    }

    fn remember_local_copy(&self, id: Uuid, item: Item, publisher: &Device) -> Result<()> {
        let publication = Publication::from_device(item, publisher);
        {
            let saved = self.saved.lock().unwrap();
            ensure!(saved.active == Some(id), "当前小组已切换");
            if Self::joined_group(&saved, id)?.local_copy.as_ref() == Some(&publication) {
                return Ok(());
            }
        }
        self.edit(|saved| {
            ensure!(saved.active == Some(id), "当前小组已切换");
            Self::joined_group(saved, id)?;
            Self::group_mut(saved, id)?.local_copy = Some(publication);
            Ok(())
        })
        .context("本地副本保存失败")
    }

    pub async fn local_clipboard(&self, id: Uuid) -> Result<Item> {
        let item = {
            let saved = self.saved.lock().unwrap();
            ensure!(saved.active == Some(id), "请先选择要取用的小组");
            let group = Self::joined_group(&saved, id)?;
            group
                .local_copy
                .as_ref()
                .context("当前小组没有本地副本")?
                .item
                .clone()
        };
        self.store.verify_parts(&item).await?;
        Ok(item)
    }
}
