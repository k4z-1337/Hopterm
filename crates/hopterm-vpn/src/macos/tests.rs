use super::*;
use base64ct::{Base64, Encoding};
use sha2::{Digest, Sha256};
use std::os::unix::fs::{PermissionsExt, symlink};

fn public(seed: u8) -> Identity {
    Identity {
        wg: Base64::encode_string(&[seed; 32]),
        rp: Base64::encode_string(&vec![seed; hopterm_vpn::RP_BYTES]),
    }
}
#[test]
fn client_refuses_gateway_actions_and_noncanonical_paths() {
    let marker = format!("{}-{}", "3".repeat(32), "a".repeat(64));
    let (dest, digest) = request(&marker).unwrap();
    assert_eq!(digest, "a".repeat(64));
    assert_eq!(
        dest,
        PathBuf::from(format!("/private/tmp/hopterm-vpn-{}.json", "3".repeat(32)))
    );
    for bad in [
        "",
        "bad-name",
        &marker.to_uppercase(),
        &format!("{marker}/file"),
        &format!("..{marker}"),
    ] {
        assert!(request(bad).is_err());
    }
    let plan = Plan::client("192.0.2.2", None, "203.0.113.19")
        .unwrap()
        .gateway();
    let info = Setup {
        plan,
        own: public(1),
        peer: public(2),
    };
    assert!(client(&serde_json::to_vec(&info).unwrap()).is_err())
}

#[test]
fn public_request_is_digest_bound_private_and_not_a_link() {
    if rustix::process::getuid().as_raw() == 0 {
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("sample");
    let plan = Plan::client("192.0.2.2", None, "203.0.113.19").unwrap();
    let info = Setup {
        plan,
        own: public(1),
        peer: public(2),
    };
    let data = serde_json::to_vec(&info).unwrap();
    let hash = hex::encode(Sha256::digest(&data));
    private_file(&path).unwrap().write_all(&data).unwrap();
    assert_eq!(pairing(&path, &hash).unwrap(), info);
    assert!(pairing(&path, &"0".repeat(64)).is_err());
    let link = dir.path().join("link");
    symlink(&path, &link).unwrap();
    assert!(pairing(&link, &hash).is_err());
    fs::set_permissions(&path, fs::Permissions::from_mode(0o644)).unwrap();
    assert!(pairing(&path, &hash).is_err());
    fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).unwrap();
    fs::hard_link(&path, dir.path().join("other")).unwrap();
    assert!(pairing(&path, &hash).is_err());
}
