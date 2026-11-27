use anyhow::{Context, Result, ensure};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD as BASE64};
use ed25519_dalek::{Signature, Signer, SigningKey, VerifyingKey};
use serde::{Deserialize, Serialize};
use std::{collections::BTreeMap, net::SocketAddr};
use uuid::Uuid;

pub(crate) const NOISE: &str = "Noise_XX_25519_ChaChaPoly_BLAKE2s";

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct Device {
    pub id: String,
    pub name: String,
    pub platform: String,
    pub(crate) signing_key: String,
    pub(crate) addresses: Vec<SocketAddr>,
}

#[derive(Clone, Deserialize, Serialize)]
pub(crate) struct Identity {
    pub device: Device,
    pub noise_secret: Vec<u8>,
    signing_secret: [u8; 32],
}

impl Identity {
    pub fn new(name: String) -> Result<Self> {
        validate_name(&name)?;
        let keys = snow::Builder::new(NOISE.parse()?).generate_keypair()?;
        let mut signing_secret = [0; 32];
        getrandom::fill(&mut signing_secret).map_err(|error| anyhow::anyhow!(error.to_string()))?;
        let signer = SigningKey::from_bytes(&signing_secret);
        Ok(Self {
            device: Device {
                id: BASE64.encode(keys.public),
                name,
                platform: std::env::consts::OS.to_owned(),
                signing_key: BASE64.encode(signer.verifying_key().to_bytes()),
                addresses: Vec::new(),
            },
            noise_secret: keys.private,
            signing_secret,
        })
    }
}

pub(crate) fn validate_name(name: &str) -> Result<()> {
    ensure!(
        !name.trim().is_empty()
            && name.chars().count() <= 48
            && !name.chars().any(char::is_control),
        "请输入 1–48 个字符的名称"
    );
    Ok(())
}

pub(crate) fn encode_key(key: &[u8]) -> String {
    BASE64.encode(key)
}

pub(crate) fn decode_key(key: &str) -> Result<[u8; 32]> {
    BASE64
        .decode(key)?
        .try_into()
        .map_err(|_| anyhow::anyhow!("设备身份无效"))
}

impl Device {
    fn validate(&self) -> Result<()> {
        decode_key(&self.id)?;
        VerifyingKey::from_bytes(&decode_key(&self.signing_key)?)?;
        validate_name(&self.name)?;
        ensure!(self.platform.len() <= 16, "设备平台无效");
        ensure!(self.addresses.len() <= 12, "设备地址过多");
        Ok(())
    }
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
pub(crate) struct Journal {
    pub id: Uuid,
    pub name: String,
    pub founder: Device,
    updates: Vec<Update>,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
struct Update {
    change: Change,
    signature: String,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
pub(crate) enum Change {
    Admit(Device),
    Handoff { target: String, ticket: Uuid },
    Remove { device: String, blocked: bool },
    AllowRejoin { device: String },
}

#[derive(Default)]
struct Membership<'a> {
    active: BTreeMap<&'a str, (&'a Device, usize)>,
    blocked: BTreeMap<&'a str, &'a Device>,
}

impl<'a> Membership<'a> {
    fn apply(&mut self, change: &'a Change, revision: usize) {
        match change {
            Change::Admit(device) => {
                self.active.insert(&device.id, (device, revision));
            }
            Change::Remove { device, blocked } => {
                if let Some((removed, _)) = self.active.remove(device.as_str())
                    && *blocked
                {
                    self.blocked.insert(device, removed);
                }
            }
            Change::AllowRejoin { device } => {
                self.blocked.remove(device.as_str());
            }
            Change::Handoff { .. } => {}
        }
    }
}

impl Journal {
    pub fn new(name: String, founder: Device) -> Result<Self> {
        validate_name(&name)?;
        founder.validate()?;
        Ok(Self {
            id: Uuid::new_v4(),
            name,
            founder,
            updates: Vec::new(),
        })
    }

    pub fn revision(&self) -> usize {
        self.updates.len()
    }

    pub fn leader(&self) -> &str {
        self.updates
            .iter()
            .rev()
            .find_map(|update| match &update.change {
                Change::Handoff { target, .. } => Some(target.as_str()),
                _ => None,
            })
            .unwrap_or(&self.founder.id)
    }

    pub fn last_handoff(&self) -> Option<(&str, &str, Uuid)> {
        let mut previous = self.founder.id.as_str();
        let mut last = None;
        for update in &self.updates {
            if let Change::Handoff { target, ticket } = &update.change {
                last = Some((previous, target.as_str(), *ticket));
                previous = target;
            }
        }
        last
    }

    pub fn has(&self, id: &str) -> bool {
        self.device(id).is_some()
    }

