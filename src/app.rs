use crate::{
    config::{self, Config, PublicConfig, Review, hash, remote, same_path},
    oauth::OAuthManager,
    server::{ApiError, ApiResult, Backend},
    stats,
    vault_core::{self, SyncBaseline, SyncExpectation},
};
use serde_json::{Value, json};
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::sync::{
    Arc, Mutex, MutexGuard,
    atomic::{AtomicBool, AtomicUsize, Ordering},
};
use std::{thread, time::Duration};

struct State {
    cfg: Config,
    onboarding: Value,
    setup_can_cancel: bool,
    watcher: Value,
    awaiting_exit: bool,
    exit_samples: u8,
    observed_runner: Option<String>,
    watch_supported: Option<bool>,
    stats_epoch: u64,
}
impl State {
    fn new(cfg: Config, onboarding: Value, setup_can_cancel: bool) -> Self {
        let watch_supported = candidate_for(&onboarding, &cfg.save_dir)
            .and_then(|row| row["watchSupported"].as_bool());
        let mut state = Self {
            cfg,
            onboarding,
            setup_can_cancel,
            watcher: json!({}),
            awaiting_exit: false,
            exit_samples: 0,
            observed_runner: None,
            watch_supported,
            stats_epoch: 0,
        };
        state.reset();
        state
    }
    fn reset(&mut self) {
        self.awaiting_exit = false;
        self.exit_samples = 0;
        self.observed_runner = None;
        self.watcher = json!({
            "status":if self.cfg.watch_enabled{"learning"}else{"off"},
            "processName":null,"processVerified":false
        });
    }
    // A failed/ambiguous observation is never evidence of a game exit.
    fn forget_runner(&mut self) {
        self.awaiting_exit = false;
        self.exit_samples = 0;
        self.observed_runner = None;
        self.watcher["processName"] = Value::Null;
        self.watcher["processVerified"] = json!(false);
    }
    fn watcher_error(&mut self, message: &str) {
        self.forget_runner();
        self.watcher["status"] = json!("error");
        self.watcher["lastError"] = json!(message);
        self.watcher["errorKind"] = json!("sync");
    }
}
pub struct App {
    path: PathBuf,
    state: Mutex<State>,
    oauth: OAuthManager,
    pub stop: Arc<AtomicBool>,
    picker: Mutex<()>,
    stats_calls: AtomicUsize,
    // Holds only normalized authenticated stats and a private strong
    // snapshot identity. No title image, plaintext or key material.
    deep_cache: Mutex<stats::DeepCache>,
    synthetic: bool,
    default_config: bool,
    watcher_thread: Mutex<Option<thread::Thread>>,
    native_windows: bool,
    process_lookup: Arc<dyn Fn(&str) -> Result<bool, ApiError> + Send + Sync>,
    runner_supported: Arc<dyn Fn(&Path) -> bool + Send + Sync>,
    runner_probe: Arc<dyn Fn(&Path) -> Result<Option<String>, ApiError> + Send + Sync>,
    restore_prepare: Arc<dyn Fn(&Path) -> Result<(), ApiError> + Send + Sync>,
}
fn bad(e: impl std::fmt::Display) -> ApiError {
    ApiError::bad(e.to_string())
}
fn keys(body: &Value, expected: &[&str]) -> Result<(), ApiError> {
    let obj = body
        .as_object()
        .ok_or_else(|| ApiError::bad("Send a JSON object."))?;
    if obj.len() != expected.len() || expected.iter().any(|k| !obj.contains_key(*k)) {
        return Err(ApiError::bad("Unexpected request fields."));
    }
    Ok(())
}
fn text<'a>(body: &'a Value, key: &str) -> Result<&'a str, ApiError> {
    body[key]
        .as_str()
        .ok_or_else(|| ApiError::bad("Invalid request field."))
}
fn yes(body: &Value, key: &str) -> Result<bool, ApiError> {
    body[key]
        .as_bool()
        .ok_or_else(|| ApiError::bad("Invalid confirmation."))
}
fn hash_or_null(body: &Value, key: &str) -> Result<Option<String>, ApiError> {
    if body[key].is_null() {
        return Ok(None);
    }
    text(body, key).and_then(|h| {
        if hash(h) {
            Ok(Some(h.into()))
        } else {
            Err(ApiError::bad("Refresh the sync status before continuing."))
        }
    })
}
fn side(status: &Value, which: &str) -> Option<String> {
    status[which]["hash"]
        .as_str()
        .filter(|h| hash(h))
        .map(str::to_owned)
}
fn cloud_revision(status: &Value) -> Option<String> {
    status["cloudRevision"]
        .as_str()
        .filter(|h| hash(h))
        .map(str::to_owned)
}
fn blocked(reason: &str) -> Value {
    json!({"state":"blocked","local":null,"cloud":null,"reason":reason,"canPush":false,"canPull":false})
}
// Only an independently eligible candidate may proceed to cloud checks.
// Diagnostics refine generic catalogue reasons, but cannot confer eligibility.
fn runner_block_status(
    candidate: Option<&Value>,
    explicit_issue: impl FnOnce() -> Option<&'static str>,
) -> Option<Value> {
    if candidate.is_some_and(|row| row["autoEligible"] == true && row["migrationEligible"] == true) {
        return None;
    }
    let listed = candidate.and_then(|row| row["reason"].as_str());
    let reason = match listed {
        None | Some("relocated_archive_only") | Some("runner_unverified") | Some("runner_not_detected") =>
            explicit_issue().or(listed),
        _ => listed,
    }.unwrap_or("runner_not_detected");
    let mut status = blocked("The selected local runner profile is not independently verified. Close the game and check again, or inspect the runner in the migration wizard.");
    status["runnerVerification"] = json!(reason);
    Some(status)
}
fn unconfigured() -> Value {
    json!({"state":"unconfigured","local":null,"cloud":null,"reason":null,"canPush":false,"canPull":false})
}
fn discovery_payload(path: &Path, synthetic: bool) -> Value {
    let mut d = if synthetic {
        json!({"paths":[],"candidates":[],"status":"unavailable","processName":null,"processVerified":false,"processSuggestion":null,"watchSupported":null})
    } else {
        stats::discovery()
    };
    if !d.is_object() {
        d = json!({"paths":[],"candidates":[],"status":"unavailable"});
    }
    // A compatible installed host is not a running process. This
    // advisory field uses discovery's already-validated source and
    // installed-path evidence; Finish independently checks again.
    let unique = d["status"] == "unique";
    let ambiguous = d["status"] == "ambiguous";
    let mut supported = false;
    if let Some(rows) = d["candidates"].as_array_mut() {
        for row in rows.iter_mut().filter(|row| row.is_object()) {
            let yes = row["autoEligible"] == true && row["processVerified"] == true
                && row["path"].as_str().is_some_and(|p|stats::watch_supported(Path::new(p)));
            // A detected alternative prevents silent prefill. An explicitly
            // selected dedicated source may still support a verified watcher.
            row["watchSupported"] = json!(yes);
            supported |= yes;
        }
    }
    d["watchSupported"] = if unique || ambiguous { json!(supported) } else { Value::Null };
    let default = config::default_vault_dir(path)
        .ok()
        .map(|p| p.to_string_lossy().into_owned())
        .unwrap_or_default();
    d["defaultVaultDir"] = json!(default);
    d["detected"] = json!(d["paths"].as_array().is_some_and(|p| !p.is_empty()));
    d
}
fn candidate_for<'a>(d: &'a Value, path: &str) -> Option<&'a Value> {
    d["candidates"]
        .as_array()?
        .iter()
        .find(|row| row["path"].as_str().is_some_and(|p| same_path(p, path)))
}
fn verified_process(d: &Value, path: &str, name: &str) -> bool {
    !name.is_empty()
        && candidate_for(d, path).is_some_and(|row| {
            row["autoEligible"] == true
                && row["processVerified"] == true
                && row["processName"]
                    .as_str()
                    .is_some_and(|v| v.eq_ignore_ascii_case(name))
        })
}
fn prefill_setup(cfg: &mut Config, d: &Value) {
    if cfg.setup_complete {
        return;
    }
    // Suggestions remain only in memory until the user deliberately finishes.
    cfg.watch_enabled = false;
    if cfg.save_dir.is_empty() && d["status"] == "unique" {
        if let Some(paths) = d["paths"].as_array() {
            if paths.len() == 1 {
                if let Some(path) = paths[0].as_str() {
                    if candidate_for(d, path).is_some_and(|row| {
                        row["autoEligible"] == true
                            && (config::check_dir(Path::new(path)).is_ok()
                                || row["restoreOnly"] == true && row["createOnFinish"] == true)
                    }) && config::clean_path(path, true).is_ok() {
                        cfg.save_dir = path.to_owned();
                    }
                }
            }
        }
    }
    if !cfg.save_dir.is_empty() && cfg.process_name.is_empty() {
        if let Some(row) = candidate_for(d, &cfg.save_dir) {
            if let Some(name) = row["processName"].as_str() {
                if verified_process(d, &cfg.save_dir, name) {
                    cfg.process_name = name.to_owned();
                }
            }
        }
    }
    if cfg.provider == "local" && cfg.vault_dir.is_empty() {
        cfg.vault_dir = d["defaultVaultDir"].as_str().unwrap_or_default().into();
    }
}
impl App {
    pub fn new(path: PathBuf, stop: Arc<AtomicBool>, synthetic: bool) -> Result<Self, ApiError> {
        let mut cfg = config::load(&path)?;
        let setup_can_cancel = cfg.setup_complete;
        let default_config = same_path(
            &path.to_string_lossy(),
            &config::config_location().to_string_lossy(),
        );
        let onboarding =
            discovery_payload(&path, synthetic || cfg.setup_complete || !default_config);
        prefill_setup(&mut cfg, &onboarding);
        let parent = path
            .parent()
            .ok_or_else(|| ApiError::bad("Invalid configuration location."))?;
        let oauth = OAuthManager::new(parent);
        Ok(Self {
            path,
            state: Mutex::new(State::new(cfg, onboarding, setup_can_cancel)),
            oauth,
            stop,
            picker: Mutex::new(()),
            stats_calls: AtomicUsize::new(0),
            deep_cache: Mutex::new(stats::DeepCache::default()),
            synthetic,
            default_config,
            watcher_thread: Mutex::new(None),
            native_windows: cfg!(windows),
            process_lookup: Arc::new(process_running),
            runner_supported: Arc::new(move |save| !synthetic && stats::watch_supported(save)),
            restore_prepare: Arc::new(move |save| {
                if synthetic || !default_config {
                    return Err(ApiError::bad("Automatic empty game-folder preparation requires the standard native setup."));
                }
                stats::prepare_clean_target(save).map_err(bad)
            }),
            runner_probe: Arc::new(move |save| {
                if synthetic {
                    return Err(ApiError::conflict("Game process observation is disabled in synthetic mode."));
                }
                stats::probe_runner(save).map_err(|_| ApiError::conflict(
                    "The game host process or selected profile could not be verified. No automatic transfer was started."
                ))
            }),
        })
    }
    fn lock(&self) -> Result<MutexGuard<'_, State>, ApiError> {
        self.state.lock().map_err(|_| {
            ApiError::unavailable("The local application is closing after an internal error.")
        })
    }
    fn require_open(&self) -> Result<(), ApiError> {
        if self.stop.load(Ordering::Acquire) {
            Err(ApiError::conflict("Save Vault is closing."))
        } else {
            Ok(())
        }
    }
    pub fn stats_calls(&self) -> usize {
        self.stats_calls.load(Ordering::Acquire)
    }
    pub fn watch_enabled(&self) -> bool {
        self.lock()
            .map(|s| s.cfg.setup_complete && s.cfg.watch_enabled)
            .unwrap_or(false)
    }
    pub fn shutdown(&self) {
        self.stop.store(true, Ordering::Release);
        self.wake_watcher();
        // Wait for the operation mutex: active archive/restore/provider mutations
        // finish before process drops. Queued requests re-check stop under lock.
        if let Ok(_guard) = self.state.lock() {
            self.oauth.close();
        }
        // Release the state mutex first: the read-only stats worker may
        // need it to reject a stale or closing session after decoding.
        if let Ok(mut cache) = self.deep_cache.lock() {
            cache.clear();
        }
    }
    fn invalidate_stats(&self, s: &mut State) {
        s.stats_epoch = s.stats_epoch.wrapping_add(1);
        // Never wait on a decoder while owning the state mutex. A
        // running decoder also checks the epoch and clears stale cache.
        if let Ok(mut cache) = self.deep_cache.try_lock() {
            cache.clear();
        }
    }
    fn set_cfg(&self, s: &mut State, cfg: Config) {
        if s.cfg.save_dir != cfg.save_dir || s.cfg.export_path != cfg.export_path
            || s.cfg.setup_complete != cfg.setup_complete
        {
            self.invalidate_stats(s);
        }
        s.cfg = cfg;
    }
    fn persist(&self, s: &mut State, cfg: Config) -> Result<(), ApiError> {
        config::save(&self.path, &cfg)?;
        self.set_cfg(s, cfg);
        self.wake_watcher();
        Ok(())
    }
    fn history_dir(&self, cfg: &Config) -> Option<PathBuf> {
        let parent = self.path.parent()?;
        match cfg.provider.as_str() {
            "google" => Some(parent.join("history")),
            "yandex" => Some(parent.join("history-yandex")),
            "local" if !cfg.vault_dir.is_empty() => Some(PathBuf::from(&cfg.vault_dir)),
            _ => None,
        }
    }
    fn recovery_dir(&self, cfg: &Config) -> PathBuf {
        self.path
            .parent()
            .unwrap_or_else(|| Path::new("."))
            .join(if cfg.provider == "yandex" {
                "recovery-yandex"
            } else {
                "recovery"
            })
    }
    fn auth(&self, provider: &str) -> Value {
        if remote(provider) {
            self.oauth.status(provider)
        } else {
            json!({"provider":"local","configured":false,"connected":false,"pending":false,"error":null})
        }
    }
    fn connected(&self, provider: &str) -> bool {
        self.auth(provider)["connected"].as_bool() == Some(true)
    }
    fn baseline(&self, cfg: &Config) -> SyncBaseline {
        if cfg.provider == "local"
            || cfg.sync_binding.is_some() && cfg.sync_binding == self.oauth.binding(&cfg.provider)
        {
            SyncBaseline {
                hash: cfg.sync_hash.clone(),
                revision: cfg.sync_revision.clone(),
            }
        } else {
            SyncBaseline {
                hash: None,
                revision: None,
            }
        }
    }
    fn flags(&self, cfg: &Config, mut value: Value) -> Value {
        let l = side(&value, "local");
        let c = side(&value, "cloud");
        let b = self.baseline(cfg);
        let revision = cloud_revision(&value);
        let same_remote = c.is_some()
            && c == b.hash
            && (!remote(&cfg.provider) || revision.is_some() && revision == b.revision);
        let conflict = l.is_some()
            && l != c
            && (c.is_some() && !same_remote || c.is_none() && b.hash.is_some());
        value["localChangedOnly"] = json!(l.is_some() && c.is_some() && l != c && same_remote);
        value["requiresPushConfirmation"] = json!(conflict);
        value["requiresPullConfirmation"] = json!(true);
        value["provider"] = json!(cfg.provider);
        value["reviewRequired"] = json!(cfg.pending());
        value["restorePending"] = json!(cfg.restore_pending);
        if value.get("cloudRevision").is_none() {
            value["cloudRevision"] = Value::Null
        }
        if value.get("candidates").is_none() {
            value["candidates"] = json!([])
        }
        if value.get("canResolve").is_none() {
            value["canResolve"] = json!(false)
        }
        value
    }
    fn sync_status(&self, cfg: &Config) -> Value {
        if !cfg.setup_complete {
            return self.flags(cfg, unconfigured());
        }
        let local = Path::new(&cfg.save_dir);
        let extended = self.native_windows && !self.synthetic && crate::runner_discovery::is_extended_path(local);
        if extended {
            let candidate=crate::runner_discovery::candidate_for_path(local);
            if let Some(status) = runner_block_status(candidate.as_ref(), ||
                crate::runner_discovery::explicit_standalone_issue_at(local, &stats::local_bases(), stats::roaming_data().as_deref())
            ) {
                return self.flags(cfg, status);
            }
        }
        let mut value = if cfg.save_dir.is_empty()
            || cfg.provider == "local" && cfg.vault_dir.is_empty()
            || remote(&cfg.provider) && !self.connected(&cfg.provider)
        {
            unconfigured()
        } else if cfg.provider == "local" {
            vault_core::cloud_status(local, Path::new(&cfg.vault_dir))
        } else {
            self.remote_status(cfg, local)
                .unwrap_or_else(|e| blocked(&e.message))
        };
        if extended { value["runnerImportPreflight"]=json!(true); }
        self.flags(cfg, value)
    }
    fn remote_status(&self, cfg: &Config, save: &Path) -> ApiResult {
        let token = self.oauth.access_token(&cfg.provider).map_err(bad)?;
        let r = match cfg.provider.as_str() {
            "google" => crate::google_drive::DriveSync::new(&token)
                .map_err(bad)?
                .status(save),
            "yandex" => crate::yandex_drive::YandexSync::new(&token)
                .map_err(bad)?
                .status(save),
            _ => return Err(ApiError::bad("Choose a supported cloud provider.")),
        };
        Ok(r)
    }
    fn arm_review(&self, s: &mut State) -> Result<(), ApiError> {
        let binding = self
            .oauth
            .binding(&s.cfg.provider)
            .ok_or_else(|| ApiError::bad("No verified current account association. Link again."))?;
        let row = Review {
            provider: s.cfg.provider.clone(),
            binding,
            save_dir: s.cfg.save_dir.clone(),
        };
        let mut cfg = s.cfg.clone();
        if !cfg.sync_reviews.contains(&row) {
            if cfg.sync_reviews.len() >= 32 {
                return Err(ApiError::conflict(
                    "Review an earlier unresolved cloud synchronization first.",
                ));
            }
            cfg.sync_reviews.push(row);
        }
        // Persist before remote mutation. Never touch cloud if this fails.
        self.persist(s, cfg)
    }
    fn remember(&self, s: &mut State, value: &Value, clear_review: bool, clear_restore: bool) -> Option<String> {
        let l = side(value, "local");
        let c = side(value, "cloud");
        if value["state"] != "same" || l.is_none() || l != c {
            return None;
        }
        let mut cfg = s.cfg.clone();
        if clear_restore {
            cfg.restore_pending=false;
        }
        cfg.sync_hash = l;
        if remote(&cfg.provider) {
            match (cloud_revision(value), self.oauth.binding(&cfg.provider)) {
                (Some(rev), Some(binding)) => {
                    cfg.sync_revision = Some(rev);
                    cfg.sync_binding = Some(binding);
                }
                _ => {
                    return Some(
                        "Content verified, but no account/revision baseline was available.".into(),
                    );
                }
            };
            if clear_review {
                cfg.clear_reviews_for_selected_source();
            }
        }
        if cfg != s.cfg && self.persist(s, cfg).is_err() {
            return Some(
                "Content verified, but the local synchronization baseline could not be saved."
                    .into(),
            );
        }
        None
    }
    fn require_folders<'a>(&self, cfg: &'a Config) -> Result<(&'a Path, PathBuf), ApiError> {
        if cfg.save_dir.is_empty() {
            return Err(ApiError::bad("Choose a save folder first."));
        }
        let history = self
            .history_dir(cfg)
            .ok_or_else(|| ApiError::bad("Choose a storage location first."))?;
        Ok((Path::new(&cfg.save_dir), history))
    }
    fn closed_game(&self, cfg: &Config) -> Result<(), ApiError> {
        let save = Path::new(&cfg.save_dir);
        // Watch mode must never interpret an uncertain probe as absence.
        // For recognized native sources, explicit transfers get the same
        // live process safety check; a typed filename cannot override it.
        if self.native_windows && cfg.watch_enabled {
            if (self.runner_probe)(save)?.is_some() {
                return Err(ApiError::conflict(
                    "Close the verified game host before transferring saves.",
                ));
            }
        } else if self.native_windows && !self.synthetic && stats::watch_source_path(save) {
            // A documented native source remains protected even if its
            // newest save header is invalid or the profile is empty.
            // Empty ordinary targets may be imported only after a reliable
            // snapshot of all known possible hosts confirms they are idle.
            if !stats::probe_manual_closed(save).map_err(|e| ApiError::conflict(
                format!("Game/runner safety check: {e}")
            ))? {
                return Err(ApiError::conflict("Close the game host before transferring saves."));
            }
        } else if !cfg.process_name.is_empty()
            && self.native_windows
            && (self.process_lookup)(&cfg.process_name)?
        {
            return Err(ApiError::conflict(
                "Close the game before backing up or restoring saves.",
            ));
        }
        Ok(())
    }
    fn sync(
        &self,
        s: &mut State,
        name: &str,
        e: SyncExpectation,
        confirm: bool,
        auto: bool,
    ) -> ApiResult {
        let cfg = s.cfg.clone();
        // Pull may modify local saves or leave a partially failed local
        // transaction. Invalidate prior observations before any attempt,
        // under the same state transaction mutex.
        if name == "pull" {
            self.invalidate_stats(s);
        }
        // Recheck after verified status/network work; the game may have
        // restarted between the second absent sample and the operation.
        if auto {
            self.closed_game(&cfg)?;
        }
        let (save, history) = self.require_folders(&cfg)?;
        let b = self.baseline(&cfg);
        let mut result = if remote(&cfg.provider) {
            if auto && cfg.pending() {
                return Err(ApiError::conflict(review_message()));
            }
            let token = self.oauth.access_token(&cfg.provider).map_err(bad)?;
            if auto {
                self.closed_game(&cfg)?;
            }
            // Freeze one bearer per transfer. For push, run the source-bound
            // process guard after network preflight and immediately before
            // a real provider mutation. Arm the crash/review ledger only
            // when the first mutation is actually about to be attempted.
            if name == "push" {
                let mut armed = false;
                let mut guard = || {
                    self.closed_game(&cfg).map_err(|e| vault_core::VaultError(e.message))?;
                    if !armed {
                        self.arm_review(s).map_err(|e| vault_core::VaultError(e.message))?;
                        armed = true;
                    }
                    Ok(())
                };
                match cfg.provider.as_str() {
                    "google" => crate::google_drive::DriveSync::new(&token)
                        .map_err(bad)?.push_guarded(save, &e, &b, confirm, &mut guard),
                    "yandex" => crate::yandex_drive::YandexSync::new(&token)
                        .map_err(bad)?.push_guarded(save, &e, &b, confirm, &mut guard),
                    _ => return Err(ApiError::bad("Choose a supported cloud provider.")),
                }.map_err(bad)?
            } else {
                self.closed_game(&cfg)?;
                // No provider objects are mutated by pull; verify the game
                // is still closed after the network/validation work and
                // immediately before the local restore transaction.
                let mut guard = || self.closed_game(&cfg).map_err(|e| vault_core::VaultError(e.message));
                self.arm_review(s)?;
                match cfg.provider.as_str() {
                    "google" => crate::google_drive::DriveSync::new(&token)
                        .map_err(bad)?.pull_guarded(save, &self.recovery_dir(&cfg), &e, confirm, &mut guard),
                    "yandex" => crate::yandex_drive::YandexSync::new(&token)
                        .map_err(bad)?.pull_guarded(save, &self.recovery_dir(&cfg), &e, confirm, &mut guard),
                    _ => return Err(ApiError::bad("Choose a supported cloud provider.")),
                }.map_err(bad)?
            }
        } else if name == "push" {
            let mut guard = || self.closed_game(&cfg).map_err(|e| vault_core::VaultError(e.message));
            vault_core::cloud_push_guarded(save, Path::new(&cfg.vault_dir), &e, &b, confirm, &mut guard).map_err(bad)?
        } else {
            let mut guard = || self.closed_game(&cfg).map_err(|e| vault_core::VaultError(e.message));
            vault_core::cloud_pull_guarded(
                save,
                Path::new(&cfg.vault_dir),
                &self.recovery_dir(&cfg),
                &e,
                confirm,
                &mut guard,
            )
            .map_err(bad)?
        };
        let verified = result["state"] == "same"
            && side(&result, "local").is_some()
            && side(&result, "local") == side(&result, "cloud")
            && (!remote(&cfg.provider) || cloud_revision(&result).is_some());
        result["verifiedEqual"] = json!(verified);
        // A verified, explicitly selected sync direction may leave a
        // usable native profile. Revalidate after either transfer without
        // enabling the watcher or initiating another transfer on its own.
        if verified && !auto {
            s.watch_supported = Some((self.runner_supported)(save));
        }
        if let Some(warning) = self.remember(s, &result, true, verified && !auto) {
            result["baselineWarning"] = json!(warning)
        }
        if !verified
            && matches!(
                result["action"].as_str(),
                Some("pushed" | "pulled" | "unchanged")
            )
        {
            result["verificationWarning"] = json!(
                "The operation returned, but current copies are not verified equal. Refresh and review."
            );
        }
        if name == "push" && result["action"] == "pushed" && cfg.history_enabled {
            if !verified {
                result["historyWarning"] = json!(
                    "Optional history was not created because copies were not verified equal."
                )
            } else if auto && self.closed_game(&cfg).is_err() {
                result["historyWarning"] = json!(
                    "Current copy updated; optional history skipped because the game host was active or could not be verified closed."
                );
            } else {
                let snapshot = if auto {
                    vault_core::backup_after_exit(save, &history)
                } else {
                    vault_core::backup(save, &history)
                };
                match snapshot {
                    Ok(x) => result["historySnapshot"] = x,
                    Err(_) => {
                        result["historyWarning"] =
                            json!("Current copy updated; optional history could not be created.")
                    }
                }
            }
        }
        if !auto
            && matches!(
                result["action"].as_str(),
                Some("pushed" | "pulled" | "unchanged")
            )
        {
            if s.cfg.watch_enabled && s.cfg.pending() {
                s.watcher_error(review_message());
            } else if s.cfg.watch_enabled && !s.awaiting_exit {
                s.watcher["status"] = json!(if s.observed_runner.is_some() {"waiting"} else {"learning"});
                if let Some(o) = s.watcher.as_object_mut() { o.remove("lastError"); o.remove("errorKind"); }
            }
        }
        Ok(self.flags(&s.cfg, result))
    }
    fn state_lite(&self, s: &State) -> Value {
        let cfg = &s.cfg;
        let mut onboarding = s.onboarding.clone();
        onboarding["required"] = json!(!cfg.setup_complete);
        onboarding["canCancel"] = json!(s.setup_can_cancel);
        let mut sync = unconfigured();
        if cfg.setup_complete {
            sync["state"] = json!("checking");
        }
        // Presentation-only snapshot: never read save files, archive history,
        // provider tokens or remote contents. Action buttons remain disabled.
        json!({"partial":true,"recoveryAvailable":self.native_windows&&!self.synthetic&&self.default_config,"config":cfg.public_json(),"onboarding":onboarding,"files":[],"snapshots":[],"warnings":[],
                "watchSupported":if cfg.restore_pending{Some(false)}else{s.watch_supported},"appVersion":env!("CARGO_PKG_VERSION"),
                "watcher":s.watcher,"sync":self.flags(cfg,sync),"auth":self.auth(&cfg.provider)})
    }
    fn state_json(&self, s: &State) -> Value {
        let cfg = &s.cfg;
        let mut warnings = vec![];
        let files = if !cfg.setup_complete || cfg.save_dir.is_empty() {
            json!([])
        } else {
            match vault_core::preview(Path::new(&cfg.save_dir)) {
                Ok(v) => v,
                Err(e) => {
                    warnings.push(format!("Save folder: {e}"));
                    json!([])
                }
            }
        };
        let mut snapshots = json!([]);
        if let Some(history) = self.history_dir(cfg) {
            if cfg.setup_complete
                && (cfg.provider == "local" || std::fs::symlink_metadata(&history).is_ok())
            {
                match vault_core::list_snapshot_status(&history) {
                    Ok(status) => {
                        snapshots = status["snapshots"].clone();
                        if status["unavailable"].as_u64().unwrap_or(0) > 0 {
                            warnings.push("Some archives are unavailable or invalid.".into());
                        }
                    }
                    Err(e) => warnings.push(format!("Archive: {e}")),
                }
            }
        }
        let mut onboarding = s.onboarding.clone();
        onboarding["required"] = json!(!cfg.setup_complete);
        onboarding["canCancel"] = json!(s.setup_can_cancel);
        json!({"recoveryAvailable":self.native_windows&&!self.synthetic&&self.default_config,"config":cfg.public_json(),"onboarding":onboarding,"files":files,"snapshots":snapshots,"warnings":warnings,
               "watchSupported":if cfg.restore_pending{Some(false)}else{s.watch_supported},"appVersion":env!("CARGO_PKG_VERSION"),
               "watcher":s.watcher,"sync":self.sync_status(cfg),"auth":self.auth(&cfg.provider)})
    }
    fn update(&self, s: &mut State, body: Value) -> ApiResult {
        let input: PublicConfig =
            serde_json::from_value(body).map_err(|_| ApiError::bad("Invalid settings."))?;
        let complete = input.setup_complete.unwrap_or(s.cfg.setup_complete);
        let completing = !s.cfg.setup_complete && complete;
        if s.cfg.setup_complete && !complete {
            s.onboarding = discovery_payload(&self.path, self.synthetic || !self.default_config);
        }
        let mut cfg = Config::from(input);
        cfg.setup_complete = complete;
        if !complete {
            cfg.watch_enabled = false;
        }
        let default_path = config::default_vault_dir(&self.path).ok();
        if cfg.provider == "local" && cfg.vault_dir.is_empty() {
            cfg.vault_dir = default_path
                .as_ref()
                .ok_or_else(|| ApiError::bad("The default backup folder is unavailable."))?
                .to_string_lossy()
                .into_owned();
        }
        let default_selected = cfg.provider == "local"
            && default_path
                .as_ref()
                .is_some_and(|p| same_path(&cfg.vault_dir, &p.to_string_lossy()));
        cfg = cfg.validate()?;
        if complete && self.native_windows && !self.synthetic && crate::runner_discovery::is_extended_path(Path::new(&cfg.save_dir))
            && !crate::runner_discovery::candidate_for_path(Path::new(&cfg.save_dir)).is_some_and(|r|r["autoEligible"]==true) {
            return Err(ApiError::bad("This runner is detected but not independently verified for normal synchronization. Use the migration wizard to inspect or preserve saves."));
        }
        // A missing final saves directory is allowed only as a verified
        // first-run restore target. Staging never creates any directories.
        // On Finish, discovery and the closed-game probe run again.
        let restore_target = !s.cfg.setup_complete
            && candidate_for(&s.onboarding,&cfg.save_dir)
                .is_some_and(|r| r["autoEligible"]==true && r["restoreOnly"]==true);
        let create_on_finish = restore_target
            && candidate_for(&s.onboarding,&cfg.save_dir)
                .is_some_and(|r| r["createOnFinish"]==true);
        if !cfg.save_dir.is_empty() && !create_on_finish {
            config::check_dir(Path::new(&cfg.save_dir))?;
        }
        if cfg.provider == "local" && !cfg.vault_dir.is_empty() && !default_selected {
            config::check_dir(Path::new(&cfg.vault_dir))?;
        }
        if complete && cfg.save_dir.is_empty() {
            return Err(ApiError::bad("Confirm a compatible save folder first."));
        }
        if completing {
            if cfg.save_dir.is_empty() {
                return Err(ApiError::bad("Confirm a compatible save folder first."));
            }
            if candidate_for(&s.onboarding, &cfg.save_dir)
                .is_some_and(|row| row["autoEligible"] == false)
            {
                return Err(ApiError::bad(
                    "This root contains multiple incompatible game profiles. Select one supported profile.",
                ));
            }
            if remote(&cfg.provider) && !self.connected(&cfg.provider) {
                return Err(ApiError::bad(
                    "Link the chosen cloud provider or choose local storage to finish setup.",
                ));
            }
        }
        // Only a deliberate verified sync can clear the latch. A later
        // game launch creating a new local save is not permission to upload.
        let base = if s.cfg.setup_complete {
            s.cfg.clone()
        } else {
            config::load(&self.path)?
        };
        let restore_pending=(completing && restore_target)
            || (base.restore_pending && same_path(&cfg.save_dir,&base.save_dir));
        cfg.restore_pending=complete && restore_pending;
        if restore_pending && cfg.watch_enabled {
            return Err(ApiError::bad("Resolve the new PC restore in manual mode first. Enable game-exit sync after a verified explicit transfer."));
        }
        if cfg.watch_enabled && !self.native_windows {
            return Err(ApiError::bad("Game-exit watcher requires Windows."));
        }
        // Cache only an explicit selection/discovery result. A new
        // after-exit enable always revalidates; state-lite never performs
        // discovery, SARC reads or process scans.
        let watch_supported = if cfg.save_dir.is_empty() {
            None
        } else if cfg.watch_enabled || !same_path(&cfg.save_dir, &s.cfg.save_dir) || s.watch_supported.is_none() {
            Some((self.runner_supported)(Path::new(&cfg.save_dir)))
        } else {
            s.watch_supported
        };
        if cfg.watch_enabled && watch_supported != Some(true) {
            return Err(ApiError::bad(
                "Automatic game-exit sync requires a supported, single compatible profile and a recognized host runner. Use manual mode for this source.",
            ));
        }
        if cfg.watch_enabled && remote(&cfg.provider) && !self.connected(&cfg.provider) {
            return Err(ApiError::bad("Link the selected cloud provider first."));
        }
        if cfg.watch_enabled
            && s.cfg.setup_complete
            && !s.cfg.save_dir.is_empty()
            && cfg.provider != s.cfg.provider
        {
            return Err(ApiError::bad("Switch provider in manual mode first."));
        }
        // A staged wizard never writes config; the previous committed settings
        // remain authoritative for baseline/review records until Finish.
        cfg.sync_reviews = base.sync_reviews.clone();
        if same_path(&cfg.save_dir, &base.save_dir) {
            cfg.export_path = base.export_path.clone();
            cfg.portraits = base.portraits.clone();
            if cfg.provider == base.provider {
                let same_target = if remote(&cfg.provider) {
                    base.sync_binding.is_some()
                        && base.sync_binding == self.oauth.binding(&cfg.provider)
                } else {
                    same_path(&cfg.vault_dir, &base.vault_dir)
                };
                if same_target {
                    cfg.sync_hash = base.sync_hash.clone();
                    cfg.sync_revision = base.sync_revision.clone();
                    cfg.sync_binding = base.sync_binding.clone();
                }
            }
        }
        let previous = s.cfg.provider.clone();
        let changed = cfg != s.cfg;
        if complete {
            if completing && restore_target {
                (self.restore_prepare)(Path::new(&cfg.save_dir))?;
                config::check_dir(Path::new(&cfg.save_dir))?;
            }
            if default_selected {
                config::prepare_default_vault(&self.path)?;
            }
            self.persist(s, cfg)?;
            s.setup_can_cancel = true;
        } else {
            s.setup_can_cancel |= base.setup_complete;
            self.set_cfg(s, cfg);
        }
        s.watch_supported = watch_supported;
        if previous != s.cfg.provider {
            self.oauth.cancel_pending(&previous);
        }
        if changed {
            s.reset();
            self.wake_watcher();
        }
        if !complete || completing {
            return Ok(self.state_lite(s));
        }
        let view = self.state_json(s);
        let _ = self.remember(s, &view["sync"], false, false);
        Ok(view)
    }
    fn cancel_setup(&self, s: &mut State, body: Value) -> ApiResult {
        keys(&body, &[])?;
        if s.cfg.setup_complete {
            return Ok(self.state_lite(s));
        }
        let saved = config::load(&self.path)?;
        if !saved.setup_complete {
            return Err(ApiError::bad(
                "Initial setup has no committed settings. Close the app to cancel.",
            ));
        }
        self.oauth.cancel_pending(&s.cfg.provider);
        self.set_cfg(s, saved);
        s.watch_supported = candidate_for(&s.onboarding,&s.cfg.save_dir)
            .and_then(|row| row["watchSupported"].as_bool());
        s.setup_can_cancel = true;
        s.reset();
        self.wake_watcher();
        Ok(self.state_lite(s))
    }
    fn authentication(&self, s: &mut State, name: &str, body: Value) -> ApiResult {
        let p = s.cfg.provider.clone();
        if !remote(&p) || self.synthetic {
            return Err(ApiError::bad("Select a supported cloud provider."));
        }
        let clear = |this: &Self, s: &mut State| -> Result<(), ApiError> {
            let mut cfg = s.cfg.clone();
            cfg.clear_baseline();
            if cfg.setup_complete {
                this.persist(s, cfg)?;
            } else {
                this.set_cfg(s, cfg);
            }
            s.reset();
            Ok(())
        };
        match name {
            "auth-config" => {
                let result = if p == "google" {
                    keys(&body, &["path"])?;
                    let path = config::clean_path(text(&body, "path")?, true)?;
                    self.oauth.configure_google(Path::new(&path)).map_err(bad)?
                } else {
                    keys(&body, &["clientId"])?;
                    self.oauth
                        .configure_yandex(text(&body, "clientId")?)
                        .map_err(bad)?
                };
                clear(self, s)?;
                Ok(result)
            }
            "auth-default" => {
                keys(&body, &[])?;
                let result = self.oauth.use_default(&p).map_err(bad)?;
                clear(self, s)?;
                Ok(result)
            }
            "auth-start" => {
                keys(&body, &[])?;
                let a = self.auth(&p);
                if a["configured"] != true || a["connected"] == true || a["pending"] == true {
                    return Err(ApiError::conflict(
                        "Finish or disconnect the existing authorization first.",
                    ));
                }
                clear(self, s)?;
                self.oauth.start(&p).map_err(bad)
            }
            "auth-code" => {
                keys(&body, &["code"])?;
                if p != "yandex" {
                    return Err(ApiError::bad(
                        "This action accepts only a Yandex confirmation code.",
                    ));
                }
                self.oauth.finish_yandex(text(&body, "code")?).map_err(bad)
            }
            "auth-disconnect" => {
                keys(&body, &["confirm"])?;
                if !yes(&body, "confirm")? {
                    return Err(ApiError::bad("Confirm disconnecting the provider."));
                }
                clear(self, s)?;
                self.oauth.disconnect(&p).map_err(bad)
            }
            _ => Err(ApiError::bad("Unsupported authorization operation.")),
        }
    }
    fn resolve(&self, s: &mut State, body: Value) -> ApiResult {
        keys(&body, &["expectedCandidates", "keepRevision", "confirm"])?;
        let cfg = s.cfg.clone();
        if !remote(&cfg.provider) || !yes(&body, "confirm")? {
            return Err(ApiError::bad(
                "Explicitly confirm the selected cloud candidate.",
            ));
        }
        let expected = body["expectedCandidates"]
            .as_array()
            .ok_or_else(|| ApiError::bad("Refresh the candidate list."))?;
        let list: Vec<String> = expected
            .iter()
            .map(|v| {
                v.as_str()
                    .filter(|x| hash(x))
                    .map(str::to_owned)
                    .ok_or_else(|| ApiError::bad("Refresh the candidate list."))
            })
            .collect::<Result<_, _>>()?;
        let keep = text(&body, "keepRevision")?;
        if !(2..=64).contains(&list.len())
            || list.iter().collect::<BTreeSet<_>>().len() != list.len()
            || !list.iter().any(|x| x == keep)
        {
            return Err(ApiError::bad(
                "Refresh the candidate list and select a verified version.",
            ));
        }
        let (save, _) = self.require_folders(&cfg)?;
        self.closed_game(&cfg)?;
        let token = self.oauth.access_token(&cfg.provider).map_err(bad)?;
        self.arm_review(s)?;
        let mut result = if cfg.provider == "google" {
            crate::google_drive::DriveSync::new(&token)
                .map_err(bad)?
                .resolve(save, &list, keep, true)
        } else {
            crate::yandex_drive::YandexSync::new(&token)
                .map_err(bad)?
                .resolve(save, &list, keep, true)
        }
        .map_err(bad)?;
        if let Some(warning) = self.remember(s, &result, true, false) {
            result["baselineWarning"] = json!(warning)
        }
        Ok(self.flags(&s.cfg, result))
    }

    // Runner migration is a separately requested local operation. The client
    // selects discovered paths; it cannot supply runner/build evidence.
    fn migration_allowed(&self, s: &State, mutation: bool) -> Result<(), ApiError> {
        // Explicit read-only diagnostics can use an isolated native config.
        // Real copy/recovery operations require the standard installation.
        if self.synthetic || !self.native_windows || (mutation && !self.default_config) {
            return Err(ApiError::bad("Runner migration requires the standard native Windows application."));
        }
        if !s.cfg.setup_complete {
            return Err(ApiError::bad("Finish initial setup before moving progress."));
        }
        Ok(())
    }
    fn migration_endpoint(&self, raw: &str, transfer: bool) -> Result<crate::runner_transfer::RunnerEndpoint, ApiError> {
        let path = config::clean_path(raw, true)?;
        let save = PathBuf::from(path);
        let row = crate::runner_discovery::candidate_for_path(&save)
            .ok_or_else(|| ApiError::conflict("This runner profile is no longer detected. Search again."))?;
        let runner = row["runnerId"].as_str().filter(|s| !s.is_empty())
            .ok_or_else(|| ApiError::bad("The runner identity is not verified."))?;
        if row["reason"] == "overlapping_registrations" {
            return Err(ApiError::conflict("Multiple runner registrations point to this folder. Resolve the overlap and rescan."));
        }
        if transfer && row["migrationEligible"] != true {
            return Err(ApiError::conflict("This runner is detected but not verified for direct migration. Keep a backup of the original profile."));
        }
        // Do not turn a candidate-only source into verified build evidence.
        // The transfer engine independently checks actual local title bytes.
        let title_image = if row["migrationEligible"] == true {
            row["titleImage"].as_str().filter(|p| !p.is_empty()).map(PathBuf::from)
        } else { None };
        Ok(crate::runner_transfer::RunnerEndpoint {
            runner_id: runner.to_owned(),
            save_root: save,
            title_image,
        })
    }
    fn migration_idle(path: &Path) -> vault_core::VaultResult<()> {
        match stats::probe_migration_closed(path) {
            Ok(true) => Ok(()),
            _ => Err(vault_core::VaultError("Close all game runners before proceeding; an idle native profile could not be verified.".into())),
        }
    }
    fn migration_safety_dir(&self) -> Result<PathBuf,ApiError> {
        let base=self.path.parent().ok_or_else(|| ApiError::bad("Missing local backup location."))?;
        Ok(base.join("runner-migration"))
    }
    fn migration(&self, s: &mut State, name: &str, body: Value) -> ApiResult {
        self.migration_allowed(s,name!="runner-preflight")?;
        if name=="runner-publish" {
            keys(&body,&["id","confirm"])?;
            if !yes(&body,"confirm")?{return Err(ApiError::bad("Confirm sending this converted archive to your selected cloud."))}
            if s.cfg.pending(){return Err(ApiError::conflict(review_message()))}
            let id=text(&body,"id")?;
            if !vault_core::valid_id(id){return Err(ApiError::bad("Invalid converted archive ID."))}
            let cfg=s.cfg.clone();
            let history=self.history_dir(&cfg).ok_or_else(||ApiError::bad("Choose a vault location first."))?;
            let origin=history.join(format!("{id}.zip"));
            return if remote(&cfg.provider){
                let token=self.oauth.access_token(&cfg.provider).map_err(bad)?;
                let mut armed=false;
                let mut guard=||{
                    if !armed{self.arm_review(s).map_err(|e|vault_core::VaultError(e.message))?;armed=true}
                    Ok(())
                };
                match cfg.provider.as_str(){
                    "google"=>crate::google_drive::DriveSync::new(&token).map_err(bad)?.publish_normalized_guarded(&origin,&mut guard),
                    "yandex"=>crate::yandex_drive::YandexSync::new(&token).map_err(bad)?.publish_normalized_guarded(&origin,&mut guard),
                    _=>return Err(ApiError::bad("Choose a supported cloud provider."))
                }.map_err(bad)
            }else{
                vault_core::publish_normalized_current(Path::new(&cfg.vault_dir),&origin,&mut ||Ok(())).map_err(bad)
            };
        }
        if name=="runner-convert" {
            keys(&body,&["path","target","confirm"])?;
            if !yes(&body,"confirm")?{return Err(ApiError::bad("Confirm creating a separate converted ZIP."))}
            let path=PathBuf::from(config::clean_path(text(&body,"path")?,true)?);
            let four=match text(&body,"target")?{
                "four"=>true,"three"=>false,_=>return Err(ApiError::bad("Choose the supported four-member or legacy three-member archive layout."))
            };
            // No current source runner or game profile is necessary for
            // an archive-only conversion. Write the new artifact to the
            // vault's local history (four) or separate export directory (three).
            let output=if four{self.history_dir(&s.cfg).ok_or_else(||ApiError::bad("Choose a vault location first."))?}
                else{self.migration_safety_dir()?};
            let mut result=crate::runner_transfer::convert_archive(&path,&output,four).map_err(bad)?;
            result["backupDir"]=json!(output);
            return Ok(result)
        }
        if name=="runner-backup" {
            keys(&body,&["source","confirm"])?;
            if !yes(&body,"confirm")? { return Err(ApiError::bad("Confirm creating the local recovery copy.")); }
            let source=self.migration_endpoint(text(&body,"source")?,false)?;
            Self::migration_idle(&source.save_root).map_err(bad)?;
            let safety=self.migration_safety_dir()?;
            let mut guard=|| Self::migration_idle(&source.save_root);
            let mut result=crate::runner_transfer::backup_source(&source,&safety,&mut guard).map_err(bad)?;
            result["backupDir"]=json!(safety.to_string_lossy());
            return Ok(result);
        }
        let apply=name=="runner-transfer";
        if apply {
            keys(&body,&["source","destination","fingerprint","confirm"])?;
            if !yes(&body,"confirm")? { return Err(ApiError::bad("Confirm copying progress into the selected destination.")); }
            if s.cfg.pending() { return Err(ApiError::conflict("Resolve the pending synchronization review before moving progress.")); }
        } else { keys(&body,&["source","destination"])?; }
        let source=self.migration_endpoint(text(&body,"source")?,apply)?;
        let destination=self.migration_endpoint(text(&body,"destination")?,apply)?;
        if same_path(&source.save_root.to_string_lossy(),&destination.save_root.to_string_lossy()) {
            return Err(ApiError::bad("Choose two different save profiles."));
        }
        if !apply {
            return crate::runner_transfer::preflight(&source,&destination).map_err(bad);
        }
        let expected=text(&body,"fingerprint")?;
        if !hash(expected) { return Err(ApiError::bad("Run compatibility check again before copying.")); }
        let safety=self.migration_safety_dir()?;
        Self::migration_idle(&source.save_root).map_err(bad)?;
        Self::migration_idle(&destination.save_root).map_err(bad)?;
        let mut guard=|| {
            match stats::probe_migration_processes_closed() {
                Ok(true) => Ok(()),
                _ => Err(vault_core::VaultError("Close all game runners and launchers before proceeding.".into())),
            }
        };
        guard().map_err(bad)?;
        self.invalidate_stats(s);
        let mut result=crate::runner_transfer::transfer(&source,&destination,&safety,expected,true,&mut guard).map_err(bad)?;
        // Do not change cloud credentials, provider, selected current profile,
        // or auto-watch mode as a side effect of copying a local save.
        s.reset();
        self.wake_watcher();
        result["backupDir"]=json!(safety.to_string_lossy());
        Ok(result)
    }

    fn statistics_with(
        &self,
        load_deep: impl FnOnce(&Path, &mut stats::DeepCache) -> Result<Value, stats::DeepError>,
    ) -> ApiResult {
        let (save_dir, export_path, epoch, setup_complete) = {
            let s = self.lock()?;
            self.require_open()?;
            if s.cfg.save_dir.is_empty() {
                return Err(ApiError::bad("Choose a compatible save folder first."));
            }
            (s.cfg.save_dir.clone(), s.cfg.export_path.clone(), s.stats_epoch, s.cfg.setup_complete)
        };
        self.stats_calls.fetch_add(1, Ordering::AcqRel);
        if self.synthetic {
            return Ok(json!({
                "available":true,"playtime_seconds":30,"export_status":"not_selected","character_export":null,
                "deep_status":"unavailable",
                "character_availability":{"jason":{"status":"unknown","evidence":null},"lucia":{"status":"unknown","evidence":null}},
                "source_availability":{"save_header":"unavailable","launcher_metadata":"available","gallery":"separate","detailed":"unavailable"}
            }));
        }
        let save = Path::new(&save_dir);
        let mut value = stats::read_stats(save).unwrap_or_else(|_| json!({
            "available":false,
            "character_availability":{"jason":{"status":"unknown","evidence":null},"lucia":{"status":"unknown","evidence":null}},
            "source_availability":{"save_header":"unavailable","launcher_metadata":"unavailable","gallery":"separate","detailed":"unavailable"}
        }));
        value["export_status"] = json!("not_selected");
        value["deep_status"] = json!("unavailable");
        value["character_export"] = Value::Null;

        // A second local refresh must not queue another expensive decode
        // behind the first one or tie up the shared state mutex.
        self.require_open()?;
        let mut cache_guard = if setup_complete {
            match self.deep_cache.try_lock() {
                Ok(cache) => Some(cache),
                Err(std::sync::TryLockError::WouldBlock) => {
                    value["deep_status"] = json!("busy");
                    None
                }
                Err(std::sync::TryLockError::Poisoned(_)) => None,
            }
        } else {
            // A staged profile may show its existing shallow observation,
            // but neither title-image decoding nor a detailed report read
            // occurs before the user's deliberate setup Finish.
            None
        };
        if let Some(cache) = cache_guard.as_mut() {
            self.require_open()?;
            match load_deep(save, cache) {
                Ok(report) => {
                    // Summary and detailed data must describe the same
                    // authenticated, still-current saved moment.
                    let paired = report["verifiedSaveTimestamp"].as_str()
                        .zip(value["progress_saved_utc"].as_str())
                        .is_some_and(|(a,b)| {
                            match (chrono::DateTime::parse_from_rfc3339(a),
                                   chrono::DateTime::parse_from_rfc3339(b)) {
                                (Ok(a),Ok(b)) => a == b,
                                _ => false,
                            }
                        });
                    let any_section = report["sourceSections"].as_object()
                        .is_some_and(|sections| sections.values().any(|v| v == "available"));
                    if report["dataOrigin"] != "authenticated_local_save" || !paired {
                        cache.clear();
                        value["deep_status"] = json!("stale");
                    } else if any_section {
                        // Only the mapping module's allowlisted display
                        // projection is returned; never PlainStory or hashes.
                        value["character_export"] = report;
                        value["export_status"] = json!("available");
                        value["deep_status"] = json!("available");
                        value["source_availability"]["detailed"] = json!("available");
                    }
                }
                Err(error) => {
                    value["deep_status"] = json!(error.status());
                }
            }
        }
        // The optional explicitly chosen report remains a distinct,
        // unverified fallback. Never mix it into the authenticated data.
        if setup_complete && value["deep_status"] != "available" && value["deep_status"] != "busy" {
            if let Some(path) = export_path.as_deref() {
                match stats::read_export(Path::new(path)) {
                    Ok(mut report) => {
                        report["dataOrigin"] = json!("user_selected_report");
                        value["character_export"] = report;
                        value["export_status"] = json!("available");
                        value["source_availability"]["detailed"] = json!("available");
                    }
                    Err(_) => value["export_status"] = json!("unavailable"),
                }
            }
        }
        // Keep the cache guard until the source check. A profile switched
        // away and back still has a different epoch, so no old result can
        // escape under the new selection. Config changes only try-lock it.
        let s = self.lock()?;
        if self.stop.load(Ordering::Acquire) || s.stats_epoch != epoch
            || s.cfg.save_dir != save_dir || s.cfg.export_path != export_path
        {
            if let Some(cache) = cache_guard.as_mut() {
                cache.clear();
            }
            return Err(ApiError::conflict("The selected save changed or Save Vault closed. Refresh statistics."));
        }
        Ok(value)
    }

    pub fn watch_once(&self) {
        let Ok(mut s) = self.lock() else { return };
        if self.stop.load(Ordering::Acquire) || !s.cfg.setup_complete || !s.cfg.watch_enabled || s.cfg.restore_pending {
            return;
        }
        if remote(&s.cfg.provider) && !self.connected(&s.cfg.provider) {
            s.watcher_error("The selected cloud provider is not linked.");
            return;
        }
        if s.cfg.pending() {
            s.watcher_error(review_message());
            return;
        }
        let observed = match (self.runner_probe)(Path::new(&s.cfg.save_dir)) {
            Ok(value) => {
                if s.watcher["errorKind"] == "observation" {
                    // A recovered scan returns to learning, not an exit.
                    if let Some(o) = s.watcher.as_object_mut() {
                        o.remove("lastError");
                        o.remove("errorKind");
                    }
                }
                value
            }
            Err(e) => {
                s.watcher_error(&e.message);
                s.watcher["errorKind"] = json!("observation");
                return;
            }
        };
        let result = (|| -> Result<(), ApiError> {
            if let Some(name) = observed {
                // Only a source-bound, positively verified live host can
                // arm an exit. Mere installation or a manual name cannot.
                s.observed_runner = Some(name.clone());
                s.awaiting_exit = true;
                s.exit_samples = 0;
                s.watcher["status"] = json!("running");
                s.watcher["processName"] = json!(name);
                s.watcher["processVerified"] = json!(true);
                if let Some(o) = s.watcher.as_object_mut() {
                    o.remove("lastError");
                    o.remove("errorKind");
                }
            } else if s.awaiting_exit {
                s.exit_samples += 1;
                s.watcher["status"] = json!("checking");
                if s.exit_samples >= 2 {
                    s.awaiting_exit = false;
                    s.exit_samples = 0;
                    s.watcher["status"] = json!("backup");
                    let st = self.sync_status(&s.cfg);
                    if st["requiresPushConfirmation"] == true
                        || st["canPush"] != true && st["state"] != "same"
                    {
                        return Err(ApiError::conflict(
                            "Current synchronization needs manual review.",
                        ));
                    }
                    let e = SyncExpectation {
                        local_hash: side(&st, "local"),
                        cloud_hash: side(&st, "cloud"),
                        cloud_revision: cloud_revision(&st),
                    };
                    let r = self.sync(&mut s, "push", e, false, true)?;
                    if r["verifiedEqual"] != true
                        || !matches!(r["action"].as_str(), Some("pushed" | "unchanged"))
                    {
                        return Err(ApiError::conflict(
                            "Automatic synchronization could not be verified.",
                        ));
                    }
                    if r["action"] == "pushed" {
                        if let Some(t) = r["cloud"]["createdAt"].as_str() {
                            s.watcher["lastSync"] = json!(t)
                        }
                        if let Some(t) = r["historySnapshot"]["createdAt"].as_str() {
                            s.watcher["lastBackup"] = json!(t)
                        }
                    }
                    if let Some(o) = s.watcher.as_object_mut() {
                        o.remove("lastError");
                    }
                    s.watcher["status"] = json!("waiting");
                }
            } else if s.watcher.get("lastError").is_none() {
                s.watcher["status"] = json!(if s.observed_runner.is_some() {"waiting"} else {"learning"});
            }
            Ok(())
        })();
        if let Err(e) = result {
            // Neither process-query failures nor failed mutations can arm
            // another automatic attempt. Wait for a fresh positive observation.
            s.watcher_error(&e.message);
        }
    }
    fn wake_watcher(&self) {
        if let Ok(guard) = self.watcher_thread.lock() {
            if let Some(thread) = guard.as_ref() {
                thread.unpark();
            }
        }
    }
    pub fn spawn_watcher(self: &Arc<Self>) -> thread::JoinHandle<()> {
        let app = self.clone();
        thread::spawn(move || {
            if let Ok(mut handle) = app.watcher_thread.lock() {
                *handle = Some(thread::current());
            }
            while !app.stop.load(Ordering::Acquire) {
                let enabled = app.watch_enabled();
                if enabled {
                    app.watch_once();
                }
                // No high-frequency polling in manual mode. Explicit config
                // changes and shutdown unpark immediately; after-exit remains 3s.
                thread::park_timeout(Duration::from_secs(if enabled { 3 } else { 30 }));
            }
            if let Ok(mut handle) = app.watcher_thread.lock() {
                *handle = None;
            }
        })
    }
}
fn review_message() -> &'static str {
    "Review the unresolved cloud operation in its original save folder before automatic sync can resume."
}

