plugin_toolkit::instrument::bootstrap!();

use plugin_toolkit::plugin::PluginServer;

fn main() -> plugin_toolkit::anyhow::Result<()> {
    PluginServer::named("unifi", plugin_toolkit::plugin_version!())
        .service(unifi::UnifiBackend::new("unifi"))
        .instance_config::<unifi::instance::UnifiInstance>()
        .device_provider(unifi::UnifiDevices)
        .serve()
}
