use super::*;
use base64::{Engine as _, engine::general_purpose::STANDARD};
use ring::signature::{Ed25519KeyPair, KeyPair};
use serde_json::{Value, json};
use sha2::{Digest as _, Sha256};

pub(in crate::update) fn anchor(channel: Channel) -> (Ed25519KeyPair, Trust) {
    let pkcs8 = Ed25519KeyPair::generate_pkcs8(&ring::rand::SystemRandom::new()).unwrap();
    let pair = Ed25519KeyPair::from_pkcs8(pkcs8.as_ref()).unwrap();
    let raw = pair.public_key().as_ref();
    let der = [
        b"\x30\x2a\x30\x05\x06\x03\x2b\x65\x70\x03\x21\x00".as_slice(),
        raw,
    ]
    .concat();
    let trust = Trust::new(channel, "isolated-test", &STANDARD.encode(der)).unwrap();
    let expected: String = ring::digest::digest(&ring::digest::SHA256, raw)
        .as_ref()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    assert_eq!(trust.fingerprint(), expected);
    (pair, trust)
}

fn sign(key: &Ed25519KeyPair, json: Vec<u8>) -> Signed {
    Signed {
        sig: key.sign(&json).as_ref().to_owned(),
        json,
    }
}

pub(in crate::update) fn release(preview: Option<&str>) -> Value {
    let version = env!("CARGO_PKG_VERSION");
    let tag = preview
        .map(str::to_owned)
        .unwrap_or_else(|| format!("v{version}"));
    let label = preview.unwrap_or(version);
    let mut assets = json!({});
    for (kind, bytes) in [
        ("AppImage", "image"),
        ("deb", "debian"),
        ("rpm", "rpm"),
        ("tar.gz", "cli"),
    ] {
        let prefix = if kind == "tar.gz" {
            "TUIONLY_e-tui"
        } else {
            "e-desktop"
        };
        assets[format!("{prefix}-{label}-linux-x64.{kind}")] =
            json!({"size":bytes.len(), "sha256":super::super::hex(&Sha256::digest(bytes))});
    }
    json!({"schemaVersion":1, "version":version, "tag":tag, "notes":format!("https://github.com/gloridifice/e-agent/releases/tag/{tag}"),
        "channel":if preview.is_some() { "preview" } else { "stable" }, "target":"linux-x64", "ipcVersion":e_runtime::local_ipc::PROTOCOL_VERSION, "assets":assets})
}

pub(in crate::update) fn signed(key: &Ed25519KeyPair, data: &Value) -> Signed {
    sign(key, serde_json::to_vec(data).unwrap())
}

#[test]
fn exact_bytes_and_channel_key_precede_metadata_and_package_handoff() {
    let (key, trust) = anchor(Channel::Stable);
    let data = release(None);
    let good = signed(&key, &data);
    let current = Manifest::verify(&trust, &good).unwrap();
    assert!(current.plan_upgrade(&current, &current.tag).is_err());
    let mut version = semver::Version::parse(env!("CARGO_PKG_VERSION")).unwrap();
    version.patch += 1;
    let next = data
        .to_string()
        .replace(env!("CARGO_PKG_VERSION"), &version.to_string());
    let candidate = Manifest::verify(&trust, &sign(&key, next.into_bytes())).unwrap();
    candidate.plan_upgrade(&current, &current.tag).unwrap();
    assert!(Manifest::verify(&anchor(Channel::Stable).1, &good).is_err());
    let mut other = trust.clone();
    other.channel = Channel::Preview;
    assert!(Manifest::verify(&other, &good).is_err());
    let mut bad = good.clone();
    bad.json.push(b' ');
    assert!(Manifest::verify(&trust, &bad).is_err());
    bad = good.clone();
    bad.sig[31] ^= 1;
    assert!(Manifest::verify(&trust, &bad).is_err());
    bad.sig.pop();
    assert!(Manifest::verify(&trust, &bad).is_err());
    for (kind, bytes) in [
        (Package::Deb, "debian"),
        (Package::Rpm, "rpm"),
        (Package::AppImage, "image"),
    ] {
        let (_, asset) = current.asset(kind);
        let mut out = Vec::new();
        asset.transfer(bytes.as_bytes(), &mut out, |_| {}).unwrap();
        assert_eq!(out, bytes.as_bytes());
        for bad in [&out[1..], &[&out[..], b"!"].concat(), &vec![0; out.len()]] {
            assert!(asset.transfer(bad, std::io::sink(), |_| {}).is_err());
        }
    }
}

