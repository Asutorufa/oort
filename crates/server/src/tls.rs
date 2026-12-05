//! TLS settings and certificates for the listener: the user's PEM files, or a self-signed
//! certificate generated once and kept in `~/.oort/tls`.

use std::io::Write;
use std::path::{Path, PathBuf};
use std::str::FromStr;
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use rcgen::{CertificateParams, DnType, ExtendedKeyUsagePurpose, KeyPair, KeyUsagePurpose};
use tokio_rustls::TlsAcceptor;
use tokio_rustls::rustls::pki_types::pem::PemObject;
use tokio_rustls::rustls::pki_types::{CertificateDer, PrivateKeyDer};
use tokio_rustls::rustls::{self, crypto::aws_lc_rs};

const DAY: Duration = Duration::from_secs(24 * 60 * 60);
/// Apple platforms refuse server certificates valid for longer, even locally trusted ones.
const VALIDITY_DAYS: u32 = 825;
/// A generated certificate this close to expiry is issued again at startup.
const RENEW_BEFORE_DAYS: u32 = 30;

const CERT_FILE: &str = "cert.pem";
const KEY_FILE: &str = "key.pem";
/// Marks a certificate as generated here: its expiry, then one subject name per line.
const INFO_FILE: &str = "cert.info";

/// `OORT_TLS_MODE`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum TlsMode {
    /// Plain HTTP and HTTPS on the same port.
    #[default]
    Auto,
    /// HTTPS; plain HTTP requests are redirected to it.
    Required,
    /// Plain HTTP only.
    Off,
}

impl FromStr for TlsMode {
    type Err = String;

    fn from_str(s: &str) -> Result<Self, String> {
        match s.trim().to_ascii_lowercase().as_str() {
            "auto" => Ok(Self::Auto),
            "required" => Ok(Self::Required),
            "off" => Ok(Self::Off),
            other => Err(format!("expected auto, required or off, got `{other}`")),
        }
    }
}

#[derive(Debug, Clone, Default)]
pub struct TlsSettings {
    pub mode: TlsMode,
    /// `OORT_TLS_CERT`: PEM certificate chain.
    pub cert: Option<PathBuf>,
    /// `OORT_TLS_KEY`: PEM private key.
    pub key: Option<PathBuf>,
    /// `OORT_TLS_HOSTS`: extra names / addresses for the generated certificate.
    pub hosts: Vec<String>,
    /// Where the generated certificate is kept (`~/.oort/tls`).
    pub dir: Option<PathBuf>,
}

/// What the listener accepts.
#[derive(Clone)]
pub struct Protocols {
    pub(crate) tls: Option<TlsAcceptor>,
    pub(crate) tls_required: bool,
    pub(crate) handshake_timeout: Duration,
}

impl Protocols {
    /// Plain HTTP only.
    pub fn plain() -> Self {
        Self {
            tls: None,
            tls_required: false,
            handshake_timeout: Duration::from_secs(10),
        }
    }

    /// In `auto` mode a certificate that cannot be generated only disables HTTPS, so that a
    /// server without a writable home keeps working. Everything else that fails is an error.
    pub fn from_settings(settings: &TlsSettings) -> Result<Self, String> {
        let plain = Self::plain();
        if settings.mode == TlsMode::Off {
            return Ok(plain);
        }
        let tls_required = settings.mode == TlsMode::Required;
        let acceptor = match (&settings.cert, &settings.key) {
            (Some(cert), Some(key)) => acceptor(cert, key)?,
            (None, None) => match self_signed(settings) {
                Ok(acceptor) => acceptor,
                Err(e) if !tls_required => {
                    tracing::warn!(error = %e, "HTTPS disabled: no certificate");
                    return Ok(plain);
                }
                Err(e) => return Err(e),
            },
            _ => return Err("set both OORT_TLS_CERT and OORT_TLS_KEY, or neither".into()),
        };
        Ok(Self {
            tls: Some(acceptor),
            tls_required,
            ..plain
        })
    }

    /// How long a client may take to send its first bytes and finish the TLS handshake.
    pub fn with_handshake_timeout(mut self, timeout: Duration) -> Self {
        self.handshake_timeout = timeout;
        self
    }

    /// For the startup log.
    /// Every connection must use HTTPS (plain HTTP is refused).
    pub fn tls_required(&self) -> bool {
        self.tls_required
    }

