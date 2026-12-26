//! The desktop application's HTTP boundary. A request names its feature and
//! contains only that feature's permitted inputs.

use std::{
    path::PathBuf,
    sync::{
        Arc, Mutex, MutexGuard,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use gpui_pre::{Context, IntoElement};
use mkit::button::{Button, Size, Variant};

use crate::{app::Laika, settings::*, tiles_net::OSM, ui};

mod publish;

pub(crate) const UPDATE_HOST: &str = "api.github.com";
const RELEASE_FEED: &str = "https://api.github.com/repos/s4njee/laika/releases?per_page=20";
const NIGHTLY_FEED: &str = "https://api.github.com/repos/s4njee/laika/releases/tags/nightly";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Service {
    Updates,
    Tiles,
    Models,
    Plugins,
}

#[derive(Clone, Copy)]
pub(crate) enum Request<'a> {
    Releases {
        manual: bool,
        nightly: bool,
    },
    UpdateAsset {
        release: &'a crate::updates::Release,
        manual: bool,
        cache_epoch: u64,
    },
    Tile {
        template: &'a str,
        z: u8,
        x: u32,
        y: u32,
        cancel: &'a AtomicBool,
    },
    PluginUpload { grant: &'a crate::plugins::Installed, cancel: &'a AtomicBool },
    Model { model: crate::imaging::models::Model, approved: bool, cancel: &'a AtomicBool },
}

impl Request<'_> {
    fn service(self) -> Service {
        match self {
            Self::Releases { .. } | Self::UpdateAsset { .. } => Service::Updates,
            Self::Tile { .. } => Service::Tiles,
            Self::Model { .. } => Service::Models,
            Self::PluginUpload { .. } => Service::Plugins,
        }
    }

    fn url(self) -> Option<url::Url> {
        match self {
            Self::Releases { nightly, .. } => {
                url::Url::parse(if nightly { NIGHTLY_FEED } else { RELEASE_FEED }).ok()
            }
            Self::UpdateAsset { release, .. } => {
                let asset = release.asset.as_ref().filter(|_| release.valid())?;
                let mut url =
                    url::Url::parse("https://github.com/s4njee/laika/releases/download/").ok()?;
                url.path_segments_mut()
                    .ok()?
                    .pop_if_empty()
                    .push(&release.tag)
                    .push(&asset.name);
                Some(url)
            }
            Self::Tile {
                template, z, x, y, ..
            } => tile_url(template, z, x, y),
            Self::Model { model, .. } => Some(model.url()),
            Self::PluginUpload { grant, .. } => grant.endpoint(),
        }
    }
}

pub(crate) fn tile_url(template: &str, z: u8, x: u32, y: u32) -> Option<url::Url> {
    let suffix = template.strip_prefix("https://")?;
    let authority = suffix.split(['/', '?', '#']).next()?;
    if authority.contains(['{', '}', '@', '\\'])
        || template.len() > 2048
        || template
            .chars()
            .any(|c| c.is_control() || c.is_whitespace() || c == '\\')
        || !["{z}", "{x}", "{y}"]
            .into_iter()
            .all(|token| template.contains(token))
    {
        return None;
    }
    let url = url::Url::parse(
        &template
            .replace("{z}", &z.to_string())
            .replace("{x}", &x.to_string())
            .replace("{y}", &y.to_string()),
    )
    .ok()?;
    if url.scheme() == "https"
        && url.host().is_some()
        && url.username().is_empty()
        && url.password().is_none()
        && url.fragment().is_none()
    {
        Some(url)
    } else {
        None
    }
}

fn display_host(url: &url::Url) -> String {
    let host = url.host_str().unwrap_or_default();
    url.port()
        .map_or_else(|| host.to_owned(), |port| format!("{host}:{port}"))
}

pub(crate) fn tile_host(template: &str) -> Option<String> {
    tile_url(template, 0, 0, 0).as_ref().map(display_host)
}

#[derive(Clone, PartialEq, Eq)]
struct Policy {
    offline: bool,
    safe: bool,
    automatic_updates: bool,
    update_channel: String,
    download_updates: bool,
    update_cache_epoch: u64,
    skipped_stable: Option<String>,
    skipped_nightly: Option<String>,
    approved_map: Option<String>,
    models: bool,
    plugins: bool,
    plugin_grants: crate::plugins::Registry,
    publishing: bool,
    publish_grants: publish::Grants,
}

impl Policy {
    fn from_prefs(prefs: &Prefs, safe: bool) -> Self {
        let tile_url = prefs.get(&MAP_TILE_URL).as_deref().unwrap_or(OSM);
        let approved = prefs.value(&MAP_ONLINE)
            && prefs.get(&MAP_CONSENTED_SOURCE).as_deref() == Some(tile_url)
            && tile_host(tile_url).is_some();
        Self {
            offline: prefs.value(&WORK_OFFLINE),
            safe,
            automatic_updates: prefs.value(&UPDATE_AUTOMATIC),
            update_channel: prefs.get(&UPDATE_CHANNEL).clone(),
            download_updates: prefs.get(&UPDATE_DELIVERY) == "download",
            update_cache_epoch: prefs.value(&UPDATE_CACHE_EPOCH),
            skipped_stable: prefs.get(&UPDATE_SKIPPED_STABLE).clone(),
            skipped_nightly: prefs.get(&UPDATE_SKIPPED_NIGHTLY).clone(),
            approved_map: approved.then(|| tile_url.to_owned()),
            models: prefs.value(&MODEL_DOWNLOADS),
            plugins: prefs.value(&PLUGIN_NETWORK),
            plugin_grants: prefs.get(&PLUGINS).clone(),
            publishing: prefs.value(&PUBLISH_NETWORK),
            publish_grants: publish::grants(prefs),
        }
    }

    fn allows(&self, request: Request<'_>) -> bool {
        !self.offline
            && !self.safe
            && match request {
                Request::Releases { manual, nightly } => {
                    (manual || self.automatic_updates)
                        && nightly == (self.update_channel == "nightly")
                }
                Request::UpdateAsset {
                    release,
                    manual,
                    cache_epoch,
                } => {
                    let nightly = release.tag == "nightly";
                    let skipped = if nightly {
                        &self.skipped_nightly
                    } else {
                        &self.skipped_stable
                    };
                    self.download_updates
                        && (manual || self.automatic_updates)
                        && nightly == (self.update_channel == "nightly")
                        && self.update_cache_epoch == cache_epoch
                        && skipped.as_ref() != Some(&release.version)
                }
                Request::Tile {
                    template, cancel, ..
                } => {
                    self.approved_map.as_deref() == Some(template)
                        && !cancel.load(Ordering::Relaxed)
                }
                Request::PluginUpload { grant, cancel } => self.plugins && grant.enabled
                    && self.plugin_grants.get(&grant.manifest.id) == Some(grant)
                    && !cancel.load(Ordering::Relaxed),
                Request::Model { approved, cancel, .. } => self.models && approved && !cancel.load(Ordering::Relaxed),
            }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub(crate) struct LastUse {
    pub at: u64,
    pub host: String,
}

struct State {
    policy: Policy,
    path: Option<PathBuf>,
    epoch: u64,
    active: usize,
    clearing_tiles: bool,
    update_used: Option<LastUse>,
    tiles_used: Option<LastUse>,
    models_used: Option<LastUse>,
    plugin_used: Option<LastUse>,
    publish_used: std::collections::HashMap<uuid::Uuid, LastUse>,
}

#[derive(Clone)]
pub(crate) struct Network(Arc<Mutex<State>>);

pub(crate) struct Changes {
    pub maps: bool,
    pub updates: bool,
}

impl Network {
    pub(crate) fn new(prefs: &Prefs, safe: bool, path: Option<PathBuf>) -> Self {
        Self(Arc::new(Mutex::new(State {
            policy: Policy::from_prefs(prefs, safe),
            path,
            epoch: 0,
            active: 0,
            clearing_tiles: false,
            update_used: prefs
                .value(&UPDATE_NETWORK_AT)
                .or_else(|| prefs.value(&UPDATE_CHECKED_AT))
                .map(|at| LastUse {
                    at,
                    host: UPDATE_HOST.into(),
                }),
            tiles_used: prefs
                .value(&MAP_NETWORK_AT)
                .zip(prefs.get(&MAP_NETWORK_HOST).clone())
                .map(|(at, host)| LastUse { at, host }),
            models_used: prefs.value(&MODEL_NETWORK_AT).map(|at| LastUse {
                at, host: crate::imaging::models::HOST.into(),
            }),
            plugin_used: prefs.get(&PLUGIN_LAST_USE).clone(),
            publish_used: Default::default(),
        })))
    }

    fn lock(&self) -> MutexGuard<'_, State> {
        self.0.lock().unwrap_or_else(|error| error.into_inner())
    }

    pub(crate) fn configure(&self, prefs: &Prefs, safe: bool) -> Changes {
        let next = Policy::from_prefs(prefs, safe);
        let mut state = self.lock();
        let blocking = state.policy.offline != next.offline || state.policy.safe != next.safe;
        let maps = blocking || state.policy.approved_map != next.approved_map;
        let updates = blocking
            || state.policy.automatic_updates != next.automatic_updates
            || state.policy.update_channel != next.update_channel
            || state.policy.download_updates != next.download_updates;
        if state.policy != next {
            state.epoch = state.epoch.wrapping_add(1);
            state.policy = next;
        }
        Changes { maps, updates }
    }

    pub(crate) fn work_offline(&self) -> bool {
        self.lock().policy.offline
    }

    pub(crate) fn online_maps(&self) -> bool {
        let state = self.lock();
        !state.policy.offline
            && !state.policy.safe
            && !state.clearing_tiles
            && state.policy.approved_map.is_some()
    }

    pub(crate) fn clearing_tiles(&self) -> bool {
        self.lock().clearing_tiles
    }

    pub(crate) fn set_clearing_tiles(&self, clearing: bool) {
        let mut state = self.lock();
        if state.clearing_tiles != clearing {
            state.clearing_tiles = clearing;
            state.epoch = state.epoch.wrapping_add(1);
        }
    }

    pub(crate) fn preferences_path(&self) -> Option<PathBuf> {
        self.lock().path.clone()
    }

    pub(crate) fn last_use(&self, service: Service) -> Option<LastUse> {
        let state = self.lock();
        match service {
            Service::Updates => state.update_used.clone(),
            Service::Tiles => state.tiles_used.clone(),
            Service::Models => state.models_used.clone(),
            Service::Plugins => state.plugin_used.clone(),
        }
    }

    fn begin<'a>(&'a self, request: Request<'a>, host: String) -> Result<Lease<'a>, Error> {
        let mut state = self.lock();
        if (state.clearing_tiles && request.service() == Service::Tiles)
            || !state.policy.allows(request)
        {
            return Err(Error::Blocked);
        }
        state.active += 1;
        let used = LastUse { at: now(), host };
        let slot = match request.service() {
            Service::Updates => &mut state.update_used,
            Service::Tiles => &mut state.tiles_used,
            Service::Models => &mut state.models_used,
            Service::Plugins => &mut state.plugin_used,
        };
        let changed = slot.as_ref() != Some(&used);
        *slot = Some(used.clone());
        Ok(Lease {
            network: self,
            request,
            epoch: state.epoch,
            persist: state
                .path
                .clone()
                .filter(|_| changed)
                .map(|path| (path, used)),
        })
    }

    /// All HTTP requests, redirects, and body limits are defined here. The feature calls
    /// cannot supply their own agent or send an arbitrary URL.
    pub(crate) fn get(&self, request: Request<'_>) -> Result<Response, Error> {
        if matches!(request, Request::PluginUpload { .. }) {
            return Err(Error::InvalidSource);
        }
        let url = request.url().ok_or(Error::InvalidSource)?;
        let lease = self.begin(request, display_host(&url))?;
        let (agent, limit, accept) = match request {
            Request::Releases { .. } => (
                UPDATE_HTTP.get_or_init(|| agent(10, "Laika")),
                2 * 1024 * 1024,
                Some("application/vnd.github+json"),
            ),
            Request::UpdateAsset { .. } | Request::PluginUpload { .. } => return Err(Error::InvalidSource),
            Request::Tile { .. } => (
                TILE_HTTP.get_or_init(|| agent(8, "Laika/0.2 (https://github.com/s4njee/laika)")),
                2_097_152,
                None,
            ),
            Request::Model { model, .. } => (
                MODEL_HTTP.get_or_init(|| agent(90, "Laika")),
                model.bytes() as u64,
                None,
            ),
        };
        if !lease.allowed() {
            return Err(Error::Blocked);
        }
        let builder = agent.get(url.as_str());
        let builder = if let Some(accept) = accept {
            builder.header("Accept", accept)
        } else {
            builder
        };
        let mut response = builder
            .call()
            .map_err(|error| Error::Transport(error.to_string()))?;
        if matches!(request, Request::Model { model, .. } if model.uses_release_asset())
            && response.status().is_redirection()
        {
            let destination = response.headers().get("location").and_then(|header| header.to_str().ok())
                .and_then(github_asset_redirect)
                .ok_or(Error::InvalidSource)?;
            if !lease.allowed() {
                return Err(Error::Blocked);
            }
            response = agent.get(destination.as_str()).call()
                .map_err(|error| Error::Transport(error.to_string()))?;
        }
        if response.status() != 200 {
            return Err(Error::Http(response.status().as_u16()));
        }
        let cache_control = response
            .headers()
            .get("cache-control")
            .and_then(|value| value.to_str().ok())
            .unwrap_or_default()
            .to_owned();
        let body = response
            .body_mut()
            .with_config()
            .limit(limit)
            .read_to_vec()
            .map_err(|error| Error::Transport(error.to_string()))?;
        if !lease.allowed() {
            return Err(Error::Blocked);
        }
        Ok(Response {
            body,
            cache_control,
            epoch: lease.epoch,
        })
    }

    pub(crate) fn still_current(&self, response: &Response, request: Request<'_>) -> bool {
        let state = self.lock();
        state.epoch == response.epoch && state.policy.allows(request)
    }

    pub(crate) fn download_update(
        &self,
        release: &crate::updates::Release,
        manual: bool,
        cache_epoch: u64,
        target: &mut std::fs::File,
    ) -> Result<(), String> {
        let request = Request::UpdateAsset {
            release,
            manual,
            cache_epoch,
        };
        let url = request.url().ok_or("Invalid update package source.")?;
        let asset = release
            .asset
            .as_ref()
            .ok_or("No update package is available.")?;
        let lease = self
            .begin(request, display_host(&url))
            .map_err(|error| error.to_string())?;
        let agent = DOWNLOAD_HTTP.get_or_init(|| agent(300, "Laika"));
        let fetch = |url: &url::Url| {
            if !lease.allowed() {
                return Err(Error::Blocked.to_string());
            }
            agent
                .get(url.as_str())
                .call()
                .map_err(|_| "Couldn’t reach GitHub’s update server.".into())
        };
        let mut response = fetch(&url)?;
        if response.status().is_redirection() {
            let redirected = response
                .headers()
                .get("location")
                .and_then(|value| value.to_str().ok())
                .and_then(github_asset_redirect)
                .ok_or("GitHub returned an unexpected update download destination.")?;
            response = fetch(&redirected)?;
        }
        if response.status() != 200 {
            return Err(format!(
                "The update server returned HTTP {}.",
                response.status().as_u16()
            ));
        }
        asset.copy_verified(response.body_mut().as_reader(), target, || lease.allowed())
    }

    pub(crate) fn check_plugin_upload(
        &self, grant: &crate::plugins::Installed, cancel: &AtomicBool,
    ) -> Result<(), Error> {
        let request = Request::PluginUpload { grant, cancel };
        let path = {
            let state = self.lock();
            if !state.policy.allows(request) {
                return Err(Error::Blocked);
            }
            state.path.clone()
        };
        if let Some(path) = path {
            // A headless process can change the grant or go offline while Laika is open.
            let prefs = Prefs::load(&path);
            if prefs.value(&WORK_OFFLINE) || !prefs.value(&PLUGIN_NETWORK)
                || prefs.get(&PLUGINS).get(&grant.manifest.id) != Some(grant)
            {
                return Err(Error::Blocked);
            }
        }
        Ok(())
    }

    pub(crate) fn upload_plugin_jpeg(
        &self, grant: &crate::plugins::Installed, jpeg: &[u8], cancel: &AtomicBool,
    ) -> Result<(), Error> {
        if jpeg.len() > 32 * 1024 * 1024 || !jpeg.starts_with(&[0xff, 0xd8]) {
            return Err(Error::InvalidSource);
        }
        let request = Request::PluginUpload { grant, cancel };
        let url = request.url().ok_or(Error::InvalidSource)?;
        self.check_plugin_upload(grant, cancel)?;
        let lease = self.begin(request, display_host(&url))?;
        let agent = PLUGIN_HTTP.get_or_init(|| ureq::Agent::config_builder()
            .proxy(None)
            .max_redirects(0)
            .http_status_as_error(false)
            .timeout_global(Some(Duration::from_secs(30)))
            .user_agent("Laika")
            .build().into());
        let mut reader = PluginBody { lease: &lease, remaining: jpeg };
        if !lease.allowed() {
            return Err(Error::Blocked);
        }
        let response = agent.post(url.as_str())
            .header("Content-Type", "image/jpeg")
            .header("Content-Length", jpeg.len().to_string())
            .header("Connection", "close")
            .send(ureq::SendBody::from_reader(&mut reader))
            .map_err(|error| if lease.allowed() { Error::Transport(error.to_string()) } else { Error::Blocked })?;
        if response.status().is_success() {
            Ok(())
        } else {
            Err(Error::Http(response.status().as_u16()))
        }
    }

    pub(crate) fn offline_label(&self) -> Option<&'static str> {
        let state = self.lock();
        state.policy.offline.then_some(if state.active == 0 {
            "Work offline"
        } else {
            "Going offline…"
        })
    }
}

struct PluginBody<'a, 'b> {
    lease: &'a Lease<'b>,
    remaining: &'a [u8],
}

impl std::io::Read for PluginBody<'_, '_> {
    fn read(&mut self, buffer: &mut [u8]) -> std::io::Result<usize> {
        if !self.lease.allowed() {
            return Err(std::io::Error::other("Plug-in upload permission changed."));
        }
        std::io::Read::read(&mut self.remaining, buffer)
    }
}

struct Lease<'a> {
    network: &'a Network,
    request: Request<'a>,
    epoch: u64,
    persist: Option<(PathBuf, LastUse)>,
}

