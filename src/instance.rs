use plugin_toolkit::contract::config::OrcaEnv;
use plugin_toolkit::instances::{instances, InstanceConfig, PluginInstance};
use plugin_toolkit::prelude::*;
use plugin_toolkit::secrets::get_required;
use plugin_toolkit::tool_manifest::minimal_ctx;

use crate::UnifiConfig;

#[orca::object]
pub struct UnifiInstance {
    pub base_url: String,
    #[orca(default)]
    pub insecure: bool,
}

impl InstanceConfig for UnifiInstance {
    const PLUGIN: &'static str = "unifi";
}

pub type Instance = PluginInstance<UnifiInstance>;

pub fn enabled() -> Result<Vec<Instance>> {
    let mut ctx = minimal_ctx(OrcaEnv::default());
    ctx.set_plugin_principal(UnifiInstance::PLUGIN);
    Ok(instances::<UnifiInstance>(&ctx)?
        .into_iter()
        .filter(|i| i.enabled)
        .collect())
}

pub fn config(instance: &Instance) -> Result<UnifiConfig> {
    let decl = instance
        .secrets
        .get("api_key")
        .ok_or_else(|| anyhow!("instance `{}` has no `api_key` secret", instance.name))?;
    Ok(UnifiConfig {
        base_url: instance.config.base_url.clone(),
        api_key: get_required(&decl.path.to_string())?,
        insecure: instance.config.insecure,
    })
}
