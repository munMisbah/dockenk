//! Independent read-only resource endpoints; failures do not invalidate core inventory.

use super::*;
use crate::resources::{
    ContainerReference, NetworkSubnet, NetworkSummary, ResourceSnapshot, VolumeSummary,
};

const RESOURCE_TIMEOUT: Duration = Duration::from_secs(3);

#[derive(Default)]
pub(super) struct ResourceUsage {
    networks_by_id: HashMap<String, Vec<ContainerReference>>,
    networks_by_name: HashMap<String, Vec<ContainerReference>>,
    volumes: HashMap<String, Vec<ContainerReference>>,
}

impl ResourceUsage {
    pub(super) fn collect(containers: &[bollard::models::ContainerSummary]) -> Self {
        let mut usage = Self::default();
        for container in containers {
            let Some(id) = container.id.as_deref().filter(|id| !id.is_empty()) else {
                continue;
            };
            let reference = ContainerReference {
                id: id.to_string(),
                name: container
                    .names
                    .as_ref()
                    .and_then(|names| names.first())
                    .map(|name| name.trim_start_matches('/'))
                    .unwrap_or(id)
                    .to_string(),
            };
            if let Some(networks) = container
                .network_settings
                .as_ref()
                .and_then(|settings| settings.networks.as_ref())
            {
                for (name, endpoint) in networks {
                    let (map, key) =
                        match endpoint.network_id.as_deref().filter(|id| !id.is_empty()) {
                            Some(id) => (&mut usage.networks_by_id, id),
                            None => (&mut usage.networks_by_name, name.as_str()),
                        };
                    map.entry(key.to_string())
                        .or_default()
                        .push(reference.clone());
                }
            }
            for mount in container.mounts.iter().flatten() {
                if mount.typ == Some(bollard::models::MountPointTypeEnum::VOLUME)
                    && let Some(name) = mount.name.as_deref().filter(|name| !name.is_empty())
                {
                    usage
                        .volumes
                        .entry(name.to_string())
                        .or_default()
                        .push(reference.clone());
                }
            }
        }
        usage
    }

    pub(super) fn apply(mut self, snapshot: &mut ResourceSnapshot) {
        if let Ok(networks) = &mut snapshot.networks {
            for network in networks {
                network.containers = self.networks_by_id.remove(&network.id).unwrap_or_default();
                network.containers.extend(
                    self.networks_by_name
                        .remove(&network.name)
                        .unwrap_or_default(),
                );
                deduplicate(&mut network.containers);
            }
        }
        if let Ok(volumes) = &mut snapshot.volumes {
            for volume in volumes {
                volume.containers = self.volumes.remove(&volume.name).unwrap_or_default();
                deduplicate(&mut volume.containers);
            }
        }
    }
}

fn deduplicate(references: &mut Vec<ContainerReference>) {
    references.sort_unstable_by(|a, b| a.id.cmp(&b.id));
    references.dedup_by(|a, b| a.id == b.id);
}

async fn networks(client: &Docker) -> Result<Vec<NetworkSummary>, String> {
    let response = tokio::time::timeout(RESOURCE_TIMEOUT, client.list_networks::<String>(None))
        .await
        .map_err(|_| "Network inventory timed out".to_string())?
        .map_err(|error| format!("Network inventory: {error}"))?;
    let mut items = Vec::with_capacity(response.len());
    for network in response {
        let id = network
            .id
            .filter(|id| !id.is_empty())
            .ok_or_else(|| "Docker returned a network without an ID".to_string())?;
        items.push(NetworkSummary {
            id,
            name: network.name.unwrap_or_default(),
            driver: network.driver.unwrap_or_default(),
            scope: network.scope.unwrap_or_default(),
            internal: network.internal,
            attachable: network.attachable,
            ingress: network.ingress,
            ipv6: network.enable_ipv6,
            subnets: network
                .ipam
                .and_then(|ipam| ipam.config)
                .unwrap_or_default()
                .into_iter()
                .map(|subnet| NetworkSubnet {
                    subnet: subnet.subnet.unwrap_or_default(),
                    gateway: subnet.gateway.unwrap_or_default(),
                    ip_range: subnet.ip_range.unwrap_or_default(),
                })
                .collect(),
            containers: Vec::new(),
        });
    }
    items.sort_by(|a, b| a.name.cmp(&b.name).then_with(|| a.id.cmp(&b.id)));
    Ok(items)
}

async fn volumes(client: &Docker) -> Result<(Vec<VolumeSummary>, Vec<String>), String> {
    let response = tokio::time::timeout(RESOURCE_TIMEOUT, client.list_volumes::<String>(None))
        .await
        .map_err(|_| "Volume inventory timed out".to_string())?
        .map_err(|error| format!("Volume inventory: {error}"))?;
    let mut items = Vec::new();
    for volume in response.volumes.unwrap_or_default() {
        if volume.name.is_empty() {
            return Err("Docker returned a volume without a name".to_string());
        }
        items.push(VolumeSummary {
            name: volume.name,
            driver: volume.driver,
            scope: volume
                .scope
                .map(|scope| scope.to_string())
                .unwrap_or_default(),
            mountpoint: volume.mountpoint,
            created_at: volume.created_at.unwrap_or_default(),
            containers: Vec::new(),
        });
    }
    items.sort_by(|a, b| a.name.cmp(&b.name));
    Ok((items, response.warnings.unwrap_or_default()))
}

pub(super) async fn fetch(client: &Docker) -> ResourceSnapshot {
    let (networks, volumes) = tokio::join!(networks(client), volumes(client));
    let (volumes, volume_warnings) = match volumes {
        Ok((items, warnings)) => (Ok(items), warnings),
        Err(error) => (Err(error), Vec::new()),
    };
    ResourceSnapshot {
        networks,
        volumes,
        volume_warnings,
    }
}

#[cfg(test)]
mod tests;