impl Lease<'_> {
    fn allowed(&self) -> bool {
        let state = self.network.lock();
        state.epoch == self.epoch && state.policy.allows(self.request)
    }
}

impl Drop for Lease<'_> {
    fn drop(&mut self) {
        self.network.lock().active -= 1;
        if let Some((path, used)) = self.persist.take() {
            let _ = Prefs::modify_when(&path, |prefs| match self.request.service() {
                Service::Updates
                    if prefs
                        .value(&UPDATE_NETWORK_AT)
                        .is_none_or(|at| at <= used.at) =>
                {
                    prefs.set(&UPDATE_NETWORK_AT, Some(used.at));
                    true
                }
                Service::Tiles if prefs.value(&MAP_NETWORK_AT).is_none_or(|at| at <= used.at) => {
                    prefs.set(&MAP_NETWORK_AT, Some(used.at));
                    prefs.set(&MAP_NETWORK_HOST, Some(used.host));
                    true
                }
                Service::Models if prefs.value(&MODEL_NETWORK_AT).is_none_or(|at| at <= used.at) => {
                    prefs.set(&MODEL_NETWORK_AT, Some(used.at));
                    true
                }
                Service::Plugins if prefs.get(&PLUGIN_LAST_USE).as_ref().is_none_or(|last| last.at <= used.at) => {
                    prefs.set(&PLUGIN_LAST_USE, Some(used));
                    true
                }
                _ => false,
            });
        }
    }
}

