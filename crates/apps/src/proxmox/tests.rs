//! The Proxmox check's parameters, and what the API's answers become;
//! `tests/proxmox_api.rs` reads a fake API over HTTPS.

use std::collections::BTreeMap;

use monitorflow_sensors::port::PortTargets;
use serde_json::{json, Value};

use super::*;
use crate::{build, open_into, seal_form, secret_params, PROXMOX};

const SECRET: &str = "3f2a7c1e-5b4d-4e8a-9c6f-0123456789ab";

fn params(pairs: &[(&str, &str)]) -> BTreeMap<String, String> {
    pairs
        .iter()
        .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
        .collect()
}

fn error(pairs: &[(&str, &str)], place: Place<'_>) -> String {
    build(PROXMOX, &params(pairs), place)
        .err()
        .unwrap()
        .to_string()
}

#[test]
fn parameters_are_checked() {
    assert!(build(PROXMOX, &BTreeMap::new(), Place::Check).is_ok());
    let print = "AB:".repeat(31) + "AB";
    let all = [
        ("host", "pve-01.example.com"),
        ("port", "8443"),
        ("token_id", "watcher@pam!ro"),
        ("token", SECRET),
        ("fingerprint", print.as_str()),
    ];
    assert!(build(PROXMOX, &params(&all), Place::Relay).is_ok());
    assert!(error(&[("token_id", "monitorflow")], Place::Check).contains("user@realm!tokenid"));
    assert!(error(&[("token", "a b")], Place::Check).contains("without spaces"));
    assert!(error(&[("fingerprint", "abc")], Place::Check).contains("64 hexadecimal digits"));
    assert!(error(&[("tls", "off")], Place::Check).contains("unknown parameter `tls`"));
    assert!(error(&[("port", "0")], Place::Check).contains("between 1 and 65535"));
    assert!(error(&[("host", "169.254.169.254")], Place::Central).contains("link-local"));
    // An agent connects only where its port targets allow.
    let targets = PortTargets::parse(&["127.0.0.1:8006"]).unwrap();
    assert!(build(PROXMOX, &BTreeMap::new(), Place::Agent(Some(&targets))).is_ok());
    let other = [("port", "8007")];
    assert!(error(&other, Place::Agent(Some(&targets))).contains("port_targets"));
    // The secret is sealed alone, under its own name.
    assert_eq!(secret_params(PROXMOX), ["token"]);
    let given = params(&[("token", SECRET)]);
    let sealed = seal_form(PROXMOX, &given);
    assert_eq!(sealed, SECRET);
    let mut opened = BTreeMap::new();
    open_into(PROXMOX, &sealed, &mut opened);
    assert_eq!(opened, given);
    let sensor = Proxmox::from_params(&mut Params::new(PROXMOX, &given), Place::Check).unwrap();
    assert!(!format!("{sensor:?}").contains(SECRET));
}

fn status() -> Value {
    json!([
        {"type": "cluster", "id": "cluster", "name": "prod", "nodes": 3, "quorate": 1, "version": 5},
        {"type": "node", "id": "node/pve-01", "name": "pve-01", "online": 1, "local": 1, "nodeid": 1, "ip": "192.0.2.11"},
        {"type": "node", "id": "node/pve-02", "name": "pve-02", "online": 1, "local": 0, "nodeid": 2, "ip": "192.0.2.12"},
        {"type": "node", "id": "node/pve-03", "name": "pve-03", "online": 0, "local": 0, "nodeid": 3, "ip": "192.0.2.13"}
    ])
}

fn node(name: &str, status: &str, cpu: f64, mem: f64) -> Value {
    json!({"type": "node", "id": format!("node/{name}"), "node": name, "status": status,
           "cpu": cpu, "maxcpu": 16, "mem": mem, "maxmem": 64.0e9, "uptime": 86400})
}

fn storage(node: &str, name: &str, kind: &str, shared: u8, status: &str, used: f64) -> Value {
    json!({"type": "storage", "id": format!("storage/{node}/{name}"), "node": node, "storage": name,
           "plugintype": kind, "shared": shared, "status": status, "disk": used, "maxdisk": 1.0e12,
           "content": "images,rootdir"})
}

fn guest(kind: &str, vmid: u32, name: &str, node: &str, status: &str, template: u8) -> Value {
    json!({"type": kind, "id": format!("{kind}/{vmid}"), "vmid": vmid, "name": name, "node": node,
           "status": status, "template": template})
}

fn resources() -> Value {
    json!([
        node("pve-01", "online", 0.25, 60.0e9),
        node("pve-02", "online", 0.5, 16.0e9),
        {"type": "node", "id": "node/pve-03", "node": "pve-03", "status": "offline"},
        storage("pve-01", "local-lvm", "lvmthin", 0, "available", 900.0e9),
        storage("pve-02", "local-lvm", "lvmthin", 0, "available", 100.0e9),
        storage("pve-03", "local-lvm", "lvmthin", 0, "unknown", 0.0),
        storage("pve-01", "nfs-backup", "nfs", 1, "available", 500.0e9),
        storage("pve-02", "nfs-backup", "nfs", 1, "unknown", 0.0),
        guest("qemu", 100, "web-01", "pve-01", "running", 0),
        guest("qemu", 101, "db-01", "pve-02", "stopped", 0),
        guest("lxc", 105, "dns-01", "pve-02", "stopped", 0),
        guest("qemu", 9000, "debian-template", "pve-01", "stopped", 1),
        guest("qemu", 110, "app-03", "pve-03", "unknown", 0),
        {"type": "pool", "id": "/pool/shop", "pool": "shop"}
    ])
}

