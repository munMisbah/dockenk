use super::*;
use crate::{app::App, theme::Options};
use std::sync::{
    Arc,
    atomic::{AtomicU8, Ordering},
};
use tokio::{
    io::AsyncBufReadExt,
    net::TcpListener,
    task::{JoinHandle, JoinSet},
};

struct Api {
    client: Docker,
    mode: Arc<AtomicU8>,
    requests: mpsc::UnboundedReceiver<String>,
    task: JoinHandle<()>,
}

impl Api {
    async fn new() -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let client = Docker::connect_with_http(
            &format!("http://{address}"),
            5,
            bollard::API_DEFAULT_VERSION,
        )
        .unwrap();
        let mode = Arc::new(AtomicU8::new(0));
        let state = mode.clone();
        let (requests, rx) = mpsc::unbounded_channel();
        let task = tokio::spawn(async move {
            let mut connections = JoinSet::new();
            loop {
                tokio::select! {
                    accepted = listener.accept() => {
                        let (stream, _) = accepted.unwrap();
                        let mode = state.clone();
                        let requests = requests.clone();
                        connections.spawn(async move {
                            let mut reader = BufReader::new(stream);
                            let mut line = String::new();
                            if reader.read_line(&mut line).await.unwrap() == 0 { return; }
                            let mut words = line.split_whitespace();
                            let method = words.next().unwrap().to_string();
                            let path = words.next().unwrap().split('?').next().unwrap().to_string();
                            requests.send(format!("{method} {path}")).unwrap();
                            assert_eq!(method, "GET", "inventory must never mutate Docker resources");
                            loop { line.clear(); if reader.read_line(&mut line).await.unwrap() == 0 || line == "\r\n" { break; } }
                            let mut stream = reader.into_inner();
                            let mode = mode.load(Ordering::SeqCst);
                            let mut status = "200 OK";
                            let body = if path.ends_with("/containers/json") {
                                serde_json::json!([{
                                    "Id":"stopped", "Names":["/stopped-worker"], "State":"exited", "Image":"fixture:local",
                                    "NetworkSettings":{"Networks":{"first":{"NetworkID":"id-a"}, "fallback":{}}},
                                    "Mounts":[{"Type":"volume","Name":"data"},{"Type":"volume","Name":"data"},{"Type":"bind","Source":"data"}]
                                }])
                            } else if path.ends_with("/images/json") { serde_json::json!([]) }
                            else if path.ends_with("/system/df") { serde_json::json!({}) }
                            else if path.ends_with("/networks") {
                                if mode == 1 { status = "403 Forbidden"; serde_json::json!({"message":"network denied"}) }
                                else if mode == 3 { std::future::pending::<()>().await; return; }
                                else if mode == 5 { serde_json::json!([]) }
                                else if mode == 6 { serde_json::json!([{"Name":"missing-id"}]) }
                                else { serde_json::json!([
                                    {"Id":"id-b","Name":"fallback","Driver":"bridge","IPAM":{"Config":[{"Subnet":"fd42::/64","Gateway":"fd42::1"}]}, "EnableIPv6":true},
                                    {"Id":"id-a","Name":"first","Driver":"bridge","Scope":"local"},
                                    {"Id":"unused","Name":"standalone","Driver":"bridge"}
                                ]) }
                            } else if path.ends_with("/volumes") {
                                if mode == 2 { status = "403 Forbidden"; serde_json::json!({"message":"volume denied"}) }
                                else if mode == 4 { serde_json::json!({"Volumes":[],"Warnings":["plugin unavailable"]}) }
                                else if mode == 5 { serde_json::json!({"Volumes":null,"Warnings":null}) }
                                else if mode == 7 { std::future::pending::<()>().await; return; }
                                else if mode == 8 { serde_json::json!({"Volumes":[{"Name":"","Driver":"local","Scope":"local","Mountpoint":"/tmp","Labels":{},"Options":{}}]}) }
                                else { serde_json::json!({"Volumes":[
                                    {"Name":"data","Driver":"local","Scope":"local","Mountpoint":"/var/lib/docker/volumes/data/_data","Labels":{},"Options":{}},
                                    {"Name":"unreferenced","Driver":"local","Scope":"local","Mountpoint":"/var/lib/docker/volumes/unreferenced/_data","Labels":{},"Options":{}}
                                ],"Warnings":[]}) }
                            } else { panic!("unexpected inventory endpoint: {path}"); };
                            let body = body.to_string();
                            let response = format!("HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len());
                            let _ = stream.write_all(response.as_bytes()).await;
                        });
                    }
                    Some(result) = connections.join_next() => { result.unwrap(); }
                }
            }
        });
        Self {
            client,
            mode,
            requests: rx,
            task,
        }
    }

