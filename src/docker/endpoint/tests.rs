use super::*;
use std::fs::DirBuilder;
use std::net::SocketAddr;
use std::os::unix::fs::DirBuilderExt;
use std::sync::{
    Arc,
    atomic::{AtomicU64, Ordering},
};
use std::time::Duration;

use rcgen::{
    BasicConstraints, Certificate, CertificateParams, DnType, ExtendedKeyUsagePurpose, IsCa,
    KeyPair, KeyUsagePurpose,
};
use tokio::io::{
    AsyncBufReadExt, AsyncRead, AsyncWrite, AsyncWriteExt, BufReader as AsyncBufReader,
};
use tokio::net::TcpListener;
use tokio::sync::mpsc;
use tokio::task::{JoinHandle, JoinSet};
use tokio_rustls::TlsAcceptor;

struct TestDirectory(PathBuf);

impl TestDirectory {
    fn new() -> Self {
        static NEXT_ID: AtomicU64 = AtomicU64::new(0);
        let path = std::env::temp_dir().join(format!(
            "donk-tls-{}-{}",
            std::process::id(),
            NEXT_ID.fetch_add(1, Ordering::Relaxed)
        ));
        DirBuilder::new().mode(0o700).create(&path).unwrap();
        Self(path)
    }
}

impl Drop for TestDirectory {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

struct TlsFixture {
    directory: TestDirectory,
    ca: Certificate,
    server: Certificate,
    server_key: KeyPair,
}

impl TlsFixture {
    fn new(expired_server: bool) -> Self {
        let directory = TestDirectory::new();
        let ca_key = KeyPair::generate().unwrap();
        let mut ca_params = CertificateParams::new(Vec::<String>::new()).unwrap();
        ca_params
            .distinguished_name
            .push(DnType::CommonName, "Dockenk test CA");
        ca_params.is_ca = IsCa::Ca(BasicConstraints::Unconstrained);
        ca_params.key_usages = vec![KeyUsagePurpose::KeyCertSign, KeyUsagePurpose::CrlSign];
        let ca = ca_params.self_signed(&ca_key).unwrap();
        let server_key = KeyPair::generate().unwrap();
        let mut server_params = CertificateParams::new(vec!["localhost".to_string()]).unwrap();
        server_params
            .distinguished_name
            .push(DnType::CommonName, "localhost");
        server_params.extended_key_usages = vec![ExtendedKeyUsagePurpose::ServerAuth];
        if expired_server {
            server_params.not_before = rcgen::date_time_ymd(1999, 1, 1);
            server_params.not_after = rcgen::date_time_ymd(2000, 1, 1);
        }
        let server = server_params.signed_by(&server_key, &ca, &ca_key).unwrap();
        let client_key = KeyPair::generate().unwrap();
        let mut client_params = CertificateParams::new(Vec::<String>::new()).unwrap();
        client_params
            .distinguished_name
            .push(DnType::CommonName, "Dockenk test client");
        client_params.extended_key_usages = vec![ExtendedKeyUsagePurpose::ClientAuth];
        let client = client_params.signed_by(&client_key, &ca, &ca_key).unwrap();
        std::fs::write(directory.0.join("ca.pem"), ca.pem()).unwrap();
        std::fs::write(directory.0.join("cert.pem"), client.pem()).unwrap();
        std::fs::write(directory.0.join("key.pem"), client_key.serialize_pem()).unwrap();
        Self {
            directory,
            ca,
            server,
            server_key,
        }
    }

    fn settings(&self) -> ConnectionSettings {
        ConnectionSettings {
            tls_for_tcp: false,
            cert_directory: Some(self.directory.0.clone()),
        }
    }

    fn server_config(&self) -> rustls::ServerConfig {
        let mut roots = rustls::RootCertStore::empty();
        roots.add(self.ca.der().clone()).unwrap();
        let verifier = rustls::server::WebPkiClientVerifier::builder(Arc::new(roots))
            .build()
            .unwrap();
        rustls::ServerConfig::builder()
            .with_client_cert_verifier(verifier)
            .with_single_cert(
                vec![self.server.der().clone()],
                rustls::pki_types::PrivatePkcs8KeyDer::from(self.server_key.serialize_der()).into(),
            )
            .unwrap()
    }
}

struct TestServer {
    address: SocketAddr,
    requests: mpsc::Receiver<String>,
    task: JoinHandle<()>,
}

impl TestServer {
    async fn start(config: Option<rustls::ServerConfig>) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let (requests_tx, requests) = mpsc::channel(64);
        let acceptor = config.map(|config| TlsAcceptor::from(Arc::new(config)));
        let task = tokio::spawn(async move {
            let mut connections = JoinSet::new();
            loop {
                tokio::select! {
                    accepted = listener.accept() => {
                        let (stream, _) = accepted.unwrap();
                        let acceptor = acceptor.clone();
                        let requests = requests_tx.clone();
                        connections.spawn(async move {
                            let _ = tokio::time::timeout(Duration::from_secs(3), async {
                                if let Some(acceptor) = acceptor {
                                    if let Ok(stream) = acceptor.accept(stream).await {
                                        serve_request(stream, requests).await;
                                    }
                                } else {
                                    serve_request(stream, requests).await;
                                }
                            }).await;
                        });
                    }
                    _ = connections.join_next(), if !connections.is_empty() => {}
                }
            }
        });
        Self {
            address,
            requests,
            task,
        }
    }

