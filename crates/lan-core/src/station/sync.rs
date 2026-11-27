use super::{
    Context, Discovery, Identity, Notice, Remote, Result, Station, Uuid, ensure, rpc, timeout,
    validate_display_name,
};
use futures_util::{StreamExt, stream};
use std::time::{Duration, Instant};

impl Station {
    pub async fn refresh(&self) {
        let _refresh = self.sync.lock().await;
        let saved = self.read();
        let ids: Vec<_> = saved
            .active
            .into_iter()
            .chain(
                saved
                    .groups
                    .keys()
                    .copied()
                    .filter(|id| Some(*id) != saved.active),
            )
            .collect();
        stream::iter(ids)
            .for_each_concurrent(4, |id| async move {
                self.refresh_group(id).await;
            })
            .await;
    }

    pub(super) async fn refresh_group(&self, id: Uuid) {
        let saved = self.read();
        let Some(state) = saved.groups.get(&id) else {
            return;
        };
        if state.delivery.is_some()
            && let Ok(_operation) = self.operation(id).await
        {
            self.deliver(id).await;
        }
        if state.journal.leader() == saved.identity.device.id {
            return;
        }
        self.refresh_status(id).await;
        if self
            .read()
            .groups
            .get(&id)
            .is_some_and(|state| state.leaving)
        {
            let _ = self.send_departure(id).await;
        }
    }

    async fn refresh_status(&self, id: Uuid) {
        let saved = self.read();
        let Some(state) = saved.groups.get(&id) else {
            return;
        };
        let journal = &state.journal;
        let leader = journal.leader();
        if let Some(device) = journal.device(leader)
            && self
                .check_status(id, &saved.identity, &self.locate(device))
                .await
        {
            self.follow_redirect(id, leader).await;
            return;
        }

        // A follower that was offline when the successor joined can validate its signed history.
        let mut candidates: Vec<_> = self
            .local
            .lock()
            .unwrap()
            .discovered
            .values()
            .filter(|peer| !journal.has(&peer.id))
            .cloned()
            .collect();
        candidates.extend(
            journal
                .devices()
                .filter(|device| device.id != saved.identity.device.id && device.id != leader)
                .map(|device| self.locate(device)),
        );
        let identity = &saved.identity;
        let checks = stream::iter(candidates)
            .map(|peer| async move { self.check_status(id, identity, &peer).await })
            .buffer_unordered(8)
            .any(std::future::ready);
        let _ = timeout(Duration::from_secs(5), checks).await;
        self.follow_redirect(id, leader).await;
    }

    async fn follow_redirect(&self, id: Uuid, previous: &str) {
        let saved = self.read();
        if let Some(state) = saved.groups.get(&id)
            && state.journal.leader() != previous
            && state.journal.leader() != saved.identity.device.id
            && let Some(next) = state.journal.device(state.journal.leader())
        {
            self.check_status(id, &saved.identity, &self.locate(next))
                .await;
        }
    }

    async fn check_status(&self, id: Uuid, identity: &Identity, peer: &Discovery) -> bool {
        timeout(
            Duration::from_secs(2),
            self.fetch_status(id, identity, peer),
        )
        .await
        .is_ok_and(|result| result.unwrap_or(false))
    }

