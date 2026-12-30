//! 局域网直连走一遍本机真实的 IPv4（不是回环）：主机听全部网卡，另一台用主机状态里显示的地址连。
//!
//! 单独一个文件：听全部网卡时 Windows 防火墙会对没见过的程序弹窗，别的用例都只听回环（`support/lan.rs`）。

mod support;

use support::lan::{MANUAL, Wire, desk_with, titles, wait_joined};
use support::world::{user, world};

#[test]
fn two_computers_pair_over_the_address_the_host_shows() {
    let Some(ip) = atm_lan_relay::net::addresses().first().copied() else {
        println!("skipped: this machine has no private IPv4 address");
        return;
    };
    let (mac, pc) = (
        world("lan-net-mac", &[]),
        world("lan-net-pc", &[("PA", "PA", true)]),
    );
    let wire = Wire::new();
    let on_every_interface =
        |w, name, wire: &Wire| desk_with(w, name, std::sync::Arc::new(wire.clone()), MANUAL, None);
    let m = on_every_interface(&mac, "Mac", &Wire::new());
    let p = on_every_interface(&pc, "台式机", &wire);
    pc.seed_task("PA", "从 PC 来");

    let hosted = m.host(&user(), None).unwrap();
    // 照着主机显示的抄：端口不是默认的时候地址里带着它。
    let address = hosted["addresses"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|a| a.as_str())
        .find(|a| a.split(':').next() == Some(&ip.to_string()))
        .unwrap_or_else(|| panic!("{ip} is shown: {hosted}"))
        .to_owned();
    p.connect(&user(), &address, hosted["code"].as_str().unwrap(), None)
        .unwrap();
    wait_joined(&m);
    assert_eq!(titles(&mac, "PA"), ["从 PC 来"]);
    mac.seed_task("PA", "从 Mac 来");
    m.sync_now(&user()).unwrap();
    p.sync_now(&user()).unwrap();
    assert_eq!(titles(&pc, "PA"), ["从 Mac 来", "从 PC 来"]);
    let there = format!("http://{ip}:");
    assert!(
        wire.since(0).iter().all(|(_, url)| url.starts_with(&there)),
        "every request went over the real address"
    );
}
