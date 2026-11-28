use super::{
    Admission, Device, FILE_TRANSFER_LIFETIME, GroupMode, Journal, NearbyGroup, Publication,
    RPC_LIFETIME, Result, SocketAddr, Staged, Station, Uuid, Wire, clipboard::transfer_lifetime,
    now, timeout,
};
use crate::payload::{Item, ItemKind, MAX_FILE_BYTES};
use anyhow::{Context, bail, ensure};
use serde::{Deserialize, Serialize};
use std::sync::Arc;

const LEGACY_FILE_LIMIT: u64 = 128 * 1024 * 1024;

#[derive(Deserialize, Serialize)]
struct Envelope {
    port: u16,
    max_file_bytes: Option<u64>,
    #[serde(default)]
    supports_folders: bool,
    request: Request,
}

#[derive(Deserialize, Serialize)]
pub(super) enum JoinTarget {
    Id(Uuid),
    Name(String),
}

#[derive(Deserialize, Serialize)]
pub(super) enum Request {
    DiscoverGroups,
    Join {
        target: JoinTarget,
        code: String,
        device: Device,
    },
    Status {
        group: Uuid,
        ticket: Option<Uuid>,
        include_latest: Option<bool>,
    },
    Fetch {
        group: Uuid,
    },
    Publish {
        group: Uuid,
        item: Item,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        publisher_name: Option<String>,
    },
    Ask {
        group: Uuid,
        ticket: Uuid,
        #[serde(default)]
        supports_free_mode: bool,
        #[serde(default)]
        supports_group_rename: bool,
    },
    Cancel {
        group: Uuid,
        ticket: Uuid,
    },
    Prepare {
        journal: Journal,
        ticket: Uuid,
        item: Option<Publication>,
        #[serde(default)]
        admission: Admission,
        #[serde(default)]
        mode: GroupMode,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        display_name: Option<String>,
    },
    Activate {
        journal: Journal,
        ticket: Uuid,
    },
    Leave {
        group: Uuid,
        admission_revision: usize,
    },
}

#[derive(Clone, Copy, Deserialize, Serialize)]
pub(super) enum Outcome {
    Declined,
    Expired,
}

#[derive(Deserialize, Serialize)]
pub(super) enum Reply {
    Ok,
    DiscoveredGroups {
        groups: Vec<NearbyGroup>,
    },
    Joined {
        journal: Journal,
        #[serde(default)]
        mode: GroupMode,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        display_name: Option<String>,
    },
    Status {
        journal: Journal,
        item: Option<Publication>,
        outcome: Option<Outcome>,
        #[serde(default)]
        pending_ticket: Option<Uuid>,
        #[serde(default)]
        mode: GroupMode,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        display_name: Option<String>,
        #[serde(default)]
        supports_folders: bool,
    },
    Removed {
        journal: Journal,
    },
    Clipboard {
        item: Item,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        publisher: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        publisher_name: Option<String>,
    },
    Problem {
        message: String,
    },
}

impl Reply {
    pub(super) fn expect_ok(self) -> Result<()> {
        ensure!(matches!(self, Self::Ok), "小组响应无效");
        Ok(())
    }
}

impl Station {
    pub(super) async fn call(&self, wire: &mut Wire, request: Request) -> Result<Reply> {
        wire.send(&Envelope {
            port: self.port,
            max_file_bytes: Some(MAX_FILE_BYTES),
            supports_folders: true,
            request,
        })
        .await?;
        self.reply(wire).await
    }

    pub(super) async fn reply(&self, wire: &mut Wire) -> Result<Reply> {
        match wire.receive().await? {
            Reply::Problem { message } => bail!(message),
            response => Ok(response),
        }
    }

    pub(super) async fn serve(
        self: &Arc<Self>,
        wire: &mut Wire,
        address: SocketAddr,
    ) -> Result<()> {
        let envelope: Envelope = timeout(RPC_LIFETIME, wire.receive()).await??;
        let Envelope {
            port,
            max_file_bytes,
            supports_folders,
            request,
        } = envelope;
        ensure!(port > 0, "设备端口无效");
        let max_file_bytes = max_file_bytes.unwrap_or(LEGACY_FILE_LIMIT);
        let address = SocketAddr::new(address.ip(), port);
        if self
            .saved
            .lock()
            .unwrap()
            .groups
            .values()
            .any(|group| group.journal.has(&wire.peer))
        {
            self.local
                .lock()
                .unwrap()
                .contacts
                .insert(wire.peer.clone(), address);
        }
        let lifetime = match &request {
            Request::Fetch { .. } => FILE_TRANSFER_LIFETIME,
            Request::Publish { item, .. } => transfer_lifetime(item.kind),
            Request::Prepare {
                item: Some(publication),
                ..
            } => transfer_lifetime(publication.item.kind),
            _ => RPC_LIFETIME,
        };
        match timeout(
            lifetime,
            self.dispatch(wire, address, max_file_bytes, supports_folders, request),
        )
        .await?
        {
            Ok(Some(reply)) => wire.send(&reply).await,
            Ok(None) => Ok(()),
            Err(error) => {
                wire.send(&Reply::Problem {
                    message: error.to_string(),
                })
                .await
            }
        }
    }