    pub fn device(&self, id: &str) -> Option<&Device> {
        for update in self.updates.iter().rev() {
            match &update.change {
                Change::Admit(device) if device.id == id => return Some(device),
                Change::Remove { device, .. } if device == id => return None,
                _ => {}
            }
        }
        (self.founder.id == id).then_some(&self.founder)
    }

    pub fn devices(&self) -> impl Iterator<Item = &Device> {
        self.membership()
            .active
            .into_values()
            .map(|(device, _)| device)
    }

    pub fn blocked(&self) -> impl Iterator<Item = &Device> {
        self.membership().blocked.into_values()
    }

    pub fn admission_revision(&self, device: &str) -> Option<usize> {
        self.membership()
            .active
            .get(device)
            .map(|(_, revision)| *revision)
    }

    pub fn removal_proof(&self, id: &str) -> Option<Self> {
        if self.has(id) {
            return None;
        }
        let index = self.updates.iter().rposition(
            |update| matches!(&update.change, Change::Remove { device, .. } if device == id),
        )?;
        Some(Self {
            id: self.id,
            name: self.name.clone(),
            founder: self.founder.clone(),
            updates: self.updates[..=index].to_vec(),
        })
    }

    fn membership(&self) -> Membership<'_> {
        let mut state = Membership::default();
        state.active.insert(&self.founder.id, (&self.founder, 0));
        for (index, update) in self.updates.iter().enumerate() {
            state.apply(&update.change, index + 1);
        }
        state
    }

    pub fn append(&mut self, signer: &Identity, change: Change) -> Result<()> {
        ensure!(
            self.leader() == signer.device.id,
            "只有当前主设备可以更新工作组"
        );
        Self::validate_change(&change, &self.membership(), self.leader())?;
        let signature = SigningKey::from_bytes(&signer.signing_secret)
            .sign(&self.signing_bytes(self.updates.len(), &change)?);
        self.updates.push(Update {
            change,
            signature: BASE64.encode(signature.to_bytes()),
        });
        Ok(())
    }

    // A trusted journal may only be extended, even when contact switches to a different device.
    pub fn verify(&self, trusted: Option<&Self>) -> Result<()> {
        let start = if let Some(known) = trusted {
            ensure!(
                self.id == known.id
                    && self.name == known.name
                    && self.founder == known.founder
                    && self.updates.starts_with(&known.updates),
                "工作组记录不连续"
            );
            known.updates.len()
        } else {
            self.founder.validate()?;
            validate_name(&self.name)?;
            0
        };
        let mut leader = trusted.map(Self::leader).unwrap_or(&self.founder.id);
        let mut members = if let Some(known) = trusted {
            known.membership()
        } else {
            Membership {
                active: BTreeMap::from([(self.founder.id.as_str(), (&self.founder, 0))]),
                blocked: BTreeMap::new(),
            }
        };
        for (index, update) in self.updates.iter().enumerate().skip(start) {
            let (signer, _) = members.active.get(leader).context("找不到小组签名的设备")?;
            let key = VerifyingKey::from_bytes(&decode_key(&signer.signing_key)?)?;
            let signature = Signature::from_slice(&BASE64.decode(&update.signature)?)?;
            key.verify_strict(&self.signing_bytes(index, &update.change)?, &signature)?;
            Self::validate_change(&update.change, &members, leader)?;
            if let Change::Handoff { target, .. } = &update.change {
                leader = target;
            }
            members.apply(&update.change, index + 1);
        }
        Ok(())
    }

    fn signing_bytes(&self, index: usize, change: &Change) -> Result<Vec<u8>> {
        let previous = index
            .checked_sub(1)
            .map(|index| &self.updates[index].signature);
        Ok(serde_json::to_vec(&(
            "ay-clipboard/group/v1",
            self.id,
            &self.name,
            &self.founder,
            index,
            previous,
            change,
        ))?)
    }

    fn validate_change(change: &Change, members: &Membership<'_>, leader: &str) -> Result<()> {
        match change {
            Change::Admit(device) => {
                device.validate()?;
                ensure!(
                    !members.active.contains_key(device.id.as_str()),
                    "设备已加入工作组"
                );
                ensure!(
                    !members.blocked.contains_key(device.id.as_str()),
                    "请主设备允许本机重新加入"
                );
            }
            Change::Handoff { target, .. } => {
                ensure!(
                    target != leader && members.active.contains_key(target.as_str()),
                    "接管设备不在工作组中"
                );
            }
            Change::Remove { device, .. } => {
                ensure!(
                    device != leader && members.active.contains_key(device.as_str()),
                    "只能移出当前副设备"
                );
            }
            Change::AllowRejoin { device } => {
                ensure!(
                    members.blocked.contains_key(device.as_str()),
                    "找不到被移出的设备"
                );
            }
        }
        Ok(())
    }
}