pub(crate) struct Response {
    pub body: Vec<u8>,
    pub cache_control: String,
    epoch: u64,
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Error {
    Blocked,
    InvalidSource,
    Http(u16),
    Transport(String),
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Blocked => f.write_str("Network access is paused or permission has changed."),
            Self::InvalidSource => f.write_str("The network source is invalid."),
            Self::Http(code) => write!(f, "The server returned HTTP {code}."),
            Self::Transport(error) => f.write_str(error),
        }
    }
}

static UPDATE_HTTP: std::sync::OnceLock<ureq::Agent> = std::sync::OnceLock::new();
static DOWNLOAD_HTTP: std::sync::OnceLock<ureq::Agent> = std::sync::OnceLock::new();
static TILE_HTTP: std::sync::OnceLock<ureq::Agent> = std::sync::OnceLock::new();
static PLUGIN_HTTP: std::sync::OnceLock<ureq::Agent> = std::sync::OnceLock::new();
static MODEL_HTTP: std::sync::OnceLock<ureq::Agent> = std::sync::OnceLock::new();

fn agent(timeout: u64, user_agent: &str) -> ureq::Agent {
    ureq::Agent::config_builder()
        .https_only(true)
        .max_redirects(0)
        .timeout_global(Some(Duration::from_secs(timeout)))
        .user_agent(user_agent)
        .build()
        .into()
}