fn ha() -> Value {
    json!([
        {"id": "quorum", "type": "quorum", "node": "pve-01", "status": "OK", "quorate": 1},
        {"id": "service:vm:100", "type": "service", "sid": "vm:100", "state": "started", "node": "pve-01"},
        {"id": "service:ct:105", "type": "service", "sid": "ct:105", "state": "error", "node": "pve-02"}
    ])
}

fn find<'a>(samples: &'a [Sample], metric: &str, instance: &str) -> Option<&'a Sample> {
    samples
        .iter()
        .find(|s| s.sensor == metric && s.instance == instance)
}

fn value(samples: &[Sample], metric: &str, instance: &str) -> Option<f64> {
    find(samples, metric, instance).map(|s| s.value)
}

#[test]
fn a_cluster_becomes_samples() {
    let view = View::read(&status(), &resources());
    assert_eq!(view.cluster.as_deref(), Some("prod"));
    let samples = view.samples();
    assert_eq!(value(&samples, "quorate", ""), Some(1.0));
    assert_eq!(value(&samples, "nodes", ""), Some(3.0));
    assert_eq!(value(&samples, "nodes_online", ""), Some(2.0));
    assert_eq!(value(&samples, "node_online", "pve-03"), Some(0.0));
    assert_eq!(value(&samples, "node_cpu_usage_ratio", "pve-02"), Some(0.5));
    assert_eq!(
        value(&samples, "node_memory_usage_ratio", "pve-01"),
        Some(60.0 / 64.0)
    );
    // An offline node has no use to report.
    assert_eq!(value(&samples, "node_cpu_usage_ratio", "pve-03"), None);
    // Local storages per node; those of an offline node left to its own
    // incident.
    assert_eq!(
        value(&samples, "storage_usage_ratio", "pve-01/local-lvm"),
        Some(0.9)
    );
    let local = find(&samples, "storage_active", "pve-02/local-lvm").unwrap();
    assert_eq!(
        (local.value, local.labels["type"].as_str()),
        (1.0, "lvmthin")
    );
    assert!(find(&samples, "storage_active", "pve-03/local-lvm").is_none());
    // A shared storage once, with the space a node that reaches it sees.
    let nfs = find(&samples, "storage_active", "nfs-backup").unwrap();
    assert_eq!(nfs.value, 0.0);
    assert_eq!(nfs.labels["unreachable_from"], "pve-02");
    assert_eq!(nfs.labels["shared"], "true");
    assert_eq!(
        value(&samples, "storage_usage_ratio", "nfs-backup"),
        Some(0.5)
    );
    assert!(find(&samples, "storage_active", "pve-01/nfs-backup").is_none());
    // Templates are not guests.
    assert_eq!(value(&samples, "guests", ""), Some(4.0));
    assert_eq!(value(&samples, "guests_running", ""), Some(1.0));
    let stopped: Vec<u32> = view.stopped_guests().iter().map(|g| g.vmid).collect();
    assert_eq!(stopped, [101, 105]);
    let ha = ha_samples(&ha());
    assert_eq!(value(&ha, "ha_resources", ""), Some(2.0));
    let failed = find(&ha, "ha_resources_error", "").unwrap();
    assert_eq!(
        (failed.value, failed.labels["resources"].as_str()),
        (1.0, "ct:105")
    );
    // Every metric is the template's.
    let template = crate::templates::of(PROXMOX).unwrap();
    for sample in samples.iter().chain(&ha) {
        assert!(
            template.metrics.iter().any(|m| m.suffix == sample.sensor),
            "{}",
            sample.sensor
        );
    }
}

#[test]
fn a_node_alone_has_no_quorum_to_lose() {
    let status =
        json!([{"type": "node", "id": "node/pve", "name": "pve", "local": 1, "nodeid": 0}]);
    let resources = json!([node("pve", "online", 0.1, 8.0e9), {"type": "node", "node": "../x"},
        {"type": "node", "node": ".."}]);
    let view = View::read(&status, &resources);
    let samples = view.samples();
    assert!(view.cluster.is_none());
    assert_eq!(value(&samples, "quorate", ""), None);
    assert_eq!(value(&samples, "nodes", ""), Some(1.0));
    assert_eq!(value(&samples, "node_online", "pve"), Some(1.0));
    // Answers that are not lists give an empty view.
    let empty = View::read(&json!(null), &json!({"a": 1}));
    assert!(empty.nodes.is_empty() && empty.guests.is_empty());
}
