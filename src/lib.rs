#![allow(clippy::disallowed_types)]

pub mod instance;

use plugin_toolkit::contract::device::{DeviceClass, DeviceReport};
use plugin_toolkit::contract::network::ItemProvider;
use plugin_toolkit::contract::BoxFuture;
use plugin_toolkit::prelude::*;
use plugin_toolkit::reqwest;
use plugin_toolkit::secrets::Secret;
use plugin_toolkit::serde_json;
use plugin_toolkit::service::{Runtime, ServiceBackend, ServiceCapability};
use serde::de::DeserializeOwned;

#[derive(Debug, Clone)]
pub struct UnifiBackend {
    provider: &'static str,
}

impl UnifiBackend {
    pub fn new(provider: &'static str) -> Self {
        Self { provider }
    }
}

impl ServiceBackend for UnifiBackend {
    fn provider(&self) -> &str {
        self.provider
    }

    fn runtimes(&self) -> Vec<Runtime> {
        vec![Runtime::Docker, Runtime::Podman, Runtime::Lxc, Runtime::Vm]
    }

    fn capabilities(&self) -> Vec<ServiceCapability> {
        vec![
            ServiceCapability::Deploy,
            ServiceCapability::Backup,
            ServiceCapability::Restore,
            ServiceCapability::Configure,
            ServiceCapability::Status,
        ]
    }

    fn default_port(&self) -> u16 {
        8443
    }

    fn data_paths(&self) -> Vec<String> {
        vec!["/config".to_string()]
    }
}

#[derive(Debug, Clone, Deserialize)]
pub struct UnifiSite {
    pub id: String,
    #[serde(default)]
    pub name: String,
}

