//! mTLS: when a client CA is configured, the handshake requires a client
//! certificate chaining to it. Certificates are generated with the openssl
//! CLI (present on CI runners and most dev machines).

use kasitek_execution_core::{Engine, SystemClock};
use kasitek_execution_server::{app, mtls_rustls_config, AppState, ServerConfig, ServerStore};
use kasitek_execution_store_sqlite::SqliteStore;
use std::path::Path;
use std::process::Command;
use tempfile::tempdir;
use tokio::net::TcpListener;

fn openssl(dir: &Path, args: &[&str]) {
    let output = Command::new("openssl")
        .args(args)
        .current_dir(dir)
        .output()
        .expect("run openssl");
    assert!(
        output.status.success(),
        "openssl {args:?} failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
}

struct Certs {
    server_cert_pem: Vec<u8>,
    server_key_pem: Vec<u8>,
    ca_pem: Vec<u8>,
    client_cert_pem: Vec<u8>,
    client_key_pem: Vec<u8>,
    rogue_client_cert_pem: Vec<u8>,
    rogue_client_key_pem: Vec<u8>,
}

fn generate_certs(dir: &Path) -> Certs {
    // CA
    openssl(
        dir,
        &[
            "req",
            "-x509",
            "-newkey",
            "rsa:2048",
            "-keyout",
            "ca.key",
            "-out",
            "ca.crt",
            "-days",
            "2",
            "-nodes",
            "-subj",
            "/CN=Test CA",
            "-addext",
            "basicConstraints=critical,CA:TRUE",
        ],
    );
    // Server cert (SAN IP/DNS, serverAuth)
    std::fs::write(
        dir.join("server.ext"),
        "subjectAltName=IP:127.0.0.1,DNS:localhost\nextendedKeyUsage=serverAuth\n",
    )
    .expect("write ext");
    openssl(
        dir,
        &[
            "req",
            "-newkey",
            "rsa:2048",
            "-keyout",
            "server.key",
            "-out",
            "server.csr",
            "-nodes",
            "-subj",
            "/CN=localhost",
        ],
    );
    openssl(
        dir,
        &[
            "x509",
            "-req",
            "-in",
            "server.csr",
            "-CA",
            "ca.crt",
            "-CAkey",
            "ca.key",
            "-CAcreateserial",
            "-out",
            "server.crt",
            "-days",
            "2",
            "-extfile",
            "server.ext",
        ],
    );
    // Client cert (clientAuth), signed by the CA.
    std::fs::write(dir.join("client.ext"), "extendedKeyUsage=clientAuth\n").expect("write ext");
    openssl(
        dir,
        &[
            "req",
            "-newkey",
            "rsa:2048",
            "-keyout",
            "client.key",
            "-out",
            "client.csr",
            "-nodes",
            "-subj",
            "/CN=worker-1",
        ],
    );
    openssl(
        dir,
        &[
            "x509",
            "-req",
            "-in",
            "client.csr",
            "-CA",
            "ca.crt",
            "-CAkey",
            "ca.key",
            "-CAcreateserial",
            "-out",
            "client.crt",
            "-days",
            "2",
            "-extfile",
            "client.ext",
        ],
    );
    // Rogue CA + client cert signed by it.
    openssl(
        dir,
        &[
            "req",
            "-x509",
            "-newkey",
            "rsa:2048",
            "-keyout",
            "rogue-ca.key",
            "-out",
            "rogue-ca.crt",
            "-days",
            "2",
            "-nodes",
            "-subj",
            "/CN=Rogue CA",
            "-addext",
            "basicConstraints=critical,CA:TRUE",
        ],
    );
    openssl(
        dir,
        &[
            "req",
            "-newkey",
            "rsa:2048",
            "-keyout",
            "rogue.key",
            "-out",
            "rogue.csr",
            "-nodes",
            "-subj",
            "/CN=worker-rogue",
        ],
    );
    openssl(
        dir,
        &[
            "x509",
            "-req",
            "-in",
            "rogue.csr",
            "-CA",
            "rogue-ca.crt",
            "-CAkey",
            "rogue-ca.key",
            "-CAcreateserial",
            "-out",
            "rogue.crt",
            "-days",
            "2",
            "-extfile",
            "client.ext",
        ],
    );

    let read = |name: &str| std::fs::read(dir.join(name)).expect("read cert file");
    Certs {
        server_cert_pem: read("server.crt"),
        server_key_pem: read("server.key"),
        ca_pem: read("ca.crt"),
        client_cert_pem: read("client.crt"),
        client_key_pem: read("client.key"),
        rogue_client_cert_pem: read("rogue.crt"),
        rogue_client_key_pem: read("rogue.key"),
    }
}

fn combined(cert: &[u8], key: &[u8]) -> Vec<u8> {
    let mut out = cert.to_vec();
    out.extend_from_slice(key);
    out
}

#[tokio::test]
async fn mtls_requires_client_certificate_from_configured_ca() {
    let dir = tempdir().expect("tempdir");
    let certs = generate_certs(dir.path());

    let config = mtls_rustls_config(&certs.server_cert_pem, &certs.server_key_pem, &certs.ca_pem)
        .expect("mtls config");

    let store = SqliteStore::in_memory().expect("store");
    let engine = Engine::new(ServerStore::Sqlite(store), Box::new(SystemClock));
    let state = AppState::new(engine, ServerConfig::default()).expect("state");
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
    let address = listener.local_addr().expect("address");
    drop(listener);
    let handle = tokio::spawn(async move {
        axum_server::bind_rustls(address, config)
            .serve(app(state).into_make_service())
            .await
            .expect("serve");
    });

    let url = format!("https://127.0.0.1:{}/v1/protocol", address.port());

    // No client certificate -> handshake failure.
    let anonymous = reqwest::Client::builder()
        .use_rustls_tls()
        .danger_accept_invalid_certs(true)
        .build()
        .expect("anonymous client");
    assert!(anonymous.get(&url).send().await.is_err());

    // Certificate from a different CA -> handshake failure.
    let rogue_identity = reqwest::Identity::from_pem(&combined(
        &certs.rogue_client_cert_pem,
        &certs.rogue_client_key_pem,
    ))
    .expect("rogue identity");
    let rogue = reqwest::Client::builder()
        .use_rustls_tls()
        .identity(rogue_identity)
        .danger_accept_invalid_certs(true)
        .build()
        .expect("rogue client");
    assert!(rogue.get(&url).send().await.is_err());

    // Certificate issued by the configured CA -> request succeeds.
    let identity =
        reqwest::Identity::from_pem(&combined(&certs.client_cert_pem, &certs.client_key_pem))
            .expect("client identity");
    let valid = reqwest::Client::builder()
        .use_rustls_tls()
        .identity(identity)
        .danger_accept_invalid_certs(true)
        .build()
        .expect("valid client");
    let response = valid.get(&url).send().await.expect("mtls request");
    assert_eq!(response.status(), 200);
    let body: serde_json::Value = response.json().await.expect("protocol json");
    assert_eq!(body["preferred_version"], 1);

    handle.abort();
}
