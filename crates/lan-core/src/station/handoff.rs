use super::{
    Admission, Change, Context, GroupMode, ItemKind, Journal, Notice, Pending, REQUEST_LIFETIME,
    Result, Staged, Station, Uuid, Wire, ensure, now, rpc, validate_display_name,
};

impl Station {
    pub async fn auto_handoff(&self, enabled: bool) -> Result<()> {
        self.edit(|saved| {
            saved.auto_handoff = enabled;
            Ok(())
        })
    }

    pub async fn request_handoff(&self, id: Uuid) -> Result<()> {
        self.refresh_group(id).await;
        let saved = self.read();
        let journal = &Self::joined_group(&saved, id)?.journal;
        ensure!(
            journal.leader() != saved.identity.device.id,
            "本机已经是{}",
            Self::joined_group(&saved, id)?.mode.authority_label()
        );
        let leader = journal
            .device(journal.leader())
            .context("找不到当前主设备")?;
        let ticket = Uuid::new_v4();
        {
            let mut local = self.local.lock().unwrap();
            let runtime = local.groups.entry(id).or_default();
            ensure!(
                !runtime
                    .outgoing
                    .as_ref()
                    .is_some_and(|pending| pending.expires_at > now()),
                "正在等待当前主设备交接"
            );
            runtime.outgoing = Some(Pending {
                ticket,
                device: leader.id.clone(),
                expires_at: now() + REQUEST_LIFETIME,
                supports_free_mode: true,
                supports_group_rename: true,
                supports_folders: true,
            });
            local.notice = None;
        }
        let result = async {
            let mut wire = self.connect(&saved.identity, leader).await?;
            self.call(
                &mut wire,
                rpc::Request::Ask {
                    group: id,
                    ticket,
                    supports_free_mode: true,
                    supports_group_rename: true,
                },
            )
            .await?
            .expect_ok()
        }
        .await;
        if result.is_err() {
            self.clear_outgoing(id, ticket, None);
        }
        result
    }

    pub async fn cancel_handoff(&self, id: Uuid) -> Result<()> {
        let pending = self
            .local
            .lock()
            .unwrap()
            .groups
            .get(&id)
            .and_then(|runtime| runtime.outgoing.clone())
            .context("当前没有接管请求")?;
        let saved = self.read();
        let journal = &Self::joined_group(&saved, id)?.journal;
        let leader = journal.device(&pending.device).context("找不到原主设备")?;
        let mut wire = self.connect(&saved.identity, leader).await?;
        self.call(
            &mut wire,
            rpc::Request::Cancel {
                group: id,
                ticket: pending.ticket,
            },
        )
        .await?
        .expect_ok()?;
        let _operation = self.operation(id).await?;
        if self
            .read()
            .groups
            .get(&id)
            .and_then(|state| state.staged.as_ref())
            .is_some_and(|stage| stage.ticket == pending.ticket)
        {
            self.edit(|saved| {
                Self::group_mut(saved, id)?.staged = None;
                Ok(())
            })?;
        }
        self.clear_outgoing(id, pending.ticket, None);
        Ok(())
    }

