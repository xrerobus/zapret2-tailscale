//! Serialized Tailscale state, CLI output parsing and IPC-facing views.

use std::collections::HashMap;
fn nullable<'de,T:Deserialize<'de>+Default,D:serde::Deserializer<'de>>(d:D)->Result<T,D::Error>{Ok(Option::<T>::deserialize(d)?.unwrap_or_default())}
fn version_field<'de,D:serde::Deserializer<'de>>(d:D)->Result<Option<String>,D::Error>{Ok(serde_json::Value::deserialize(d)?.as_str().map(str::to_owned))}

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, rename_all = "PascalCase")]
pub struct RawStatus {
    #[serde(rename = "BackendState")]
    pub backend_state: String,
    #[serde(rename = "AuthURL")]
    pub auth_url: String,
    #[serde(rename = "TailscaleIPs", deserialize_with="nullable")]
    pub tailscale_ips: Vec<String>,
    #[serde(rename = "Self")]
    pub self_node: Option<RawNode>,
    #[serde(rename = "CurrentTailnet")]
    pub current_tailnet: Option<RawTailnet>,
    #[serde(rename = "MagicDNSSuffix")]
    pub magic_dns_suffix: String,
    #[serde(rename = "Health")]
    pub health: Option<Vec<String>>,
    #[serde(rename = "Peer", deserialize_with="nullable")]
    pub peer: HashMap<String, RawNode>,
    #[serde(rename = "ExitNodeStatus")]
    pub exit_node_status: Option<RawExitNodeStatus>,
    #[serde(rename = "Version")]
    pub version: Option<String>,
    #[serde(rename = "ClientVersion", deserialize_with="version_field")]
    pub client_version: Option<String>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, rename_all = "PascalCase")]
pub struct RawNode {
    #[serde(rename = "ID")]
    pub id: String,
    pub host_name: String,
    #[serde(rename = "DNSName")]
    pub dns_name: String,
    #[serde(rename = "TailscaleIPs", deserialize_with="nullable")]
    pub tailscale_ips: Vec<String>,
    #[serde(rename="OS",alias="Os")]
    pub os: String,
    pub online: Option<bool>,
    pub active: Option<bool>,
    #[serde(rename = "ExitNodeOption")]
    pub exit_node_option: bool,
    pub exit_node: bool,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, rename_all = "PascalCase")]
pub struct RawTailnet {
    pub name: String,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, rename_all = "PascalCase")]
pub struct RawExitNodeStatus {
    #[serde(rename = "ID")]
    pub id: String,
    pub online: bool,
    #[serde(rename = "TailscaleIPs", deserialize_with="nullable")]
    pub tailscale_ips: Vec<String>,
}

impl RawStatus {
    pub fn exit_node_active(&self) -> bool {
        self.exit_node_status.is_some()
    }

    pub fn exit_node_name(&self) -> Option<String> {
        let status = self.exit_node_status.as_ref()?;
        let peer = self
            .peer
            .values()
            .find(|p| !status.id.is_empty() && p.id == status.id)
            .or_else(|| {
                self.peer.values().find(|p| {
                    !status.tailscale_ips.is_empty()
                        && p.tailscale_ips.iter().any(|ip| status.tailscale_ips.contains(ip))
                })
            });
        Some(
            peer.map(|p| {
                if p.host_name.is_empty() {
                    p.dns_name.trim_end_matches('.').to_string()
                } else {
                    p.host_name.clone()
                }
            })
            .unwrap_or_else(|| {
                if status.id.is_empty() {
                    status
                        .tailscale_ips
                        .first()
                        .cloned()
                        .unwrap_or_default()
                } else {
                    status.id.clone()
                }
            }),
        )
    }

    pub fn hostname(&self) -> String {
        let Some(node) = self.self_node.as_ref() else {
            return String::new();
        };
        if !node.host_name.is_empty() {
            node.host_name.clone()
        } else {
            dns_short_name(&node.dns_name)
        }
    }

    pub fn dns_name(&self) -> Option<String> {
        let node = self.self_node.as_ref()?;
        (!node.dns_name.is_empty()).then(|| node.dns_name.trim_end_matches('.').to_string())
    }

    pub fn tailnet_name(&self) -> String {
        self.current_tailnet
            .as_ref()
            .map(|t| t.name.clone())
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| self.magic_dns_suffix.trim_end_matches('.').to_string())
    }

    pub fn version_string(&self) -> Option<String> {
        self.client_version
            .clone()
            .or_else(|| self.version.clone())
            .filter(|s| !s.is_empty())
    }

    pub fn peers(&self) -> Vec<RawNode> {
        let mut peers: Vec<RawNode> = self.peer.values().cloned().collect();
        peers.sort_by(|a, b| {
            let an = if a.host_name.is_empty() { &a.dns_name } else { &a.host_name };
            let bn = if b.host_name.is_empty() { &b.dns_name } else { &b.host_name };
            an.to_lowercase().cmp(&bn.to_lowercase())
        });
        peers
    }
}

