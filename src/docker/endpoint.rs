use std::borrow::Cow;
use std::ffi::OsString;
use std::fs::File;
use std::io::BufReader;
use std::os::unix::fs::FileTypeExt;
use std::path::{Path, PathBuf};
use std::process::Command;

use bollard::{API_DEFAULT_VERSION, Docker};
use rustls::pki_types::CertificateDer;

#[derive(Default)]
struct ConnectionSettings {
    tls_for_tcp: bool,
    cert_directory: Option<PathBuf>,
}

impl ConnectionSettings {
    fn from_env() -> Self {
        Self::from_lookup(|name| std::env::var_os(name))
    }

    fn from_lookup(mut lookup: impl FnMut(&str) -> Option<OsString>) -> Self {
        let tls_for_tcp = ["DOCKER_TLS_VERIFY", "DOCKER_TLS"]
            .iter()
            .any(|name| lookup(name).is_some_and(|value| !value.is_empty()));
        let cert_directory = lookup("DOCKER_CERT_PATH")
            .filter(|value| !value.is_empty())
            .or_else(|| lookup("DOCKER_CONFIG").filter(|value| !value.is_empty()))
            .map(PathBuf::from)
            .or_else(|| {
                lookup("HOME")
                    .filter(|value| !value.is_empty())
                    .map(|home| PathBuf::from(home).join(".docker"))
            });
        Self {
            tls_for_tcp,
            cert_directory,
        }
    }

    fn certificates(&self) -> Result<TlsCertificates, String> {
        let directory = self.cert_directory.as_ref().ok_or_else(|| {
            "Cannot locate Docker TLS certificates; set DOCKER_CERT_PATH, DOCKER_CONFIG, or HOME"
                .to_string()
        })?;
        // Compose changes its working directory; both transports must use the same files.
        let directory = if directory.is_absolute() {
            directory.clone()
        } else {
            std::env::current_dir()
                .map_err(|err| format!("Cannot resolve Docker TLS certificate directory: {err}"))?
                .join(directory)
        };
        Ok(TlsCertificates {
            ca: directory.join("ca.pem"),
            certificate: directory.join("cert.pem"),
            key: directory.join("key.pem"),
        })
    }
}

enum Endpoint<'a> {
    Unix(&'a str),
    Network { address: Cow<'a, str>, tls: bool },
}

fn parse_endpoint(uri: &str, tls_for_tcp: bool) -> Result<Endpoint<'_>, String> {
    let uri = uri.trim();
    if uri.chars().any(char::is_control) {
        return Err("Docker endpoint must not contain control characters".to_string());
    }
    if let Some(path) = uri
        .strip_prefix("unix://")
        .or_else(|| uri.starts_with('/').then_some(uri))
    {
        if !Path::new(path).is_absolute() {
            return Err("Unix Docker socket path must be absolute".to_string());
        }
        return Ok(Endpoint::Unix(path));
    }

    let Some((scheme, rest)) = uri.split_once("://") else {
        return Err("Docker endpoint requires unix://, http://, https://, or tcp://".to_string());
    };
    let (tls, default_port) = match scheme {
        "http" => (false, 80),
        "https" => (true, 443),
        "tcp" if tls_for_tcp => (true, 2376),
        "tcp" => (false, 2375),
        _ => {
            return Err(
                "Unsupported Docker endpoint scheme (expected unix://, http://, https://, or tcp://)"
                    .to_string(),
            );
        }
    };
    let parsed = uri
        .parse::<http::Uri>()
        .map_err(|_| "Invalid Docker network endpoint URI".to_string())?;
    let authority = parsed
        .authority()
        .filter(|authority| !authority.host().is_empty())
        .ok_or_else(|| "Docker network endpoint requires a hostname".to_string())?;
    if authority.as_str().contains('@') {
        return Err("Docker endpoint must not contain user information or credentials".to_string());
    }
    if rest.contains(['?', '#']) || !matches!(parsed.path(), "" | "/") {
        return Err("Docker endpoint must contain only a hostname and optional port".to_string());
    }
    if authority.as_str().ends_with(':')
        || (authority.port().is_some() && authority.port_u16().is_none())
    {
        return Err("Docker endpoint has an invalid port".to_string());
    }
    // Spell out default ports: Docker CLI's tcp:// defaults differ from HTTP(S).
    let address = if authority.port_u16().is_some() {
        Cow::Borrowed(rest.strip_suffix('/').unwrap_or(rest))
    } else {
        Cow::Owned(format!("{authority}:{default_port}"))
    };
    Ok(Endpoint::Network { address, tls })
}

pub(super) fn display_docker_host(uri: &str) -> String {
    match parse_endpoint(uri, ConnectionSettings::from_env().tls_for_tcp) {
        Ok(Endpoint::Unix(path)) => format!("unix://{path}"),
        Ok(Endpoint::Network { address, tls }) => {
            format!("{}://{address}", if tls { "https" } else { "http" })
        }
        // Invalid userinfo/query strings may contain credentials; never put them in the TUI.
        Err(_) => "<invalid Docker endpoint>".to_string(),
    }
}

struct TlsCertificates {
    ca: PathBuf,
    certificate: PathBuf,
    key: PathBuf,
}

