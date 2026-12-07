//! The main view's client state (`UserCtx`/`ConfigCtx` of plan §4.2, as one context). Built identically on the
//! server and in the browser from the same `SessionState`, so hydration matches.
use leptos::prelude::*;
use leptos::task::spawn_local;

use crate::api::{self, types::*};
use crate::bridge::{self, SocketInfo};
use crate::logic;

#[derive(Clone, Copy)]
pub struct AppCtx {
    pub user: RwSignal<Option<User>>,
    pub configs: RwSignal<Vec<Config>>,
    pub versions: RwSignal<Vec<Version>>,
    pub active: RwSignal<Option<i64>>,
    pub version: RwSignal<Option<Version>>,
    /// F1: the active config's own version, when the server no longer has it.
    pub missing: RwSignal<Option<String>>,
    pub limit: RwSignal<Option<u32>>,
    pub offers: StoredValue<Vec<RoleOffer>>,
    pub github_login: bool,
    /// The viewer's logins (B15).
    pub links: RwSignal<Vec<OwnLink>>,
    pub sockets: RwSignal<Vec<SocketInfo>>,
    /// Set once the terminal iframe has been pointed at a version (browser only).
    pub show_app: RwSignal<bool>,
    /// Bumped to make the terminal load again with the same config (e.g. a new gateway).
    pub reload: RwSignal<u32>,
    pub error: RwSignal<Option<String>>,
}

impl AppCtx {
    pub fn new(s: SessionState) -> Self {
        let mut configs = s.configs;
        if s.user.is_none() && !s.versions.is_empty() {
            configs.push(logic::new_temporary(
                &configs,
                s.versions.first().map(|v| v.version.as_str()),
            ));
        }
        let active = logic::default_config(&configs, s.user.as_ref().and_then(|u| u.active_config));
        let choice = active
            .and_then(|id| configs.iter().find(|c| c.id == id))
            .map(|c| logic::resolve_version(c, &s.versions))
            .unwrap_or(logic::VersionChoice {
                version: None,
                missing: None,
            });
        AppCtx {
            user: RwSignal::new(s.user),
            configs: RwSignal::new(configs),
            versions: RwSignal::new(s.versions),
            active: RwSignal::new(active),
            version: RwSignal::new(choice.version),
            missing: RwSignal::new(choice.missing),
            limit: RwSignal::new(s.connection_limit),
            offers: StoredValue::new(s.upgrade_offers),
            github_login: s.github_login,
            links: RwSignal::new(s.links),
            sockets: RwSignal::new(vec![]),
            show_app: RwSignal::new(false),
            reload: RwSignal::new(0),
            error: RwSignal::new(None),
        }
    }

    pub fn logged_in(&self) -> bool {
        self.user.with(Option::is_some)
    }

    pub fn active_config(&self) -> Option<Config> {
        let id = self.active.get()?;
        self.configs
            .with(|c| c.iter().find(|c| c.id == id).cloned())
    }

    fn fail(&self, e: ServerFnError) {
        self.error.set(Some(api::error_text(&e)));
    }

    /// Switch config: flush the old one's pending save first (F12), then pick its version (F1).
    pub fn select(self, id: i64) {
        spawn_local(async move {
            bridge::flush().await;
            let Some(config) = self
                .configs
                .with_untracked(|c| c.iter().find(|c| c.id == id).cloned())
            else {
                return;
            };
            let choice = self
                .versions
                .with_untracked(|v| logic::resolve_version(&config, v));
            self.missing.set(choice.missing);
            self.version.set(choice.version);
            self.active.set(Some(id));
        });
    }

    /// Pick a version for the active config; it gets recorded when the terminal loads.
    pub fn select_version(self, version: Version) {
        spawn_local(async move {
            bridge::flush().await;
            self.missing.set(None);
            self.version.set(Some(version));
        });
    }

    /// Records the config/version pair the terminal now runs, as the old `loadApp` PATCH did.
    pub fn record_selection(self, id: i64, version: String) {
        let unchanged = self.configs.with_untracked(|c| {
            c.iter()
                .any(|c| c.id == id && c.last_used_with_version.as_deref() == Some(&version))
        });
        let active_already = self
            .user
            .with_untracked(|u| u.as_ref().is_some_and(|u| u.active_config == Some(id)));
        if id < 0 || !self.logged_in() || (unchanged && active_already) {
            return;
        }
        spawn_local(async move {
            match api::select_config(id, Some(version)).await {
                Ok(saved) => {
                    self.replace_config(saved);
                    self.user.update(|u| {
                        if let Some(u) = u {
                            u.active_config = Some(id);
                        }
                    });
                }
                Err(e) => self.fail(e),
            }
        });
    }

    fn replace_config(&self, saved: Config) {
        self.configs
            .update(|list| match list.iter_mut().find(|c| c.id == saved.id) {
                Some(c) => *c = saved,
                None => list.push(saved),
            });
    }

    fn newest_version(&self) -> Option<String> {
        self.version
            .get_untracked()
            .or_else(|| self.versions.with_untracked(|v| v.first().cloned()))
            .map(|v| v.version)
    }

    pub fn create(self) {
        spawn_local(async move {
            let version = self.newest_version();
            let config = if self.logged_in() {
                match api::create_config(version).await {
                    Ok(c) => c,
                    Err(e) => return self.fail(e),
                }
            } else {
                self.configs
                    .with_untracked(|c| logic::new_temporary(c, version.as_deref()))
            };
            let id = config.id;
            self.configs.update(|c| c.push(config));
            self.select(id);
        });
    }

    /// Duplicates the active config; the copy is listed but not selected, as before.
    pub fn duplicate(self) {
        spawn_local(async move {
            let Some(source) = self.active_config() else {
                return;
            };
            // The copy is made from saved content, so pending edits go first
            bridge::flush().await;
            if self.logged_in() {
                match api::duplicate_config(source.id).await {
                    Ok(copy) => self.configs.update(|c| c.push(copy)),
                    Err(e) => self.fail(e),
                }
            } else {
                let copy = self
                    .configs
                    .with_untracked(|c| logic::temporary_copy(&source, c));
                bridge::copy_temporary_config(source.id, copy.id);
                self.configs.update(|c| c.push(copy));
            }
        });
    }

    /// F3/F4: only after an in-app confirm; falls back to another config or a fresh one.
    pub fn delete(self, id: i64) {
        spawn_local(async move {
            if self.logged_in()
                && id >= 0
                && let Err(e) = api::delete_config(id).await
            {
                return self.fail(e);
            }
            self.configs.update(|c| c.retain(|c| c.id != id));
            let remaining = self.configs.get_untracked();
            let have_versions = self.versions.with_untracked(|v| !v.is_empty());
            match logic::after_delete(&remaining, None, have_versions) {
                logic::AfterDelete::Select(next) => self.select(next),
                logic::AfterDelete::CreateNew => self.create(),
                logic::AfterDelete::Nothing => {
                    self.active.set(None);
                    self.version.set(None);
                    self.missing.set(None);
                }
            }
        });
    }
}
