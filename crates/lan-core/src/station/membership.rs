use super::{
    Admission, Change, Context, Device, GroupMode, GroupState, IpAddr, Journal, Result, SocketAddr,
    Station, Uuid, Wire, bail, ensure, rpc, timeout, validate_display_name, validate_name,
};
use std::time::{Duration, Instant};

impl Station {
    pub async fn create_group(&self, name: String, code: String, mode: GroupMode) -> Result<Uuid> {
        let name = name.trim().to_owned();
        let admission = Admission::new(true, code)?;
        self.edit(|saved| {
            ensure!(
                !saved.groups.values().any(|group| group.name() == name
                    && group.journal.leader() == saved.identity.device.id),
                "本机已有同名小组"
            );
            let journal = Journal::new(name, self.local_device(&saved.identity))?;
            let id = journal.id;
            saved
                .groups
                .insert(id, GroupState::new(journal, admission, mode));
            saved.active.get_or_insert(id);
            Ok(id)
        })
    }

    pub fn select_group(&self, id: Uuid) -> Result<()> {
        self.edit(|saved| {
            Self::joined_group(saved, id)?;
            saved.active = Some(id);
            Ok(())
        })
    }

    pub async fn join_nearby(&self, id: Uuid, leader: String, code: String) -> Result<Uuid> {
        let group = self
            .local
            .lock()
            .unwrap()
            .nearby_groups
            .values()
            .find(|group| group.id == id && group.device.id == leader)
            .cloned()
            .context("这个小组已离线或暂停加入，请刷新附近小组")?;
        let identity = self.saved.lock().unwrap().identity.clone();
        let wire = self.dial(&identity, &group.device).await?;
        self.join_via(wire, rpc::JoinTarget::Id(id), &group.name, code)
            .await
    }

    pub async fn join_at(&self, name: String, address: SocketAddr, code: String) -> Result<Uuid> {
        let name = name.trim().to_owned();
        validate_name(&name)?;
        let identity = self.saved.lock().unwrap().identity.clone();
        let wire = timeout(
            Duration::from_secs(3),
            Wire::connect(address, &identity, None),
        )
        .await
        .context("连接主设备超时")?
        .context("无法连接此地址。请检查主设备是否在线")?;
        self.local
            .lock()
            .unwrap()
            .contacts
            .insert(wire.peer.clone(), address);
        self.join_via(wire, rpc::JoinTarget::Name(name.clone()), &name, code)
            .await
    }

    async fn join_via(
        &self,
        mut wire: Wire,
        target: rpc::JoinTarget,
        name: &str,
        code: String,
    ) -> Result<Uuid> {
        let code = Admission::new(true, code)?.code;
        let saved = self.read();
        let device = self.local_device(&saved.identity);
        ensure!(device.id != wire.peer, "本机已经在这个小组中");
        ensure!(
            !saved.groups.values().any(|state| {
                state.leaving
                    && match &target {
                        rpc::JoinTarget::Id(id) => state.journal.id == *id,
                        rpc::JoinTarget::Name(name) => {
                            (state.name() == name || state.journal.name == *name)
                                && state.journal.leader() == wire.peer
                        }
                    }
            }),
            "正在同步退出请求，请稍后再加入"
        );
        let expected_id = match &target {
            rpc::JoinTarget::Id(id) => Some(*id),
            _ => None,
        };
        let rpc::Reply::Joined {
            journal,
            mode,
            display_name,
        } = self
            .call(
                &mut wire,
                rpc::Request::Join {
                    target,
                    code,
                    device,
                },
            )
            .await?
        else {
            bail!("加入时收到无效响应");
        };
        journal.verify(None)?;
        validate_display_name(display_name.as_deref())?;
        ensure!(
            expected_id.map_or_else(
                || display_name.as_deref() == Some(name) || journal.name == name,
                |id| id == journal.id
            ) && journal.leader() == wire.peer
                && journal.has(&saved.identity.device.id),
            "小组信息已变更，请刷新后重试"
        );
        let id = journal.id;
        self.edit(|saved| {
            if let Some(known) = saved.groups.get(&id) {
                ensure!(!known.leaving, "正在同步退出请求，请稍后再加入");
                journal.verify(Some(&known.journal))?;
            } else {
                let mut group = GroupState::new(journal, Admission::default(), mode);
                group.display_name = display_name;
                saved.groups.insert(id, group);
            }
            saved.active.get_or_insert(id);
            Ok(id)
        })
    }