fn github_asset_redirect(location: &str) -> Option<url::Url> {
    let url = url::Url::parse(location).ok()?;
    (url.scheme() == "https"
        && url.port().is_none()
        && url.username().is_empty()
        && url.password().is_none()
        && matches!(
            url.host_str(),
            Some("release-assets.githubusercontent.com" | "objects.githubusercontent.com")
        ))
    .then_some(url)
}

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

impl Laika {
    pub(crate) fn set_work_offline(&mut self, offline: bool, cx: &mut Context<Self>) {
        self.change_preferences(cx, |prefs| prefs.set(&WORK_OFFLINE, offline));
    }

    pub(crate) fn apply_network_preferences(&mut self, cx: &mut Context<Self>) {
        let changed = self.network.configure(&self.prefs, self.safe_mode);
        if changed.maps {
            self.map.tiles.reset();
        }
        if changed.updates {
            self.apply_update_preferences(self.prefs.clone(), cx);
        }
    }

    pub(crate) fn offline_badge(&self, cx: &mut Context<Self>) -> Option<impl IntoElement + use<>> {
        let label = self.network.offline_label()?;
        Some(
            Button::new(label)
                .id(ui::id("header-work-offline"))
                .size(Size::Small)
                .variant(Variant::Secondary)
                .on_click(cx.listener(|app, _, _, cx| {
                    app.open_settings_at(WORK_OFFLINE.definition.id, cx)
                })),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{fs, path::Path};

    #[test]
    fn people_models_require_download_permission_and_approval() {
        use crate::imaging::models::{HOST, Model};

        let mut prefs = Prefs::default();
        let network = Network::new(&prefs, false, None);
        let cancel = AtomicBool::new(false);
        let model = |approved| Request::Model { model: Model::YuNet, approved, cancel: &cancel };
        assert!(matches!(network.get(model(true)), Err(Error::Blocked)));
        prefs.set(&MODEL_DOWNLOADS, true);
        network.configure(&prefs, false);
        assert!(matches!(network.get(model(false)), Err(Error::Blocked)));
        let lease = network.begin(model(true), HOST.into()).unwrap();
        assert!(lease.allowed());
        assert_eq!(network.last_use(Service::Models).unwrap().host, HOST);
        cancel.store(true, Ordering::Relaxed);
        assert!(!lease.allowed());
        cancel.store(false, Ordering::Relaxed);
        prefs.set(&WORK_OFFLINE, true);
        network.configure(&prefs, false);
        assert!(!lease.allowed());
        assert!(matches!(network.get(model(true)), Err(Error::Blocked)));
    }

    #[test]
    fn plugin_uploads_require_the_identical_approval_and_online_switch() {
        use crate::plugins::{Installed, Permission};

        let mut prefs = Prefs::default();
        let network = Network::new(&prefs, false, None);
        let manifest = serde_json::from_value(serde_json::json!({
            "api": 1,
            "id": "test.upload",
            "name": "Local test",
            "permission": {"kind": "export", "endpoint": "http://127.0.0.1:1/upload"}
        })).unwrap();
        let allowed = Installed { manifest, sha256: "0".repeat(64), enabled: true };
        let cancel = AtomicBool::new(false);
        assert!(!prefs.value(&PLUGIN_NETWORK));
        assert!(prefs.edit(&PLUGINS).approve(allowed.clone()));
        network.configure(&prefs, false);
        assert_eq!(network.check_plugin_upload(&allowed, &cancel), Err(Error::Blocked));
        prefs.set(&PLUGIN_NETWORK, true);
        network.configure(&prefs, false);
        assert_eq!(network.check_plugin_upload(&allowed, &cancel), Ok(()));
        let mut changed = allowed.clone();
        changed.manifest.permission = Permission::Export { endpoint: "http://127.0.0.1:2/upload".into() };
        assert_eq!(network.check_plugin_upload(&changed, &cancel), Err(Error::Blocked));
        prefs.set(&WORK_OFFLINE, true);
        network.configure(&prefs, false);
        assert_eq!(network.check_plugin_upload(&allowed, &cancel), Err(Error::Blocked));
        prefs.set(&WORK_OFFLINE, false);
        prefs.edit(&PLUGINS).revoke("test.upload");
        network.configure(&prefs, false);
        assert_eq!(network.check_plugin_upload(&allowed, &cancel), Err(Error::Blocked));
        assert!(network.last_use(Service::Plugins).is_none());
    }

    #[test]
    fn offline_overrides_every_saved_permission_and_one_time_checks() {
        let mut prefs = Prefs::default();
        prefs.set(&UPDATE_AUTOMATIC, true);
        prefs.set(&MAP_ONLINE, true);
        prefs.set(&MAP_CONSENTED_SOURCE, Some(OSM.to_owned()));
        prefs.set(&MODEL_DOWNLOADS, true);
        prefs.set(&PUBLISH_NETWORK, true);
        prefs.set(&WORK_OFFLINE, true);
        let network = Network::new(&prefs, false, None);
        let cancel = AtomicBool::new(false);
        for request in [
            Request::Releases {
                manual: false,
                nightly: false,
            },
            Request::Releases {
                manual: true,
                nightly: false,
            },
            Request::Tile {
                template: OSM,
                z: 10,
                x: 100,
                y: 200,
                cancel: &cancel,
            },
        ] {
            assert!(matches!(network.get(request), Err(Error::Blocked)));
            assert!(network.last_use(request.service()).is_none());
        }
        assert_eq!(network.offline_label(), Some("Work offline"));
    }

    #[test]
    fn consent_is_specific_and_work_offline_waits_for_active_requests() {
        let mut prefs = Prefs::default();
        let network = Network::new(&prefs, false, None);
        let release = Request::Releases {
            manual: false,
            nightly: false,
        };
        assert!(matches!(network.get(release), Err(Error::Blocked)));
        assert!(!prefs.value(&MAP_ONLINE));
        assert!(!prefs.value(&MODEL_DOWNLOADS));
        assert!(!prefs.value(&PUBLISH_NETWORK));

        prefs.set(&MAP_ONLINE, true);
        prefs.set(&MAP_CONSENTED_SOURCE, Some(OSM.to_owned()));
        network.configure(&prefs, false);
        let cancel = AtomicBool::new(false);
        let tile = |template| Request::Tile {
            template,
            z: 0,
            x: 0,
            y: 0,
            cancel: &cancel,
        };
        let other = "https://tiles.example/{z}/{x}/{y}.png";
        assert!(matches!(network.get(tile(other)), Err(Error::Blocked)));
        let lease = network.begin(tile(OSM), tile_host(OSM).unwrap()).unwrap();
        assert!(lease.allowed());
        assert_eq!(
            network.last_use(Service::Tiles).unwrap().host,
            "tile.openstreetmap.org"
        );

        prefs.set(&WORK_OFFLINE, true);
        network.configure(&prefs, false);
        assert!(!lease.allowed());
        assert_eq!(network.offline_label(), Some("Going offline…"));
        assert!(matches!(network.get(tile(OSM)), Err(Error::Blocked)));
        drop(lease);
        assert_eq!(network.offline_label(), Some("Work offline"));
    }

    #[test]
    fn map_disclosure_uses_the_real_host_and_never_includes_query_parameters() {
        assert_eq!(
            tile_host("https://tiles.example:8443/{z}/{x}/{y}?token=value").as_deref(),
            Some("tiles.example:8443")
        );
        for template in [
            "http://tiles.example/{z}/{x}/{y}",
            "https://tiles.example@other.example/{z}/{x}/{y}",
            "https://{z}.tiles.example/{x}/{y}",
            "https://tiles.example/{z}/{x}/{y}#fragment",
        ] {
            assert_eq!(tile_host(template), None, "{template}");
        }
    }

    #[test]
    fn native_network_transport_and_url_launches_live_at_the_registered_boundaries() {
        let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
        let mut directories = vec![src.clone()];
        let mut violations = Vec::new();
        while let Some(directory) = directories.pop() {
            for entry in fs::read_dir(directory).unwrap() {
                let path = entry.unwrap().path();
                if path.is_dir() {
                    directories.push(path);
                    continue;
                }
                if path.extension().and_then(|ext| ext.to_str()) != Some("rs") {
                    continue;
                }
                let relative = path.strip_prefix(&src).unwrap();
                if relative == Path::new("network.rs") || relative == Path::new("network/publish.rs") {
                    continue;
                }
                for (index, line) in fs::read_to_string(&path).unwrap().lines().enumerate() {
                    let line = line.trim();
                    // The browser-only Photos fixture reads files hosted beside that page.
                    let browser_fixture = relative == Path::new("photos_page.rs")
                        && [
                            r#"const listing = await (await fetch(base + "listing.json", { cache: "no-store" })).json();"#,
                            r#"const response = await fetch(base + path, { cache: "no-store" });"#,
                        ].contains(&line);
                    let direct_transport = [
                        "ureq::",
                        "reqwest::",
                        "hyper::",
                        "curl::",
                        "ssh2::",
                        "isahc::",
                        "surf::",
                        "TcpStream",
                        "TcpListener",
                        "UdpSocket",
                        "NSURLSession",
                        "WinHttp",
                        "std::net::",
                        "tokio::net::",
                        "Command::new(\"curl\")",
                        "Command::new(\"wget\")",
                        ".http_client(",
                        "await fetch(",
                        ".fetch_with_",
                        "XMLHttpRequest",
                        "WebSocket::new",
                    ]
                    .iter()
                    .any(|api| line.contains(api));
                    if direct_transport && !browser_fixture
                        || line.contains(".open_url(") && relative != Path::new("web_link.rs")
                    {
                        violations.push(format!("{}:{}", relative.display(), index + 1));
                    }
                }
            }
        }
        assert!(
            violations.is_empty(),
            "register network access through network.rs and browser launches through web_link.rs: {}",
            violations.join(", ")
        );
    }
}
