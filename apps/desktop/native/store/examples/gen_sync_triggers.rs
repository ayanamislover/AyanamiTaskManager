//! 重新生成多机同步迁移里的捕获触发器段（规格 §3.3：触发器由生成器生成，禁止手写）。
//!
//! `cargo run -p atm-store --example gen_sync_triggers`：把 `migrations/NNNN_multi_device_sync.sql` 里
//! `-- BEGIN GENERATED` 与 `-- END GENERATED` 之间的文本换成 [`atm_store::sync_schema::triggers_sql`] 的输出，
//! 换行一律 LF。只能用在尚未发布的迁移上：已发布的迁移文本被改动，旧库打开时会被拒绝。

use atm_store::sync_schema::{GENERATED_BEGIN, GENERATED_END, MIGRATION_NAME, triggers_sql};
use std::path::PathBuf;

fn main() {
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("migrations");
    let suffix = format!("_{MIGRATION_NAME}.sql");
    let path = std::fs::read_dir(&dir)
        .expect("read migrations")
        .filter_map(|e| e.ok().map(|e| e.path()))
        .find(|p| {
            p.file_name()
                .and_then(|n| n.to_str())
                .is_some_and(|n| n.ends_with(&suffix))
        })
        .expect("the multi-device migration exists");
    let text = std::fs::read_to_string(&path).expect("read the migration");
    let start = text.find(GENERATED_BEGIN).expect("begin marker") + GENERATED_BEGIN.len();
    let end = start + text[start..].find(GENERATED_END).expect("end marker");
    let next = format!("{}{}{}", &text[..start], triggers_sql(), &text[end..]);
    assert!(!next.contains('\r'), "the migration must stay LF");
    std::fs::write(&path, next).expect("write the migration");
    println!("regenerated {}", path.display());
}
