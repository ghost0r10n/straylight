use super::*;

/// A service on another device, opened on 127.0.0.1.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Forward {
    pub device: String,
    pub port: u16,
    pub local: u16,
    /// first part of its web address
    #[serde(default)]
    pub name: String,
}
impl Forward {
    /// The name it gets if nobody chooses one.
    pub(super) fn usual_name(&self) -> String {
        let port = format!("-{}", self.port);
        let room = 32 - port.len();
        let device = &self.device[..self.device.len().min(room)];
        format!("{device}{port}")
    }
}
/// A service of this device, open to the others.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Exposure {
    pub port: u16,
    /// `None`: every device in the network
    pub only: Option<Vec<String>>,
}
/// How a direct connection with a device is going. See [`Node::allow_direct`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[non_exhaustive]
pub enum DirectState {
    /// Not allowed on this device.
    #[default]
    Off,
    /// Allowed: tried when something is used.
    Ready,
    Trying,
    /// The other device does not allow it.
    Refused,
    /// Both allow it and know each other's address, but the networks in between do not let it through.
    Blocked,
    Open,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct DeviceStatus {
    pub name: String,
    pub this: bool,
    pub owner: bool,
    pub connected: bool,
    pub direct: bool,
    #[serde(default)]
    pub direct_state: DirectState,
    /// How long it took to answer last time, in milliseconds.
    #[serde(default)]
    pub delay_ms: Option<u64>,
    /// Bytes received from it and sent to it since this device started.
    #[serde(default)]
    pub received: u64,
    #[serde(default)]
    pub sent: u64,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct NetworkStatus {
    pub network: String,
    pub mode: String,
    /// the path in use now
    pub path: String,
    pub direct_with: Vec<String>,
    pub tor_ready: bool,
    pub tor: String,
    pub list_version: u64,
    pub list_issued: u64,
    /// last time the owner confirmed the list
    pub list_confirmed: u64,
    pub devices: Vec<DeviceStatus>,
    pub exposed: Vec<Exposure>,
    pub forwards: Vec<Forward>,
    /// once [`Node::serve_names`] is on
    pub names: Option<Names>,
}
impl NetworkStatus {
    /// The web address of a service. `plain`: the one that needs no system setup.
    pub fn address(&self, f: &Forward, plain: bool) -> Option<String> {
        let n = self.names.as_ref()?;
        Some(match &n.domain {
            Some(d) if !plain => format!("https://{}.{d}", f.name),
            _ => format!("http://{}.{}.localhost:{}", f.name, self.network, n.http),
        })
    }
}

impl Node {
    pub fn status(&self) -> NetworkStatus {
        let (r, s) = (self.roster(), lock(&self.0.settings).clone());
        let (tor_ready, tor) = self.0.transport.status();
        let owner = r.owner_device == self.0.me;
        let traffic = lock(&self.0.traffic).clone();
        let bytes = |id, which: fn(&Traffic) -> &AtomicU64| {
            traffic.get(id).map_or(0, |t| which(t).load(Relaxed))
        };
        let is_direct = |id| self.direct(id).is_some();
        let mut direct_with = vec![];
        for d in &r.devices {
            if self.may_go_direct(&d.id) {
                direct_with.push(d.name.clone());
            }
        }
        NetworkStatus {
            network: r.network_name.clone(),
            mode: match r.mode {
                Mode::TorOnly if direct_with.is_empty() => "Tor only".into(),
                Mode::TorOnly => "Tor, direct allowed".into(),
            },
            path: if r.devices.iter().any(|d| is_direct(&d.id)) {
                "Tor and direct".into()
            } else {
                "Tor".into()
            },
            direct_with,
            tor_ready,
            tor,
            list_version: r.version,
            list_issued: r.issued,
            list_confirmed: if owner { now() } else { s.confirmed },
            devices: r
                .devices
                .iter()
                .map(|d| DeviceStatus {
                    name: d.name.clone(),
                    this: d.id == self.0.me,
                    owner: d.id == r.owner_device,
                    connected: self.live(&d.id).is_some(),
                    direct: is_direct(&d.id),
                    direct_state: self.direct_state(&d.id),
                    delay_ms: self
                        .live(&d.id)
                        .and_then(|l| l.delay())
                        .map(|d| d.as_millis() as u64),
                    received: bytes(&d.id, |t| &t.down),
                    sent: bytes(&d.id, |t| &t.up),
                })
                .collect(),
            exposed: s
                .exposed
                .iter()
                .map(|e| Exposure {
                    port: e.port,
                    only: e.only.as_ref().map(|o| {
                        o.iter()
                            .filter_map(|id| r.device(id).map(|d| d.name.clone()))
                            .collect()
                    }),
                })
                .collect(),
            forwards: s.forwards,
            names: lock(&self.0.names).is_some().then_some(s.names),
        }
    }
}
