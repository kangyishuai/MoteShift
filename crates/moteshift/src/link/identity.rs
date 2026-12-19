use super::{INVALID, VERSION};
use crate::{storage::Result, tasks::digest};
use base64::{Engine, engine::general_purpose::STANDARD as B64};
use rustls::{
    ClientConfig, RootCertStore, ServerConfig,
    pki_types::{CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer},
    server::WebPkiClientVerifier,
};
use serde::{Deserialize, Serialize};
use std::sync::Arc;
use zeroize::{Zeroize, Zeroizing};

pub(super) const NAME: &str = "moteshift.invalid";
pub(super) const ALPN: &[u8] = b"moteshift/1";
const CREDENTIAL: &str = "本机配对凭据不可用，请检查系统凭据存储";

/// Public data only. Pre-authentication input cannot contain an action.
#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Card {
    version: u8,
    name: String,
    cert: String,
}
impl Card {
    fn valid_name(s: &str) -> bool {
        !s.trim().is_empty()
            && s.len() <= 48
            && s.chars().all(|c| c.is_alphanumeric() || " -_.".contains(c))
    }
    pub(super) fn check(&self) -> Result<CertificateDer<'static>> {
        if self.version != VERSION || !Self::valid_name(&self.name) || self.cert.len() > 1024 {
            return Err(INVALID);
        }
        let bytes = B64.decode(&self.cert).map_err(|_| INVALID)?;
        if B64.encode(&bytes) != self.cert {
            return Err(INVALID);
        }
        let cert = CertificateDer::from(bytes);
        RootCertStore::empty()
            .add(cert.clone())
            .map_err(|_| INVALID)?;
        Ok(cert)
    }
    /// Non-authoritative name supplied by the other user.
    pub fn name(&self) -> &str {
        &self.name
    }
    /// Compare the full SHA-256 certificate fingerprint on both displays.
    pub fn fingerprint(&self) -> Result<String> {
        use ring::digest::{SHA256, digest};
        let der = self.check()?;
        let bytes = digest(&SHA256, &der);
        Ok(bytes.as_ref().iter().map(|b| format!("{b:02X}")).collect())
    }
}

/// Per-pair identity. Never send or serialize this in a view model.
#[derive(Clone)]
pub struct Identity {
    card: Card,
    key: Arc<Zeroizing<Vec<u8>>>,
}
impl Identity {
    /// Issue a new device key only when starting a pairing ceremony.
    pub fn create(name: &str) -> Result<Self> {
        if !Card::valid_name(name) {
            return Err("请填写 1 至 48 字节的电脑别名，仅限文字、数字、空格、点、短横线和下划线");
        }
        let issued =
            rcgen::generate_simple_self_signed(vec![NAME.to_string()]).map_err(|_| CREDENTIAL)?;
        Ok(Self {
            card: Card {
                version: VERSION,
                name: name.to_string(),
                cert: B64.encode(issued.cert.der()),
            },
            key: Arc::new(Zeroizing::new(issued.signing_key.serialize_der())),
        })
    }
    /// No private key in this form.
    pub fn public(&self) -> Card {
        self.card.clone()
    }
    fn secret(&self) -> PrivateKeyDer<'static> {
        PrivatePkcs8KeyDer::from(self.key.as_slice().to_vec()).into()
    }
    /// The UI must display both complete fingerprints and require a local
    /// decision for this exact candidate. An IP address never grants trust.
    pub(super) fn trust(&self, other: Card, confirmed: &str) -> Result<Pair> {
        if self.card.cert == other.cert || other.fingerprint()? != confirmed {
            return Err(INVALID);
        }
        Pair::build(self.clone(), other)
    }
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Vault {
    own: Card,
    other: Card,
    key: String,
}
impl Drop for Vault {
    fn drop(&mut self) {
        self.key.zeroize();
    }
}

/// TLS configuration for one approved peer. No ticket resumption or early data.
#[derive(Clone)]
pub struct Pair {
    local: Identity,
    peer: Card,
    pub(super) client: Arc<ClientConfig>,
    pub(super) server: Arc<ServerConfig>,
    pub(super) pinned: CertificateDer<'static>,
}
impl Pair {
    fn build(local: Identity, peer: Card) -> Result<Self> {
        let own = local.card.check()?;
        let pinned = peer.check()?;
        if pinned == own {
            return Err(INVALID);
        }
        let mut roots = RootCertStore::empty();
        roots.add(pinned.clone()).map_err(|_| INVALID)?;
        let provider = Arc::new(rustls::crypto::aws_lc_rs::default_provider());
        let verifier =
            WebPkiClientVerifier::builder_with_provider(Arc::new(roots.clone()), provider.clone())
                .build()
                .map_err(|_| INVALID)?;
        let versions = [&rustls::version::TLS13];
        let mut server = ServerConfig::builder_with_provider(provider.clone())
            .with_protocol_versions(&versions)
            .map_err(|_| INVALID)?
            .with_client_cert_verifier(verifier)
            .with_single_cert(vec![own.clone()], local.secret())
            .map_err(|_| CREDENTIAL)?;
        server.alpn_protocols = vec![ALPN.to_vec()];
        server.send_tls13_tickets = 0;
        server.max_early_data_size = 0;
        let mut client = ClientConfig::builder_with_provider(provider)
            .with_protocol_versions(&versions)
            .map_err(|_| INVALID)?
            .with_root_certificates(roots)
            .with_client_auth_cert(vec![own], local.secret())
            .map_err(|_| CREDENTIAL)?;
        client.alpn_protocols = vec![ALPN.to_vec()];
        client.resumption = rustls::client::Resumption::disabled();
        client.enable_early_data = false;
        Ok(Self {
            local,
            peer,
            client: Arc::new(client),
            server: Arc::new(server),
            pinned,
        })
    }

    /// Dedicated key in the local OS credential vault, separate from service endpoints.
    pub fn slot() -> String {
        digest("MoteShift/paired-identity/v1")
    }
    /// Bound peer label, used only after the certificate has been approved.
    pub fn peer(&self) -> &Card {
        &self.peer
    }
    /// Own public label.
    pub fn local(&self) -> &Card {
        &self.local.card
    }

    /// The encoded identity contains a private key. Pass it to the native
    /// credential manager only. Never put it into JSON sent to the WebView.
    pub fn seal_for_vault(&self) -> Result<Zeroizing<String>> {
        let record = Vault {
            own: self.local.card.clone(),
            other: self.peer.clone(),
            key: B64.encode(self.local.key.as_slice()),
        };
        let data = Zeroizing::new(serde_json::to_string(&record).map_err(|_| CREDENTIAL)?);
        if data.len() > 2400 {
            return Err(CREDENTIAL);
        }
        Ok(data)
    }

    /// Restores identity only, never a listener, a connection or a grant.
    pub fn from_vault(data: &str) -> Result<Self> {
        if data.len() > 2400 {
            return Err(CREDENTIAL);
        }
        let record: Vault = serde_json::from_str(data).map_err(|_| CREDENTIAL)?;
        let local = Identity {
            card: record.own.clone(),
            key: Arc::new(Zeroizing::new(
                B64.decode(&record.key).map_err(|_| CREDENTIAL)?,
            )),
        };
        Self::build(local, record.other.clone())
    }
}
