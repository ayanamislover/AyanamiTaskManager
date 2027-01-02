//! 密钥库经真实的运行时接通（ADR-020、ADR-021）：每个系统都用自己的加密，重启之后值还解得开。

mod support;

use atm_domain::principal::{Principal, UiSurface};
use atm_service::vault::items::NewItem;
use atm_vault::local::Kind;
use atm_vault::secret::SecretBytes;
use support::*;

const VALUE: &str = "tok_runtime-vault-0123456789";

#[test]
fn a_secret_saved_by_one_run_of_the_host_opens_in_the_next() {
    let n = dir("vault-restart").join("N");
    let user = Principal::trusted_ui(UiSurface::Tray);
    let first = atm_runtime::start(&options(&n, &Events::default())).unwrap();
    let (svc, _) = first.service().unwrap();
    let made = svc
        .vault_create_item(
            &user,
            NewItem {
                name: "TOKEN".into(),
                kind: Kind::Env,
                value: SecretBytes::new(VALUE.as_bytes().to_vec()),
                note: Default::default(),
                sync: false,
                group: String::new(),
            },
        )
        .unwrap();
    let id = made.id;
    drop(svc);
    first.stop(&|_| {});

    for entry in tree(&n) {
        assert!(
            !entry.2.windows(VALUE.len()).any(|w| w == VALUE.as_bytes()),
            "the value is never on disk in the clear: {}",
            entry.0.display()
        );
    }

    let second = atm_runtime::start(&options(&n, &Events::default())).unwrap();
    let (svc, _) = second.service().unwrap();
    let shown = svc.vault_reveal_item(&user, &id).unwrap();
    assert_eq!(shown["value"], VALUE);
    drop(svc);
    second.stop(&|_| {});
}
