//! Read-only Docker resource snapshots, stable list selection, and detail fields.

use std::borrow::Cow;

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum ResourceTab {
    #[default]
    Context,
    Networks,
    Volumes,
}

impl ResourceTab {
    pub const ALL: [Self; 3] = [Self::Context, Self::Networks, Self::Volumes];

    pub fn label(self) -> &'static str {
        match self {
            Self::Context => "Context",
            Self::Networks => "Networks",
            Self::Volumes => "Volumes",
        }
    }

    pub fn cycle(self, forward: bool) -> Self {
        let index = Self::ALL.iter().position(|tab| *tab == self).unwrap();
        Self::ALL[(index + if forward { 1 } else { 2 }) % 3]
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum ResourceTarget {
    Network(String),
    Volume(String),
}

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct ContainerReference {
    pub id: String,
    pub name: String,
}

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct NetworkSubnet {
    pub subnet: String,
    pub gateway: String,
    pub ip_range: String,
}

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct NetworkSummary {
    pub id: String,
    pub name: String,
    pub driver: String,
    pub scope: String,
    pub internal: Option<bool>,
    pub attachable: Option<bool>,
    pub ingress: Option<bool>,
    pub ipv6: Option<bool>,
    pub subnets: Vec<NetworkSubnet>,
    pub containers: Vec<ContainerReference>,
}

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct VolumeSummary {
    pub name: String,
    pub driver: String,
    pub scope: String,
    pub mountpoint: String,
    pub created_at: String,
    pub containers: Vec<ContainerReference>,
}

#[derive(Clone, Debug)]
pub struct ResourceSnapshot {
    pub networks: Result<Vec<NetworkSummary>, String>,
    pub volumes: Result<Vec<VolumeSummary>, String>,
    pub volume_warnings: Vec<String>,
}

#[derive(Debug)]
pub struct ResourceList<T> {
    pub items: Vec<T>,
    pub selected: usize,
    pub scroll: usize,
    pub loaded: bool,
    pub error: Option<String>,
}

impl<T> Default for ResourceList<T> {
    fn default() -> Self {
        Self {
            items: Vec::new(),
            selected: 0,
            scroll: 0,
            loaded: false,
            error: None,
        }
    }
}

impl<T> ResourceList<T> {
    fn update(&mut self, result: Result<Vec<T>, String>, identity: impl Fn(&T) -> &str) {
        match result {
            Ok(items) => {
                self.selected = self
                    .items
                    .get(self.selected)
                    .and_then(|old| {
                        items
                            .iter()
                            .position(|item| identity(item) == identity(old))
                    })
                    .unwrap_or(self.selected.min(items.len().saturating_sub(1)));
                self.items = items;
                self.scroll = self.scroll.min(self.items.len().saturating_sub(1));
                self.loaded = true;
                self.error = None;
            }
            Err(error) => self.error = Some(error),
        }
    }

    fn ensure_visible(&mut self, height: usize) {
        let height = height.max(1);
        if self.selected < self.scroll {
            self.scroll = self.selected;
        } else if self.selected >= self.scroll.saturating_add(height) {
            self.scroll = self.selected.saturating_sub(height - 1);
        }
        self.scroll = self.scroll.min(self.items.len().saturating_sub(height));
    }
}

#[derive(Debug, Default)]
pub struct ResourceInventory {
    pub tab: ResourceTab,
    pub networks: ResourceList<NetworkSummary>,
    pub volumes: ResourceList<VolumeSummary>,
    pub volume_warnings: Vec<String>,
    pub refreshing: bool,
}

impl ResourceInventory {
    pub fn update(&mut self, snapshot: ResourceSnapshot) {
        if snapshot.volumes.is_ok() {
            self.volume_warnings = snapshot.volume_warnings;
        }
        self.networks.update(snapshot.networks, |item| &item.id);
        self.volumes.update(snapshot.volumes, |item| &item.name);
        self.refreshing = false;
    }

    pub fn count(&self) -> usize {
        match self.tab {
            ResourceTab::Context => 0,
            ResourceTab::Networks => self.networks.items.len(),
            ResourceTab::Volumes => self.volumes.items.len(),
        }
    }

    pub fn selected(&self) -> usize {
        match self.tab {
            ResourceTab::Context => 0,
            ResourceTab::Networks => self.networks.selected,
            ResourceTab::Volumes => self.volumes.selected,
        }
    }

    pub fn scroll(&self) -> usize {
        match self.tab {
            ResourceTab::Context => 0,
            ResourceTab::Networks => self.networks.scroll,
            ResourceTab::Volumes => self.volumes.scroll,
        }
    }

    pub fn select(&mut self, index: usize, height: usize) {
        let index = index.min(self.count().saturating_sub(1));
        match self.tab {
            ResourceTab::Context => return,
            ResourceTab::Networks => self.networks.selected = index,
            ResourceTab::Volumes => self.volumes.selected = index,
        }
        self.ensure_visible(height);
    }

    pub fn ensure_visible(&mut self, height: usize) {
        match self.tab {
            ResourceTab::Context => {}
            ResourceTab::Networks => self.networks.ensure_visible(height),
            ResourceTab::Volumes => self.volumes.ensure_visible(height),
        }
    }

    pub fn set_scroll(&mut self, offset: usize, height: usize) {
        let offset = offset.min(self.count().saturating_sub(height.max(1)));
        match self.tab {
            ResourceTab::Context => {}
            ResourceTab::Networks => self.networks.scroll = offset,
            ResourceTab::Volumes => self.volumes.scroll = offset,
        }
    }

    pub fn selected_target(&self) -> Option<ResourceTarget> {
        match self.tab {
            ResourceTab::Context => None,
            ResourceTab::Networks => self
                .networks
                .items
                .get(self.networks.selected)
                .map(|item| ResourceTarget::Network(item.id.clone())),
            ResourceTab::Volumes => self
                .volumes
                .items
                .get(self.volumes.selected)
                .map(|item| ResourceTarget::Volume(item.name.clone())),
        }
    }

    pub fn detail(&self, target: &ResourceTarget) -> Option<ResourceDetail<'_>> {
        match target {
            ResourceTarget::Network(id) => self
                .networks
                .items
                .iter()
                .find(|item| &item.id == id)
                .map(ResourceDetail::Network),
            ResourceTarget::Volume(name) => self
                .volumes
                .items
                .iter()
                .find(|item| &item.name == name)
                .map(ResourceDetail::Volume),
        }
    }
}

