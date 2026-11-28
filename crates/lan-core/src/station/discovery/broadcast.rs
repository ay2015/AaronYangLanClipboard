use crate::station::{Discovery, Identity, NearbyGroup, Result, Station, Wire, rpc, validate_name};
use futures_util::{StreamExt, stream};
use if_addrs::{IfAddr, Ifv4Addr};
use std::{
    collections::HashSet,
    net::{IpAddr, Ipv4Addr, SocketAddr},
    sync::Arc,
    time::Duration,
};
use tokio::{net::UdpSocket, time::timeout};
use uuid::Uuid;

const QUERY: &[u8; 8] = b"AYCLIPD?";
const REPLY: &[u8; 8] = b"AYCLIPD!";
const NONCE_END: usize = QUERY.len() + 16;
const PACKET_LEN: usize = NONCE_END + 2;
const UDP_BUFFER_LEN: usize = u16::MAX as usize;
const DISCOVERY_INTERVAL: Duration = Duration::from_secs(15);
const REPLY_WINDOW: Duration = Duration::from_millis(700);
const GROUP_TIMEOUT: Duration = Duration::from_secs(1);
const MAX_PEERS: usize = 24;

impl Station {
    pub(super) fn start_broadcast_discovery(self: &Arc<Self>, port: u16) {
        let station = self.clone();
        tokio::spawn(async move {
            let Ok(socket) = UdpSocket::bind((Ipv4Addr::UNSPECIFIED, port)).await else {
                return;
            };
            let mut packet = vec![0; UDP_BUFFER_LEN];
            while let Ok((size, source)) = socket.recv_from(&mut packet).await {
                if size == PACKET_LEN
                    && packet.starts_with(QUERY)
                    && is_lan_address(source.ip())
                    && station.has_open_group()
                {
                    // Echo the scan nonce and advertise only the TCP port. Group details use the
                    // authenticated connection, and the response is the same size as the query.
                    packet[..QUERY.len()].copy_from_slice(REPLY);
                    packet[NONCE_END..PACKET_LEN].copy_from_slice(&station.port.to_be_bytes());
                    let _ = socket.send_to(&packet[..PACKET_LEN], source).await;
                }
            }
        });

        let station = self.clone();
        tokio::spawn(async move {
            let mut scan = tokio::time::interval(DISCOVERY_INTERVAL);
            scan.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
            loop {
                scan.tick().await;
                station.scan_broadcast().await;
            }
        });
    }

    pub(super) async fn scan_broadcast(&self) {
        let Some(port) = self.discovery_port else {
            return;
        };
        let Ok(_scan) = self.broadcast_scan.try_lock() else {
            return;
        };
        let networks = interfaces();
        let destinations: HashSet<_> = networks
            .iter()
            .filter(|network| !network.is_loopback())
            .filter_map(|network| network.broadcast)
            .chain([Ipv4Addr::BROADCAST])
            .map(|ip| SocketAddr::from((ip, port)))
            .collect();
        let peers = broadcast_endpoints(destinations, &networks).await;
        let identity = self.saved.lock().unwrap().identity.clone();
        let groups: Vec<_> = stream::iter(peers)
            .map(|address| {
                let identity = &identity;
                async move {
                    timeout(GROUP_TIMEOUT, self.groups_at(address, identity))
                        .await
                        .ok()
                        .and_then(Result::ok)
                        .unwrap_or_default()
                }
            })
            .buffer_unordered(6)
            .collect()
            .await;
        self.local.lock().unwrap().broadcast_groups = groups.into_iter().flatten().collect();
    }

    fn has_open_group(&self) -> bool {
        let saved = self.saved.lock().unwrap();
        saved
            .groups
            .values()
            .any(|group| group.advertises(&saved.identity.device.id))
    }

    pub(in crate::station) fn open_groups(&self) -> Vec<NearbyGroup> {
        let saved = self.saved.lock().unwrap();
        let device = Discovery {
            id: saved.identity.device.id.clone(),
            name: saved.identity.device.name.clone(),
            addresses: Vec::new(),
        };
        saved
            .groups
            .values()
            .filter(|group| group.advertises(&device.id))
            .map(|group| NearbyGroup {
                id: group.journal.id,
                name: group.name().to_owned(),
                device: device.clone(),
                code_required: !group.admission.code.is_empty(),
                mode: group.mode,
            })
            .collect()
    }

    async fn groups_at(
        &self,
        address: SocketAddr,
        identity: &Identity,
    ) -> Result<Vec<NearbyGroup>> {
        let mut wire = Wire::connect(address, identity, None).await?;
        if wire.peer == identity.device.id {
            return Ok(Vec::new());
        }
        let rpc::Reply::DiscoveredGroups { groups } =
            self.call(&mut wire, rpc::Request::DiscoverGroups).await?
        else {
            return Ok(Vec::new());
        };
        Ok(groups
            .into_iter()
            .filter(|group| {
                group.device.id == wire.peer
                    && validate_name(&group.name).is_ok()
                    && validate_name(&group.device.name).is_ok()
            })
            .map(|mut group| {
                group.device.addresses = vec![address];
                group
            })
            .collect())
    }
}

