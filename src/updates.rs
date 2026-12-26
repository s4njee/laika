//! Optional update checks, cached results, and package delivery.

use std::{
    path::Path,
    sync::Arc,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use gpui_pre::{Context, Entity, Task, Window};
use mkit::button::{Button, Size, Variant};
use mkit::dialog::Dialog;
use semver::Version;

#[path = "updates_package.rs"]
mod package;
#[path = "updates_release.rs"]
mod release;
#[path = "updates_ui.rs"]
mod ui_view;

use package::{Downloaded, Package};
use release::Channel;
pub(crate) use release::{Asset, Release};

use crate::app::Laika;
use crate::network::{Network, Request};
use crate::settings::*;
use crate::ui;

const UPDATE_INTERVAL: Duration = Duration::from_secs(24 * 60 * 60);
const VERSION: &str = match option_env!("LAIKA_RELEASE_VERSION") {
    Some(version) => version,
    None => env!("CARGO_PKG_VERSION"),
};

#[derive(Default)]
pub(crate) struct Updates {
    prefs: Prefs,
    checking: bool,
    manual: bool,
    timer: Option<Task<()>>,
    download: Option<Arc<Downloaded>>,
    downloading: bool,
    clearing_downloads: bool,
    download_error: Option<String>,
    notes: Option<(Entity<Dialog>, gpui_pre::Subscription)>,
}

impl Updates {
    pub(crate) fn from_prefs(prefs: Prefs) -> Self {
        Self {
            prefs,
            ..Self::default()
        }
    }

    fn offer(&self) -> Option<Release> {
        let channel = Channel::selected(&self.prefs);
        let release =
            self.prefs.get(&UPDATE_RELEASE).clone().or_else(|| {
                Release::from_old_tag(self.prefs.get(&UPDATE_LATEST_TAG).as_deref()?)
            })?;
        let current = Version::parse(VERSION).ok()?;
        (release.channel() == channel
            && release.newer_than(&current)
            && self.prefs.get(channel.skip_key()).as_ref() != Some(&release.version))
        .then_some(release)
    }
}

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

fn check_in(prefs: &Prefs, at: u64) -> Duration {
    prefs
        .value(&UPDATE_CHECKED_AT)
        .map_or(Duration::ZERO, |then| {
            UPDATE_INTERVAL.saturating_sub(Duration::from_secs(at.saturating_sub(then)))
        })
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct CheckScope {
    channel: Channel,
    epoch: u64,
}

impl CheckScope {
    fn for_prefs(prefs: &Prefs) -> Self {
        Self {
            channel: Channel::selected(prefs),
            epoch: prefs.value(&UPDATE_CACHE_EPOCH),
        }
    }
}

fn fetch_release(
    network: &Network,
    channel: Channel,
    manual: bool,
) -> Result<Option<Release>, String> {
    let current = Version::parse(VERSION).map_err(|error| error.to_string())?;
    let response = network
        .get(Request::Releases {
            manual,
            nightly: channel == Channel::Nightly,
        })
        .map_err(|error| error.to_string())?;
    let feed = serde_json::from_slice(&response.body).map_err(|error| error.to_string())?;
    let suffixes = Package::installed().map_or(&[][..], |package| package.suffixes());
    let release = release::latest(&feed, channel, suffixes)
        .ok_or_else(|| format!("GitHub returned no matching {} release.", channel.label()))?;
    Ok(release.newer_than(&current).then_some(release))
}

fn begin_check(prefs: &mut Prefs, scope: CheckScope, manual: bool, attempt: u64) -> bool {
    if prefs.value(&WORK_OFFLINE)
        || CheckScope::for_prefs(prefs) != scope
        || !manual && (!prefs.value(&UPDATE_AUTOMATIC) || !check_in(prefs, attempt).is_zero())
    {
        return false;
    }
    prefs.set(&UPDATE_CHECKED_AT, Some(attempt));
    prefs.set(&UPDATE_RESULT, None);
    true
}

fn record_check(
    prefs: &mut Prefs,
    scope: CheckScope,
    attempt: u64,
    result: Result<Option<Release>, String>,
) -> bool {
    if CheckScope::for_prefs(prefs) != scope
        || prefs.value(&WORK_OFFLINE)
        || prefs.value(&UPDATE_CHECKED_AT) != Some(attempt)
    {
        return false;
    }
    let message = match result {
        Ok(release) => {
            let message = match &release {
                Some(release)
                    if prefs.get(scope.channel.skip_key()).as_ref() == Some(&release.version) =>
                {
                    format!("Skipped {}.", release.title())
                }
                Some(release) => format!("{} is available.", release.title()),
                None => format!(
                    "Laika is up to date on the {} channel.",
                    scope.channel.label()
                ),
            };
            prefs.set(&UPDATE_RELEASE, release);
            prefs.set(&UPDATE_LATEST_TAG, None);
            message
        }
        Err(error) => {
            log::warn!("Update check failed: {error}");
            format!(
                "Couldn’t check the {} channel. Try again.",
                scope.channel.label()
            )
        }
    };
    prefs.set(&UPDATE_RESULT, Some(message));
    true
}

fn check(
    path: &Path,
    scope: CheckScope,
    manual: bool,
    fetch: impl FnOnce() -> Result<Option<Release>, String>,
) -> Result<(Prefs, bool), String> {
    let attempt = now();
    let mut claimed = false;
    let prefs = Prefs::modify_when(path, |prefs| {
        claimed = begin_check(prefs, scope, manual, attempt);
        claimed
    })
    .map_err(|error| format!("Couldn’t save the update check. {error}"))?;
    if !claimed {
        return Ok((prefs, false));
    }
    // Claim the daily attempt before connecting, including failures and concurrent launches.
    let result = fetch();
    let mut recorded = false;
    let prefs = Prefs::modify_when(path, |prefs| {
        recorded = record_check(prefs, scope, attempt, result);
        recorded
    })
    .map_err(|error| format!("Couldn’t save the update result. {error}"))?;
    Ok((prefs, recorded))
}

impl Laika {
    pub(crate) fn schedule_update_check(&mut self, cx: &mut Context<Self>) {
        self.set_update_timer(check_in(&self.updates.prefs, now()), cx);
    }

    fn set_update_timer(&mut self, delay: Duration, cx: &mut Context<Self>) {
        self.updates.timer = (self.automatic_updates()
            && !self.updates.checking
            && !self.safe_mode
            && !self.network.work_offline())
        .then(|| {
            cx.spawn(async move |app, cx| {
                cx.background_executor().timer(delay).await;
                app.update(cx, |app, cx| app.check_for_updates(false, cx))
                    .ok();
            })
        });
    }

    pub(crate) fn request_update_check(&mut self, cx: &mut Context<Self>) {
        if self.network.work_offline() || self.automatic_updates() {
            self.check_for_updates(true, cx);
        } else {
            self.open_settings_at(UPDATE_AUTOMATIC.definition.id, cx);
        }
    }

    pub(crate) fn check_for_updates(&mut self, manual: bool, cx: &mut Context<Self>) {
        if self.network.work_offline() || self.safe_mode {
            if manual {
                if self.safe_mode {
                    self.show_notice("Update checks are paused in Safe Mode.", cx);
                } else {
                    self.show_settings_notice("Work offline is on. Turn it off in Privacy to check for updates.", WORK_OFFLINE.definition, cx);
                }
            }
            return;
        }
        if self.updates.checking {
            if manual {
                self.updates.manual = true;
                self.show_notice("Checking GitHub for updates…", cx);
            }
            return;
        }
        self.updates.timer = None;
        self.updates.checking = true;
        self.updates.manual = manual;
        if manual {
            self.show_notice("Checking GitHub for updates…", cx);
        }
        cx.notify();
        let network = self.network.clone();
        let path = network.preferences_path();
        let mut prefs = self.updates.prefs.clone();
        let scope = CheckScope::for_prefs(&prefs);
        let job = cx.background_executor().spawn(async move {
            let fetch = || fetch_release(&network, scope.channel, manual);
            if let Some(path) = path {
                return check(&path, scope, manual, fetch);
            }
            let attempt = now();
            let recorded = begin_check(&mut prefs, scope, manual, attempt)
                && record_check(&mut prefs, scope, attempt, fetch());
            Ok((prefs, recorded))
        });
        cx.spawn(async move |app, cx| {
            let result = job.await;
            let _ = app.update(cx, |app, cx| {
                app.finish_update_check(result, scope, !manual, cx)
            });
        })
        .detach();
    }

    fn finish_update_check(
        &mut self,
        result: Result<(Prefs, bool), String>,
        scope: CheckScope,
        automatic: bool,
        cx: &mut Context<Self>,
    ) {
        self.updates.checking = false;
        let manual_message = std::mem::take(&mut self.updates.manual);
        if CheckScope::for_prefs(&self.prefs) != scope || self.network.work_offline() {
            self.schedule_update_check(cx);
            cx.notify();
            return;
        }
        match result {
            Ok((prefs, recorded)) => {
                self.updates.prefs = prefs;
                self.drop_previous_download();
                if recorded
                    && manual_message
                    && let Some(message) = self.updates.prefs.get(&UPDATE_RESULT).clone()
                {
                    self.show_notice(message, cx);
                }
                if recorded && automatic && !manual_message {
                    self.download_update(false, cx);
                }
                self.schedule_update_check(cx);
            }
            Err(error) => {
                self.updates.prefs.set(&UPDATE_RESULT, Some(error.clone()));
                if manual_message {
                    self.show_notice(error, cx);
                }
                self.set_update_timer(UPDATE_INTERVAL, cx);
            }
        }
        cx.notify();
    }

    pub(crate) fn automatic_updates(&self) -> bool {
        self.updates.prefs.value(&UPDATE_AUTOMATIC)
    }

    pub(crate) fn update_check_running(&self) -> bool {
        self.updates.checking
    }

    pub(crate) fn update_check_summary(&self) -> String {
        if self.updates.checking {
            return format!(
                "Checking the {} channel…",
                Channel::selected(&self.updates.prefs).label()
            );
        }
        let Some(at) = self
            .updates
            .prefs
            .value(&UPDATE_CHECKED_AT)
            .and_then(|at| i64::try_from(at).ok())
            .and_then(|at| chrono::DateTime::from_timestamp(at, 0))
        else {
            return self
                .updates
                .prefs
                .get(&UPDATE_RESULT)
                .clone()
                .unwrap_or_else(|| "Last check · Never".into());
        };
        let result = self
            .updates
            .prefs
            .get(&UPDATE_RESULT)
            .as_deref()
            .unwrap_or("No result recorded.");
        format!(
            "Last check · {} · {result}",
            at.with_timezone(&chrono::Local).format("%Y-%m-%d %H:%M")
        )
    }

    pub(crate) fn set_automatic_updates(&mut self, automatic: bool, cx: &mut Context<Self>) {
        if self.safe_mode {
            self.show_notice("Update checks are paused in Safe Mode.", cx);
            return;
        }
        self.change_preferences(cx, |prefs| prefs.set(&UPDATE_AUTOMATIC, automatic));
    }

    pub(crate) fn has_release_cache(&self) -> bool {
        !self.updates.clearing_downloads
            && (self.updates.prefs.get(&UPDATE_RELEASE).is_some()
                || self.updates.prefs.get(&UPDATE_LATEST_TAG).is_some()
                || self.updates.download.is_some()
                || self.updates.downloading
                || package::has_staged_packages())
    }

    pub(crate) fn clear_release_cache(&mut self, cx: &mut Context<Self>) {
        if self.change_preferences(cx, |prefs| {
            prefs.set(&UPDATE_LATEST_TAG, None);
            prefs.set(&UPDATE_RELEASE, None);
            prefs.set(
                &UPDATE_CACHE_EPOCH,
                prefs.value(&UPDATE_CACHE_EPOCH).wrapping_add(1),
            );
        }) {
            self.apply_update_preferences(self.prefs.clone(), cx);
            self.updates.download_error = None;
            self.updates.clearing_downloads = true;
            let work = cx
                .background_executor()
                .spawn(async { package::clear_staged_packages() });
            cx.spawn(async move |app, cx| {
                let result = work.await;
                let _ = app.update(cx, |app, cx| {
                    app.updates.clearing_downloads = false;
                    if let Err(error) = result {
                        app.show_notice(format!("Couldn’t clear downloaded updates. {error}"), cx);
                    }
                    cx.notify();
                });
            })
            .detach();
        }
    }

    fn skip_update(&mut self, release: &Release, window: &mut Window, cx: &mut Context<Self>) {
        if self.change_preferences(cx, |prefs| {
            prefs.set(release.channel().skip_key(), Some(release.version.clone()))
        }) {
            self.apply_update_preferences(self.prefs.clone(), cx);
            self.close_release_notes(window, cx);
        }
    }

    fn drop_previous_download(&mut self) {
        if let Some(download) = &self.updates.download
            && !self
                .updates
                .offer()
                .is_some_and(|offer| offer == download.release)
        {
            self.updates.download = None;
        }
    }

    pub(crate) fn apply_update_preferences(&mut self, mut prefs: Prefs, cx: &mut Context<Self>) {
        if !self.prefs_enabled {
            // In-memory catalogs have no on-disk check record to reload.
            prefs.set(
                &UPDATE_CHECKED_AT,
                self.updates.prefs.value(&UPDATE_CHECKED_AT),
            );
            prefs.set(
                &UPDATE_RESULT,
                self.updates.prefs.get(&UPDATE_RESULT).clone(),
            );
            if CheckScope::for_prefs(&prefs).epoch
                == CheckScope::for_prefs(&self.updates.prefs).epoch
            {
                prefs.set(
                    &UPDATE_RELEASE,
                    self.updates.prefs.get(&UPDATE_RELEASE).clone(),
                );
            }
        }
        self.updates.prefs = prefs;
        self.drop_previous_download();
        self.schedule_update_check(cx);
        cx.notify();
    }

    pub(crate) fn update_offer(&self) -> bool {
        self.updates.offer().is_some()
    }

    pub(crate) fn render_update_badge(&self, cx: &mut Context<Self>) -> Option<Button> {
        self.updates.offer().map(|release| {
            let label = if release.tag == "nightly" {
                "Nightly update available"
            } else {
                "Update available"
            };
            Button::new(label)
                .id(ui::id("update-available"))
                .variant(Variant::Ghost)
                .size(Size::Small)
                .on_click(cx.listener(|app, _, _, cx| app.open_release_notes(cx)))
        })
    }

    fn download_update(&mut self, manual: bool, cx: &mut Context<Self>) {
        if self.updates.downloading
            || self.updates.clearing_downloads
            || self.updates.download.is_some()
            || self.network.work_offline()
            || self.safe_mode
            || self.updates.prefs.get(&UPDATE_DELIVERY) != "download"
        {
            return;
        }
        let Some(release) = self.updates.offer().filter(download_supported) else {
            return;
        };
        self.updates.downloading = true;
        self.updates.download_error = None;
        let network = self.network.clone();
        let scope = CheckScope::for_prefs(&self.updates.prefs);
        let job_release = release.clone();
        let work = cx
            .background_executor()
            .spawn(async move { Downloaded::stage(&network, job_release, manual, scope.epoch) });
        cx.spawn(async move |app, cx| {
            let result = work.await;
            let _ = app.update(cx, |app, cx| {
                app.updates.downloading = false;
                if CheckScope::for_prefs(&app.updates.prefs) == scope
                    && app.updates.offer().as_ref() == Some(&release)
                    && app.updates.prefs.get(&UPDATE_DELIVERY) == "download"
                {
                    match result {
                        Ok(package) => {
                            app.updates.download = Some(Arc::new(package));
                            app.show_notice(
                                "Update downloaded. Review Release Notes to install.",
                                cx,
                            );
                        }
                        Err(error) => app.updates.download_error = Some(error),
                    }
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }
}

fn download_supported(release: &Release) -> bool {
    Package::installed().is_some_and(|package| {
        release
            .asset
            .as_ref()
            .is_some_and(|asset| package.matches(asset))
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn stable() -> Release {
        Release::from_old_tag("v9.0.0").unwrap()
    }

    fn nightly_feed(version: &str) -> serde_json::Value {
        json!({
            "tag_name": "nightly", "draft": false, "prerelease": true,
            "body": "### New export tools",
            "assets": [{
                "name": format!("Laika-{version}-linux-x64.AppImage"),
                "size": 120, "digest": format!("sha256:{}", "a".repeat(64))
            }]
        })
    }

    #[test]
    fn stable_ignores_the_rolling_tag_and_nightly_identifies_each_build() {
        let nightly = nightly_feed("0.3.1-nightly.20261220.1ab2cd3");
        let feed = json!([
            nightly,
            {"tag_name": "v0.4.0-preview.1", "prerelease": true, "draft": false},
            {"tag_name": "v0.4.0", "prerelease": false, "draft": true},
            {"tag_name": "v0.2.0", "prerelease": false, "draft": false, "body":"Stable notes"}
        ]);
        let stable = release::latest(&feed, Channel::Stable, &[]).unwrap();
        assert_eq!(stable.version, "0.2.0");
        assert_eq!(stable.notes, "Stable notes");
        let nightly =
            release::latest(&nightly, Channel::Nightly, &["-linux-x64.AppImage"]).unwrap();
        assert_eq!(nightly.version, "0.3.1-nightly.20261220.1ab2cd3");
        assert!(nightly.asset.is_some());
        let newer = |installed| nightly.newer_than(&Version::parse(installed).unwrap());
        assert!(newer("0.3.0"));
        assert!(newer("0.3.1-nightly.20261220.fffffff"));
        assert!(newer("0.3.1-nightly.20261219.aabbccd"));
        assert!(!newer("0.3.1-nightly.20261220.1ab2cd3"));
        assert!(!newer("0.3.1-nightly.20261221.abcdef1"));
        assert!(!newer("0.3.2"));
    }

    #[test]
    fn skip_survives_reload_and_a_new_nightly_is_still_offered() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("preferences.json");
        let version = "99.0.0-nightly.20261220.1ab2cd3";
        let skipped = release::latest(&nightly_feed(version), Channel::Nightly, &[]).unwrap();
        Prefs::modify_when(&path, |prefs| {
            prefs.set(&UPDATE_CHANNEL, "nightly".into());
            prefs.set(&UPDATE_SKIPPED_NIGHTLY, Some(version.into()));
            prefs.set(&UPDATE_RELEASE, Some(skipped));
            true
        })
        .unwrap();
        assert!(Updates::from_prefs(Prefs::load(&path)).offer().is_none());
        let new = release::latest(
            &nightly_feed("99.0.0-nightly.20261220.9ab2cd3"),
            Channel::Nightly,
            &[],
        )
        .unwrap();
        let (saved, _) =
            Prefs::modify(&path, |prefs| prefs.set(&UPDATE_RELEASE, Some(new.clone()))).unwrap();
        assert_eq!(Updates::from_prefs(saved).offer(), Some(new));
        let (stable, _) =
            Prefs::modify(&path, |prefs| prefs.set(&UPDATE_CHANNEL, "stable".into())).unwrap();
        assert!(Updates::from_prefs(stable).offer().is_none());
    }

    #[test]
    fn manual_check_preserves_consent_and_records_release_and_result() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("preferences.json");
        let scope = CheckScope::for_prefs(&Prefs::default());
        let (_, checked) = check(&path, scope, false, || {
            panic!("automatic check without consent")
        })
        .unwrap();
        assert!(!checked);
        let (prefs, checked) = check(&path, scope, true, || Ok(Some(stable()))).unwrap();
        assert!(checked);
        assert!(prefs.value(&UPDATE_CHECKED_AT).is_some());
        assert!(
            prefs
                .get(&UPDATE_RESULT)
                .as_deref()
                .unwrap()
                .contains("9.0.0")
        );
        assert_eq!(prefs.get(&UPDATE_RELEASE), &Some(stable()));
        assert!(!Prefs::load(&path).value(&UPDATE_AUTOMATIC));
        assert_eq!(prefs.get(&UPDATE_DELIVERY), "notify");
    }

    #[test]
    fn one_automatic_attempt_per_day_and_a_channel_change_discards_in_flight_results() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("preferences.json");
        let prefs = Prefs::modify_when(&path, |prefs| {
            prefs.set(&UPDATE_AUTOMATIC, true);
            prefs.set(&UPDATE_CHANNEL, "stable".into());
            true
        })
        .unwrap();
        let scope = CheckScope::for_prefs(&prefs);
        let (prefs, checked) = check(&path, scope, false, || {
            let (_, duplicate) =
                check(&path, scope, false, || panic!("duplicate daily request")).unwrap();
            assert!(!duplicate);
            Err("offline".into())
        })
        .unwrap();
        assert!(checked);
        assert!(
            prefs
                .get(&UPDATE_RESULT)
                .as_deref()
                .unwrap()
                .contains("Couldn’t")
        );
        let attempt = prefs.value(&UPDATE_CHECKED_AT).unwrap();
        assert_eq!(check_in(&prefs, attempt + 86_399), Duration::from_secs(1));
        assert_eq!(check_in(&prefs, attempt + 86_400), Duration::ZERO);
        let (prefs, checked) = check(&path, scope, true, || {
            Prefs::modify_when(&path, |prefs| {
                prefs.set(&UPDATE_CHANNEL, "nightly".into());
                true
            })
            .unwrap();
            Ok(Some(stable()))
        })
        .unwrap();
        assert!(!checked);
        assert!(prefs.get(&UPDATE_RELEASE).is_none());
    }

    #[test]
    fn update_package_copy_checks_size_digest_and_cancellation() {
        use sha2::{Digest, Sha256};
        let bytes = b"test package";
        let asset = Asset {
            name: "Laika-9.0.0-linux-x64.AppImage".into(),
            size: bytes.len() as u64,
            digest: format!("sha256:{:x}", Sha256::digest(bytes)),
        };
        assert!(asset.valid());
        let mut target = Vec::new();
        asset
            .copy_verified(&bytes[..], &mut target, || true)
            .unwrap();
        assert_eq!(target, bytes);
        assert!(
            asset
                .copy_verified(&b"test Package"[..], Vec::new(), || true)
                .is_err()
        );
        assert!(
            asset
                .copy_verified(&b"test package!"[..], Vec::new(), || true)
                .is_err()
        );
        assert!(
            asset
                .copy_verified(&bytes[..5], Vec::new(), || true)
                .is_err()
        );
        assert!(
            asset
                .copy_verified(&bytes[..], Vec::new(), || false)
                .is_err()
        );
    }
}