    async fn fetch_status(&self, id: Uuid, identity: &Identity, peer: &Discovery) -> Result<bool> {
        let status_started = Instant::now();
        let mut wire = self.dial(identity, peer).await?;
        let ticket = self
            .local
            .lock()
            .unwrap()
            .groups
            .get(&id)
            .and_then(|runtime| runtime.outgoing.as_ref())
            .filter(|pending| pending.device == peer.id)
            .map(|pending| pending.ticket);
        let include_latest = self.active_id() == Some(id);
        let reply = self
            .call(
                &mut wire,
                rpc::Request::Status {
                    group: id,
                    ticket,
                    include_latest: Some(include_latest),
                },
            )
            .await?;
        let _operation = self.operation(id).await?;
        let saved = self.read();
        let state = saved.groups.get(&id).context("找不到本地小组")?;
        let known = &state.journal;
        let (journal, item, outcome, pending_ticket, mode, display_name, supports_folders) =
            match reply {
                rpc::Reply::Removed { journal } => {
                    journal.verify(Some(known))?;
                    ensure!(
                        !journal.has(&identity.device.id)
                            && journal.removal_proof(&identity.device.id).is_some(),
                        "无效的移出记录"
                    );
                    self.finish_departure(id, !state.leaving, state.name())?;
                    return Ok(true);
                }
                rpc::Reply::Status {
                    journal,
                    item,
                    outcome,
                    pending_ticket,
                    mode,
                    display_name,
                    supports_folders,
                } => (
                    journal,
                    item,
                    outcome,
                    pending_ticket,
                    mode,
                    display_name,
                    supports_folders,
                ),
                _ => return Ok(false),
            };
        if journal.revision() < known.revision() {
            return Ok(false);
        }
        journal.verify(Some(known))?;
        ensure!(
            journal.has(&peer.id) && journal.has(&identity.device.id),
            "响应设备不在小组中"
        );
        if journal.leader() == identity.device.id {
            // Activation requires the staged clipboard and the authenticated handoff RPC.
            return Ok(false);
        }
        let from_leader = journal.leader() == peer.id;
        if from_leader {
            validate_display_name(display_name.as_deref())?;
        }
        if let Some(publication) = &item {
            publication.item.validate()?;
        }
        let changed = journal.revision() > known.revision();
        if from_leader
            && !changed
            && self
                .local
                .lock()
                .unwrap()
                .groups
                .get(&id)
                .and_then(|runtime| runtime.remote.as_ref())
                .is_some_and(|remote| {
                    remote.leader == peer.id && remote.status_started > status_started
                })
        {
            return Ok(true);
        }
        let settings_changed =
            from_leader && (state.mode != mode || state.display_name != display_name);
        let discard_stage = state.staged.as_ref().is_some_and(|stage| {
            (from_leader && pending_ticket != Some(stage.ticket))
                || journal.last_handoff() != stage.base.last_handoff()
        });
        if changed || discard_stage || settings_changed {
            self.edit(|saved| {
                let group = Self::group_mut(saved, id)?;
                if discard_stage {
                    group.staged = None;
                }
                if settings_changed {
                    group.mode = mode;
                    group.display_name = display_name;
                }
                if changed {
                    if group.delivery.is_some() {
                        group.finish_hosting(&identity.device.id);
                    }
                    group.journal = journal.clone();
                }
                Ok(())
            })?;
        }
        if let (Some(ticket), Some(outcome)) = (ticket, outcome) {
            let message = match outcome {
                rpc::Outcome::Declined => "当前主设备拒绝了交接请求",
                rpc::Outcome::Expired => "接管请求已过期",
            };
            self.clear_outgoing(id, ticket, Some(message.into()));
        }
        if from_leader {
            let mut local = self.local.lock().unwrap();
            let runtime = local.groups.entry(id).or_default();
            let item = if include_latest && saved.active == Some(id) {
                item
            } else {
                runtime
                    .remote
                    .as_ref()
                    .filter(|previous| previous.leader == peer.id)
                    .and_then(|previous| previous.item.clone())
            };
            runtime.remote = Some(Remote {
                leader: peer.id.clone(),
                seen: Instant::now(),
                status_started,
                item,
                supports_folders,
            });
        }
        Ok(from_leader || changed)
    }

    async fn send_departure(&self, id: Uuid) -> Result<()> {
        let _operation = self.operation(id).await?;
        let saved = self.read();
        let state = saved
            .groups
            .get(&id)
            .filter(|state| state.leaving)
            .context("当前没有退出请求")?;
        let journal = &state.journal;
        let leader = journal
            .device(journal.leader())
            .context("找不到当前主设备")?;
        let revision = journal
            .admission_revision(&saved.identity.device.id)
            .context("本机已离开小组")?;
        let mut wire = self.connect(&saved.identity, leader).await?;
        self.call(
            &mut wire,
            rpc::Request::Leave {
                group: id,
                admission_revision: revision,
            },
        )
        .await?
        .expect_ok()?;
        self.finish_departure(id, false, state.name())
    }

    fn finish_departure(&self, id: Uuid, removed_by_main: bool, name: &str) -> Result<()> {
        self.edit(|saved| {
            saved.groups.remove(&id);
            if saved.active == Some(id) {
                saved.active = None;
            }
            Ok(())
        })?;
        let mut local = self.local.lock().unwrap();
        local.groups.remove(&id);
        if removed_by_main {
            local.notice = Some(Notice::new(format!("本机已被移出「{name}」")));
        }
        Ok(())
    }
}