    pub async fn set_admission(&self, id: Uuid, open: bool, code: String) -> Result<()> {
        let _operation = self.operation(id).await?;
        let admission = Admission::new(open, code)?;
        self.edit(|saved| {
            Self::leader_group(saved, id)?;
            Self::group_mut(saved, id)?.admission = admission;
            Ok(())
        })
    }

    pub async fn set_group_mode(&self, id: Uuid, mode: GroupMode) -> Result<()> {
        let _operation = self.operation(id).await?;
        self.edit(|saved| {
            Self::leader_group(saved, id)?;
            let group = Self::group_mut(saved, id)?;
            if group.mode != mode {
                group.mode = mode;
                group.publication_order = self.next_publication_order();
            }
            Ok(())
        })
    }

    pub async fn rename_group(&self, id: Uuid, name: String) -> Result<()> {
        let name = name.trim().to_owned();
        validate_name(&name)?;
        let _operation = self.operation(id).await?;
        self.edit(|saved| {
            Self::leader_group(saved, id)?;
            ensure!(
                !saved.groups.iter().any(|(other_id, group)| *other_id != id
                    && group.journal.leader() == saved.identity.device.id
                    && group.name() == name),
                "本机已有同名小组"
            );
            let group = Self::group_mut(saved, id)?;
            // The original name remains part of the signed membership journal.
            group.display_name = (group.journal.name != name).then_some(name);
            Ok(())
        })
    }

    pub async fn leave_group(&self, id: Uuid) -> Result<()> {
        let _operation = self.operation(id).await?;
        self.edit(|saved| {
            let state = Self::joined_group(saved, id)?;
            ensure!(
                state.journal.leader() != saved.identity.device.id,
                "请先交接主设备再退出"
            );
            ensure!(
                state.staged.is_none() && state.delivery.is_none(),
                "剪贴组正在交接，请稍后退出"
            );
            Self::group_mut(saved, id)?.leaving = true;
            if saved.active == Some(id) {
                saved.active = None;
            }
            Ok(())
        })?;
        self.local
            .lock()
            .unwrap()
            .groups
            .entry(id)
            .or_default()
            .outgoing = None;
        Ok(())
    }

    pub async fn remove_member(&self, id: Uuid, device: String) -> Result<()> {
        let _operation = self.operation(id).await?;
        self.edit(|saved| {
            Self::leader_group(saved, id)?;
            let identity = saved.identity.clone();
            Self::group_mut(saved, id)?.journal.append(
                &identity,
                Change::Remove {
                    device: device.clone(),
                    blocked: true,
                },
            )
        })?;
        self.drop_handoff_request(id, &device);
        Ok(())
    }

    pub async fn allow_rejoin(&self, id: Uuid, device: String) -> Result<()> {
        let _operation = self.operation(id).await?;
        self.edit(|saved| {
            Self::leader_group(saved, id)?;
            let identity = saved.identity.clone();
            Self::group_mut(saved, id)?
                .journal
                .append(&identity, Change::AllowRejoin { device })
        })
    }

