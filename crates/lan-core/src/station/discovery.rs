mod broadcast;

use super::{
    Device, Discovery, GroupAdvertisement, GroupMode, GroupState, HashMap, Identity, IpAddr,
    Ipv4Addr, NearbyGroup, Result, SocketAddr, Station, Uuid, Wire, bail, timeout, validate_name,
};
pub(super) use broadcast::is_lan_address;
use futures_util::{StreamExt, stream};
use mdns_sd::{ResolvedService, ServiceEvent, ServiceInfo};
use std::{sync::Arc, time::Duration};

const DEVICES: &str = "_ayclip._tcp.local.";
const GROUPS: &str = "_ayclipgrp._tcp.local.";

impl GroupState {
    fn advertises(&self, local_device: &str) -> bool {
        !self.leaving && self.journal.leader() == local_device && self.admission.open
    }
}

impl Station {
    pub(super) fn start_discovery(self: &Arc<Self>) {
        if let Some(port) = self.discovery_port {
            self.start_broadcast_discovery(port);
        }
        let Some(mdns) = &self.mdns else {
            return;
        };
        self.update_advertisements();

        if let Ok(events) = mdns.browse(DEVICES) {
            let station = self.clone();
            tokio::spawn(async move {
                let local_id = station.saved.lock().unwrap().identity.device.id.clone();
                let mut names = HashMap::new();
                while let Ok(event) = events.recv_async().await {
                    match event {
                        ServiceEvent::ServiceResolved(info) => {
                            if let Some(device) = discovered(&info, "name")
                                && device.id != local_id
                            {
                                names.insert(info.get_fullname().to_owned(), device.id.clone());
                                station
                                    .local
                                    .lock()
                                    .unwrap()
                                    .discovered
                                    .insert(device.id.clone(), device);
                            }
                        }
                        ServiceEvent::ServiceRemoved(_, fullname) => {
                            if let Some(id) = names.remove(&fullname) {
                                station.local.lock().unwrap().discovered.remove(&id);
                            }
                        }
                        _ => {}
                    }
                }
            });
        }
        self.browse_nearby_groups();
    }

    pub async fn rescan_nearby(self: &Arc<Self>) {
        self.browse_nearby_groups();
        self.scan_broadcast().await;
    }

    fn browse_nearby_groups(self: &Arc<Self>) {
        let Some(mdns) = &self.mdns else {
            return;
        };
        let (events, round) = {
            let mut local = self.local.lock().unwrap();
            if local.discovery_active && mdns.stop_browse(GROUPS).is_err() {
                return;
            }
            local.discovery_round += 1;
            local.nearby_groups.clear();
            let events = mdns.browse(GROUPS);
            local.discovery_active = events.is_ok();
            (events, local.discovery_round)
        };
        let Ok(events) = events else { return };
        let station = self.clone();
        tokio::spawn(async move {
            let local_id = station.saved.lock().unwrap().identity.device.id.clone();
            while let Ok(event) = events.recv_async().await {
                let mut local = station.local.lock().unwrap();
                if local.discovery_round != round {
                    return;
                }
                match event {
                    ServiceEvent::ServiceResolved(info) => {
                        if let Some(group) = nearby_group(&info)
                            && group.device.id != local_id
                        {
                            local
                                .nearby_groups
                                .insert(info.get_fullname().to_owned(), group);
                        }
                    }
                    ServiceEvent::ServiceRemoved(_, fullname) => {
                        local.nearby_groups.remove(&fullname);
                    }
                    _ => {}
                }
            }
            let mut local = station.local.lock().unwrap();
            if local.discovery_round == round {
                local.discovery_active = false;
                local.nearby_groups.clear();
            }
        });
    }

    pub(super) fn update_advertisements(&self) {
        let Some(mdns) = &self.mdns else {
            return;
        };
        let saved = self.saved.lock().unwrap();
        let identity = &saved.identity.device;
        let Ok(node) = node_name(&identity.id) else {
            return;
        };
        let host = format!("ayclip-{node}.local.");
        let mut local = self.local.lock().unwrap();
        if local.advertised_device_name.as_ref() != Some(&identity.name)
            && let Ok(info) = ServiceInfo::new(
                DEVICES,
                &node,
                &host,
                "",
                self.port,
                HashMap::from([
                    ("id".into(), identity.id.clone()),
                    ("name".into(), identity.name.clone()),
                ]),
            )
            && mdns.register(info.enable_addr_auto()).is_ok()
        {
            local.advertised_device_name = Some(identity.name.clone());
        }
        let is_open = |id: &Uuid| {
            saved
                .groups
                .get(id)
                .is_some_and(|state| state.advertises(&identity.id))
        };
        local
            .advertisements
            .retain(|id, entry| is_open(id) || mdns.unregister(&entry.fullname).is_err());
        for (&id, state) in saved.groups.iter().filter(|(id, _)| is_open(id)) {
            let requires_code = !state.admission.code.is_empty();
            if local.advertisements.get(&id).is_some_and(|entry| {
                entry.code_required == requires_code
                    && entry.device_name == identity.name
                    && entry.mode == state.mode
                    && entry.display_name == state.display_name
            }) {
                continue;
            }
            let instance = format!("{}-{node}", id.simple());
            let mut properties = HashMap::from([
                ("id".into(), identity.id.clone()),
                ("device".into(), identity.name.clone()),
                ("group".into(), id.to_string()),
                ("name".into(), state.journal.name.clone()),
                ("code".into(), if requires_code { "1" } else { "0" }.into()),
                (
                    "mode".into(),
                    if state.mode == GroupMode::Free {
                        "free"
                    } else {
                        "main"
                    }
                    .into(),
                ),
            ]);
            if let Some(name) = &state.display_name {
                properties.insert("display".into(), name.clone());
            }
            let Ok(info) = ServiceInfo::new(GROUPS, &instance, &host, "", self.port, properties)
            else {
                continue;
            };
            let fullname = info.get_fullname().to_owned();
            if mdns.register(info.enable_addr_auto()).is_ok() {
                local.advertisements.insert(
                    id,
                    GroupAdvertisement {
                        fullname,
                        device_name: identity.name.clone(),
                        code_required: requires_code,
                        mode: state.mode,
                        display_name: state.display_name.clone(),
                    },
                );
            }
        }
    }

