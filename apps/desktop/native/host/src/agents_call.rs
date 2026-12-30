//! 设置页「Agent 接入」的桥方法怎么落到 atm-agents 上。Windows 与 macOS 的宿主共用这一份。

use std::sync::Arc;

use atm_agents::integrations::Agents;
use atm_agents::{AgentError, Settings};
use atm_domain::principal::Principal;
use atm_service::write::Service;
use serde_json::Value;

pub struct ServiceSettings(pub Arc<Service>);

impl Settings for ServiceSettings {
    fn memory_profile_enabled(&self) -> bool {
        self.0.memory_profile_enabled()
    }

    fn commit_memory_profile(
        &self,
        principal: &Principal,
        enabled: bool,
    ) -> Result<(), AgentError> {
        let op = self.0.auto_op_id()?;
        self.0.set_memory_profile(principal, enabled, &op)?;
        Ok(())
    }
}

/// 错误交给界面的形状：码、以码开头的话，与可选的细节（切换失败时的整份报告）。
pub type Failure = (String, String, Option<Value>);

fn failure(e: AgentError) -> Failure {
    (e.code, e.message, e.details)
}

/// 一个桥方法。`endpoint` 是 Agent 入口的地址与令牌（入口开着时）。
pub fn call(
    agents: &Agents,
    principal: &Principal,
    method: &str,
    args: &[Value],
    endpoint: Option<(String, String)>,
) -> Result<Value, Failure> {
    let s = |i: usize| args.get(i).and_then(Value::as_str).unwrap_or_default();
    match method {
        "getMcpConfigs" => {
            let Some((url, token)) = endpoint else {
                return Err((
                    "RUNTIME_NOT_READY".into(),
                    crate::i18n::BRIDGE_RUNTIME_NOT_READY.get().into(),
                    None,
                ));
            };
            agents.mcp_configs(principal, &url, &token)
        }
        "getMcpBridges" => agents.bridges(principal),
        "getMemoryProfile" => agents.memory_profile(principal).map(Value::Bool),
        "setMemoryProfile" => agents.set_memory_profile(
            principal,
            args.first().and_then(Value::as_bool) == Some(true),
        ),
        "installMcp" => agents.install_mcp(principal, s(0)),
        "getAgentIntegrations" => agents.integrations(principal),
        "manageAgentIntegration" => agents.manage(principal, s(0), s(1)),
        other => Err(AgentError::new(
            "AGENTS_METHOD_UNKNOWN",
            crate::i18n::bridge_unknown_method(other),
        )),
    }
    .map_err(failure)
}