    async fn refresh(&mut self, app: &mut App, mode: u8) {
        self.mode.store(mode, Ordering::SeqCst);
        let (events, mut rx) = mpsc::channel(16);
        crate::docker::refresh_snapshot(&self.client, &events)
            .await
            .unwrap();
        drop(events);
        while let Some(event) = rx.recv().await {
            app.apply_backend_event(event);
        }
        assert!(
            app.daemon_connected,
            "resource endpoint errors must not disconnect core inventory"
        );
    }
}

impl Drop for Api {
    fn drop(&mut self) {
        self.task.abort();
    }
}

fn app() -> App {
    let mut app = App::new(Options::default(), None, true, None, None);
    app.daemon_connected = true;
    app
}

#[tokio::test]
async fn lists_global_resources_and_counts_stopped_references_by_identity_not_mount_path() {
    let mut api = Api::new().await;
    let mut app = app();
    api.refresh(&mut app, 0).await;
    let networks = &app.resources.networks.items;
    assert_eq!(
        networks
            .iter()
            .map(|network| network.name.as_str())
            .collect::<Vec<_>>(),
        ["fallback", "first", "standalone"]
    );
    assert_eq!(networks[0].subnets[0].subnet, "fd42::/64");
    assert_eq!(networks[0].ipv6, Some(true));
    assert_eq!(networks[0].containers[0].id, "stopped");
    assert_eq!(networks[1].containers[0].name, "stopped-worker");
    assert!(networks[2].containers.is_empty());
    let volumes = &app.resources.volumes.items;
    assert!(
        app.resources.volumes.error.is_none(),
        "volume inventory failed: {:?}",
        app.resources.volumes.error
    );
    assert_eq!(volumes[0].name, "data");
    assert_eq!(
        volumes[0].containers.len(),
        1,
        "duplicate mounts of one volume must count one container"
    );
    assert_eq!(volumes[0].mountpoint, "/var/lib/docker/volumes/data/_data");
    assert!(volumes[1].containers.is_empty());
    let requests: Vec<_> = std::iter::from_fn(|| api.requests.try_recv().ok()).collect();
    assert_eq!(
        requests.len(),
        5,
        "no per-resource inspect requests or mutation calls"
    );
    assert!(requests.iter().all(|request| request.starts_with("GET ")));
}

#[tokio::test]
async fn endpoint_denials_timeouts_and_malformed_identities_preserve_last_successful_lists() {
    let mut api = Api::new().await;
    let mut app = app();
    api.refresh(&mut app, 0).await;
    for mode in [1, 2, 3, 7, 6, 8] {
        api.refresh(&mut app, mode).await;
        assert!(
            app.containers
                .iter()
                .any(|container| container.id == "stopped")
        );
        assert!(
            app.resources
                .networks
                .items
                .iter()
                .any(|network| network.id == "id-a")
        );
        assert!(
            app.resources
                .volumes
                .items
                .iter()
                .any(|volume| volume.name == "data")
        );
        if [1, 3, 6].contains(&mode) {
            assert!(app.resources.networks.error.is_some());
            assert!(app.resources.volumes.error.is_none());
        } else {
            assert!(app.resources.volumes.error.is_some());
            assert!(app.resources.networks.error.is_none());
        }
    }
}

#[tokio::test]
async fn partial_volume_warnings_and_empty_success_are_distinct() {
    let mut api = Api::new().await;
    let mut app = app();
    api.refresh(&mut app, 4).await;
    assert_eq!(app.resources.volume_warnings, ["plugin unavailable"]);
    assert!(app.resources.volumes.items.is_empty());
    api.refresh(&mut app, 5).await;
    assert!(app.resources.volume_warnings.is_empty());
    assert!(app.resources.networks.loaded && app.resources.volumes.loaded);
    assert!(app.resources.networks.items.is_empty() && app.resources.volumes.items.is_empty());
    assert!(app.resources.networks.error.is_none() && app.resources.volumes.error.is_none());
}

#[test]
fn network_and_volume_events_refresh_inventory_and_network_attachments_refresh_selected_inspection()
{
    for (kind, action) in [
        ("network", "connect"),
        ("network", "disconnect"),
        ("volume", "mount"),
        ("volume", "unmount"),
    ] {
        let event: EventMessage = serde_json::from_value(serde_json::json!({"Type":kind,"Action":action,"Actor":{"ID":"resource-id","Attributes":{"container":"selected-container"}}})).unwrap();
        assert!(crate::docker::is_inventory_event(&event));
        assert_eq!(
            crate::docker::telemetry_target_from_event(&event),
            if kind == "network" {
                Some("selected-container")
            } else {
                None
            }
        );
    }
}
