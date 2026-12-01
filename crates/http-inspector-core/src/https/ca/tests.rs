use std::error::Error;
use std::ffi::OsString;

use super::*;
use http_inspector_settings::paths;

#[test]
fn public_loader_reads_only_the_certificate_and_never_creates_a_ca() -> Result<(), Box<dyn Error>> {
    let root = tempfile::tempdir()?;
    let directory = root.path().join("ca");
    let missing = CaInfo::load_public(&directory);
    assert!(matches!(
        missing,
        Err(HttpsSetupError::MissingCertificate(_))
    ));
    assert!(!directory.exists(), "the public loader created files");

    let created = CaInfo::load_or_create(&directory)?;
    let identity = directory.join(IDENTITY_FILE);
    // An unreadable identity does not matter: it is never opened.
    fs::set_permissions(&identity, fs::Permissions::from_mode(0o000))?;
    assert_eq!(CaInfo::load_public(&directory)?, created);
    fs::remove_file(&identity)?;
    let entries = fs::read_dir(&directory)?.count();
    assert_eq!(CaInfo::load_public(&directory)?, created);
    assert_eq!(fs::read_dir(&directory)?.count(), entries);
    assert!(!identity.exists());
    Ok(())
}

#[test]
fn ca_identity_survives_restart_with_private_permissions() -> Result<(), HttpsSetupError> {
    let directory = tempfile::tempdir().map_err(|source| HttpsSetupError::Io {
        operation: "create test directory",
        path: PathBuf::from("temporary directory"),
        source,
    })?;
    fs::set_permissions(directory.path(), fs::Permissions::from_mode(0o700)).map_err(|source| {
        HttpsSetupError::Io {
            operation: "set test directory permissions on",
            path: directory.path().to_owned(),
            source,
        }
    })?;

    let first = CertificateAuthority::load_or_create(directory.path())?;
    let second = CertificateAuthority::load_or_create(directory.path())?;
    assert_eq!(
        first.info.fingerprint_sha256,
        second.info.fingerprint_sha256
    );
    let metadata = fs::metadata(directory.path().join(IDENTITY_FILE)).map_err(|source| {
        HttpsSetupError::Io {
            operation: "inspect",
            path: directory.path().join(IDENTITY_FILE),
            source,
        }
    })?;
    assert_eq!(metadata.permissions().mode() & 0o777, 0o600);
    Ok(())
}

#[test]
fn loads_existing_ca_from_settings_ca_directory_unchanged() -> Result<(), Box<dyn Error>> {
    let root = tempfile::tempdir()?;
    let home = root.path().to_path_buf();
    let data_home = root.path().join("xdg-data");
    let ca_dir = paths::ca_directory(|name| match name {
        "HOME" => Some(OsString::from(&home)),
        "XDG_DATA_HOME" => Some(OsString::from(&data_home)),
        _ => None,
    })
    .ok_or("CA directory must resolve from absolute HOME/XDG_DATA_HOME")?;

    let first = CaInfo::load_or_create(&ca_dir)?;
    let public_pem_before = fs::read(first.certificate_path())?;
    let second = CaInfo::load_or_create(&ca_dir)?;
    let public_pem_after = fs::read(second.certificate_path())?;

    assert_eq!(first, second);
    assert_eq!(first.certificate_path(), ca_dir.join(CERTIFICATE_FILE));
    let now = std::time::SystemTime::now();
    assert!(first.valid_from() < now && now < first.valid_until());
    let lifetime = first
        .valid_until()
        .duration_since(first.valid_from())
        .map_err(|_| "validity must end after it starts")?;
    // Created one day back and valid for 1,825 days ahead.
    assert_eq!(lifetime.as_secs() / 86_400, 1_826);
    assert_eq!(public_pem_before, public_pem_after);
    assert!(
        public_pem_after
            .windows(b"-----BEGIN CERTIFICATE-----".len())
            .any(|window| window == b"-----BEGIN CERTIFICATE-----")
    );
    assert!(
        !public_pem_after
            .windows(b"PRIVATE KEY".len())
            .any(|window| window == b"PRIVATE KEY")
    );
    assert_eq!(fs::metadata(&ca_dir)?.permissions().mode() & 0o777, 0o700);
    assert_eq!(
        fs::metadata(ca_dir.join(IDENTITY_FILE))?
            .permissions()
            .mode()
            & 0o777,
        0o600
    );
    assert_eq!(
        fs::metadata(ca_dir.join(CERTIFICATE_FILE))?
            .permissions()
            .mode()
            & 0o777,
        0o644
    );
    Ok(())
}

#[test]
fn rejects_incomplete_ca_identity_without_overwriting() -> Result<(), Box<dyn Error>> {
    let root = tempfile::tempdir()?;
    let ca_dir = root.path().join("ca");
    let first = CaInfo::load_or_create(&ca_dir)?;
    fs::remove_file(first.certificate_path())?;

    assert!(matches!(
        CaInfo::load_or_create(&ca_dir),
        Err(HttpsSetupError::IncompleteIdentity(_))
    ));
    assert!(!first.certificate_path().exists());
    Ok(())
}