fn open_pem(path: &Path) -> Result<BufReader<File>, String> {
    let metadata = std::fs::metadata(path)
        .map_err(|err| format!("Cannot access Docker TLS file '{}': {err}", path.display()))?;
    if !metadata.is_file() {
        return Err(format!(
            "Docker TLS file '{}' must be a regular file",
            path.display()
        ));
    }
    File::open(path)
        .map(BufReader::new)
        .map_err(|err| format!("Cannot open Docker TLS file '{}': {err}", path.display()))
}

fn read_certificates(path: &Path) -> Result<Vec<CertificateDer<'static>>, String> {
    let certificates = rustls_pemfile::certs(&mut open_pem(path)?)
        .collect::<Result<Vec<_>, _>>()
        .map_err(|_| {
            format!(
                "Invalid PEM certificate in Docker TLS file '{}'",
                path.display()
            )
        })?;
    if certificates.is_empty() {
        return Err(format!(
            "Docker TLS file '{}' must contain a PEM certificate",
            path.display()
        ));
    }
    Ok(certificates)
}

impl TlsCertificates {
    fn validate(&self) -> Result<(), String> {
        // Bollard defers reading client keys and silently ignores unusable CA entries.
        // Reject invalid configuration before publishing a client or spawning Compose.
        let mut roots = rustls::RootCertStore::empty();
        for certificate in read_certificates(&self.ca)? {
            roots.add(certificate).map_err(|err| {
                format!(
                    "Invalid Docker TLS CA certificate '{}': {err}",
                    self.ca.display()
                )
            })?;
        }
        let certificates = read_certificates(&self.certificate)?;
        let key = rustls_pemfile::private_key(&mut open_pem(&self.key)?)
            .map_err(|_| "Invalid PEM Docker TLS private key".to_string())?
            .ok_or_else(|| "Docker TLS key.pem must contain a PEM private key".to_string())?;
        rustls::sign::CertifiedKey::from_der(
            certificates,
            key,
            rustls::ClientConfig::builder().crypto_provider(),
        )
        .map_err(|err| format!("Invalid Docker TLS client certificate/key pair: {err}"))?;
        Ok(())
    }
}

pub(super) fn connect_docker_endpoint(uri: &str) -> Result<Docker, String> {
    connect_with_settings(uri, &ConnectionSettings::from_env())
}

fn connect_with_settings(uri: &str, settings: &ConnectionSettings) -> Result<Docker, String> {
    match parse_endpoint(uri, settings.tls_for_tcp)? {
        Endpoint::Unix(path) => {
            let metadata = std::fs::metadata(path)
                .map_err(|err| format!("Cannot access Docker socket '{path}': {err}"))?;
            if !metadata.file_type().is_socket() {
                return Err(format!(
                    "Docker endpoint '{path}' is not a Unix domain socket"
                ));
            }
            Docker::connect_with_unix(path, 120, API_DEFAULT_VERSION)
                .map_err(|err| format!("Failed to initialize Unix Docker client: {err}"))
        }
        Endpoint::Network { address, tls: true } => {
            let certificates = settings.certificates()?;
            certificates.validate()?;
            Docker::connect_with_ssl(
                &address,
                &certificates.key,
                &certificates.certificate,
                &certificates.ca,
                120,
                API_DEFAULT_VERSION,
            )
            .map_err(|err| format!("Failed to initialize HTTPS Docker client: {err}"))
        }
        Endpoint::Network {
            address,
            tls: false,
        } => Docker::connect_with_http(&address, 120, API_DEFAULT_VERSION)
            .map_err(|err| format!("Failed to initialize HTTP Docker client: {err}")),
    }
}

pub(super) fn configure_docker_command(command: &mut Command, uri: &str) -> Result<(), String> {
    configure_command_with_settings(command, uri, &ConnectionSettings::from_env())
}

fn configure_command_with_settings(
    command: &mut Command,
    uri: &str,
    settings: &ConnectionSettings,
) -> Result<(), String> {
    let endpoint = parse_endpoint(uri, settings.tls_for_tcp)?;
    let tls = matches!(endpoint, Endpoint::Network { tls: true, .. });
    let certificates = if tls {
        let certificates = settings.certificates()?;
        certificates.validate()?;
        Some(certificates)
    } else {
        None
    };
    for name in [
        "DOCKER_HOST",
        "DOCKER_CONTEXT",
        "DOCKER_TLS",
        "DOCKER_TLS_VERIFY",
        "DOCKER_CERT_PATH",
    ] {
        command.env_remove(name);
    }
    command.arg("--host");
    match endpoint {
        Endpoint::Unix(path) => command.arg(format!("unix://{path}")),
        Endpoint::Network { address, .. } => command.arg(format!("tcp://{address}")),
    };
    if let Some(certificates) = certificates {
        command
            .arg("--tlsverify")
            .arg("--tlscacert")
            .arg(certificates.ca)
            .arg("--tlscert")
            .arg(certificates.certificate)
            .arg("--tlskey")
            .arg(certificates.key);
    } else {
        // Even --tlsverify=false enables TLS in Docker CLI; remove its env instead.
        command.arg("--tls=false");
    }
    Ok(())
}

#[cfg(test)]
mod tests;