    pub async fn resolve_handoff(&self, id: Uuid, ticket: Uuid, approve: bool) -> Result<()> {
        let _operation = self.operation(id).await?;
        let saved = self.read();
        let state = Self::leader_group(&saved, id)?;
        let pending = self
            .local
            .lock()
            .unwrap()
            .groups
            .get(&id)
            .and_then(|runtime| runtime.pending.clone())
            .filter(|pending| pending.ticket == ticket && pending.expires_at > now())
            .context("这次接管请求已取消或过期")?;
        if !approve {
            let mut local = self.local.lock().unwrap();
            let runtime = local.groups.entry(id).or_default();
            runtime
                .resolution
                .insert(pending.device, (ticket, rpc::Outcome::Declined));
            runtime.pending = None;
            runtime.problem = None;
            return Ok(());
        }
        ensure!(
            state.mode != GroupMode::Free || pending.supports_free_mode,
            "请先将申请设备更新到支持自由模式的版本"
        );
        ensure!(
            state.display_name.is_none() || pending.supports_group_rename,
            "请先将申请设备更新到支持小组改名的版本"
        );
        ensure!(
            pending.supports_folders
                || !state
                    .latest
                    .as_ref()
                    .is_some_and(|shared| shared.item.kind == ItemKind::Folders),
            "请先将申请设备更新到支持共享文件夹的版本"
        );
        let mut journal = state.journal.clone();
        let device = journal
            .device(&pending.device)
            .context("接管设备已离开小组")?;
        let mut wire = self.connect(&saved.identity, device).await?;
        self.call(
            &mut wire,
            rpc::Request::Prepare {
                journal: journal.clone(),
                ticket,
                item: state
                    .latest
                    .as_ref()
                    .map(|publication| publication.for_transfer(&saved.identity.device)),
                admission: state.admission.clone(),
                mode: state.mode,
                display_name: state.display_name.clone(),
            },
        )
        .await?
        .expect_ok()?;
        if let Some(publication) = &state.latest {
            self.store.send(&publication.item, &mut wire).await?;
        }
        self.reply(&mut wire).await?.expect_ok()?;
        journal.append(
            &saved.identity,
            Change::Handoff {
                target: pending.device.clone(),
                ticket,
            },
        )?;
        self.edit(|saved| {
            let state = Self::group_mut(saved, id)?;
            state.journal = journal;
            state.delivery = Some(pending);
            Ok(())
        })?;
        {
            let mut local = self.local.lock().unwrap();
            let runtime = local.groups.entry(id).or_default();
            runtime.pending = None;
            runtime.problem = None;
            local.notice = None;
        }
        // Persist retirement before offering the transfer certificate to the new master.
        self.deliver(id).await;
        Ok(())
    }

    pub(super) async fn deliver(&self, id: Uuid) {
        // The caller holds the per-group lock, so separate groups may transfer concurrently.
        let saved = self.read();
        let Ok(state) = Self::joined_group(&saved, id) else {
            return;
        };
        let Some(pending) = &state.delivery else {
            return;
        };
        let Some(peer) = state.journal.device(&pending.device) else {
            return;
        };
        let result = async {
            let mut wire = self.connect(&saved.identity, peer).await?;
            self.call(
                &mut wire,
                rpc::Request::Activate {
                    journal: state.journal.clone(),
                    ticket: pending.ticket,
                },
            )
            .await?
            .expect_ok()
        }
        .await;
        if result.is_ok()
            && self
                .edit(|saved| {
                    let local_id = saved.identity.device.id.clone();
                    let state = Self::group_mut(saved, id)?;
                    state.finish_hosting(&local_id);
                    Ok(())
                })
                .is_ok()
        {
            self.local.lock().unwrap().notice = Some(Notice::new(format!(
                "「{}」已完成{}交接",
                state.name(),
                state.mode.authority_label()
            )));
        }
    }

    pub(super) fn clear_outgoing(&self, id: Uuid, ticket: Uuid, notice: Option<String>) {
        let mut local = self.local.lock().unwrap();
        if let Some(runtime) = local.groups.get_mut(&id)
            && runtime
                .outgoing
                .as_ref()
                .is_some_and(|pending| pending.ticket == ticket)
        {
            runtime.outgoing = None;
            local.notice = notice.map(Notice::new);
        }
    }

    pub(super) async fn accept_request(
        &self,
        peer: &str,
        id: Uuid,
        ticket: Uuid,
        supports_free_mode: bool,
        supports_group_rename: bool,
        supports_folders: bool,
    ) -> Result<bool> {
        let _operation = self.operation(id).await?;
        let saved = self.read();
        let state = Self::leader_group(&saved, id)?;
        ensure!(
            state.journal.has(peer) && saved.identity.device.id != peer,
            "只有当前副设备可以申请接管"
        );
        ensure!(
            state.mode != GroupMode::Free || supports_free_mode,
            "请先更新本机工具箱，再申请接管自由模式小组"
        );
        ensure!(
            state.display_name.is_none() || supports_group_rename,
            "请先将本机更新到支持小组改名的版本，再申请接管"
        );
        ensure!(
            supports_folders
                || !state
                    .latest
                    .as_ref()
                    .is_some_and(|shared| shared.item.kind == ItemKind::Folders),
            "请更新本机工具箱后再接管含有共享文件夹的小组"
        );
        let mut local = self.local.lock().unwrap();
        let runtime = local.groups.entry(id).or_default();
        ensure!(
            !runtime
                .pending
                .as_ref()
                .is_some_and(|pending| pending.expires_at > now()),
            "当前主设备正在处理另一个接管请求"
        );
        runtime.pending = Some(Pending {
            device: peer.to_owned(),
            ticket,
            expires_at: now() + REQUEST_LIFETIME,
            supports_free_mode,
            supports_group_rename,
            supports_folders,
        });
        runtime.problem = None;
        Ok(saved.auto_handoff)
    }

