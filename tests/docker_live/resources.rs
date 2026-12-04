use super::*;
use bollard::{network::CreateNetworkOptions, volume::CreateVolumeOptions};
use dockenk::resources::{ResourceTab, ResourceTarget};

impl Fixtures {
    async fn resource_pair(&mut self) -> TestResult<(String, String, String)> {
        let prefix = format!(
            "donk-res-{:x}",
            SystemTime::now().duration_since(UNIX_EPOCH)?.as_nanos()
        );
        let name = format!("{prefix}-network");
        let network = self
            .docker
            .create_network(CreateNetworkOptions {
                name: name.clone(),
                driver: "bridge".to_string(),
                internal: true,
                labels: HashMap::from([(LABEL.to_string(), self.run_id.clone())]),
                ..Default::default()
            })
            .await?;
        self.networks.push(network.id.clone());
        let volume = self
            .docker
            .create_volume(CreateVolumeOptions {
                name: format!("{prefix}-volume"),
                driver: "local".to_string(),
                labels: HashMap::from([(LABEL.to_string(), self.run_id.clone())]),
                ..Default::default()
            })
            .await?;
        self.volumes.push(volume.name.clone());
        Ok((network.id, name, volume.name))
    }
}

fn select_resource(harness: &mut Harness, index: usize) {
    harness.key(KeyCode::Home);
    for _ in 0..index {
        harness.key(KeyCode::Down);
    }
    harness.key(KeyCode::Enter);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "requires a real Unix Docker socket and pulled fixture images; Linux CI runs this explicitly"]
async fn global_network_and_volume_inventory_tracks_inactive_container_references_and_removal()
-> TestResult {
    let mut fixtures = Fixtures::connect().await?;
    let (network_id, network_name, volume_name) = fixtures.resource_pair().await?;
    let container_id = fixtures
        .container(SH_IMAGE, true, Some((&network_name, &volume_name)))
        .await?;
    fixtures.docker.stop_container(&container_id, None).await?;
    let mut harness = Harness::new(&fixtures.endpoint);
    harness
        .wait_for(
            "global resource references including an inactive container",
            |app| {
                app.resources.networks.items.iter().any(|network| {
                    network.id == network_id
                        && network
                            .containers
                            .iter()
                            .any(|reference| reference.id == container_id)
                }) && app.resources.volumes.items.iter().any(|volume| {
                    volume.name == volume_name
                        && volume
                            .containers
                            .iter()
                            .any(|reference| reference.id == container_id)
                })
            },
        )
        .await?;
    harness.key(KeyCode::Char('5'));
    harness.key(KeyCode::Char(']'));
    assert_eq!(harness.app.resources.tab, ResourceTab::Networks);
    let index = harness
        .app
        .resources
        .networks
        .items
        .iter()
        .position(|network| network.id == network_id)
        .unwrap();
    select_resource(&mut harness, index);
    assert!(
        matches!(&harness.app.modal, Modal::ResourceDetail { target: ResourceTarget::Network(id), .. } if id == &network_id)
    );
    let buffer = harness.screen();
    let text: String = buffer.content.iter().map(|cell| cell.symbol()).collect();
    assert!(text.contains(&network_name) && text.contains("bridge") && text.contains("References"));
    harness.key(KeyCode::Esc);
    harness.key(KeyCode::Char(']'));
    let index = harness
        .app
        .resources
        .volumes
        .items
        .iter()
        .position(|volume| volume.name == volume_name)
        .unwrap();
    select_resource(&mut harness, index);
    let actual = fixtures.docker.inspect_volume(&volume_name).await?;
    let loaded = harness
        .app
        .resources
        .volumes
        .items
        .iter()
        .find(|volume| volume.name == volume_name)
        .unwrap();
    assert_eq!(loaded.mountpoint, actual.mountpoint);
    assert_eq!(loaded.containers.len(), 1);
    let buffer = harness.screen();
    assert!(
        buffer
            .content
            .iter()
            .map(|cell| cell.symbol())
            .collect::<String>()
            .contains("Mountpoint")
    );
    harness.key(KeyCode::Esc);
    harness.key(KeyCode::Char('d'));
    harness.key(KeyCode::Delete);
    assert!(matches!(harness.app.modal, Modal::None));
    assert_eq!(
        fixtures.docker.inspect_volume(&volume_name).await?.name,
        volume_name
    );

    fixtures
        .docker
        .remove_container(&container_id, None)
        .await?;
    fixtures.ids.pop();
    harness.key(KeyCode::F(5));
    harness
        .wait_for(
            "resource references clear after the only container is removed",
            |app| {
                app.resources
                    .networks
                    .items
                    .iter()
                    .any(|network| network.id == network_id && network.containers.is_empty())
                    && app
                        .resources
                        .volumes
                        .items
                        .iter()
                        .any(|volume| volume.name == volume_name && volume.containers.is_empty())
            },
        )
        .await?;
    let index = harness
        .app
        .resources
        .volumes
        .items
        .iter()
        .position(|volume| volume.name == volume_name)
        .unwrap();
    select_resource(&mut harness, index);
    fixtures.docker.remove_volume(&volume_name, None).await?;
    fixtures.volumes.pop();
    fixtures.docker.remove_network(&network_id).await?;
    fixtures.networks.pop();
    harness.key(KeyCode::F(5));
    harness
        .wait_for("removed resources disappear from global inventory", |app| {
            !app.resources
                .volumes
                .items
                .iter()
                .any(|volume| volume.name == volume_name)
                && !app
                    .resources
                    .networks
                    .items
                    .iter()
                    .any(|network| network.id == network_id)
        })
        .await?;
    assert!(
        matches!(&harness.app.modal, Modal::ResourceDetail { target: ResourceTarget::Volume(name), .. } if name == &volume_name)
    );
    let buffer = harness.screen();
    assert!(
        buffer
            .content
            .iter()
            .map(|cell| cell.symbol())
            .collect::<String>()
            .contains("Resource no longer in latest inventory")
    );
    harness.shutdown().await?;
    fixtures.cleanup().await
}