    pub fn describe(&self) -> &'static str {
        match (&self.tls, self.tls_required) {
            (None, _) => "HTTP",
            (Some(_), false) => "HTTP + HTTPS",
            (Some(_), true) => "HTTPS; HTTP redirects",
        }
    }
}

fn acceptor(cert: &Path, key: &Path) -> Result<TlsAcceptor, String> {
    let at = |p: &Path, e: &dyn std::fmt::Display| format!("{}: {e}", p.display());
    let chain = CertificateDer::pem_file_iter(cert)
        .map_err(|e| at(cert, &e))?
        .collect::<Result<Vec<_>, _>>()
        .map_err(|e| at(cert, &e))?;
    if chain.is_empty() {
        return Err(at(cert, &"no certificate in the file"));
    }
    let private = PrivateKeyDer::from_pem_file(key).map_err(|e| at(key, &e))?;
    let mut config =
        rustls::ServerConfig::builder_with_provider(Arc::new(aws_lc_rs::default_provider()))
            .with_safe_default_protocol_versions()
            .map_err(|e| e.to_string())?
            .with_no_client_auth()
            .with_single_cert(chain, private)
            .map_err(|e| at(cert, &e))?;
    config.alpn_protocols = vec![b"h2".to_vec(), b"http/1.1".to_vec()];
    Ok(TlsAcceptor::from(Arc::new(config)))
}

/// Loads the generated certificate, creating or renewing it first when needed. A renewal keeps
/// the private key. Files without [`INFO_FILE`] were put there by the user and are left alone.
fn self_signed(settings: &TlsSettings) -> Result<TlsAcceptor, String> {
    let dir = settings
        .dir
        .as_deref()
        .ok_or("no home directory to keep the certificate in; set OORT_TLS_CERT / OORT_TLS_KEY")?;
    let cert = dir.join(CERT_FILE);
    let key = dir.join(KEY_FILE);
    let info = dir.join(INFO_FILE);

    let mut names: Vec<String> = ["localhost", "127.0.0.1", "::1"]
        .into_iter()
        .map(String::from)
        .chain(settings.hosts.iter().cloned())
        .collect();
    names.sort();
    names.dedup();

    let present = cert.exists() && key.exists();
    let current = match std::fs::read_to_string(&info) {
        Ok(text) => present && is_current(&text, &names),
        Err(_) => present,
    };
    if !current {
        generate(dir, &names).map_err(|e| format!("{}: {e}", dir.display()))?;
        tracing::info!(cert = %cert.display(), ?names, "generated a self-signed certificate");
    }
    restrict(&key).map_err(|e| format!("{}: {e}", key.display()))?;
    acceptor(&cert, &key)
}

fn unix_secs(t: SystemTime) -> u64 {
    t.duration_since(UNIX_EPOCH).unwrap_or_default().as_secs()
}

fn is_current(info: &str, names: &[String]) -> bool {
    let mut lines = info.lines();
    let Some(not_after) = lines.next().and_then(|l| l.parse::<u64>().ok()) else {
        return false;
    };
    not_after > unix_secs(SystemTime::now() + DAY * RENEW_BEFORE_DAYS)
        && lines.eq(names.iter().map(String::as_str))
}

fn generate(dir: &Path, names: &[String]) -> Result<(), Box<dyn std::error::Error>> {
    std::fs::create_dir_all(dir)?;
    let key_path = dir.join(KEY_FILE);
    let key = match std::fs::read_to_string(&key_path) {
        Ok(pem) => KeyPair::from_pem(&pem)?,
        // ECDSA P-256.
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => KeyPair::generate()?,
        Err(e) => return Err(e.into()),
    };
    let mut params = CertificateParams::new(names.to_vec())?;
    params.distinguished_name = Default::default();
    params
        .distinguished_name
        .push(DnType::CommonName, "Oort self-signed");
    params.key_usages = vec![KeyUsagePurpose::DigitalSignature];
    params.extended_key_usages = vec![ExtendedKeyUsagePurpose::ServerAuth];
    // Backdated a day for clients whose clock is behind.
    let not_before = SystemTime::now() - DAY;
    let not_after = not_before + DAY * VALIDITY_DAYS;
    params.not_before = not_before.into();
    params.not_after = not_after.into();
    let cert = params.self_signed(&key)?;

    write_private(&key_path, &key.serialize_pem())?;
    write_private(&dir.join(CERT_FILE), &cert.pem())?;
    let info = format!("{}\n{}\n", unix_secs(not_after), names.join("\n"));
    write_private(&dir.join(INFO_FILE), &info)?;
    Ok(())
}

