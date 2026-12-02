//! Provisioning input validation for the private, explicitly selected board profile.
#![cfg(unix)]
#![allow(
    clippy::unwrap_used,
    reason = "Any fixture setup failure should fail the test"
)]
#[path = "../build/wearable_fixture.rs"]
mod fixture;
use std::{fs, os::unix::fs::PermissionsExt};

#[test]
fn rejects_public_or_in_tree_credentials_and_in_tree_artifacts() {
    let tmp = std::env::temp_dir().join(format!("fr29-credential-{}", std::process::id()));
    fs::create_dir(&tmp).unwrap();
    fs::set_permissions(&tmp, fs::Permissions::from_mode(0o700)).unwrap();
    let repo = tmp.join("repo");
    let out = tmp.join("private-build");
    fs::create_dir(&repo).unwrap();
    fs::create_dir(&out).unwrap();
    let path = tmp.join("test-device");
    fs::write(&path, [0x42; 38]).unwrap();
    fs::set_permissions(&path, fs::Permissions::from_mode(0o644)).unwrap();
    assert!(fixture::validate(&path, &out, &repo).is_err());
    fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).unwrap();
    assert!(fixture::validate(&path, &out, &repo).is_ok());
    assert!(fixture::validate(&path, &repo, &repo).is_err());
    let in_repo = repo.join("device");
    fs::copy(&path, &in_repo).unwrap();
    assert!(fixture::validate(&in_repo, &out, &repo).is_err());
    fs::write(&path, [0_u8; 38]).unwrap();
    assert!(fixture::validate(&path, &out, &repo).is_err());
    fs::write(&path, [0x42; 37]).unwrap();
    assert!(fixture::validate(&path, &out, &repo).is_err());
    fs::remove_dir_all(tmp).unwrap();
}