    pub fn stop_discovery(&self) {
        if let Some(mdns) = &self.mdns {
            if let Ok(stopped) = mdns.shutdown() {
                let _ = stopped.recv_timeout(Duration::from_millis(350));
            }
        }
    }

    pub(super) fn local_device(&self, identity: &Identity) -> Device {
        let mut device = identity.device.clone();
        device.addresses = if_addrs::get_if_addrs()
            .unwrap_or_default()
            .into_iter()
            .filter_map(|interface| match interface.ip() {
                IpAddr::V4(ip) if !ip.is_loopback() && !ip.is_unspecified() => {
                    Some(SocketAddr::new(ip.into(), self.port))
                }
                _ => None,
            })
            .take(11)
            .collect();
        device
            .addresses
            .push(SocketAddr::new(Ipv4Addr::LOCALHOST.into(), self.port));
        device
    }

    pub(super) async fn connect(&self, identity: &Identity, device: &Device) -> Result<Wire> {
        self.dial(identity, &self.locate(device)).await
    }

    pub(super) async fn dial(&self, identity: &Identity, endpoint: &Discovery) -> Result<Wire> {
        let attempts = stream::iter(endpoint.addresses.iter().copied())
            .map(|address| async move {
                (
                    address,
                    timeout(
                        Duration::from_secs(2),
                        Wire::connect(address, identity, Some(&endpoint.id)),
                    )
                    .await,
                )
            })
            .buffer_unordered(4);
        tokio::pin!(attempts);
        while let Some((address, result)) = attempts.next().await {
            if let Ok(Ok(wire)) = result {
                self.local
                    .lock()
                    .unwrap()
                    .contacts
                    .insert(endpoint.id.clone(), address);
                return Ok(wire);
            }
        }
        bail!(
            "无法连接「{}」。请检查设备在线状态、网络和防火墙。",
            endpoint.name
        )
    }

    pub(super) fn locate(&self, device: &Device) -> Discovery {
        let local = self.local.lock().unwrap();
        let found = local.discovered.get(&device.id);
        let mut addresses = Vec::new();
        for &address in found
            .into_iter()
            .flat_map(|peer| &peer.addresses)
            .chain(local.contacts.get(&device.id))
            .chain(&device.addresses)
        {
            if !addresses.contains(&address) {
                addresses.push(address);
            }
        }
        Discovery {
            id: device.id.clone(),
            name: found.map_or(&device.name, |peer| &peer.name).clone(),
            addresses,
        }
    }
}

fn node_name(id: &str) -> Result<String> {
    let key = crate::group::decode_key(id)?;
    Ok(key[..10].iter().map(|byte| format!("{byte:02x}")).collect())
}

fn discovered(info: &ResolvedService, name_key: &str) -> Option<Discovery> {
    let key = info.get_property_val_str("id")?;
    let name = info.get_property_val_str(name_key)?;
    crate::group::decode_key(key).ok()?;
    validate_name(name).ok()?;
    let addresses: Vec<_> = info
        .get_addresses_v4()
        .into_iter()
        .take(12)
        .map(|ip| SocketAddr::new(IpAddr::V4(ip), info.get_port()))
        .collect();
    (!addresses.is_empty()).then(|| Discovery {
        id: key.to_owned(),
        name: name.to_owned(),
        addresses,
    })
}

fn nearby_group(info: &ResolvedService) -> Option<NearbyGroup> {
    let device = discovered(info, "device")?;
    let id = info.get_property_val_str("group")?.parse().ok()?;
    let name = info
        .get_property_val_str("display")
        .or_else(|| info.get_property_val_str("name"))?;
    validate_name(name).ok()?;
    Some(NearbyGroup {
        id,
        name: name.to_owned(),
        device,
        code_required: info.get_property_val_str("code") == Some("1"),
        mode: if info.get_property_val_str("mode") == Some("free") {
            GroupMode::Free
        } else {
            GroupMode::MainDevice
        },
    })
}