/// Replaces `path` with a file only its owner can read (mode `0600` on Unix).
fn write_private(path: &Path, contents: &str) -> std::io::Result<()> {
    let tmp = path.with_extension(format!("tmp-{}", std::process::id()));
    let _ = std::fs::remove_file(&tmp);
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    options.open(&tmp)?.write_all(contents.as_bytes())?;
    std::fs::rename(&tmp, path)
}

fn restrict(path: &Path) -> std::io::Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if std::fs::metadata(path)?.permissions().mode() & 0o077 != 0 {
            std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600))?;
        }
    }
    #[cfg(not(unix))]
    let _ = path;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn settings(tag: &str) -> TlsSettings {
        let dir = std::env::temp_dir().join(format!("oort-tls-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        TlsSettings {
            dir: Some(dir),
            ..Default::default()
        }
    }

    fn read(s: &TlsSettings, name: &str) -> String {
        std::fs::read_to_string(s.dir.as_ref().unwrap().join(name)).unwrap()
    }

    #[test]
    fn mode_parses() {
        assert_eq!("Required".parse(), Ok(TlsMode::Required));
        assert_eq!("off".parse(), Ok(TlsMode::Off));
        assert!("on".parse::<TlsMode>().is_err());
    }

    #[test]
    fn generated_certificate_is_stable_and_follows_the_hosts() {
        let mut s = settings("stable");
        Protocols::from_settings(&s).unwrap();
        let (cert, key) = (read(&s, CERT_FILE), read(&s, KEY_FILE));
        Protocols::from_settings(&s).unwrap();
        assert_eq!(read(&s, CERT_FILE), cert, "kept across restarts");

        s.hosts = vec!["oort.lan".into(), "192.168.1.5".into()];
        Protocols::from_settings(&s).unwrap();
        assert_ne!(
            read(&s, CERT_FILE),
            cert,
            "new names need a new certificate"
        );
        assert_eq!(read(&s, KEY_FILE), key, "the key is kept");
        assert!(read(&s, INFO_FILE).contains("oort.lan"));

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let path = s.dir.as_ref().unwrap().join(KEY_FILE);
            let mode = std::fs::metadata(path).unwrap().permissions().mode();
            assert_eq!(mode & 0o777, 0o600);
        }
    }

    #[test]
    fn expiring_certificate_is_renewed() {
        let names = vec!["localhost".to_string()];
        let in_days = |d| unix_secs(SystemTime::now() + DAY * d);
        assert!(is_current(&format!("{}\nlocalhost\n", in_days(90)), &names));
        assert!(!is_current(&format!("{}\nlocalhost\n", in_days(7)), &names));
        assert!(!is_current("garbage", &names));
    }

    #[test]
    fn files_placed_by_the_user_are_not_overwritten() {
        let s = settings("user-files");
        Protocols::from_settings(&s).unwrap();
        let cert = read(&s, CERT_FILE);
        std::fs::remove_file(s.dir.as_ref().unwrap().join(INFO_FILE)).unwrap();
        let mut other = s.clone();
        other.hosts = vec!["oort.lan".into()];
        Protocols::from_settings(&other).unwrap();
        assert_eq!(read(&s, CERT_FILE), cert);
    }

    #[test]
    fn bad_settings() {
        let mut s = settings("bad");
        s.cert = Some("cert.pem".into());
        assert!(Protocols::from_settings(&s).is_err(), "key missing");
        s.key = Some("/nonexistent/key.pem".into());
        assert!(Protocols::from_settings(&s).is_err(), "unreadable files");

        // Nowhere to keep a certificate: HTTP only in auto mode, fatal when TLS is required.
        let mut s = TlsSettings::default();
        assert_eq!(Protocols::from_settings(&s).unwrap().describe(), "HTTP");
        s.mode = TlsMode::Required;
        assert!(Protocols::from_settings(&s).is_err());
        s.mode = TlsMode::Off;
        assert_eq!(Protocols::from_settings(&s).unwrap().describe(), "HTTP");
    }
}