    fn uri(&self, scheme: &str, hostname: &str) -> String {
        format!("{scheme}://{hostname}:{}", self.address.port())
    }

    async fn expect_request(&mut self, target: &str) {
        tokio::time::timeout(Duration::from_secs(2), async {
            loop {
                let request = self
                    .requests
                    .recv()
                    .await
                    .expect("test server remains active");
                if request.contains(target) {
                    break;
                }
            }
        })
        .await
        .expect("selected daemon receives the API request");
    }
}

impl Drop for TestServer {
    fn drop(&mut self) {
        self.task.abort();
    }
}

async fn serve_request(
    stream: impl AsyncRead + AsyncWrite + Unpin,
    requests: mpsc::Sender<String>,
) {
    let mut stream = AsyncBufReader::new(stream);
    let mut request = String::new();
    if stream.read_line(&mut request).await.unwrap_or(0) == 0 {
        return;
    }
    let mut header = String::new();
    loop {
        header.clear();
        if stream.read_line(&mut header).await.unwrap_or(0) == 0 || header == "\r\n" {
            break;
        }
    }
    let target = request.split_whitespace().nth(1).unwrap_or("");
    let (status, body) = if target.ends_with("/_ping") {
        ("200 OK", "OK")
    } else if target.ends_with("/version") {
        (
            "200 OK",
            r#"{"Version":"dockenk-endpoint-fixture","ApiVersion":"1.47","MinAPIVersion":"1.24","Os":"linux","Arch":"amd64","Components":[]}"#,
        )
    } else if target.contains("/containers/json") {
        ("200 OK", "[]")
    } else if target.ends_with("/info") {
        (
            "200 OK",
            r#"{"ID":"fixture","Name":"fixture","ServerVersion":"dockenk-endpoint-fixture","OSType":"linux","Architecture":"x86_64","NCPU":1,"MemTotal":67108864,"DockerRootDir":"/fixture","Driver":"overlay2"}"#,
        )
    } else {
        (
            "404 Not Found",
            r#"{"message":"unexpected test API request"}"#,
        )
    };
    let response = format!(
        "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nAPI-Version: 1.47\r\nOSType: linux\r\nConnection: close\r\nContent-Length: {}\r\n\r\n{}",
        body.len(),
        if request.starts_with("HEAD ") {
            ""
        } else {
            body
        },
    );
    requests.send(request.trim().to_string()).await.unwrap();
    let _ = stream.write_all(response.as_bytes()).await;
    let _ = stream.shutdown().await;
}

#[test]
fn invalid_endpoints_fail_without_falling_back_or_exposing_credentials() {
    let settings = ConnectionSettings::default();
    for uri in [
        "",
        "https://",
        "https:///missing",
        "https://host/path",
        "https://host?token=fixture",
        "https://host/#fragment",
        "https://user:fixture-password@host",
        "https://host:99999",
        "https://host:",
        "ssh://host",
        "unix://relative/docker.sock",
        "http://host\nheader",
    ] {
        assert!(
            connect_with_settings(uri, &settings).is_err(),
            "must reject {uri:?}"
        );
        assert!(
            configure_command_with_settings(&mut Command::new("docker"), uri, &settings).is_err()
        );
    }
    assert_eq!(
        display_docker_host("https://user:fixture-password@host"),
        "<invalid Docker endpoint>"
    );
}

#[test]
fn network_endpoints_preserve_explicit_ports_and_resolve_protocol_defaults() {
    for (uri, tls_for_tcp, expected, encrypted) in [
        ("http://localhost", false, "localhost:80", false),
        ("https://localhost/", false, "localhost:443", true),
        ("tcp://localhost", false, "localhost:2375", false),
        ("tcp://localhost", true, "localhost:2376", true),
        ("https://[::1]/", false, "[::1]:443", true),
        ("http://[::1]:1234", true, "[::1]:1234", false),
        ("https://localhost:1234", false, "localhost:1234", true),
    ] {
        let Endpoint::Network { address, tls } = parse_endpoint(uri, tls_for_tcp).unwrap() else {
            panic!("network endpoint expected");
        };
        assert_eq!(address, expected);
        assert_eq!(tls, encrypted);
    }
}

