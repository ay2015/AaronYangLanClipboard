mod clipboard;
mod discovery;
mod handoff;
mod history;
mod membership;
mod rpc;
mod sync;
#[cfg(test)]
mod tests;

use crate::{
    group::{Change, Device, Identity, Journal, validate_name},
    now,
    payload::{Item, ItemKind, Store},
    wire::Wire,
    write_config,
};
use anyhow::{Context, Result, bail, ensure};
pub use history::{HistoryDeletion, HistoryEntry};
use mdns_sd::ServiceDaemon;
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, HashMap, HashSet},
    net::{IpAddr, Ipv4Addr, SocketAddr},
    path::{Path, PathBuf},
    sync::{Arc, Mutex, atomic::AtomicU64},
    time::{Duration, Instant},
};
use tokio::{
    net::TcpListener,
    sync::{Mutex as AsyncMutex, Semaphore},
    time::timeout,
};
use uuid::Uuid;

const REQUEST_LIFETIME: u64 = 3 * 60 * 1000;
const ONLINE_WINDOW: Duration = Duration::from_secs(9);
const RPC_LIFETIME: Duration = Duration::from_secs(180);
const FILE_TRANSFER_LIFETIME: Duration = Duration::from_secs(2 * 60 * 60);

#[derive(Clone, Copy, Debug, Default, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum GroupMode {
    #[default]
    MainDevice,
    Free,
}

impl GroupMode {
    pub fn authority_label(self) -> &'static str {
        match self {
            Self::MainDevice => "主设备",
            Self::Free => "管理员",
        }
    }
}

#[derive(Clone, Serialize, Deserialize, PartialEq, Eq)]
struct Publication {
    #[serde(flatten)]
    item: Item,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    publisher: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    publisher_name: Option<String>,
}

impl Publication {
    fn from_device(item: Item, device: &Device) -> Self {
        Self {
            item,
            publisher: Some(device.id.clone()),
            publisher_name: Some(device.name.clone()),
        }
    }

    fn for_transfer(&self, host: &Device) -> Self {
        let (publisher, name) = self.publisher_on_host(host);
        Self {
            item: self.item.clone(),
            publisher: Some(publisher.to_owned()),
            publisher_name: name.map(str::to_owned),
        }
    }

    fn publisher_on_host<'a>(&'a self, host: &'a Device) -> (&'a str, Option<&'a str>) {
        let publisher = self.publisher.as_deref().unwrap_or(&host.id);
        let name = if publisher == host.id {
            Some(host.name.as_str())
        } else {
            self.publisher_display_name()
        };
        (publisher, name)
    }

    fn publisher_display_name(&self) -> Option<&str> {
        self.publisher_name
            .as_deref()
            .filter(|name| validate_name(name).is_ok())
    }
}

#[derive(Clone, Default, Deserialize, Serialize, PartialEq, Eq)]
pub struct Admission {
    pub open: bool,
    pub code: String,
}

impl Admission {
    fn new(open: bool, code: String) -> Result<Self> {
        let code = code.trim().to_owned();
        ensure!(
            code.chars().count() <= 32 && !code.chars().any(char::is_control),
            "加入口令最多 32 个字符"
        );
        Ok(Self { open, code })
    }
}

#[derive(Clone, Serialize, Deserialize)]
struct Saved {
    identity: Identity,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    custom_device_name: Option<String>,
    groups: BTreeMap<Uuid, GroupState>,
    active: Option<Uuid>,
    auto_handoff: bool,
    #[serde(default, skip_serializing_if = "history::is_empty")]
    history: Arc<Vec<HistoryEntry>>,
}

#[derive(Clone, Serialize, Deserialize)]
struct GroupState {
    journal: Journal,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    display_name: Option<String>,
    latest: Option<Publication>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    local_copy: Option<Publication>,
    admission: Admission,
    #[serde(default)]
    mode: GroupMode,
    #[serde(skip)]
    publication_order: u64,
    staged: Option<Staged>,
    delivery: Option<Pending>,
    #[serde(default)]
    leaving: bool,
}

impl GroupState {
    fn new(journal: Journal, admission: Admission, mode: GroupMode) -> Self {
        Self {
            journal,
            display_name: None,
            admission,
            mode,
            publication_order: 0,
            latest: None,
            local_copy: None,
            staged: None,
            delivery: None,
            leaving: false,
        }
    }

    fn name(&self) -> &str {
        self.display_name.as_deref().unwrap_or(&self.journal.name)
    }