    async fn dispatch(
        self: &Arc<Self>,
        wire: &mut Wire,
        address: SocketAddr,
        max_file_bytes: u64,
        supports_folders: bool,
        request: Request,
    ) -> Result<Option<Reply>> {
        let response = match request {
            Request::DiscoverGroups => {
                ensure!(
                    self.discovery_port.is_some() && super::discovery::is_lan_address(address.ip()),
                    "只在本地网络发现剪贴组"
                );
                Reply::DiscoveredGroups {
                    groups: self.open_groups(),
                }
            }
            Request::Join {
                target,
                code,
                device,
            } => {
                self.accept_join(&wire.peer, address, target, code, device)
                    .await?
            }
            Request::Status {
                group,
                ticket,
                include_latest,
            } => self.status(
                &wire.peer,
                group,
                ticket,
                include_latest.unwrap_or(true),
                max_file_bytes,
                supports_folders,
            )?,
            Request::Fetch { group } => {
                let saved = self.read();
                let state = Self::leader_group(&saved, group)?;
                ensure!(state.journal.has(&wire.peer), "该设备已离开此小组");
                let publication = state.latest.as_ref().context("当前小组还没有共享内容")?;
                let item = &publication.item;
                ensure!(
                    item.kind != ItemKind::Folders || supports_folders,
                    "请更新本机工具箱后再接收共享文件夹"
                );
                ensure!(
                    item.fits_file_limit(max_file_bytes),
                    "本机版本无法接收这批文件，请更新工具箱后重试"
                );
                let (publisher, name) = publication.publisher_on_host(&saved.identity.device);
                wire.send(&Reply::Clipboard {
                    item: item.clone(),
                    publisher: Some(publisher.to_owned()),
                    publisher_name: name.map(str::to_owned),
                })
                .await?;
                // The receiver expects file bytes after the header. An error ends the stream.
                let _ = self.store.send(item, wire).await;
                return Ok(None);
            }
            Request::Publish {
                group,
                item,
                publisher_name,
            } => {
                self.accept_publication(wire, group, item, publisher_name)
                    .await?;
                Reply::Ok
            }
            Request::Ask {
                group,
                ticket,
                supports_free_mode,
                supports_group_rename,
            } => {
                let auto = self
                    .accept_request(
                        &wire.peer,
                        group,
                        ticket,
                        supports_free_mode,
                        supports_group_rename,
                        supports_folders,
                    )
                    .await?;
                wire.send(&Reply::Ok).await?;
                if auto {
                    let station = self.clone();
                    tokio::spawn(async move {
                        if let Err(error) = station.resolve_handoff(group, ticket, true).await {
                            let mut local = station.local.lock().unwrap();
                            if let Some(runtime) = local.groups.get_mut(&group)
                                && runtime
                                    .pending
                                    .as_ref()
                                    .is_some_and(|pending| pending.ticket == ticket)
                            {
                                runtime.problem = Some(format!("自动交接未完成。{error}"));
                            }
                        }
                    });
                }
                return Ok(None);
            }
            Request::Cancel { group, ticket } => {
                self.cancel_request(&wire.peer, group, ticket).await?;
                Reply::Ok
            }
            Request::Prepare {
                journal,
                ticket,
                item,
                admission,
                mode,
                display_name,
            } => {
                self.prepare(
                    wire,
                    Staged {
                        base: journal,
                        ticket,
                        item,
                        admission,
                        mode,
                        display_name,
                    },
                )
                .await?;
                Reply::Ok
            }
            Request::Activate { journal, ticket } => {
                self.activate(&wire.peer, journal, ticket).await?;
                Reply::Ok
            }
            Request::Leave {
                group,
                admission_revision,
            } => {
                self.accept_leave(group, &wire.peer, admission_revision)
                    .await?;
                Reply::Ok
            }
        };
        Ok(Some(response))
    }

    fn status(
        &self,
        peer: &str,
        id: Uuid,
        ticket: Option<Uuid>,
        include_latest: bool,
        max_file_bytes: u64,
        supports_folders: bool,
    ) -> Result<Reply> {
        let saved = self.saved.lock().unwrap();
        let state = Self::joined_group(&saved, id)?;
        let journal = &state.journal;
        if !journal.has(peer) {
            let journal = journal
                .removal_proof(peer)
                .context("该设备尚未加入此小组")?;
            return Ok(Reply::Removed { journal });
        }
        let local = self.local.lock().unwrap();
        let outcome = ticket.and_then(|ticket| {
            let runtime = local.groups.get(&id)?;
            if let Some((recorded, outcome)) = runtime.resolution.get(peer)
                && ticket == *recorded
            {
                return Some(*outcome);
            }
            runtime
                .pending
                .as_ref()
                .filter(|pending| {
                    pending.ticket == ticket
                        && pending.device == peer
                        && pending.expires_at <= now()
                })
                .map(|_| Outcome::Expired)
        });
        Ok(Reply::Status {
            journal: journal.clone(),
            item: if include_latest && journal.leader() == saved.identity.device.id {
                state
                    .latest
                    .as_ref()
                    .filter(|publication| {
                        (supports_folders || publication.item.kind != ItemKind::Folders)
                            && publication.item.fits_file_limit(max_file_bytes)
                    })
                    .map(|publication| publication.for_transfer(&saved.identity.device))
            } else {
                None
            },
            outcome,
            pending_ticket: local
                .groups
                .get(&id)
                .and_then(|runtime| runtime.pending.as_ref())
                .filter(|pending| pending.device == peer)
                .map(|pending| pending.ticket),
            mode: state.mode,
            display_name: state.display_name.clone(),
            supports_folders: true,
        })
    }
}