    pub(super) async fn cancel_request(&self, peer: &str, id: Uuid, ticket: Uuid) -> Result<()> {
        let _operation = self.operation(id).await?;
        let saved = self.read();
        let state = Self::leader_group(&saved, id)?;
        ensure!(state.journal.has(peer), "该设备已离开此小组");
        let mut local = self.local.lock().unwrap();
        let runtime = local.groups.entry(id).or_default();
        ensure!(
            runtime
                .pending
                .as_ref()
                .is_some_and(|pending| pending.ticket == ticket && pending.device == peer),
            "此接管请求已关闭"
        );
        runtime.pending = None;
        runtime.problem = None;
        Ok(())
    }

    pub(super) async fn prepare(&self, wire: &mut Wire, mut stage: Staged) -> Result<()> {
        let id = stage.base.id;
        let _operation = self.operation(id).await?;
        let saved = self.read();
        let state = Self::joined_group(&saved, id)?;
        stage.base.verify(Some(&state.journal))?;
        ensure!(
            stage.base.leader() == wire.peer && stage.base.has(&saved.identity.device.id),
            "只有当前主设备可以交接"
        );
        ensure!(
            self.local
                .lock()
                .unwrap()
                .groups
                .get(&id)
                .and_then(|runtime| runtime.outgoing.as_ref())
                .is_some_and(|pending| pending.ticket == stage.ticket
                    && pending.device == wire.peer
                    && pending.expires_at > now()),
            "接管申请已取消或过期"
        );
        stage.admission = Admission::new(stage.admission.open, stage.admission.code)?;
        validate_display_name(stage.display_name.as_deref())?;
        if let Some(publication) = &mut stage.item {
            publication.item.validate()?;
            publication
                .publisher
                .get_or_insert_with(|| wire.peer.clone());
        }
        wire.send(&rpc::Reply::Ok).await?;
        if let Some(publication) = &stage.item {
            self.store.receive(&publication.item, wire).await?;
        }
        self.edit(|saved| {
            let state = Self::group_mut(saved, id)?;
            state.journal = stage.base.clone();
            state.staged = Some(stage);
            Ok(())
        })
    }

    pub(super) async fn activate(&self, peer: &str, journal: Journal, ticket: Uuid) -> Result<()> {
        let id = journal.id;
        let _operation = self.operation(id).await?;
        let saved = self.read();
        let state = Self::joined_group(&saved, id)?;
        let local_id = saved.identity.device.id.as_str();
        ensure!(
            journal.leader() == local_id
                && journal.last_handoff() == Some((peer, local_id, ticket)),
            "交接记录与本机不符"
        );
        if state.journal.revision() >= journal.revision()
            && state.journal.verify(Some(&journal)).is_ok()
        {
            return Ok(());
        }
        journal.verify(Some(&state.journal))?;
        let stage = state
            .staged
            .as_ref()
            .context("接管设备还没有收到交接内容")?;
        ensure!(
            stage.ticket == ticket && stage.base.revision() + 1 == journal.revision(),
            "交接内容版本已变更"
        );
        journal.verify(Some(&stage.base))?;
        self.edit(|saved| {
            let state = Self::group_mut(saved, id)?;
            let stage = state.staged.take().context("交接准备已取消")?;
            if stage.item.is_some() {
                state.local_copy = None;
            }
            state.latest = stage.item;
            state.admission = stage.admission;
            state.mode = stage.mode;
            state.display_name = stage.display_name;
            state.journal = journal;
            Ok(())
        })?;
        self.clear_outgoing(
            id,
            ticket,
            Some(format!(
                "本机已成为「{}」{}",
                stage.display_name.as_deref().unwrap_or(&state.journal.name),
                stage.mode.authority_label()
            )),
        );
        Ok(())
    }
}