    pub(super) async fn accept_join(
        &self,
        peer: &str,
        address: SocketAddr,
        target: rpc::JoinTarget,
        code: String,
        mut device: Device,
    ) -> Result<rpc::Reply> {
        ensure!(
            on_local_network(address.ip()),
            "请在主设备所在的局域网加入小组"
        );
        let code = Admission::new(true, code)?.code;
        let saved = self.read();
        let id = match target {
            rpc::JoinTarget::Id(id) => id,
            rpc::JoinTarget::Name(name) => {
                validate_name(&name)?;
                let open_groups = saved.groups.values().filter(|state| {
                    !state.leaving
                        && state.journal.leader() == saved.identity.device.id
                        && state.admission.open
                });
                let current_name = open_groups.clone().any(|state| state.name() == name);
                let mut matches = open_groups.filter(|state| {
                    (if current_name {
                        state.name()
                    } else {
                        &state.journal.name
                    }) == name
                });
                let id = matches
                    .next()
                    .context("找不到开放加入的同名小组")?
                    .journal
                    .id;
                ensure!(
                    matches.next().is_none(),
                    "此地址有多个同名小组，请从附近小组中选择"
                );
                id
            }
        };
        let _operation = self.operation(id).await?;
        let saved = self.read();
        let state = Self::leader_group(&saved, id)?;
        ensure!(state.admission.open, "此小组已暂停加入");
        ensure!(
            device.id == peer && peer != saved.identity.device.id,
            "配对设备身份无效"
        );
        ensure!(
            !state.journal.blocked().any(|device| device.id == peer),
            "本机已被移出，请主设备允许重新加入"
        );
        self.check_join_code(id, address.ip(), &code, &state.admission.code)?;
        let journal = if let Some(existing) = state.journal.device(peer) {
            ensure!(
                existing.signing_key == device.signing_key,
                "配对设备身份已变更"
            );
            state.journal.clone()
        } else {
            device.addresses.retain(|candidate| *candidate != address);
            device.addresses.insert(0, address);
            device.addresses.truncate(12);
            self.edit(|saved| {
                let identity = saved.identity.clone();
                let journal = &mut Self::group_mut(saved, id)?.journal;
                journal.append(&identity, Change::Admit(device))?;
                Ok(journal.clone())
            })?
        };
        self.local
            .lock()
            .unwrap()
            .contacts
            .insert(peer.into(), address);
        Ok(rpc::Reply::Joined {
            journal,
            mode: state.mode,
            display_name: state.display_name.clone(),
        })
    }

    fn check_join_code(&self, id: Uuid, address: IpAddr, code: &str, expected: &str) -> Result<()> {
        if expected.is_empty() {
            return Ok(());
        }
        let mut local = self.local.lock().unwrap();
        let key = (id, address);
        local
            .failed_joins
            .retain(|_, (start, _)| start.elapsed() < Duration::from_secs(40));
        ensure!(
            local
                .failed_joins
                .get(&key)
                .is_none_or(|(_, failures)| *failures < 6),
            "口令尝试次数过多，请稍后重试"
        );
        if code == expected {
            local.failed_joins.remove(&key);
            return Ok(());
        }
        if !code.is_empty() {
            local
                .failed_joins
                .entry(key)
                .or_insert((Instant::now(), 0))
                .1 += 1;
            bail!("加入口令不正确");
        }
        bail!("此小组需要加入口令")
    }

    pub(super) async fn accept_leave(&self, id: Uuid, peer: &str, revision: usize) -> Result<()> {
        let _operation = self.operation(id).await?;
        let saved = self.read();
        let state = Self::leader_group(&saved, id)?;
        let Some(current_revision) = state.journal.admission_revision(peer) else {
            ensure!(
                state.journal.removal_proof(peer).is_some(),
                "本机尚未加入这个剪贴组"
            );
            return Ok(());
        };
        if current_revision != revision {
            return Ok(());
        }
        self.edit(|saved| {
            let identity = saved.identity.clone();
            Self::group_mut(saved, id)?.journal.append(
                &identity,
                Change::Remove {
                    device: peer.to_owned(),
                    blocked: false,
                },
            )
        })?;
        self.drop_handoff_request(id, peer);
        Ok(())
    }

    fn drop_handoff_request(&self, id: Uuid, peer: &str) {
        let mut local = self.local.lock().unwrap();
        let runtime = local.groups.entry(id).or_default();
        if runtime
            .pending
            .as_ref()
            .is_some_and(|pending| pending.device == peer)
        {
            runtime.pending = None;
            runtime.problem = None;
        }
        runtime.resolution.remove(peer);
    }
}

fn on_local_network(peer: IpAddr) -> bool {
    let IpAddr::V4(peer) = peer else {
        return false;
    };
    peer.is_loopback()
        || if_addrs::get_if_addrs()
            .unwrap_or_default()
            .into_iter()
            .any(|interface| {
                if let if_addrs::IfAddr::V4(address) = interface.addr {
                    let mask = u32::from(address.netmask);
                    return mask != 0
                        && !address.ip.is_loopback()
                        && u32::from(peer) & mask == u32::from(address.ip) & mask;
                }
                false
            })
}