fn dns_short_name(dns_name: &str) -> String {
    dns_name
        .trim_end_matches('.')
        .split('.')
        .next()
        .unwrap_or("")
        .to_string()
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PeerView {
    pub id: String,
    pub hostname: String,
    pub dns_name: String,
    pub os: String,
    pub ips: Vec<String>,
    pub online: bool,
    pub exit_node_option: bool,
    pub is_exit_node: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ExitNodeView {
    pub id: String,
    pub name: String,
    pub online: bool,
    pub ips: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ExitGuardView {
    pub exit_node_active: bool,
    pub paused: bool,
    pub resume_pending: bool,
    pub last_error: Option<String>,
}

impl Default for ExitGuardView {
    fn default() -> Self {
        Self {
            exit_node_active: false,
            paused: false,
            resume_pending: false,
            last_error: None,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct TailscalePrefsState {
    pub accept_routes: bool,
    pub exit_node_allow_lan_access: bool,
    pub accept_dns: bool,
    pub ssh: bool,
    pub shields_up: bool,
    pub unattended: bool,
    pub advertise_exit_node: bool,
    pub advertise_routes: Vec<String>,
    pub auto_update: Option<bool>,
    pub update_check: Option<bool>,
}

/// Full snapshot returned by the `get_tailscale_status` command.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TailscaleView {
    pub installed: bool,
    pub cli_version: Option<String>,
    pub backend_state: String,
    pub auth_url: Option<String>,
    pub hostname: String,
    pub dns_name: Option<String>,
    pub ips: Vec<String>,
    pub tailnet: Option<String>,
    pub magic_dns_suffix: Option<String>,
    pub health: Vec<String>,
    pub exit_node: Option<ExitNodeView>,
    pub peers: Vec<PeerView>,
    pub guard: ExitGuardView,
    #[serde(default)]
    pub prefs: Option<TailscalePrefsState>,
    pub error: Option<String>,
}

impl TailscaleView {
    pub fn unavailable(error: String) -> Self {
        Self {
            installed: false,
            cli_version: None,
            backend_state: "Unavailable".into(),
            auth_url: None,
            hostname: String::new(),
            dns_name: None,
            ips: Vec::new(),
            tailnet: None,
            magic_dns_suffix: None,
            health: Vec::new(),
            exit_node: None,
            peers: Vec::new(),
            guard: ExitGuardView::default(),
            prefs: None,
            error: Some(error),
        }
    }
}

impl From<(RawStatus, Option<String>, ExitGuardView)> for TailscaleView {
    fn from((raw, cli_version, guard): (RawStatus, Option<String>, ExitGuardView)) -> Self {
        let hostname = raw.hostname();
        let dns_name = raw.dns_name();
        let ips = raw
            .self_node
            .as_ref()
            .map(|n| n.tailscale_ips.clone())
            .filter(|v| !v.is_empty())
            .unwrap_or_else(|| raw.tailscale_ips.clone());
        let tailnet = Some(raw.tailnet_name()).filter(|s| !s.is_empty());
        let exit_node = raw.exit_node_status.as_ref().map(|e| ExitNodeView {
            id: e.id.clone(),
            name: raw.exit_node_name().unwrap_or_default(),
            online: e.online,
            ips: e.tailscale_ips.clone(),
        });
        let peers = raw
            .peers()
            .into_iter()
            .map(|p| PeerView {
                hostname: if p.host_name.is_empty() {
                    dns_short_name(&p.dns_name)
                } else {
                    p.host_name.clone()
                },
                dns_name: p.dns_name.trim_end_matches('.').to_string(),
                os: p.os,
                ips: p.tailscale_ips,
                online: p.online.unwrap_or(false),
                exit_node_option: p.exit_node_option,
                is_exit_node: p.exit_node,
                id: p.id,
            })
            .collect();
        let cli_version = cli_version.filter(|s| !s.is_empty()).or_else(|| raw.version_string());
        Self {
            installed: true,
            cli_version,
            backend_state: raw.backend_state,
            auth_url: (!raw.auth_url.is_empty()).then_some(raw.auth_url),
            hostname,
            dns_name,
            ips,
            tailnet,
            magic_dns_suffix: (!raw.magic_dns_suffix.is_empty())
                .then_some(raw.magic_dns_suffix.trim_end_matches('.').to_string()),
            health: raw.health.unwrap_or_default(),
            exit_node,
            peers,
            guard,
            prefs: None,
            error: None,
        }
    }
}

#[cfg(test)] #[test] fn status_nulls(){let r:RawStatus=serde_json::from_str(r#"{"TailscaleIPs":null,"Peer":null,"Self":{"OS":"windows"},"ClientVersion":{"RunningLatest":true}}"#).unwrap();assert_eq!(r.self_node.unwrap().os,"windows");}