#[test]
fn docker_tls_environment_uses_standard_directory_precedence_and_never_disables_https() {
    let settings = ConnectionSettings::from_lookup(|name| match name {
        "DOCKER_TLS_VERIFY" => Some("0".into()),
        "DOCKER_CERT_PATH" => Some("certs".into()),
        "DOCKER_CONFIG" => Some("other-config".into()),
        "HOME" => Some("/home/fixture".into()),
        _ => None,
    });
    assert!(settings.tls_for_tcp);
    assert_eq!(
        settings.certificates().unwrap().ca,
        std::env::current_dir().unwrap().join("certs/ca.pem")
    );
    let settings = ConnectionSettings::from_lookup(|name| match name {
        "DOCKER_CERT_PATH" => Some("".into()),
        "DOCKER_CONFIG" => Some("/fixture/docker-config".into()),
        _ => None,
    });
    assert_eq!(
        settings.certificates().unwrap().ca,
        Path::new("/fixture/docker-config/ca.pem")
    );
    let settings =
        ConnectionSettings::from_lookup(|name| (name == "HOME").then(|| "/home/fixture".into()));
    assert_eq!(
        settings.certificates().unwrap().ca,
        Path::new("/home/fixture/.docker/ca.pem")
    );
    assert!(matches!(
        parse_endpoint("https://localhost", false).unwrap(),
        Endpoint::Network { tls: true, .. }
    ));
}

#[test]
fn missing_invalid_and_mismatched_tls_files_fail_before_using_a_client() {
    assert!(connect_with_settings("https://localhost:9", &ConnectionSettings::default()).is_err());
    for case in [
        "missing-key",
        "nonregular-key",
        "missing-ca",
        "empty-ca",
        "invalid-ca",
        "missing-cert",
        "empty-cert",
        "invalid-key",
        "mismatched-key",
    ] {
        let fixture = TlsFixture::new(false);
        let path = &fixture.directory.0;
        match case {
            "missing-key" => std::fs::remove_file(path.join("key.pem")).unwrap(),
            "nonregular-key" => {
                std::fs::remove_file(path.join("key.pem")).unwrap();
                std::fs::create_dir(path.join("key.pem")).unwrap();
            }
            "missing-ca" => std::fs::remove_file(path.join("ca.pem")).unwrap(),
            "empty-ca" => std::fs::write(path.join("ca.pem"), "").unwrap(),
            "invalid-ca" => std::fs::write(
                path.join("ca.pem"),
                "-----BEGIN CERTIFICATE-----\nAAAA\n-----END CERTIFICATE-----\n",
            )
            .unwrap(),
            "missing-cert" => std::fs::remove_file(path.join("cert.pem")).unwrap(),
            "empty-cert" => std::fs::write(path.join("cert.pem"), "").unwrap(),
            "invalid-key" => std::fs::write(path.join("key.pem"), "not a private key").unwrap(),
            "mismatched-key" => std::fs::write(
                path.join("key.pem"),
                KeyPair::generate().unwrap().serialize_pem(),
            )
            .unwrap(),
            _ => unreachable!(),
        }
        let error = connect_with_settings("https://localhost:9", &fixture.settings())
            .err()
            .expect(case);
        assert!(error.contains("TLS"), "{case}: {error}");
        assert!(
            !error.contains("-----BEGIN"),
            "credentials must never be echoed"
        );
        assert!(
            configure_command_with_settings(
                &mut Command::new("docker"),
                "https://localhost:9",
                &fixture.settings()
            )
            .is_err()
        );
    }
}

#[tokio::test]
async fn https_and_verified_tcp_reach_the_selected_mutual_tls_daemon() {
    let fixture = TlsFixture::new(false);
    let mut server = TestServer::start(Some(fixture.server_config())).await;
    let mut settings = fixture.settings();
    for scheme in ["https", "tcp"] {
        settings.tls_for_tcp = scheme == "tcp";
        let client = connect_with_settings(&server.uri(scheme, "localhost"), &settings).unwrap();
        let version = tokio::time::timeout(Duration::from_secs(2), client.version())
            .await
            .unwrap()
            .unwrap();
        assert_eq!(version.version.as_deref(), Some("dockenk-endpoint-fixture"));
        server.expect_request("/version").await;
    }
}