    fn finish_hosting(&mut self, local_id: &str) {
        if let Some(mut publication) = self.latest.take() {
            publication
                .publisher
                .get_or_insert_with(|| local_id.to_owned());
            self.local_copy = Some(publication);
        }
        self.delivery = None;
        self.admission = Admission::default();
    }
}

fn validate_display_name(name: Option<&str>) -> Result<()> {
    if let Some(name) = name {
        validate_name(name)?;
        ensure!(name.trim() == name, "小组名称格式无效");
    }
    Ok(())
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct LegacySaved {
    identity: Identity,
    group: Option<Journal>,
    latest: Option<Publication>,
    auto_handoff: bool,
    staged: Option<Staged>,
    delivery: Option<Pending>,
}

#[derive(Deserialize)]
#[serde(untagged)]
enum StoredConfig {
    Multi(Saved),
    Legacy(LegacySaved),
}

impl From<StoredConfig> for Saved {
    fn from(config: StoredConfig) -> Self {
        match config {
            StoredConfig::Multi(saved) => saved,
            StoredConfig::Legacy(legacy) => {
                let active = legacy.group.as_ref().map(|journal| journal.id);
                let groups = legacy
                    .group
                    .into_iter()
                    .map(|journal| {
                        (
                            journal.id,
                            GroupState {
                                journal,
                                display_name: None,
                                latest: legacy.latest.clone(),
                                local_copy: None,
                                admission: Admission::default(),
                                mode: GroupMode::MainDevice,
                                publication_order: 0,
                                staged: legacy.staged.clone(),
                                delivery: legacy.delivery.clone(),
                                leaving: false,
                            },
                        )
                    })
                    .collect();
                Self {
                    identity: legacy.identity,
                    custom_device_name: None,
                    groups,
                    active,
                    auto_handoff: legacy.auto_handoff,
                    history: Arc::default(),
                }
            }
        }
    }
}

#[derive(Clone, Serialize, Deserialize)]
struct Staged {
    base: Journal,
    ticket: Uuid,
    item: Option<Publication>,
    #[serde(default)]
    admission: Admission,
    #[serde(default)]
    mode: GroupMode,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    display_name: Option<String>,
}

#[derive(Clone, Serialize, Deserialize)]
struct Pending {
    device: String,
    ticket: Uuid,
    expires_at: u64,
    #[serde(default)]
    supports_free_mode: bool,
    #[serde(default)]
    supports_group_rename: bool,
    #[serde(default)]
    supports_folders: bool,
}

#[derive(Clone)]
struct Remote {
    leader: String,
    seen: Instant,
    status_started: Instant,
    item: Option<Publication>,
    supports_folders: bool,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct Discovery {
    pub id: String,
    pub name: String,
    pub addresses: Vec<SocketAddr>,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct NearbyGroup {
    pub id: Uuid,
    pub name: String,
    pub device: Discovery,
    pub code_required: bool,
    pub mode: GroupMode,
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct HandoffRequest {
    pub group_id: Uuid,
    pub group_name: String,
    pub device_name: String,
    pub ticket: Uuid,
    pub problem: Option<String>,
    pub mode: GroupMode,
}

#[derive(Default)]
struct GroupLocal {
    operation: Arc<AsyncMutex<()>>,
    remote: Option<Remote>,
    pending: Option<Pending>,
    outgoing: Option<Pending>,
    resolution: HashMap<String, (Uuid, rpc::Outcome)>,
    problem: Option<String>,
}

struct GroupAdvertisement {
    fullname: String,
    device_name: String,
    code_required: bool,
    mode: GroupMode,
    display_name: Option<String>,
}

#[derive(Default)]
struct Local {
    discovered: HashMap<String, Discovery>,
    nearby_groups: HashMap<String, NearbyGroup>,
    broadcast_groups: Vec<NearbyGroup>,
    advertised_device_name: Option<String>,
    advertisements: BTreeMap<Uuid, GroupAdvertisement>,
    contacts: HashMap<String, SocketAddr>,
    groups: HashMap<Uuid, GroupLocal>,
    notice: Option<Notice>,
    discovery_active: bool,
    discovery_round: u64,
    failed_joins: HashMap<(Uuid, IpAddr), (Instant, u8)>,
}

impl Local {
    fn nearby_candidates(&self) -> impl Iterator<Item = &NearbyGroup> {
        self.broadcast_groups
            .iter()
            .chain(self.nearby_groups.values())
    }
}

#[derive(Clone, Serialize)]
pub struct Notice {
    pub id: Uuid,
    pub message: String,
}

impl Notice {
    fn new(message: String) -> Self {
        Self {
            id: Uuid::new_v4(),
            message,
        }
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct GroupSummary {
    pub id: Uuid,
    pub name: String,
    pub is_main: bool,
    pub mode: GroupMode,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct GroupView {
    pub id: Uuid,
    pub name: String,
    pub leader_id: String,
    pub mode: GroupMode,
    pub devices: Vec<DeviceView>,
    pub blocked: Vec<DeviceView>,
    pub admission: Option<Admission>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DeviceView {
    pub id: String,
    pub name: String,
    pub platform: String,
    pub online: bool,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Snapshot {
    pub device: DeviceView,
    pub system_device_name: String,
    pub custom_device_name: Option<String>,
    pub group: Option<GroupView>,
    pub groups: Vec<GroupSummary>,
    pub nearby_groups: Vec<NearbyGroup>,
    pub auto_handoff: bool,
    pub latest: Option<Item>,
    pub latest_publisher: Option<String>,
    pub latest_is_local: bool,
    pub can_publish: bool,
    pub incoming: Vec<HandoffRequest>,
    pub outgoing: Option<String>,
    pub main_online: bool,
    pub handing_off: bool,
    pub discovery_active: bool,
    pub notice: Option<Notice>,
}

pub struct Station {
    config: PathBuf,
    system_device_name: String,
    saved: Mutex<Saved>,
    local: Mutex<Local>,
    sync: AsyncMutex<()>,
    receipts: AsyncMutex<()>,
    store: Store,
    publish_sequence: AtomicU64,
    port: u16,
    mdns: Option<ServiceDaemon>,
    discovery_port: Option<u16>,
    broadcast_scan: AsyncMutex<()>,
}

impl Station {
    pub async fn start(
        path: &Path,
        system_device_name: String,
        port: u16,
        discover: bool,
    ) -> Result<Arc<Self>> {
        validate_name(&system_device_name)?;
        tokio::fs::create_dir_all(path).await?;
        let config = path.join("station.json");
        let (mut saved, migrated) = match tokio::fs::read(&config).await {
            Ok(bytes) => {
                let parsed: StoredConfig =
                    serde_json::from_slice(&bytes).context("读取剪贴板配置失败")?;
                let migrated = matches!(parsed, StoredConfig::Legacy(_));
                (Saved::from(parsed), migrated)
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => (
                Saved {
                    identity: Identity::new(system_device_name.clone())?,
                    custom_device_name: None,
                    groups: BTreeMap::new(),
                    active: None,
                    auto_handoff: false,
                    history: Arc::default(),
                },
                true,
            ),
            Err(error) => return Err(error.into()),
        };
        let name = saved
            .custom_device_name
            .as_deref()
            .unwrap_or(&system_device_name);
        // Display names leave identity keys and signed group history intact.
        if migrated || saved.identity.device.name != name {
            saved.identity.device.name = name.to_owned();
            write_config(&config, &saved)?;
        }
        let listener = match TcpListener::bind((Ipv4Addr::UNSPECIFIED, port)).await {
            Ok(listener) => listener,
            Err(error) if error.kind() == std::io::ErrorKind::AddrInUse => {
                TcpListener::bind((Ipv4Addr::UNSPECIFIED, 0)).await?
            }
            Err(error) => return Err(error.into()),
        };
        let station = Arc::new(Self {
            config,
            system_device_name,
            saved: Mutex::new(saved),
            local: Mutex::new(Local::default()),
            sync: AsyncMutex::new(()),
            receipts: AsyncMutex::new(()),
            store: Store::open(path.join("items")).await?,
            publish_sequence: AtomicU64::new(1),
            port: listener.local_addr()?.port(),
            mdns: if discover {
                ServiceDaemon::new().ok()
            } else {
                None
            },
            discovery_port: (discover && port != 0).then_some(port),
            broadcast_scan: AsyncMutex::new(()),
        });
        station.start_discovery();
        station.listen(listener);
        station.watch();
        Ok(station)
    }

    pub fn port(&self) -> u16 {
        self.port
    }

    pub fn addresses(&self) -> Vec<SocketAddr> {
        self.local_device(&self.saved.lock().unwrap().identity)
            .addresses
    }

    pub fn store(&self) -> &Store {
        &self.store
    }

    pub fn active_id(&self) -> Option<Uuid> {
        self.saved.lock().unwrap().active
    }

    pub fn set_device_name(&self, name: Option<String>) -> Result<()> {
        let name = name.map(|name| name.trim().to_owned());
        if let Some(name) = &name {
            validate_name(name)?;
        }
        self.edit(|saved| {
            saved.identity.device.name = name
                .as_deref()
                .unwrap_or(&self.system_device_name)
                .to_owned();
            saved.custom_device_name = name;
            Ok(())
        })
    }

    pub fn snapshot(&self) -> Snapshot {
        let saved = self.saved.lock().unwrap();
        let local = self.local.lock().unwrap();
        let identity = &saved.identity.device;
        let state = saved.active.and_then(|id| saved.groups.get(&id));
        let runtime = saved.active.and_then(|id| local.groups.get(&id));
        let leader = state.map(|group| group.journal.leader());
        let remote = runtime
            .and_then(|runtime| runtime.remote.as_ref())
            .filter(|remote| Some(remote.leader.as_str()) == leader);
        let main_online = leader == Some(identity.id.as_str())
            || remote.is_some_and(|remote| remote.seen.elapsed() < ONLINE_WINDOW);
        let local_copy = state.and_then(|state| state.local_copy.as_ref());
        let latest_is_local = !main_online && local_copy.is_some();
        let publication = if leader == Some(identity.id.as_str()) {
            state.and_then(|state| state.latest.as_ref())
        } else if latest_is_local {
            local_copy
        } else {
            remote.and_then(|remote| remote.item.as_ref())
        };
        let latest_publisher = publication.and_then(|publication| {
            let publisher = publication.publisher.as_deref().or(leader)?;
            Some(if publisher == identity.id {
                "本机".into()
            } else if let Some(name) = publication.publisher_display_name() {
                name.to_owned()
            } else {
                state?.journal.device(publisher).map_or_else(
                    || "组内设备".into(),
                    |device| Self::view_device(device, identity, &local, false).name,
                )
            })
        });
        let mut groups: Vec<_> = saved
            .groups
            .values()
            .filter(|group| !group.leaving)
            .map(|state| GroupSummary {
                id: state.journal.id,
                name: state.name().to_owned(),
                is_main: state.journal.leader() == identity.id,
                mode: state.mode,
            })
            .collect();
        groups.sort_by(|a, b| a.name.cmp(&b.name).then(a.id.cmp(&b.id)));
        let mut seen_groups = HashSet::new();
        let mut nearby_groups: Vec<_> = local
            .nearby_candidates()
            .filter(|group| {
                group.device.id != identity.id
                    && !saved.groups.contains_key(&group.id)
                    && seen_groups.insert((group.id, group.device.id.as_str()))
            })
            .cloned()
            .collect();
        nearby_groups.sort_by(|a, b| a.name.cmp(&b.name).then(a.device.name.cmp(&b.device.name)));
        let group = state.map(|group| {
            let journal = &group.journal;
            let is_main = journal.leader() == identity.id;
            GroupView {
                id: journal.id,
                name: group.name().to_owned(),
                leader_id: journal.leader().to_owned(),
                mode: group.mode,
                devices: journal
                    .devices()
                    .map(|device| {
                        let online = if device.id == journal.leader() {
                            main_online
                        } else {
                            device.id == identity.id || local.discovered.contains_key(&device.id)
                        };
                        Self::view_device(device, identity, &local, online)
                    })
                    .collect(),
                blocked: if is_main {
                    journal
                        .blocked()
                        .map(|device| Self::view_device(device, identity, &local, false))
                        .collect()
                } else {
                    Vec::new()
                },
                admission: is_main.then(|| group.admission.clone()),
            }
        });
        let incoming = saved
            .groups
            .values()
            .filter(|state| !state.leaving && state.journal.leader() == identity.id)
            .filter_map(|state| {
                let runtime = local.groups.get(&state.journal.id)?;
                let pending = runtime
                    .pending
                    .as_ref()
                    .filter(|pending| pending.expires_at > now())?;
                let device = state.journal.device(&pending.device)?;
                Some(HandoffRequest {
                    group_id: state.journal.id,
                    group_name: state.name().to_owned(),
                    device_name: Self::view_device(device, identity, &local, true).name,
                    ticket: pending.ticket,
                    problem: runtime.problem.clone(),
                    mode: state.mode,
                })
            })
            .collect();
        Snapshot {
            device: Self::view_device(identity, identity, &local, true),
            system_device_name: self.system_device_name.clone(),
            custom_device_name: saved.custom_device_name.clone(),
            group,
            groups,
            nearby_groups,
            auto_handoff: saved.auto_handoff,
            latest: publication.map(|shared| shared.item.clone()),
            latest_publisher,
            latest_is_local,
            can_publish: state.is_some_and(|state| state.accepts_publication(&identity.id)),
            incoming,
            outgoing: runtime
                .and_then(|runtime| runtime.outgoing.as_ref())
                .filter(|pending| pending.expires_at > now())
                .and_then(|pending| state?.journal.device(&pending.device))
                .map(|device| Self::view_device(device, identity, &local, true).name),
            main_online,
            handing_off: state.is_some_and(|state| state.delivery.is_some()),
            discovery_active: local.discovery_active || self.discovery_port.is_some(),
            notice: local.notice.clone(),
        }
    }

    pub fn dismiss_notice(&self, id: Uuid) {
        let mut local = self.local.lock().unwrap();
        if local.notice.as_ref().is_some_and(|notice| notice.id == id) {
            local.notice = None;
        }
    }

    fn view_device(device: &Device, identity: &Device, local: &Local, online: bool) -> DeviceView {
        let name = if device.id == identity.id {
            &identity.name
        } else {
            local
                .discovered
                .get(&device.id)
                .map_or(&device.name, |peer| &peer.name)
        };
        DeviceView {
            id: device.id.clone(),
            name: name.clone(),
            platform: device.platform.clone(),
            online,
        }
    }

    async fn operation(&self, id: Uuid) -> Result<tokio::sync::OwnedMutexGuard<()>> {
        let lock = {
            let saved = self.saved.lock().unwrap();
            ensure!(saved.groups.contains_key(&id), "本机尚未加入这个剪贴组");
            self.local
                .lock()
                .unwrap()
                .groups
                .entry(id)
                .or_default()
                .operation
                .clone()
        };
        Ok(lock.lock_owned().await)
    }

    fn group_mut(saved: &mut Saved, id: Uuid) -> Result<&mut GroupState> {
        saved.groups.get_mut(&id).context("本机尚未加入这个剪贴组")
    }

    fn joined_group(saved: &Saved, id: Uuid) -> Result<&GroupState> {
        saved
            .groups
            .get(&id)
            .filter(|state| !state.leaving)
            .context("本机尚未加入这个剪贴组")
    }

    fn leader_group(saved: &Saved, id: Uuid) -> Result<&GroupState> {
        let group = Self::joined_group(saved, id)?;
        ensure!(
            group.journal.leader() == saved.identity.device.id,
            "此操作由当前主设备执行"
        );
        Ok(group)
    }

    fn read(&self) -> Saved {
        self.saved.lock().unwrap().clone()
    }

    fn edit<T>(&self, action: impl FnOnce(&mut Saved) -> Result<T>) -> Result<T> {
        let result = {
            let mut current = self.saved.lock().unwrap();
            let mut changed = current.clone();
            let result = action(&mut changed)?;
            write_config(&self.config, &changed).context("无法保存剪贴组状态")?;
            *current = changed;
            result
        };
        self.update_advertisements();
        Ok(result)
    }

    fn listen(self: &Arc<Self>, listener: TcpListener) {
        let station = self.clone();
        tokio::spawn(async move {
            let permits = Arc::new(Semaphore::new(32));
            while let Ok((stream, address)) = listener.accept().await {
                let Ok(permit) = permits.clone().try_acquire_owned() else {
                    continue;
                };
                let station = station.clone();
                tokio::spawn(async move {
                    let _permit = permit;
                    let identity = station.saved.lock().unwrap().identity.clone();
                    if let Ok(mut wire) = Wire::accept(stream, &identity).await {
                        let _ = station.serve(&mut wire, address).await;
                    }
                });
            }
        });
    }

    fn watch(self: &Arc<Self>) {
        let station = self.clone();
        tokio::spawn(async move {
            let mut tick = tokio::time::interval(Duration::from_secs(3));
            tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
            loop {
                tick.tick().await;
                station.refresh().await;
            }
        });
        let station = self.clone();
        tokio::spawn(async move {
            let mut tick = tokio::time::interval(Duration::from_secs(60 * 60));
            loop {
                tick.tick().await;
                let protected = station.saved.lock().unwrap().protected_items();
                let _ = station.store.prune(&protected).await;
            }
        });
    }
}