async fn broadcast_endpoints(
    destinations: HashSet<SocketAddr>,
    networks: &[Ifv4Addr],
) -> HashSet<SocketAddr> {
    let mut peers = HashSet::new();
    let Ok(socket) = UdpSocket::bind((Ipv4Addr::UNSPECIFIED, 0)).await else {
        return peers;
    };
    if socket.set_broadcast(true).is_err() {
        return peers;
    }
    let nonce = Uuid::new_v4();
    let mut request = [0; PACKET_LEN];
    request[..QUERY.len()].copy_from_slice(QUERY);
    request[QUERY.len()..NONCE_END].copy_from_slice(nonce.as_bytes());
    for address in destinations {
        let _ = socket.send_to(&request, address).await;
    }
    let mut response = vec![0; UDP_BUFFER_LEN];
    let _ = timeout(REPLY_WINDOW, async {
        while peers.len() < MAX_PEERS {
            let Ok((size, source)) = socket.recv_from(&mut response).await else {
                break;
            };
            if size != PACKET_LEN
                || !response.starts_with(REPLY)
                || &response[REPLY.len()..NONCE_END] != nonce.as_bytes()
            {
                continue;
            }
            let port = u16::from_be_bytes([response[NONCE_END], response[NONCE_END + 1]]);
            if port != 0 && in_networks(source.ip(), networks) {
                peers.insert(SocketAddr::new(source.ip(), port));
            }
        }
    })
    .await;
    peers
}

fn interfaces() -> Vec<Ifv4Addr> {
    if_addrs::get_if_addrs()
        .unwrap_or_default()
        .into_iter()
        .filter_map(|interface| match interface.addr {
            IfAddr::V4(address) if !address.ip.is_unspecified() && address.prefixlen > 0 => {
                Some(address)
            }
            _ => None,
        })
        .collect()
}

fn in_networks(ip: IpAddr, networks: &[Ifv4Addr]) -> bool {
    let IpAddr::V4(ip) = ip else { return false };
    !ip.is_unspecified()
        && !ip.is_multicast()
        && !ip.is_broadcast()
        && networks.iter().any(|network| {
            let mask = u32::from(network.netmask);
            u32::from(ip) & mask == u32::from(network.ip) & mask
        })
}

pub(in crate::station) fn is_lan_address(ip: IpAddr) -> bool {
    in_networks(ip, &interfaces())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::station::GroupMode;

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn refresh_finds_open_groups_after_leaving_with_no_mdns_result() {
        let root = tempfile::tempdir().unwrap();
        let reserved = UdpSocket::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();
        let port = reserved.local_addr().unwrap().port();
        drop(reserved);
        let leader = Station::start(&root.path().join("host"), "Host".into(), port, true)
            .await
            .unwrap();
        let member = Station::start(&root.path().join("client"), "Client".into(), 0, false)
            .await
            .unwrap();
        let open = leader
            .create_group("Open".into(), "pair".into(), GroupMode::Free)
            .await
            .unwrap();
        let closed = leader
            .create_group("Closed".into(), String::new(), GroupMode::Free)
            .await
            .unwrap();
        leader
            .set_admission(closed, false, String::new())
            .await
            .unwrap();

        let discovered = timeout(Duration::from_secs(4), async {
            // Use a loopback destination for the same UDP exchange on machines without a LAN.
            loop {
                let endpoints = broadcast_endpoints(
                    HashSet::from([SocketAddr::from((Ipv4Addr::LOCALHOST, port))]),
                    &interfaces(),
                )
                .await;
                if let Some(endpoint) = endpoints.into_iter().next() {
                    break endpoint;
                }
            }
        })
        .await
        .unwrap();
        assert_eq!(discovered.port(), leader.port());
        let identity = member.saved.lock().unwrap().identity.clone();
        let groups = member.groups_at(discovered, &identity).await.unwrap();
        assert_eq!(groups.len(), 1);
        assert_eq!(groups[0].id, open);
        assert!(groups[0].code_required);
        let host_id = groups[0].device.id.clone();
        member.local.lock().unwrap().broadcast_groups = groups;
        member
            .join_nearby(open, host_id.clone(), "pair".into())
            .await
            .unwrap();
        assert!(member.snapshot().nearby_groups.is_empty());

        member.leave_group(open).await.unwrap();
        member.refresh().await;
        assert!(member.snapshot().groups.is_empty());
        member.local.lock().unwrap().broadcast_groups.clear();
        let refreshed = broadcast_endpoints(
            HashSet::from([SocketAddr::from((Ipv4Addr::LOCALHOST, port))]),
            &interfaces(),
        )
        .await;
        assert!(refreshed.contains(&discovered));
        let groups = member.groups_at(discovered, &identity).await.unwrap();
        member.local.lock().unwrap().broadcast_groups = groups;
        assert_eq!(member.snapshot().nearby_groups[0].id, open);
        member
            .join_nearby(open, host_id, "pair".into())
            .await
            .unwrap();
        assert_eq!(member.active_id(), Some(open));
        leader.stop_discovery();
    }
}