pub enum ResourceDetail<'a> {
    Network(&'a NetworkSummary),
    Volume(&'a VolumeSummary),
}

fn boolean(value: Option<bool>) -> &'static str {
    match value {
        Some(true) => "yes",
        Some(false) => "no",
        None => "not provided",
    }
}

impl<'a> ResourceDetail<'a> {
    pub fn field_count(&self) -> usize {
        match self {
            Self::Network(item) => 10 + item.subnets.len() * 3 + item.containers.len(),
            Self::Volume(item) => 6 + item.containers.len(),
        }
    }

    pub fn field(&self, index: usize) -> Option<(&'static str, Cow<'a, str>)> {
        let borrowed = |label, value| Some((label, Cow::Borrowed(value)));
        match self {
            Self::Network(item) => match index {
                0 => borrowed("Name", item.name.as_str()),
                1 => borrowed("ID", item.id.as_str()),
                2 => borrowed("Driver", item.driver.as_str()),
                3 => borrowed("Scope", item.scope.as_str()),
                4 => borrowed("Internal", boolean(item.internal)),
                5 => borrowed("Attachable", boolean(item.attachable)),
                6 => borrowed("Ingress", boolean(item.ingress)),
                7 => borrowed("IPv6", boolean(item.ipv6)),
                8 => Some(("Subnets", Cow::Owned(item.subnets.len().to_string()))),
                9 => Some(("References", Cow::Owned(item.containers.len().to_string()))),
                _ => {
                    let offset = index - 10;
                    if offset < item.subnets.len() * 3 {
                        let subnet = &item.subnets[offset / 3];
                        match offset % 3 {
                            0 => borrowed("Subnet", subnet.subnet.as_str()),
                            1 => borrowed("Gateway", subnet.gateway.as_str()),
                            _ => borrowed("IP range", subnet.ip_range.as_str()),
                        }
                    } else {
                        item.containers
                            .get(offset - item.subnets.len() * 3)
                            .map(|container| {
                                (
                                    "Container",
                                    Cow::Owned(format!("{} ({})", container.name, container.id)),
                                )
                            })
                    }
                }
            },
            Self::Volume(item) => match index {
                0 => borrowed("Name", item.name.as_str()),
                1 => borrowed("Driver", item.driver.as_str()),
                2 => borrowed("Scope", item.scope.as_str()),
                3 => borrowed("Mountpoint", item.mountpoint.as_str()),
                4 => borrowed("Created", item.created_at.as_str()),
                5 => Some(("References", Cow::Owned(item.containers.len().to_string()))),
                _ => item.containers.get(index - 6).map(|container| {
                    (
                        "Container",
                        Cow::Owned(format!("{} ({})", container.name, container.id)),
                    )
                }),
            },
        }
    }
}