impl Backend for App {
    fn get(&self, route: &str) -> ApiResult {
        // Expensive local-only decoding must not own the watcher/config
        // transaction mutex. Only the explicit statistics endpoint can
        // enter this code; startup/state-lite never inspect a story body.
        if route == "stats" {
            return self.statistics_with(stats::read_deep_stats);
        }
        let mut s = self.lock()?;
        self.require_open()?;
        if route == "detect" {
            s.onboarding = discovery_payload(&self.path, self.synthetic);
            s.watch_supported = if s.cfg.save_dir.is_empty() {
                None
            } else {
                Some(candidate_for(&s.onboarding,&s.cfg.save_dir)
                    .and_then(|row|row["watchSupported"].as_bool()).unwrap_or(false))
            };
            let mut d = s.onboarding.clone();
            d["required"] = json!(!s.cfg.setup_complete);
            d["canCancel"] = json!(s.setup_can_cancel);
            return Ok(d);
        }
        let save = Path::new(&s.cfg.save_dir);
        match route {
            "state-lite" => Ok(self.state_lite(&s)),
            "state" => {
                let view = self.state_json(&s);
                if s.cfg.setup_complete {
                    let _ = self.remember(&mut s, &view["sync"], false, false);
                }
                Ok(view)
            }
            "auth-status" => Ok(self.auth(&s.cfg.provider)),
            "recovery-list" => {
                self.migration_allowed(&s,false)?;
                crate::runner_transfer::recovery_list().map_err(bad)
            },
            "runner-list" => {
                self.migration_allowed(&s,false)?;
                let rows=crate::runner_discovery::candidates_for_selection(save);
                Ok(json!({"candidates":rows,"selectedSource":s.cfg.save_dir}))
            },

            "gallery" => {
                if s.cfg.save_dir.is_empty() || self.synthetic {
                    Ok(json!({"photos":[],"truncated":false}))
                } else {
                    stats::list_photos(save).map_err(bad)
                }
            }
            _ if route.starts_with("photo/") => {
                let id = &route[6..];
                if self.synthetic || s.cfg.save_dir.is_empty() || !stats::is_photo_id(id) {
                    return Err(ApiError::bad("Choose a compatible local photo."));
                }
                stats::read_photo(save, id).map_err(bad)
            }
            _ => Err(ApiError::bad("Unknown request.")),
        }
    }
    fn post(&self, name: &str, body: Value) -> ApiResult {
        if name.starts_with("pick-") {
            keys(&body, &[])?;
            self.require_open()?;
            if self.synthetic {
                return Err(ApiError::bad(
                    "Native chooser is disabled during synthetic testing.",
                ));
            }
            let _guard = self
                .picker
                .try_lock()
                .map_err(|_| ApiError::conflict("A chooser is already open."))?;
            return Ok(json!({"path":pick_path(name)?}));
        }
        let mut s = self.lock()?;
        self.require_open()?;
        match name {
            "config" => self.update(&mut s, body),
            "runner-preflight" | "runner-transfer" | "runner-backup" | "runner-convert" | "runner-publish" => self.migration(&mut s,name,body),
            "recovery-preflight" | "recovery-restore" => {
                let apply=name=="recovery-restore";
                self.migration_allowed(&s,apply)?;
                if apply{keys(&body,&["path","fingerprint","confirm"])?;if !yes(&body,"confirm")?{return Err(ApiError::bad("Confirm restoring the selected backup."));}}
                else{keys(&body,&["path"])?;}
                let origin=PathBuf::from(config::clean_path(text(&body,"path")?,true)?);
                let destination=self.migration_endpoint(&s.cfg.save_dir,true)?;
                if !apply{return crate::runner_transfer::recovery_preflight(&origin,&destination).map_err(bad);}
                if s.cfg.watch_enabled{return Err(ApiError::bad("Switch to manual sync before recovering another backup."));}
                if s.cfg.pending(){return Err(ApiError::conflict(review_message()));}
                let fingerprint=text(&body,"fingerprint")?;
                if !hash(fingerprint){return Err(ApiError::bad("Run compatibility check again."))}
                self.closed_game(&s.cfg)?;
                self.invalidate_stats(&mut s);
                let safety=self.migration_safety_dir()?;
                let mut guard=||{
                    match stats::probe_migration_processes_closed(){Ok(true)=>Ok(()),_=>Err(vault_core::VaultError("Close all game runners and launchers before restoring.".into()))}
                };
                let result=crate::runner_transfer::recovery_restore(&origin,&destination,&safety,fingerprint,&mut guard).map_err(bad)?;
                s.reset();self.wake_watcher();
                Ok(result)
            },
            "setup-cancel" => self.cancel_setup(&mut s, body),
            "backup" | "restore" | "import" | "push" | "pull" | "resolve" | "export-config"
            | "photo-config"
                if !s.cfg.setup_complete =>
            {
                Err(ApiError::bad(
                    "Finish setup before changing or synchronizing game progress.",
                ))
            }
            "quit" => {
                keys(&body, &[])?;
                Ok(json!({"ok":true}))
            }
            "auth-config" | "auth-default" | "auth-start" | "auth-code" | "auth-disconnect" => {
                self.authentication(&mut s, name, body)
            }
            "resolve" => self.resolve(&mut s, body),
            "push" | "pull" => {
                let rem = remote(&s.cfg.provider);
                if rem || body.get("expectedCloudRevision").is_some() {
                    keys(
                        &body,
                        &[
                            "expectedLocalHash",
                            "expectedCloudHash",
                            "expectedCloudRevision",
                            "confirm",
                        ],
                    )?
                } else {
                    keys(
                        &body,
                        &["expectedLocalHash", "expectedCloudHash", "confirm"],
                    )?
                }
                let e = SyncExpectation {
                    local_hash: hash_or_null(&body, "expectedLocalHash")?,
                    cloud_hash: hash_or_null(&body, "expectedCloudHash")?,
                    cloud_revision: hash_or_null(&body, "expectedCloudRevision")?,
                };
                if !rem && e.cloud_revision.is_some() {
                    return Err(ApiError::bad("Unexpected remote revision for local sync."));
                }
                let confirm = yes(&body, "confirm")?;
                if name == "pull" && !confirm {
                    return Err(ApiError::bad(
                        "Confirm importing progress after closing the game.",
                    ));
                }
                self.closed_game(&s.cfg)?;
                self.sync(&mut s, name, e, confirm, false)
            }
            "backup" => {
                keys(&body, &[])?;
                self.closed_game(&s.cfg)?;
                let (save, h) = self.require_folders(&s.cfg)?;
                vault_core::backup(save, &h).map_err(bad)
            }
            "restore" => {
                keys(&body, &["id", "confirm"])?;
                if !yes(&body, "confirm")? {
                    return Err(ApiError::bad("Confirm restoring the selected archive."));
                }
                self.closed_game(&s.cfg)?;
                self.invalidate_stats(&mut s);
                let (save, h) = self.require_folders(&s.cfg)?;
                let mut guard = || self.closed_game(&s.cfg).map_err(|e| vault_core::VaultError(e.message));
                vault_core::restore_guarded(save, &h, text(&body, "id")?, &mut guard).map_err(bad)
            }
            "import" => {
                keys(&body, &["path"])?;
                let p = config::clean_path(text(&body, "path")?, true)?;
                let hist = self
                    .history_dir(&s.cfg)
                    .ok_or_else(|| ApiError::bad("Choose a history folder first."))?;
                if !Path::new(&p)
                    .extension()
                    .and_then(|x| x.to_str())
                    .is_some_and(|x| x.eq_ignore_ascii_case("zip"))
                {
                    return Err(ApiError::bad("Choose a Save Vault ZIP archive."));
                }
                vault_core::import_archive(&hist, Path::new(&p)).map_err(bad)
            }
            "export-config" => {
                keys(&body, &["path"])?;
                let p = config::clean_path(text(&body, "path")?, false)?;
                let mut cfg = s.cfg.clone();
                if p.is_empty() {
                    cfg.export_path = None
                } else {
                    if cfg.save_dir.is_empty() {
                        return Err(ApiError::bad("Choose a save folder first."));
                    }
                    if !Path::new(&p)
                        .extension()
                        .and_then(|x| x.to_str())
                        .is_some_and(|x| x.eq_ignore_ascii_case("json"))
                    {
                        return Err(ApiError::bad("Choose an existing decoded JSON export."));
                    }
                    config::check_file(Path::new(&p), 16 * 1024 * 1024)?;
                    cfg.export_path = Some(p);
                }
                self.persist(&mut s, cfg)?;
                Ok(self.state_json(&s))
            }
            "photo-config" => {
                keys(&body, &["character", "id"])?;
                let character = text(&body, "character")?;
                let id = text(&body, "id")?;
                if !matches!(character, "jason" | "lucia")
                    || !id.is_empty() && !stats::is_photo_id(id)
                {
                    return Err(ApiError::bad("Invalid portrait selection."));
                }
                let mut cfg = s.cfg.clone();
                if id.is_empty() {
                    cfg.portraits.remove(character);
                } else {
                    if cfg.save_dir.is_empty() || self.synthetic {
                        return Err(ApiError::bad("Choose a compatible local save folder."));
                    }
                    stats::read_photo(Path::new(&cfg.save_dir), id).map_err(bad)?;
                    cfg.portraits.insert(character.into(), id.into());
                }
                self.persist(&mut s, cfg)?;
                Ok(self.state_json(&s))
            }
            _ => Err(ApiError::bad("Unknown operation.")),
        }
    }
}
#[cfg(windows)]
fn process_running(name: &str) -> Result<bool, ApiError> {
    use windows_sys::Win32::Foundation::{
        CloseHandle, ERROR_NO_MORE_FILES, GetLastError, INVALID_HANDLE_VALUE,
    };
    use windows_sys::Win32::System::Diagnostics::ToolHelp::{
        CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW,
        TH32CS_SNAPPROCESS,
    };
    // SAFETY: snapshot handle checked, initialized structure has correct dwSize,
    // comparison is limited to the exact user-configured executable filename.
    unsafe {
        let h = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
        if h == INVALID_HANDLE_VALUE {
            return Err(ApiError::conflict(
                "Windows could not query the game process.",
            ));
        }
        let mut entry: PROCESSENTRY32W = std::mem::zeroed();
        entry.dwSize = std::mem::size_of::<PROCESSENTRY32W>() as u32;
        let mut ok = Process32FirstW(h, &mut entry);
        let mut found = false;
        while ok != 0 {
            let end = entry
                .szExeFile
                .iter()
                .position(|&x| x == 0)
                .unwrap_or(entry.szExeFile.len());
            if String::from_utf16_lossy(&entry.szExeFile[..end]).eq_ignore_ascii_case(name) {
                found = true;
                break;
            }
            ok = Process32NextW(h, &mut entry);
        }
        let error = if ok == 0 { GetLastError() } else { 0 };
        CloseHandle(h);
        if error != 0 && error != ERROR_NO_MORE_FILES {
            return Err(ApiError::conflict(
                "Windows could not verify the configured process is closed.",
            ));
        }
        Ok(found)
    }
}
#[cfg(not(windows))]
fn process_running(_name: &str) -> Result<bool, ApiError> {
    Err(ApiError::bad("Game-exit watcher requires Windows."))
}
#[cfg(windows)]
fn pick_path(kind: &str) -> Result<String, ApiError> {
    let dlg = rfd::FileDialog::new();
    let path = match kind {
        "pick-folder" => dlg.set_title("Choose an existing folder").pick_folder(),
        "pick-archive" => dlg.add_filter("Save Vault archive", &["zip"]).pick_file(),
        "pick-export" | "pick-oauth-config" => dlg.add_filter("JSON file", &["json"]).pick_file(),
        _ => return Err(ApiError::bad("Unknown selection type.")),
    };
    Ok(path
        .map(|p| p.to_string_lossy().into_owned())
        .unwrap_or_default())
}
#[cfg(not(windows))]
fn pick_path(_kind: &str) -> Result<String, ApiError> {
    Err(ApiError::bad("Native picker is available on Windows only."))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{fs, time::Instant};
    fn fixture() -> (tempfile::TempDir, App, PathBuf, PathBuf) {
        let dir = tempfile::tempdir().unwrap();
        let save = dir.path().join("save");
        let cloud = dir.path().join("cloud");
        fs::create_dir(&save).unwrap();
        fs::create_dir(&cloud).unwrap();
        fs::write(save.join("slot.sav"), b"synthetic-checkpoint").unwrap();
        let app = App::new(
            dir.path().join("settings.json"),
            Arc::new(AtomicBool::new(false)),
            true,
        )
        .unwrap();
        (dir, app, save, cloud)
    }
    fn configure(app: &App, save: &Path, cloud: &Path, watch: bool) -> Value {
        let payload = |watch| {
            json!({"provider":"local","saveDir":save,"vaultDir":cloud,"watchEnabled":watch,
            "processName":"Game.exe","historyEnabled":false,"setupComplete":true})
        };
        if watch && !app.lock().unwrap().cfg.setup_complete {
            app.post("config", payload(false)).unwrap();
        }
        app.post("config", payload(watch)).unwrap()
    }
    #[test]
    fn relocated_runner_diagnostic_uses_standalone_data_path_without_permitting_sync() {
        let temp = tempfile::tempdir().unwrap();
        #[cfg(not(windows))]
        let base = temp.path().canonicalize().unwrap();
        #[cfg(windows)]
        let base = temp.path().to_path_buf();
        let install = base.join("PortableVodka");
        let save = install.join("data/7952987A/saves");
        fs::create_dir_all(&save).unwrap();
        let sentinel = save.join("fixture-save");
        fs::write(&sentinel, b"synthetic-checkpoint").unwrap();
        let core = install.join("vodka-continued.exe");
        fs::write(&core, b"fixture-core").unwrap();
        fs::write(install.join("vodka-continued-launcher.exe"), b"fixture-launcher").unwrap();
        let game = base.join("Game");
        fs::create_dir(&game).unwrap();
        fs::write(game.join("game_scarlett_master.exe"), b"fixture-title").unwrap();
        let wrong_data = base.join("WrongData");
        fs::create_dir(&wrong_data).unwrap();
        let cfg = install.join("launcher-config.json");
        let config_bytes = serde_json::to_vec(&json!({
            "paths":{"larpExe":core,"gameDir":game,"dataDir":wrong_data}
        })).unwrap();
        fs::write(&cfg, &config_bytes).unwrap();

        // Simulate the read-only relocated catalogue row. Resolve its diagnostic
        // using the real standalone verification against the isolated files.
        let mut row = json!({"autoEligible":false,"migrationEligible":false,"reason":"relocated_archive_only"});
        let status = runner_block_status(Some(&row), ||
            crate::runner_discovery::explicit_standalone_issue_at(&save, std::slice::from_ref(&base), None)
        ).unwrap();
        assert_eq!(status["runnerVerification"], "standalone_data_path");
        assert_eq!(status["state"], "blocked");
        assert_eq!(status["canPush"], false);
        assert_eq!(status["canPull"], false);
        assert!(status["local"].is_null() && status["cloud"].is_null());

        // Preserve a specific safety diagnostic; do not probe more permissive
        // routes, and do not conflate an informational reason with permission.
        row["reason"] = json!("overlapping_registrations");
        let status = runner_block_status(Some(&row), || panic!("specific block must take precedence")).unwrap();
        assert_eq!(status["runnerVerification"], "overlapping_registrations");
        row["reason"] = json!("relocated_archive_only");
        let status = runner_block_status(Some(&row), || None).unwrap();
        assert_eq!(status["runnerVerification"], "relocated_archive_only");
        assert_eq!(status["state"], "blocked");
        assert_eq!(fs::read(&sentinel).unwrap(), b"synthetic-checkpoint");
        assert_eq!(fs::read(&cfg).unwrap(), config_bytes);
    }
    #[test]
    fn migration_endpoints_cannot_inspect_native_or_mutate_in_synthetic_session() {
        let (dir,app,save,cloud)=fixture();
        configure(&app,&save,&cloud,false);
        let before=fs::read(save.join("slot.sav")).unwrap();
        assert!(app.get("runner-list").is_err());
        assert!(app.post("runner-preflight",json!({"source":save,"destination":cloud})).is_err());
        assert!(app.post("runner-transfer",json!({"source":save,"destination":cloud,"fingerprint":"a".repeat(64),"confirm":true})).is_err());
        assert!(app.post("runner-backup",json!({"source":save,"confirm":true})).is_err());
        assert_eq!(fs::read(save.join("slot.sav")).unwrap(),before);
        assert!(fs::read_dir(&cloud).unwrap().next().is_none());
        assert!(!dir.path().join("runner-migration").exists());
    }
    #[test]
    fn wizard_stages_without_disk_mutation_then_finishes_local_default_and_cancels_rerun() {
        let (dir, app, save, _cloud) = fixture();
        let path = dir.path().join("settings.json");
        let backups = dir.path().join("backups");
        assert_eq!(
            app.get("state-lite").unwrap()["onboarding"]["required"],
            true
        );
        assert!(!path.exists() && !backups.exists());
        let stage = app
            .post(
                "config",
                json!({"provider":"local","saveDir":save,"vaultDir":"","setupComplete":false}),
            )
            .unwrap();
        assert_eq!(stage["config"]["setupComplete"], false);
        assert_eq!(stage["partial"], true);
        assert_eq!(stage["config"]["vaultDir"], json!(backups));
        assert!(!path.exists() && !backups.exists());
        assert!(app.post("backup", json!({})).is_err());
        let done = app
            .post(
                "config",
                json!({"provider":"local","saveDir":save,"vaultDir":"","setupComplete":true}),
            )
            .unwrap();
        assert_eq!(done["config"]["setupComplete"], true);
        assert_eq!(done["sync"]["state"], "checking");
        assert!(path.is_file() && backups.is_dir());
        let committed = fs::read(&path).unwrap();
        assert_eq!(app.get("state").unwrap()["sync"]["state"], "local_only");
        app.post(
            "config",
            json!({"provider":"google","saveDir":save,"setupComplete":false}),
        )
        .unwrap();
        assert_eq!(fs::read(&path).unwrap(), committed);
        assert_eq!(
            app.get("state-lite").unwrap()["onboarding"]["canCancel"],
            true
        );
        let cancelled = app.post("setup-cancel", json!({})).unwrap();
        assert_eq!(cancelled["config"]["provider"], "local");
        assert_eq!(cancelled["config"]["setupComplete"], true);
        assert_eq!(fs::read(&path).unwrap(), committed);
    }
    #[test]
    fn wizard_unique_prefill_allows_learning_and_refuses_ambiguous_root() {
        let (dir, mut app, save, _cloud) = fixture();
        app.native_windows = true;
        app.runner_supported = Arc::new(|_| true);
        let path = save.to_string_lossy().to_string();
        {
            let mut s = app.lock().unwrap();
            s.onboarding = json!({"status":"unique","paths":[path],"candidates":[{"path":path,"autoEligible":true,"processVerified":false,"processName":null,"processSuggestion":"Game.exe"}],"defaultVaultDir":dir.path().join("backups")});
            let d = s.onboarding.clone();
            prefill_setup(&mut s.cfg, &d);
            assert_eq!(s.cfg.save_dir, path);
            assert!(s.cfg.process_name.is_empty());
            assert!(!s.cfg.setup_complete);
        }
        // A recognized source may learn its exact host after Finish.
        let done = app.post("config",json!({"provider":"local","saveDir":path,"watchEnabled":true,"processName":"","setupComplete":true})).unwrap();
        assert_eq!(done["watcher"]["status"], "learning");
        assert_eq!(done["watchSupported"],true);
        assert_eq!(done["config"]["watchEnabled"],true);
        assert!(dir.path().join("settings.json").exists());
        assert!(!dir.path().join("backups").join("vice-city-current.zip").exists());
        // Separate fresh fixture checks that a mixed profile cannot be finished.
        let (dir, mut app, save, _cloud) = fixture();
        app.native_windows = true;
        app.runner_supported = Arc::new(|_| false);
        let path = save.to_string_lossy().to_string();
        {
            let mut s = app.lock().unwrap();
            s.onboarding = json!({"status":"ambiguous","paths":[],"candidates":[{"path":path,"autoEligible":false,"processVerified":false}]});
        }
        assert!(
            app.post(
                "config",
                json!({"provider":"local","saveDir":path,"setupComplete":true})
            )
            .is_err()
        );
        assert!(!dir.path().join("backups").exists());
    }
    #[test]
    fn verified_restore_wizard_stages_then_finishes_clean_target_without_auto_upload() {
        let (dir, mut app, save, cloud) = fixture();
        // Install a verified archive using only synthetic source data.
        let baseline = SyncBaseline::default();
        let state = vault_core::cloud_status(&save,&cloud);
        vault_core::cloud_push(&save,&cloud,&SyncExpectation{
            local_hash:side(&state,"local"),cloud_hash:side(&state,"cloud"),cloud_revision:None
        },&baseline,false).unwrap();
        let prior_cloud=fs::read(cloud.join("vice-city-current.zip")).unwrap();
        let fresh=dir.path().join("new-empty-save");
        let p=fresh.to_string_lossy().to_string();
        {
            let mut s=app.lock().unwrap();
            s.onboarding=json!({"status":"unique","paths":[p],"candidates":[{"path":p,
                "autoEligible":true,"restoreOnly":true,"createOnFinish":true,"profileCount":0,
                "processVerified":false,"watchSupported":false}],"defaultVaultDir":cloud});
            let d=s.onboarding.clone();
            prefill_setup(&mut s.cfg,&d);
            assert_eq!(s.cfg.save_dir,p);
        }
        // Test the app's selection/commit contract separately from the real
        // native root verifier (which has independent isolated-base tests).
        app.native_windows=true;
        app.runner_supported=Arc::new(|p|p.join("slot.sav").is_file());
        let target=fresh.clone();
        app.restore_prepare=Arc::new(move |p| {
            assert_eq!(p,target.as_path()); assert!(!p.exists());
            fs::create_dir(p).map_err(bad)
        });
        let payload=|complete,watch|json!({"provider":"local","saveDir":p,"vaultDir":cloud,
            "setupComplete":complete,"watchEnabled":watch,"processName":""});
        let staged=app.post("config",payload(false,false)).unwrap();
        assert_eq!(staged["onboarding"]["candidates"][0]["restoreOnly"],true);
        assert!(!fresh.exists()&&!dir.path().join("settings.json").exists());
        assert!(app.post("config",payload(true,true)).is_err());
        assert!(!fresh.exists()&&!dir.path().join("settings.json").exists());
        let finished=app.post("config",payload(true,false)).unwrap();
        assert_eq!(finished["config"]["watchEnabled"],false);
        assert_eq!(finished["config"]["restorePending"],true);
        assert!(config::load(&dir.path().join("settings.json")).unwrap().restore_pending);
        assert!(fresh.is_dir());
        // A newly created local save or changed watcher capability is not
        // consent to upload before choosing the restore direction.
        fs::write(fresh.join("slot.sav"),b"new-game").unwrap();
        assert!(app.post("config",payload(true,true)).is_err());
        app.watch_once();
        assert_eq!(fs::read(cloud.join("vice-city-current.zip")).unwrap(),prior_cloud);
        fs::remove_file(fresh.join("slot.sav")).unwrap();
        app.watch_once();
        let state=app.get("state").unwrap();
        assert_eq!(state["sync"]["state"],"cloud_only");
        assert_eq!(state["sync"]["canPush"],false);
        assert_eq!(state["sync"]["canPull"],true);
        assert_eq!(state["watchSupported"],false);
        assert!(fs::read_dir(&fresh).unwrap().next().is_none());
        let args=|confirm|json!({"expectedLocalHash":null,"expectedCloudHash":state["sync"]["cloud"]["hash"],"confirm":confirm});
        assert!(app.post("pull",args(false)).is_err());
        let pulled=app.post("pull",args(true)).unwrap();
        assert_eq!(pulled["verifiedEqual"],true);
        assert_eq!(fs::read(fresh.join("slot.sav")).unwrap(),b"synthetic-checkpoint");
        let next=app.get("state").unwrap();
        assert_eq!(next["watchSupported"],true);
        assert_eq!(next["config"]["watchEnabled"],false);
        assert_ne!(next["config"]["restorePending"],true);
        assert!(!config::load(&dir.path().join("settings.json")).unwrap().restore_pending);
        assert_eq!(fs::read(cloud.join("vice-city-current.zip")).unwrap(),prior_cloud);
    }
    #[test]
    fn restore_latch_survives_local_history_restore_and_clears_after_manual_push() {
        let (dir,mut app,save,cloud)=fixture();
        app.native_windows=true;
        app.process_lookup=Arc::new(|_|Ok(false));
        app.runner_supported=Arc::new(|p|p.join("slot.sav").is_file());
        configure(&app,&save,&cloud,false);
        {
            let mut s=app.lock().unwrap();
            let mut cfg=s.cfg.clone();
            cfg.restore_pending=true;
            app.persist(&mut s,cfg).unwrap();
        }
        let backup=app.post("backup",json!({})).unwrap();
        let id=backup["id"].as_str().unwrap();
        // Manual history restoration is not a verified cloud transfer and
        // does not clear a pending new-PC restore decision.
        fs::write(save.join("slot.sav"),b"changed").unwrap();
        assert!(app.post("restore",json!({"id":id,"confirm":false})).is_err());
        app.post("restore",json!({"id":id,"confirm":true})).unwrap();
        assert_eq!(fs::read(save.join("slot.sav")).unwrap(),b"synthetic-checkpoint");
        let state=app.get("state").unwrap();
        assert_eq!(state["config"]["restorePending"],true);
        assert_eq!(state["watchSupported"],false);
        let settings=json!({"provider":"local","saveDir":save,"vaultDir":cloud,"watchEnabled":true,"setupComplete":true});
        assert!(app.post("config",settings).is_err());
        assert!(!cloud.join("vice-city-current.zip").exists());
        assert_eq!(state["sync"]["state"],"local_only");
        let result=app.post("push",json!({"expectedLocalHash":state["sync"]["local"]["hash"],"expectedCloudHash":null,"confirm":false})).unwrap();
        assert_eq!(result["verifiedEqual"],true);
        let state=app.get("state").unwrap();
        assert_ne!(state["config"]["restorePending"],true);
        assert_eq!(state["watchSupported"],true);
        assert_eq!(state["config"]["watchEnabled"],false);
        assert!(!config::load(&dir.path().join("settings.json")).unwrap().restore_pending);
    }
    #[test]
    fn lite_state_does_not_inspect_missing_save_or_archive() {
        let (_dir, app, save, cloud) = fixture();
        configure(&app, &save, &cloud, false);
        fs::remove_dir_all(&save).unwrap();
        let lite = app.get("state-lite").unwrap();
        assert_eq!(lite["partial"], true);
        assert_eq!(lite["warnings"], json!([]));
        assert_eq!(lite["sync"]["state"], "checking");
        let full = app.get("state").unwrap();
        assert_ne!(full["warnings"], json!([]));
        assert_eq!(full["sync"]["state"], "blocked");
    }
    #[test]
    fn stats_only_on_explicit_request_and_close_waits_transaction() {
        let (_dir, app, save, cloud) = fixture();
        configure(&app, &save, &cloud, false);
        assert_eq!(app.get("state").unwrap()["sync"]["state"], "local_only");
        assert_eq!(app.stats_calls(), 0);
        app.get("stats").unwrap();
        assert_eq!(app.stats_calls(), 1);
        // Model a save mutation owning the same state transaction mutex.
        let app = Arc::new(app);
        let owner = app.clone();
        let (tx, rx) = std::sync::mpsc::channel();
        let hold = thread::spawn(move || {
            let _guard = owner.state.lock().unwrap();
            tx.send(()).unwrap();
            thread::sleep(Duration::from_millis(100));
        });
        rx.recv().unwrap();
        let at = Instant::now();
        app.shutdown();
        hold.join().unwrap();
        assert!(at.elapsed() >= Duration::from_millis(70));
        assert_eq!(app.post("backup", json!({})).unwrap_err().code, 409);
    }
    #[test]
    fn observed_exit_two_samples_requires_closed_game_and_known_baseline() {
        let (_dir, mut app, save, cloud) = fixture();
        let running = Arc::new(AtomicBool::new(false));
        let r = running.clone();
        app.native_windows = true;
        app.runner_supported = Arc::new(|_| true);
        app.runner_probe = Arc::new(move |_| {
            Ok(r.load(Ordering::Acquire).then_some("Game.exe".to_owned()))
        });
        configure(&app, &save, &cloud, true);
        app.watch_once();
        app.watch_once();
        let current = cloud.join("vice-city-current.zip");
        assert!(!current.exists());
        running.store(true, Ordering::Release);
        app.watch_once();
        assert_eq!(app.get("state").unwrap()["watcher"]["status"], "running");
        assert_eq!(app.post("backup", json!({})).unwrap_err().code, 409);
        running.store(false, Ordering::Release);
        app.watch_once();
        assert!(!current.exists());
        app.watch_once();
        assert!(current.is_file());
        assert_eq!(app.get("state").unwrap()["sync"]["state"], "same");
        let unchanged = fs::read(&current).unwrap();
        running.store(true, Ordering::Release);
        app.watch_once();
        running.store(false, Ordering::Release);
        app.watch_once();
        app.watch_once();
        assert_eq!(fs::read(&current).unwrap(), unchanged);
        assert_eq!(app.get("state").unwrap()["sync"]["state"], "same");
        fs::write(save.join("slot.sav"), b"changed-synthetic-checkpoint").unwrap();
        running.store(true, Ordering::Release);
        app.watch_once();
        running.store(false, Ordering::Release);
        app.watch_once();
        app.watch_once();
        assert_eq!(app.get("state").unwrap()["sync"]["state"], "same");
        // Deleting current after synchronization cannot trigger a blind recreate.
        fs::remove_file(&current).unwrap();
        fs::write(save.join("slot.sav"), b"newer-disposable-checkpoint").unwrap();
        running.store(true, Ordering::Release);
        app.watch_once();
        running.store(false, Ordering::Release);
        app.watch_once();
        app.watch_once();
        assert!(!current.exists());
        assert_eq!(app.get("state").unwrap()["watcher"]["status"], "error");
    }
    #[test]
    fn learning_absence_is_not_game_exit_and_probe_error_drops_session() {
        let (_dir, mut app, save, cloud) = fixture();
        let phase = Arc::new(AtomicUsize::new(0));
        let p = phase.clone();
        app.native_windows = true;
        app.runner_supported = Arc::new(|_| true);
        app.runner_probe = Arc::new(move |_| match p.load(Ordering::Acquire) {
            0 => Ok(None),
            1 => Ok(Some("VerifiedHost.exe".into())),
            _ => Err(ApiError::conflict("Ambiguous process observation.")),
        });
        let config = app.post("config", json!({
            "provider":"local","saveDir":save,"vaultDir":cloud,
            "watchEnabled":true,"processName":"","setupComplete":true,
            "historyEnabled":false
        })).unwrap();
        assert_eq!(config["watcher"]["status"],"learning");
        assert_eq!(config["watcher"]["processVerified"],false);
        let current = cloud.join("vice-city-current.zip");
        for _ in 0..3 { app.watch_once(); }
        assert!(!current.exists());
        phase.store(1, Ordering::Release);
        app.watch_once();
        let watcher = app.get("state-lite").unwrap()["watcher"].clone();
        assert_eq!(watcher["processName"],"VerifiedHost.exe");
        assert_eq!(watcher["processVerified"],true);
        assert!(app.post("backup",json!({})).is_err());
        phase.store(0, Ordering::Release);
        app.watch_once();
        assert_eq!(app.get("state-lite").unwrap()["watcher"]["status"],"checking");
        phase.store(2, Ordering::Release);
        app.watch_once();
        assert_eq!(app.get("state-lite").unwrap()["watcher"]["status"],"error");
        assert_eq!(app.get("state-lite").unwrap()["watcher"]["processVerified"],false);
        phase.store(0, Ordering::Release);
        for _ in 0..3 { app.watch_once(); }
        assert!(!current.exists(), "an ambiguous scan cannot finish the earlier session");
        assert_eq!(app.get("state-lite").unwrap()["watcher"]["status"],"learning");
        phase.store(1, Ordering::Release);
        app.watch_once();
        phase.store(0, Ordering::Release);
        app.watch_once();
        app.watch_once();
        assert!(current.is_file());
        let bytes = fs::read(&current).unwrap();
        for _ in 0..3 { app.watch_once(); }
        assert_eq!(fs::read(&current).unwrap(),bytes);
        assert_eq!(app.get("state-lite").unwrap()["watcher"]["status"],"waiting");
    }

    #[test]
    fn game_restart_during_preflight_prevents_automatic_archive() {
        let (_dir, mut app, save, cloud) = fixture();
        let probes = Arc::new(AtomicUsize::new(0));
        let calls = probes.clone();
        app.native_windows = true;
        app.runner_supported = Arc::new(|_| true);
        app.runner_probe = Arc::new(move |_| {
            let n = calls.fetch_add(1, Ordering::AcqRel);
            Ok(matches!(n,0|3).then_some("VerifiedHost.exe".to_owned()))
        });
        app.post("config",json!({
            "provider":"local","saveDir":save,"vaultDir":cloud,
            "watchEnabled":true,"processName":"","setupComplete":true
        })).unwrap();
        app.watch_once(); // positive observation
        app.watch_once(); // first absent
        app.watch_once(); // second absent, then game restarts during verified status
        assert!(probes.load(Ordering::Acquire)>=4);
        assert!(!cloud.join("vice-city-current.zip").exists());
        assert_eq!(app.get("state-lite").unwrap()["watcher"]["status"],"error");
        for _ in 0..3 { app.watch_once(); }
        assert!(!cloud.join("vice-city-current.zip").exists());
    }
    #[test]
    fn game_restart_at_core_publication_guard_prevents_automatic_archive() {
        let (_dir, mut app, save, cloud) = fixture();
        let probes = Arc::new(AtomicUsize::new(0));
        let calls = probes.clone();
        app.native_windows = true;
        app.runner_supported = Arc::new(|_| true);
        app.runner_probe = Arc::new(move |_| {
            let n = calls.fetch_add(1, Ordering::AcqRel);
            Ok(matches!(n,0|4).then_some("VerifiedHost.exe".to_owned()))
        });
        app.post("config",json!({
            "provider":"local","saveDir":save,"vaultDir":cloud,
            "watchEnabled":true,"processName":"","setupComplete":true
        })).unwrap();
        app.watch_once(); // positive observation
        app.watch_once(); // first absent
        app.watch_once(); // second absent, initial preflight clear, publication guard active
        assert!(probes.load(Ordering::Acquire)>=5);
        assert!(!cloud.join("vice-city-current.zip").exists());
        assert_eq!(app.get("state-lite").unwrap()["watcher"]["status"],"error");
        for _ in 0..3 { app.watch_once(); }
        assert!(!cloud.join("vice-city-current.zip").exists());
    }
    #[test]
    fn deep_statistics_is_nonblocking_busy_and_rejects_reselected_profile() {
        let (dir, mut app, save, cloud) = fixture();
        configure(&app, &save, &cloud, false);
        // Keep the native fixture generic, so there is no real launcher
        // metadata or title image read. Inject only a disposable decoder.
        app.synthetic = false;
        let app = Arc::new(app);
        let (entered_tx, entered_rx) = std::sync::mpsc::channel();
        let (release_tx, release_rx) = std::sync::mpsc::channel();
        let worker_app = app.clone();
        let worker = thread::spawn(move || {
            worker_app.statistics_with(|_,_| {
                entered_tx.send(()).unwrap();
                release_rx.recv_timeout(Duration::from_secs(5)).unwrap();
                Err(stats::DeepError::Unavailable)
            })
        });
        entered_rx.recv_timeout(Duration::from_secs(5)).unwrap();
        assert_eq!(app.get("state-lite").unwrap()["partial"],true);
        let busy = app.statistics_with(|_,_| panic!("concurrent decoder must not run")).unwrap();
        assert_eq!(busy["deep_status"],"busy");
        assert!(busy["character_export"].is_null());
        let other=dir.path().join("another-save");
        fs::create_dir(&other).unwrap();
        fs::write(other.join("slot.sav"),b"other-disposable").unwrap();
        for path in [&other,&save] {
            app.post("config",json!({
                "provider":"local","saveDir":path,"vaultDir":cloud,
                "watchEnabled":false,"historyEnabled":false,"processName":"",
                "setupComplete":true
            })).unwrap();
        }
        // The final path is the original one again, but the selected
        // profile epoch changed twice while this result was pending.
        release_tx.send(()).unwrap();
        assert_eq!(worker.join().unwrap().unwrap_err().code,409);
    }

    #[test]
    fn shutdown_waits_for_explicit_decoder_without_state_lock_deadlock() {
        let (_dir, mut app, save, cloud) = fixture();
        configure(&app, &save, &cloud, false);
        app.synthetic = false;
        let app=Arc::new(app);
        let (entered_tx,entered_rx)=std::sync::mpsc::channel();
        let (release_tx,release_rx)=std::sync::mpsc::channel();
        let worker_app=app.clone();
        let worker=thread::spawn(move || worker_app.statistics_with(|_,_| {
            entered_tx.send(()).unwrap();
            release_rx.recv_timeout(Duration::from_secs(5)).unwrap();
            Err(stats::DeepError::Unavailable)
        }));
        entered_rx.recv_timeout(Duration::from_secs(5)).unwrap();
        let (closed_tx,closed_rx)=std::sync::mpsc::channel();
        let closing_app=app.clone();
        let closer=thread::spawn(move || {
            closing_app.shutdown();
            closed_tx.send(()).unwrap();
        });
        assert!(closed_rx.recv_timeout(Duration::from_millis(100)).is_err());
        release_tx.send(()).unwrap();
        assert_eq!(worker.join().unwrap().unwrap_err().code,409);
        closed_rx.recv_timeout(Duration::from_secs(5)).unwrap();
        closer.join().unwrap();
    }

    #[test]
    fn manual_report_is_distinct_fallback_not_authenticated_local() {
        let (dir, mut app, save, cloud) = fixture();
        configure(&app, &save, &cloud, false);
        app.synthetic = false;
        let path=dir.path().join("selected-report.json");
        fs::write(&path,serde_json::to_vec(&json!({
            "format":"save-garage-progress","version":1,"game":"Grand Theft Auto VI","mode":"story",
            "app":{"name":"Save Garage","version":"synthetic"},"exportedAt":"2025-01-02T03:04:05Z",
            "overall":{"name":"Completion","percent":24.6},"checklist":[],
            "categories":[],"items":[],"missing":[]
        })).unwrap()).unwrap();
        app.post("export-config",json!({"path":path})).unwrap();
        let value=app.statistics_with(|_,_| Err(stats::DeepError::Unsupported)).unwrap();
        assert_eq!(value["deep_status"],"unsupported");
        assert_eq!(value["export_status"],"available");
        assert_eq!(value["character_export"]["dataOrigin"],"user_selected_report");
        assert!(value["character_export"]["verifiedSaveTimestamp"].is_null());
        assert_eq!(value["character_availability"]["lucia"]["status"],"unknown");
    }
    #[test]
    fn staged_source_never_starts_deep_decoder() {
        let (dir, mut app, save, cloud)=fixture();
        app.synthetic=false;
        app.post("config",json!({
            "provider":"local","saveDir":save,"vaultDir":cloud,
            "watchEnabled":false,"historyEnabled":false,"processName":"",
            "setupComplete":false
        })).unwrap();
        let value=app.statistics_with(|_,_| panic!("no decoder before Finish")).unwrap();
        assert_eq!(value["deep_status"],"unavailable");
        assert!(value["character_export"].is_null());
        assert!(!dir.path().join("settings.json").exists());
    }

    #[test]
    fn local_restore_and_failed_pull_invalidate_inflight_deep_result() {
        let (_dir, mut app, save, cloud)=fixture();
        configure(&app,&save,&cloud,false);
        app.native_windows=false; // no real host process probe in fixture
        app.synthetic=false;
        let backup=app.post("backup",json!({})).unwrap();
        let id=backup["id"].as_str().unwrap().to_owned();
        fs::write(save.join("slot.sav"),b"disposable-before-restore").unwrap();
        let app=Arc::new(app);
        for restore in [true,false] {
            let (entered_tx,entered_rx)=std::sync::mpsc::channel();
            let (release_tx,release_rx)=std::sync::mpsc::channel();
            let worker_app=app.clone();
            let worker=thread::spawn(move || worker_app.statistics_with(|_,_| {
                entered_tx.send(()).unwrap();
                release_rx.recv_timeout(Duration::from_secs(5)).unwrap();
                Err(stats::DeepError::Unavailable)
            }));
            entered_rx.recv_timeout(Duration::from_secs(5)).unwrap();
            let before=app.lock().unwrap().stats_epoch;
            if restore {
                app.post("restore",json!({"id":id,"confirm":true})).unwrap();
                assert_eq!(fs::read(save.join("slot.sav")).unwrap(),b"synthetic-checkpoint");
            } else {
                // There is no current cloud archive. A rejected pull must
                // still invalidate a potentially old in-flight observation.
                assert!(app.post("pull",json!({
                    "expectedLocalHash":null,"expectedCloudHash":null,"confirm":true
                })).is_err());
                assert_eq!(fs::read(save.join("slot.sav")).unwrap(),b"synthetic-checkpoint");
            }
            assert_ne!(app.lock().unwrap().stats_epoch,before);
            release_tx.send(()).unwrap();
            assert_eq!(worker.join().unwrap().unwrap_err().code,409);
        }
    }
}