#[derive(Debug, Clone, Deserialize)]
pub struct Device {
    pub id: String,
    pub mac: String,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub model: String,
    #[serde(default)]
    pub state: String,
    #[serde(default)]
    pub adopted: bool,
    #[serde(default)]
    pub ip: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct UnifiClient {
    pub id: String,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub hostname: String,
    #[serde(default)]
    pub ip_address: String,
    #[serde(default)]
    pub mac_address: String,
    #[serde(default)]
    pub connection_type: String,
    #[serde(default)]
    pub access_device_id: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct UnifiPage<T> {
    data: Vec<T>,
    #[serde(default)]
    count: u64,
    #[serde(default)]
    total_count: Option<u64>,
}

#[derive(Debug, Clone)]
pub struct UnifiConfig {
    pub base_url: String,
    pub api_key: Secret<String>,
    pub insecure: bool,
}

impl UnifiConfig {
    pub fn new(base_url: impl Into<String>, api_key: impl Into<String>) -> Self {
        Self {
            base_url: base_url.into(),
            api_key: Secret::new(api_key.into()),
            insecure: false,
        }
    }

    pub fn insecure(mut self, on: bool) -> Self {
        self.insecure = on;
        self
    }

    pub fn build_client(&self) -> Result<reqwest::Client> {
        plugin_toolkit::api_client::ApiClientBuilder::new()
            .header("x-api-key", self.api_key.expose_secret())
            .and_then(|b| b.insecure(self.insecure).build())
            .map_err(|e| anyhow!("unifi client build: {e}"))
    }

    fn api_url(&self, path: &str) -> String {
        format!(
            "{}/proxy/network/integration/v1/{}",
            self.base_url.trim_end_matches('/'),
            path.trim_start_matches('/')
        )
    }
}

async fn get_json<T: DeserializeOwned>(client: &reqwest::Client, url: &str) -> Result<T> {
    let resp = client.get(url).send().await?;
    let status = resp.status();
    let body = resp.text().await?;
    if !status.is_success() {
        bail!("unifi api error (status {}): {body}", status.as_u16());
    }
    serde_json::from_str(&body).map_err(|e| anyhow!("malformed unifi response: {e}"))
}

const PAGE_LIMIT: u64 = 200;

const MAX_PAGES: usize = 500;

async fn get_all_pages<T: DeserializeOwned>(client: &reqwest::Client, url: &str) -> Result<Vec<T>> {
    let sep = if url.contains('?') { '&' } else { '?' };
    let mut items = Vec::new();
    let mut offset: u64 = 0;
    for _ in 0..MAX_PAGES {
        let page: UnifiPage<T> = get_json(
            client,
            &format!("{url}{sep}offset={offset}&limit={PAGE_LIMIT}"),
        )
        .await?;
        items.extend(page.data);
        let Some(total_count) = page.total_count else {
            return Ok(items);
        };
        offset += page.count;
        if page.count == 0 || offset >= total_count {
            return Ok(items);
        }
    }
    bail!("unifi pagination exceeded {MAX_PAGES} pages without reaching totalCount")
}

pub async fn list_sites(client: &reqwest::Client, cfg: &UnifiConfig) -> Result<Vec<UnifiSite>> {
    get_all_pages(client, &cfg.api_url("sites")).await
}

pub async fn list_devices(
    client: &reqwest::Client,
    cfg: &UnifiConfig,
    site_id: &str,
) -> Result<Vec<Device>> {
    get_all_pages(client, &cfg.api_url(&format!("sites/{site_id}/devices"))).await
}

pub async fn list_clients(
    client: &reqwest::Client,
    cfg: &UnifiConfig,
    site_id: &str,
) -> Result<Vec<UnifiClient>> {
    get_all_pages(client, &cfg.api_url(&format!("sites/{site_id}/clients"))).await
}

fn non_empty(s: &str) -> Option<String> {
    (!s.is_empty()).then(|| s.to_owned())
}

pub fn device_report(site: &UnifiSite, d: &Device) -> DeviceReport {
    DeviceReport {
        identities: vec![format!("mac:{}", d.mac), format!("unifi:{}", d.id)],
        name: non_empty(&d.name),
        kind: Some(DeviceClass::Network),
        manufacturer: Some("Ubiquiti".to_owned()),
        model: non_empty(&d.model),
        mac: Some(d.mac.clone()),
        ip: d.ip.clone(),
        area: non_empty(&site.name),
    }
}

pub fn client_report(site: &UnifiSite, c: &UnifiClient) -> DeviceReport {
    let mut identities = vec![format!("unifi:{}", c.id)];
    identities.extend(non_empty(&c.mac_address).map(|m| format!("mac:{m}")));
    DeviceReport {
        identities,
        name: non_empty(&c.name).or_else(|| non_empty(&c.hostname)),
        kind: Some(DeviceClass::Client),
        manufacturer: None,
        model: None,
        mac: non_empty(&c.mac_address),
        ip: non_empty(&c.ip_address),
        area: non_empty(&site.name),
    }
}

pub async fn reports(cfg: &UnifiConfig) -> Result<Vec<DeviceReport>> {
    let client = cfg.build_client()?;
    let mut out = Vec::new();
    for site in list_sites(&client, cfg).await? {
        for d in list_devices(&client, cfg, &site.id).await? {
            out.push(device_report(&site, &d));
        }
        for c in list_clients(&client, cfg, &site.id).await? {
            out.push(client_report(&site, &c));
        }
    }
    Ok(out)
}

pub struct UnifiDevices;

impl ItemProvider for UnifiDevices {
    type Item = DeviceReport;
    type Write = DeviceReport;

    fn name(&self) -> &str {
        "unifi"
    }

    fn list(&self) -> BoxFuture<'_, Result<Vec<DeviceReport>>> {
        Box::pin(async {
            let mut out = Vec::new();
            for i in instance::enabled()? {
                out.extend(reports(&instance::config(&i)?).await?);
            }
            Ok(out)
        })
    }

    fn upsert<'a>(&'a self, _write: &'a DeviceReport) -> BoxFuture<'a, Result<()>> {
        Box::pin(async { bail!("unifi devices are read-only") })
    }

    fn remove<'a>(&'a self, _name: &'a str) -> BoxFuture<'a, Result<()>> {
        Box::pin(async { bail!("unifi devices are read-only") })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn client_report_prefers_name_and_tags_site() {
        let site = UnifiSite {
            id: "s".into(),
            name: "Home".into(),
        };
        let c = UnifiClient {
            id: "c1".into(),
            name: String::new(),
            hostname: "laptop".into(),
            ip_address: "10.0.0.50".into(),
            mac_address: "11:22:33:44:55:66".into(),
            connection_type: "WIRELESS".into(),
            access_device_id: None,
        };
        let r = client_report(&site, &c);
        assert_eq!(r.name.as_deref(), Some("laptop"));
        assert_eq!(r.area.as_deref(), Some("Home"));
        assert_eq!(r.kind, Some(DeviceClass::Client));
        assert!(r.identities.contains(&"mac:11:22:33:44:55:66".to_owned()));
    }

    #[test]
    fn declares_provider() {
        let b = UnifiBackend::new("unifi");
        assert_eq!(b.provider(), "unifi");
    }

    #[test]
    fn api_url_joins_cleanly() {
        let cfg = UnifiConfig::new("https://host:8443/", "k");
        assert_eq!(
            cfg.api_url("sites"),
            "https://host:8443/proxy/network/integration/v1/sites"
        );
        assert_eq!(
            cfg.api_url("/sites/default/devices"),
            "https://host:8443/proxy/network/integration/v1/sites/default/devices"
        );
    }

    #[test]
    fn page_envelope_requires_data() {
        let err = serde_json::from_str::<UnifiPage<UnifiSite>>("{}").unwrap_err();
        assert!(err.to_string().contains("data"), "{err}");
    }

    fn with_mock<T>(
        routes: &[(&str, u16, &str)],
        f: impl FnOnce(
            reqwest::Client,
            UnifiConfig,
        ) -> std::pin::Pin<Box<dyn std::future::Future<Output = Result<T>>>>,
    ) -> Result<T> {
        use plugin_toolkit::abi::{HttpRequest, HttpResponse};
        let routes: Vec<(String, u16, String)> = routes
            .iter()
            .map(|(p, s, b)| (p.to_string(), *s, b.to_string()))
            .collect();
        let sink = Box::new(move |cap: &str, op: &str| {
            assert_eq!(cap, "http.request");
            let req: HttpRequest = serde_json::from_str(op).unwrap();
            assert_eq!(req.method, "GET", "read tool must only GET");
            let (_, status, body) = routes
                .iter()
                .find(|(pat, _, _)| req.url.contains(pat.as_str()))
                .unwrap_or_else(|| panic!("unexpected request {}", req.url));
            Ok::<String, String>(
                serde_json::to_string(&HttpResponse {
                    status: *status,
                    headers: vec![],
                    body: body.as_bytes().to_vec(),
                })
                .unwrap(),
            )
        });
        let cfg = UnifiConfig::new("https://10.0.0.1:8443", "k").insecure(true);
        plugin_toolkit::capsink::with_cap_sink(sink, || {
            let rt = tokio::runtime::Builder::new_current_thread()
                .build()
                .unwrap();
            let client = cfg.build_client()?;
            rt.block_on(f(client, cfg))
        })
    }

    #[test]
    fn list_sites_parses_rows() {
        let got = with_mock(
            &[(
                "/sites",
                200,
                r#"{"data":[{"id":"abc123","name":"Default"}]}"#,
            )],
            |c, cfg| Box::pin(async move { list_sites(&c, &cfg).await }),
        )
        .unwrap();
        assert_eq!(got.len(), 1);
        assert_eq!(got[0].id, "abc123");
        assert_eq!(got[0].name, "Default");
    }

    #[test]
    fn list_sites_rejects_a_row_missing_id() {
        let err = with_mock(
            &[("/sites", 200, r#"{"data":[{"name":"Default"}]}"#)],
            |c, cfg| Box::pin(async move { list_sites(&c, &cfg).await }),
        )
        .unwrap_err();
        assert!(err.to_string().contains("malformed"), "{err}");
    }

    #[test]
    fn list_devices_parses_rows() {
        let got = with_mock(
            &[(
                "/sites/default/devices",
                200,
                r#"{"data":[{"id":"d1","mac":"aa:bb:cc:dd:ee:ff","name":"ap-1","model":"U6-Pro","state":"ONLINE","adopted":true,"ip":"10.0.0.5"}]}"#,
            )],
            |c, cfg| Box::pin(async move { list_devices(&c, &cfg, "default").await }),
        )
        .unwrap();
        assert_eq!(got.len(), 1);
        assert_eq!(got[0].mac, "aa:bb:cc:dd:ee:ff");
        assert_eq!(got[0].state, "ONLINE");
        assert!(got[0].adopted);
    }

    #[test]
    fn list_devices_rejects_a_row_missing_mac() {
        let err = with_mock(
            &[("/sites/default/devices", 200, r#"{"data":[{"id":"d1"}]}"#)],
            |c, cfg| Box::pin(async move { list_devices(&c, &cfg, "default").await }),
        )
        .unwrap_err();
        assert!(err.to_string().contains("malformed"), "{err}");
    }

    #[test]
    fn list_clients_parses_rows() {
        let got = with_mock(
            &[(
                "/sites/default/clients",
                200,
                r#"{"data":[{"id":"c1","name":"laptop","hostname":"laptop.local","ip_address":"10.0.0.50","mac_address":"11:22:33:44:55:66","connection_type":"WIRELESS","access_device_id":"d1"}]}"#,
            )],
            |c, cfg| Box::pin(async move { list_clients(&c, &cfg, "default").await }),
        )
        .unwrap();
        assert_eq!(got.len(), 1);
        assert_eq!(got[0].ip_address, "10.0.0.50");
        assert_eq!(got[0].connection_type, "WIRELESS");
        assert_eq!(got[0].access_device_id.as_deref(), Some("d1"));
    }

    #[test]
    fn list_clients_rejects_a_row_missing_id() {
        let err = with_mock(
            &[(
                "/sites/default/clients",
                200,
                r#"{"data":[{"name":"laptop"}]}"#,
            )],
            |c, cfg| Box::pin(async move { list_clients(&c, &cfg, "default").await }),
        )
        .unwrap_err();
        assert!(err.to_string().contains("malformed"), "{err}");
    }

    #[test]
    fn list_sites_surfaces_api_errors() {
        let err = with_mock(&[("/sites", 401, "unauthorized")], |c, cfg| {
            Box::pin(async move { list_sites(&c, &cfg).await })
        })
        .unwrap_err();
        assert!(err.to_string().contains("status 401"), "{err}");
    }

    #[test]
    fn list_devices_paginates_across_multiple_pages() {
        use plugin_toolkit::abi::{HttpRequest, HttpResponse};
        use std::sync::{Arc, Mutex};

        let seen_urls: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));
        let seen = seen_urls.clone();
        let sink = Box::new(move |cap: &str, op: &str| {
            assert_eq!(cap, "http.request");
            let req: HttpRequest = serde_json::from_str(op).unwrap();
            assert_eq!(req.method, "GET");
            seen.lock().unwrap().push(req.url.clone());
            let body = if req.url.contains("offset=0&limit=200") {
                r#"{"data":[{"id":"d1","mac":"aa:aa:aa:aa:aa:01"},{"id":"d2","mac":"aa:aa:aa:aa:aa:02"}],"count":2,"totalCount":3}"#
            } else if req.url.contains("offset=2&limit=200") {
                r#"{"data":[{"id":"d3","mac":"aa:aa:aa:aa:aa:03"}],"count":1,"totalCount":3}"#
            } else {
                panic!("unexpected request {}", req.url);
            };
            Ok::<String, String>(
                serde_json::to_string(&HttpResponse {
                    status: 200,
                    headers: vec![],
                    body: body.as_bytes().to_vec(),
                })
                .unwrap(),
            )
        });

        let cfg = UnifiConfig::new("https://10.0.0.1:8443", "k").insecure(true);
        let got = plugin_toolkit::capsink::with_cap_sink(sink, || {
            let rt = tokio::runtime::Builder::new_current_thread()
                .build()
                .unwrap();
            let client = cfg.build_client()?;
            rt.block_on(list_devices(&client, &cfg, "default"))
        })
        .unwrap();

        assert_eq!(got.len(), 3);
        assert_eq!(got[0].id, "d1");
        assert_eq!(got[1].id, "d2");
        assert_eq!(got[2].id, "d3");

        let urls = seen_urls.lock().unwrap();
        assert_eq!(urls.len(), 2, "{urls:?}");
        assert!(
            urls[1].contains("offset=2&limit=200"),
            "second request did not advance offset: {urls:?}"
        );
    }

    #[test]
    fn list_sites_errors_when_pagination_never_terminates() {
        let err = with_mock(
            &[(
                "/sites",
                200,
                r#"{"data":[{"id":"abc"}],"count":1,"totalCount":999999999}"#,
            )],
            |c, cfg| Box::pin(async move { list_sites(&c, &cfg).await }),
        )
        .unwrap_err();
        assert!(err.to_string().contains("pagination exceeded"), "{err}");
    }
}
