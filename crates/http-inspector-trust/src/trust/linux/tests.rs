use std::error::Error;

use std::fs;

use super::{CaTrustError, CaTrustStatus, PlatformStore, nickname};
use crate::ca::CaInfo;
use crate::trust::{CaTrustStore, public_certificate};

#[test]
fn trust_listing_requires_an_exact_nickname_and_ssl_authority_flag() {
    let entries = "Inspector 121  C,,\nInspector 12   u,C,C\nInspector 1\tCT,,\n";
    assert_eq!(super::ssl_trust(entries, "Inspector 1"), Some(true));
    assert_eq!(super::ssl_trust(entries, "Inspector 12"), Some(false));
    assert_eq!(super::ssl_trust(entries, "Inspector 121"), Some(true));
    assert_eq!(super::ssl_trust(entries, "Inspector 2"), None);
    assert_eq!(super::ssl_trust("Inspector 123 C,,", "Inspector 12"), None);
}

#[test]
fn selects_chromium_database_with_legacy_precedence() -> Result<(), Box<dyn Error>> {
    let home = tempfile::tempdir()?;
    assert_eq!(
        PlatformStore::for_user(home.path(), &home.path().join(".local/share")).location(),
        home.path().join(".local/share/pki/nssdb")
    );
    let data_home = home.path().join("custom-data");
    assert_eq!(
        PlatformStore::for_user(home.path(), &data_home).location(),
        data_home.join("pki/nssdb")
    );
    fs::create_dir_all(home.path().join(".pki/nssdb"))?;
    assert_eq!(
        PlatformStore::for_user(home.path(), &data_home).location(),
        home.path().join(".pki/nssdb")
    );
    Ok(())
}

#[tokio::test]
async fn registers_repairs_and_removes_only_this_installations_ca() -> Result<(), Box<dyn Error>> {
    let home = tempfile::tempdir()?;
    let ca = CaInfo::load_or_create(&home.path().join("ca"))?;
    let other_ca = CaInfo::load_or_create(&home.path().join("other-ca"))?;
    let store = CaTrustStore {
        platform: PlatformStore::for_user(home.path(), &home.path().join(".local/share")),
    };
    assert_eq!(store.status(&ca).await?, CaTrustStatus::NotInstalled);
    assert_eq!(store.remove(&ca).await?, CaTrustStatus::NotInstalled);
    assert!(!store.location().exists());
    assert_eq!(store.install(&other_ca).await?, CaTrustStatus::Trusted);
    assert_eq!(store.install(&ca).await?, CaTrustStatus::Trusted);
    assert_eq!(store.install(&ca).await?, CaTrustStatus::Trusted);

    let certificate = public_certificate(&ca)?;
    let nickname = nickname(&certificate);
    store
        .platform
        .run(&["-M", "-n", &nickname, "-t", ",,"], None)
        .await?;
    assert_eq!(store.status(&ca).await?, CaTrustStatus::Untrusted);
    assert_eq!(store.install(&ca).await?, CaTrustStatus::Trusted);
    store
        .platform
        .run(&["-V", "-n", &nickname, "-u", "L"], None)
        .await?;
    assert_eq!(store.remove(&ca).await?, CaTrustStatus::NotInstalled);
    assert_eq!(store.remove(&ca).await?, CaTrustStatus::NotInstalled);
    assert_eq!(store.status(&other_ca).await?, CaTrustStatus::Trusted);
    Ok(())
}

#[tokio::test]
async fn refuses_to_replace_or_delete_a_conflicting_entry() -> Result<(), Box<dyn Error>> {
    let home = tempfile::tempdir()?;
    let ca = CaInfo::load_or_create(&home.path().join("ca"))?;
    let other_ca = CaInfo::load_or_create(&home.path().join("other-ca"))?;
    let store = CaTrustStore {
        platform: PlatformStore::for_user(home.path(), &home.path().join(".local/share")),
    };
    let certificate = public_certificate(&ca)?;
    let other_certificate = public_certificate(&other_ca)?;
    fs::create_dir_all(store.location())?;
    store
        .platform
        .run(&["-N", "--empty-password"], None)
        .await?;
    let nickname = nickname(&certificate);
    store
        .platform
        .run(
            &["-A", "-n", &nickname, "-t", "C,,"],
            Some(other_certificate.as_ref()),
        )
        .await?;
    assert!(store.status(&ca).await.is_err());
    assert!(store.install(&ca).await.is_err());
    assert!(store.remove(&ca).await.is_err());
    let stored = store
        .platform
        .run(&["-L", "-n", &nickname, "-r"], None)
        .await?;
    assert_eq!(stored, other_certificate.as_ref());
    Ok(())
}

#[tokio::test]
async fn rejects_changed_or_key_bearing_public_certificate() -> Result<(), Box<dyn Error>> {
    let home = tempfile::tempdir()?;
    let ca = CaInfo::load_or_create(&home.path().join("ca"))?;
    let other_ca = CaInfo::load_or_create(&home.path().join("other-ca"))?;
    let original = fs::read_to_string(ca.certificate_path())?;
    fs::copy(other_ca.certificate_path(), ca.certificate_path())?;
    let store = CaTrustStore {
        platform: PlatformStore::for_user(home.path(), &home.path().join(".local/share")),
    };
    assert!(matches!(
        store.install(&ca).await,
        Err(CaTrustError::CertificateChanged)
    ));
    assert!(!store.location().exists());
    fs::write(
        ca.certificate_path(),
        format!("{original}\n-----BEGIN PRIVATE KEY-----\n"),
    )?;
    assert!(matches!(
        store.install(&ca).await,
        Err(CaTrustError::CertificateChanged)
    ));
    assert!(!store.location().exists());
    Ok(())
}

#[tokio::test]
async fn refuses_to_initialize_an_incomplete_database() -> Result<(), Box<dyn Error>> {
    let home = tempfile::tempdir()?;
    let ca = CaInfo::load_or_create(&home.path().join("ca"))?;
    let store = CaTrustStore {
        platform: PlatformStore::for_user(home.path(), &home.path().join(".local/share")),
    };
    fs::create_dir_all(store.location())?;
    fs::write(store.location().join("key4.db"), b"existing key database")?;
    assert!(store.install(&ca).await.is_err());
    assert_eq!(
        fs::read(store.location().join("key4.db"))?,
        b"existing key database"
    );
    assert!(!store.location().join("cert9.db").exists());
    Ok(())
}