#[test]
fn even_signed_metadata_must_match_exact_linux_inventory() {
    let (key, trust) = anchor(Channel::Stable);
    let data = release(None);
    let deb = format!("e-desktop-{}-linux-x64.deb", env!("CARGO_PKG_VERSION"));
    for (field, value) in [
        ("schemaVersion", json!(2)),
        ("target", json!("windows-x64")),
        ("tag", json!("v88.0.1")),
        ("notes", json!("https://example.invalid/download")),
        ("ipcVersion", json!(0)),
        ("version", json!("1.0.0-beta")),
        ("url", json!("ignored")),
    ] {
        let mut bad = data.clone();
        bad[field] = value;
        assert!(
            Manifest::verify(&trust, &signed(&key, &bad)).is_err(),
            "{field}"
        );
    }
    for (field, value) in [
        ("size", json!(0)),
        ("size", json!(u64::MAX)),
        ("sha256", json!("A".repeat(64))),
    ] {
        let mut bad = data.clone();
        bad["assets"][&deb][field] = value;
        assert!(
            Manifest::verify(&trust, &signed(&key, &bad)).is_err(),
            "{field}"
        );
    }
    let mut bad = data.clone();
    bad["assets"]["../other.deb"] = data["assets"][&deb].clone();
    assert!(Manifest::verify(&trust, &signed(&key, &bad)).is_err());
    bad["assets"].as_object_mut().unwrap().remove(&deb);
    assert!(Manifest::verify(&trust, &signed(&key, &bad)).is_err());
    let entry = format!("\"{deb}\":{}", data["assets"][&deb]);
    let duplicate = data
        .to_string()
        .replace(&entry, &format!("{entry},{entry}"));
    assert!(Manifest::verify(&trust, &sign(&key, duplicate.into_bytes())).is_err());
}

#[test]
fn recovery_authenticates_both_generations_but_only_the_installed_build_must_match() {
    let (key, trust) = anchor(Channel::Preview);
    let running = "preview-20260201.2";
    let current = signed(&key, &release(Some(running)));
    let mut data = release(Some("preview-20260131.10"));
    data["version"] = json!("0.0.1");
    data["ipcVersion"] = json!(e_runtime::local_ipc::PROTOCOL_VERSION + 1);
    let mut previous = signed(&key, &data);
    let verify = |old: &Signed, new: &Signed| Manifest::verify_history(&trust, old, new, running);
    let (prior, _) = verify(&previous, &current).unwrap();
    assert_eq!(prior.tag, "preview-20260131.10");
    assert!(verify(&current, &current).is_err());
    let later = signed(&key, &release(Some("preview-20260201.3")));
    assert!(verify(&later, &current).is_err());
    assert!(verify(&previous, &later).is_err());
    let mut damaged = current.clone();
    damaged.sig[0] ^= 1;
    assert!(verify(&previous, &damaged).is_err());
    previous.json.push(b' ');
    assert!(verify(&previous, &current).is_err());
}

#[test]
fn preview_advances_numerically_even_across_ipc_changes() {
    let (key, trust) = anchor(Channel::Preview);
    let running = "preview-20260131.9";
    let old = Manifest::verify(&trust, &signed(&key, &release(Some(running)))).unwrap();
    for (tag, advances) in [
        ("preview-20260131.8", false),
        (running, false),
        ("preview-20260131.10", true),
        ("preview-20260201.1", true),
    ] {
        let mut data = release(Some(tag));
        data["ipcVersion"] = json!(e_runtime::local_ipc::PROTOCOL_VERSION + 1);
        let new = Manifest::verify(&trust, &signed(&key, &data)).unwrap();
        assert_eq!(new.plan_upgrade(&old, running).is_ok(), advances, "{tag}");
        assert!(new.plan_upgrade(&old, "preview-20260101.1").is_err());
    }
    for tag in [
        "preview-20260229.1",
        "preview-20260131.01",
        "preview-20260131.0",
        "v1.2.3",
    ] {
        assert!(Manifest::verify(&trust, &signed(&key, &release(Some(tag)))).is_err());
    }
}
