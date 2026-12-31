//! ATM 3 服务层（W2b 起）。每个服务入口都带一个 [`atm_domain::principal::Principal`]，
//! 第一步做能力检查，先于一切副作用（03 P-004）；写入经存储的写线程，一次服务调用就是一个写事务。

pub mod backups;
pub mod carry;
pub mod dispatch_state;
pub(crate) mod evidence;
pub mod exchange;
pub mod fp;
pub mod git;
mod keyring;
pub use keyring::TaskKeyKind;
pub mod knowledge;
pub mod lineage;
pub mod listing;
pub mod maintenance;
pub mod memory;
pub mod metrics;
pub mod observe;
pub mod ops;
pub mod project;
pub mod quick;
pub mod read;
mod rebind;
pub mod receipts;
pub mod resolve;
pub mod review_dispatch;
pub(crate) mod review_rounds;
pub mod session;
pub mod settings;
pub mod sites;
pub mod sync_project;
pub mod sync_state;
mod task_sql;
pub mod ui;
pub mod vault;
pub mod views;
pub mod work;
pub mod write;