#[tokio::test]
async fn https_rejects_untrusted_ca_wrong_hostname_and_expired_certificates() {
    for case in ["untrusted-ca", "wrong-hostname", "expired"] {
        let fixture = TlsFixture::new(case == "expired");
        let mut server = TestServer::start(Some(fixture.server_config())).await;
        if case == "untrusted-ca" {
            let other = TlsFixture::new(false);
            std::fs::write(fixture.directory.0.join("ca.pem"), other.ca.pem()).unwrap();
        }
        let hostname = if case == "wrong-hostname" {
            "127.0.0.1"
        } else {
            "localhost"
        };
        let client =
            connect_with_settings(&server.uri("https", hostname), &fixture.settings()).unwrap();
        let error = tokio::time::timeout(Duration::from_secs(2), client.version())
            .await
            .unwrap()
            .expect_err(case);
        let message = super::super::docker_connection_error(error);
        assert!(
            message.to_lowercase().contains("certificate"),
            "{case}: {message}"
        );
        assert!(
            server.requests.try_recv().is_err(),
            "{case}: no HTTP payload may pass a failed TLS handshake"
        );
    }
}

fn isolated_cli(
    uri: &str,
    settings: &ConnectionSettings,
    decoy: &TestServer,
) -> tokio::process::Command {
    let mut command = tokio::process::Command::new("docker");
    command
        .env("DOCKER_HOST", decoy.uri("http", "127.0.0.1"))
        .env("DOCKER_CONTEXT", "dockenk-unwanted-context")
        .env("DOCKER_TLS_VERIFY", "0")
        .env("DOCKER_TLS", "1")
        .env("DOCKER_CERT_PATH", "/nonexistent/dockenk-decoy-certs")
        .stdin(std::process::Stdio::null())
        .kill_on_drop(true);
    configure_command_with_settings(command.as_std_mut(), uri, settings).unwrap();
    command
}

async fn cli_output(command: &mut tokio::process::Command) -> std::process::Output {
    tokio::time::timeout(Duration::from_secs(3), command.output())
        .await
        .expect("Docker CLI must finish promptly")
        .expect("Docker CLI is installed")
}

#[tokio::test]
#[ignore = "requires Docker CLI and Compose plugin; Linux CI runs this explicitly"]
async fn docker_cli_and_compose_use_the_selected_https_daemon_despite_ambient_context() {
    let fixture = TlsFixture::new(false);
    let mut server = TestServer::start(Some(fixture.server_config())).await;
    let mut decoy = TestServer::start(None).await;
    let mut settings = fixture.settings();
    // Use relative certificate configuration, then run Compose in another directory.
    let cwd = std::env::current_dir().unwrap();
    let mut relative = PathBuf::new();
    for component in cwd.components() {
        if matches!(component, std::path::Component::Normal(_)) {
            relative.push("..");
        }
    }
    relative.push(fixture.directory.0.strip_prefix("/").unwrap());
    settings.cert_directory = Some(relative);
    let uri = server.uri("https", "localhost");
    let output = cli_output(isolated_cli(&uri, &settings, &decoy).args([
        "version",
        "--format",
        "{{.Server.Version}}",
    ]))
    .await;
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(
        String::from_utf8_lossy(&output.stdout).trim(),
        "dockenk-endpoint-fixture"
    );
    server.expect_request("/version").await;
    let output = cli_output(
        isolated_cli(&uri, &settings, &decoy)
            .current_dir(&fixture.directory.0)
            .args([
                "compose",
                "--project-name",
                "dockenk-endpoint-test",
                "ps",
                "--format",
                "json",
            ]),
    )
    .await;
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    server.expect_request("/containers/json").await;
    assert!(
        decoy.requests.try_recv().is_err(),
        "ambient host must receive no requests"
    );
}

#[tokio::test]
#[ignore = "requires Docker CLI; Linux CI runs this explicitly"]
async fn docker_cli_keeps_http_explicit_and_refuses_unverified_https() {
    let mut server = TestServer::start(None).await;
    let mut decoy = TestServer::start(None).await;
    let output = cli_output(
        isolated_cli(
            &server.uri("http", "127.0.0.1"),
            &ConnectionSettings::default(),
            &decoy,
        )
        .args(["version", "--format", "{{.Server.Version}}"]),
    )
    .await;
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(
        String::from_utf8_lossy(&output.stdout).trim(),
        "dockenk-endpoint-fixture"
    );
    server.expect_request("/version").await;
    let fixture = TlsFixture::new(false);
    let mut server = TestServer::start(Some(fixture.server_config())).await;
    let output = cli_output(
        isolated_cli(
            &server.uri("https", "127.0.0.1"),
            &fixture.settings(),
            &decoy,
        )
        .args(["version", "--format", "{{.Server.Version}}"]),
    )
    .await;
    assert!(
        !output.status.success(),
        "Docker CLI must reject a hostname mismatch"
    );
    assert!(
        server.requests.try_recv().is_err(),
        "no API request after failed verification"
    );
    assert!(
        decoy.requests.try_recv().is_err(),
        "no fallback to ambient Docker host"
    );
}
