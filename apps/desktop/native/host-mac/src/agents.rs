//! Agent 接入：写进各客户端配置的是这个 `.app` 里的 atm-mcp。

use std::sync::Arc;

use atm_agents::env::{AgentEnv, SHIM};
use atm_agents::integrations::{Agents, Gate};
use atm_service::write::Service;

use crate::agents_call::ServiceSettings;
pub use crate::agents_call::{Failure, call};
use crate::paths::Layout;

/// 启动时能不能自动修用户的 Agent 配置、装 Agent 文档：数据根指到别处的运行（试跑、检查脚本）都不行，
/// 写进全局配置的启动方式会和这次运行的服务对不上。用户在设置页点的不受限制。
fn unattended() -> bool {
    ["ATM_DATA_DIR", "AYANAMI_TASK_DATA_DIR", "ATM3_DATA_DIR"]
        .iter()
        .all(|key| std::env::var_os(key).is_none_or(|value| value.is_empty()))
}

pub fn build(layout: &Layout, svc: Arc<Service>) -> Arc<Agents> {
    Arc::new(Agents::new(
        AgentEnv::from_process(&layout.docs_root, &layout.beside(SHIM)),
        Arc::new(ServiceSettings(svc)),
        Gate {
            manage_configs: unattended(),
        },
        Vec::new(),
    ))
}

/// 服务开着之后跑一次：先换 Agent 文档，再修旧配置、补 Skill。
pub fn startup(agents: &Agents, layout: &Layout) -> Vec<String> {
    if !unattended() {
        return vec!["agents: repair skipped (not the product data root)".to_owned()];
    }
    atm_jobs::agents::run(agents, Some(&layout.resources))
}
