//! The engine: the only code that runs a provider's network methods, after the checks that must
//! come first.
//!
//! Every upload, test and deletion goes through [`Uploader`], in this order: the app's switches
//! must allow it (the client's gate, asked again by every request), the provider's
//! configuration is built from the settings and the keychain, its destination is worked out, the
//! consent recorded in the settings must cover that destination, the configuration must have no
//! errors, and only then is a [`Connection`] opened, bound to the destination's origins. An error
//! leaves the engine with every secret of the configuration cut out of its text.
//!
//! What changes the keychain (a secret set or removed, a renamed pair, an imported `.sxcu`) holds
//! the write side of one lock until the settings that go with it are saved; a call that pairs a
//! settings snapshot with the keychain holds the read side ([`Uploader::snapshot`]) until it is
//! admitted, and lets go before anything is sent. So one host's address never meets another
//! host's token, and two imports never remove each other's values.

use std::collections::hash_map::RandomState;
use std::collections::{BTreeMap, HashMap};
use std::hash::BuildHasher;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError, RwLock, RwLockReadGuard, RwLockWriteGuard};
use std::time::Instant;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::consent::{self, ConsentInfo, RetentionNow};
use crate::http::{Connection, HttpClient};
use crate::redact::Secrets as Redacted;
use crate::secrets::SecretStore;
use crate::sxcu;
use crate::{
    pair_secret_key, CancelToken, DeleteOutcome, DeletionHandle, Destination, FieldInput, FieldValue, Issue, Provider,
    ProviderConfig, ProviderDescription, ProviderId, ProviderTestResult, Result, Secret, UploadData, UploadError,
    UploadId, UploadProgress, UploadRequest, UploadResult, Visibility,
};

/// What the engine reads from the settings for one call: the provider's own values
/// (`settings.upload.providers[<id>]`) and the consent keys (`settings.upload.confirmedProviders`).
#[derive(Clone, Copy, Debug)]
pub struct Stored<'a> {
    pub values: Option<&'a Value>,
    pub confirmed: &'a [String],
}

/// What the keychain holds for a pair whose value is empty, such as a `.sxcu` argument that only
/// has to be present. A name with no stored value is one whose value is missing, and an empty
/// keychain item is not something every store keeps (`keyring-core` says so), so the empty value
/// is written as this text, wrapped in NUL characters no header allows and no host expects, and
/// read back as empty.
const EMPTY_PAIR_VALUE: &str = "\u{0}glimpsfy:empty\u{0}";

/// Runs the providers.
pub struct Uploader {
    providers: Vec<Arc<dyn Provider>>,
    secrets: SecretStore,
    client: HttpClient,
    running: Mutex<HashMap<UploadId, CancelToken>>,
    /// Writers change the keychain and the settings that name its values; readers pair a settings
    /// snapshot with the keychain.
    order: RwLock<()>,
}

/// The read side of the engine's lock: while it is held, no secret changes and no settings that
/// go with one are saved. Take it before the settings snapshot an upload, a test or a deletion
/// reads, and keep it until the call is admitted; [`Uploader::test`] and [`Uploader::delete`] let
/// go of it before their request.
pub struct Snapshot<'a> {
    _held: RwLockReadGuard<'a, ()>,
}

/// A secret rename's target that already holds a value elsewhere.
pub const PAIR_TAKEN: &str = "upload.issue.pairTaken";

/// An upload that passed every check and waits for its worker thread.
pub struct PendingUpload {
    pub id: UploadId,
    pub provider: ProviderId,
    pub total_bytes: u64,
    pub file_name: String,
    destination: Destination,
    request: UploadRequest,
    implementation: Arc<dyn Provider>,
}

impl std::fmt::Debug for PendingUpload {
    /// Names the upload only; the request carries the configuration and its secrets.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PendingUpload")
            .field("id", &self.id)
            .field("provider", &self.provider)
            .field("total_bytes", &self.total_bytes)
            .finish_non_exhaustive()
    }
}

/// What [`Uploader::save_request_url`] did with the custom provider's request URL.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RequestUrlSaved {
    /// The entry went to the settings as the page sent it.
    AsSent,
    /// The query's pairs became parameters; these are their names, in the query's order.
    Moved(Vec<String>),
    /// The URL was refused for this reason, a key of `upload.json`, and the entry the settings
    /// held stayed.
    Refused(String),
}

/// What an imported `.sxcu` file gave the custom provider.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SxcuImported {
    /// The provider's new values, to save as `settings.upload.providers.custom`.
    pub values: BTreeMap<String, FieldValue>,
    /// The keychain keys that now hold the file's header, parameter and argument values.
    pub secret_keys: Vec<String>,
    /// What the user should know, such as a plain `http` address.
    pub warnings: Vec<Issue>,
}

impl Uploader {
    pub fn new(providers: Vec<Arc<dyn Provider>>, secrets: SecretStore, client: HttpClient) -> Uploader {
        Uploader { providers, secrets, client, running: Mutex::new(HashMap::new()), order: RwLock::new(()) }
    }

    /// Holds off every change to the keychain until the returned guard goes; see [`Snapshot`].
    pub fn snapshot(&self) -> Snapshot<'_> {
        Snapshot { _held: self.order.read().unwrap_or_else(PoisonError::into_inner) }
    }

    /// The write side of the lock, held by each change to the keychain until its settings are saved.
    fn changing(&self) -> RwLockWriteGuard<'_, ()> {
        self.order.write().unwrap_or_else(PoisonError::into_inner)
    }

    pub fn describe_all(&self) -> Vec<ProviderDescription> {
        self.providers.iter().map(|p| p.describe()).collect()
    }

    pub fn provider(&self, id: &ProviderId) -> Result<Arc<dyn Provider>> {
        self.providers.iter().find(|p| p.id() == *id).cloned().ok_or_else(|| UploadError::UnknownProvider(id.clone()))
    }

    // ------------------------------------------------------------------------------- config

    /// The configuration of one call: the non-secret values from the settings and the secrets
    /// from the keychain. A value the settings hold under a secret row's key is ignored, so a
    /// secret that slipped into the settings file is never used.
    pub fn config(&self, provider: &dyn Provider, values: Option<&Value>) -> Result<ProviderConfig> {
        let id = provider.id();
        let description = provider.describe();
        let stored: BTreeMap<String, FieldValue> = match values {
            Some(Value::Object(map)) => map
                .iter()
                .filter_map(|(k, v)| Some((k.clone(), serde_json::from_value::<FieldValue>(v.clone()).ok()?)))
                .collect(),
            _ => BTreeMap::new(),
        };
        let mut config = ProviderConfig::default();
        for field in &description.settings {
            match &field.input {
                FieldInput::Secret { .. } => {
                    if let Some(secret) = self.secrets.get(&id, &field.key)? {
                        config.secrets.insert(field.key.clone(), secret);
                    }
                }
                FieldInput::Pairs { secret_values: true, .. } => {
                    let Some(value) = stored.get(&field.key) else { continue };
                    let names = match value {
                        FieldValue::Names(names) => names.clone(),
                        FieldValue::Pairs(pairs) => pairs.iter().map(|p| p.name.clone()).collect(),
                        _ => continue,
                    };
                    for name in &names {
                        let key = pair_secret_key(&field.key, name);
                        if let Some(secret) = self.secrets.get(&id, &key)? {
                            let secret = if secret.expose() == EMPTY_PAIR_VALUE { Secret::new("") } else { secret };
                            config.secrets.insert(key, secret);
                        }
                    }
                    config.values.insert(field.key.clone(), FieldValue::Names(names));
                }
                _ => {
                    if let Some(value) = stored.get(&field.key) {
                        config.values.insert(field.key.clone(), value.clone());
                    }
                }
            }
        }
        Ok(config)
    }

    /// The problems of the stored configuration, the missing secrets included.
    pub fn validate(&self, id: &ProviderId, values: Option<&Value>) -> Result<Vec<Issue>> {
        let provider = self.provider(id)?;
        let config = self.config(provider.as_ref(), values)?;
        Ok(full_validation(provider.as_ref(), &config))
    }

    // ------------------------------------------------------------------------------- consent

    /// What the first-upload dialog shows for the provider's current destination.
    pub fn consent_info(&self, id: &ProviderId, stored: Stored) -> Result<ConsentInfo> {
        let provider = self.provider(id)?;
        let config = self.config(provider.as_ref(), stored.values)?;
        let destination = provider.destination(&config).map_err(|e| scrub(e, &config, &[]))?;
        let description = provider.describe();
        let facts = description.facts.as_ref();
        let retention = match facts {
            Some(facts) => RetentionNow::from(&facts.retention, provider.chosen_hours(&config)),
            None => RetentionNow::OwnStorage,
        };
        let visibility = match (facts, description.shape) {
            (Some(facts), _) => facts.visibility,
            (None, crate::FormShape::Bucket) => Visibility::BucketPolicy,
            (None, _) => Visibility::ServerOwner,
        };
        Ok(ConsentInfo {
            provider: id.clone(),
            name: description.name.clone(),
            domain: destination.domain.clone(),
            bucket: destination.bucket.clone(),
            operator: description.operator.clone(),
            visibility,
            retention,
            checked_on: facts.map(|f| f.checked_on.clone()),
            terms_url: facts.and_then(|f| f.terms_url.clone()),
            max_file_bytes: description.max_file_bytes,
            plain_http: destination.plain_http(),
            confirmed: consent::is_confirmed(stored.confirmed, id, &destination),
            consent_key: consent::consent_key(id, &destination),
        })
    }

    /// The consent key to record when the user confirms the provider's current destination.
    pub fn consent_key(&self, id: &ProviderId, values: Option<&Value>) -> Result<String> {
        let provider = self.provider(id)?;
        let config = self.config(provider.as_ref(), values)?;
        let destination = provider.destination(&config).map_err(|e| scrub(e, &config, &[]))?;
        Ok(consent::consent_key(id, &destination))
    }

    /// The checks every network call passes: the switches, a destination, consent to it, and no
    /// error in the configuration. Returns what the call needs to open its connection.
    fn admit(&self, id: &ProviderId, stored: Stored) -> Result<(Arc<dyn Provider>, ProviderConfig, Destination)> {
        // Before the keychain is read: a switched-off upload has no reason to touch a secret. The
        // connection asks again before each request; this is only the early refusal.
        self.client.admit()?;
        let provider = self.provider(id)?;
        let config = self.config(provider.as_ref(), stored.values)?;
        let destination = provider.destination(&config).map_err(|e| scrub(e, &config, &[]))?;
        if !consent::is_confirmed(stored.confirmed, id, &destination) {
            return Err(UploadError::NotConfirmed { provider: id.clone(), domain: destination.domain.clone() });
        }
        if let Some(issue) = full_validation(provider.as_ref(), &config).into_iter().find(Issue::is_error) {
            let field = issue.field.clone().unwrap_or_default();
            let secret_row = provider.describe().settings.iter().any(|f| f.key == field && f.secret);
            let missing = match (issue.message.as_str(), issue.params.get("name")) {
                (PAIR_VALUE_MISSING, Some(name)) => Some(pair_secret_key(&field, name)),
                ("upload.issue.required", _) if secret_row => Some(field.clone()),
                _ => None,
            };
            return Err(if let Some(key) = missing {
                UploadError::MissingSecret { provider: id.clone(), key }
            } else {
                UploadError::invalid(id, &field, issue.message)
            });
        }
        Ok((provider, config, destination))
    }

    // ------------------------------------------------------------------------------- uploads

    /// Checks everything an upload needs and registers it, without sending anything. The id it
    /// returns is the one `cancel` takes; the worker thread then calls [`Uploader::run`]. The app
    /// holds a [`Snapshot`] from before it reads `stored` until this returns.
    pub fn begin(
        &self,
        id: &ProviderId,
        stored: Stored,
        data: UploadData,
        file_name: &str,
        content_type: &str,
    ) -> Result<PendingUpload> {
        let (provider, config, destination) = self.admit(id, stored)?;
        let total_bytes = data.len()?;
        if let Some(limit) = provider.describe().max_file_bytes {
            if total_bytes > limit {
                return Err(UploadError::FileTooLarge { provider: id.clone(), size: total_bytes, limit });
            }
        }
        let upload_id = UploadId(format!("u{}", random_token(12)));
        let cancel = CancelToken::new();
        self.running_uploads().insert(upload_id.clone(), cancel.clone());
        Ok(PendingUpload {
            id: upload_id.clone(),
            provider: id.clone(),
            total_bytes,
            file_name: file_name.to_string(),
            destination,
            request: UploadRequest {
                id: upload_id,
                data,
                file_name: file_name.to_string(),
                content_type: content_type.to_string(),
                config,
                cancel,
            },
            implementation: provider,
        })
    }

    /// Sends a pending upload and returns its link. `progress` hears the bytes sent so far.
    pub fn run(&self, pending: PendingUpload, progress: &dyn Fn(UploadProgress)) -> Result<UploadResult> {
        let PendingUpload { id, provider, total_bytes, destination, request, implementation, .. } = pending;
        let config = request.config.clone();
        let connection = Connection::open(&self.client, provider.clone(), destination.origins, request.cancel.clone());
        let report = |sent: u64| {
            progress(UploadProgress {
                upload_id: id.clone(),
                provider: provider.clone(),
                sent_bytes: sent.min(total_bytes),
                total_bytes,
            })
        };
        let result = implementation.upload(&connection, request, &report);
        self.running_uploads().remove(&id);
        let written = connection.concealed();
        let result = result.map_err(|e| scrub(e, &config, &written.values))?;
        let deletion = match &result.deletion {
            Some(DeletionHandle::Url { url }) | Some(DeletionHandle::Token { url: Some(url), .. }) => {
                Some(url.as_str())
            }
            _ => None,
        };
        refuse_secret_links(
            &provider,
            &config,
            &written.credentials,
            std::iter::once(result.url.as_str()).chain(deletion),
        )?;
        Ok(result)
    }

    /// Cancels a running upload. Returns whether an upload with this id was running.
    pub fn cancel(&self, id: &UploadId) -> bool {
        match self.running_uploads().get(id) {
            Some(token) => {
                token.cancel();
                true
            }
            None => false,
        }
    }

    /// Whether an upload was admitted and has not ended.
    pub fn busy(&self) -> bool {
        !self.running_uploads().is_empty()
    }

    /// Forgets an upload that never reached `run` (its preparation failed after `begin`).
    pub fn abandon(&self, id: &UploadId) {
        self.running_uploads().remove(id);
    }

    fn running_uploads(&self) -> std::sync::MutexGuard<'_, HashMap<UploadId, CancelToken>> {
        self.running.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    // ---------------------------------------------------------------------- test and delete

    /// Checks the configuration against the host. `snapshot` was taken before `stored` was read,
    /// and goes once the call is admitted.
    pub fn test(&self, snapshot: Snapshot<'_>, id: &ProviderId, stored: Stored) -> Result<ProviderTestResult> {
        let (provider, config, destination) = self.admit(id, stored)?;
        drop(snapshot);
        let connection = Connection::open(&self.client, id.clone(), destination.origins, CancelToken::new());
        let tested = provider.test(&connection, &config);
        let written = connection.concealed();
        let tested = tested.map_err(|e| scrub(e, &config, &written.values))?;
        refuse_secret_links(id, &config, &written.credentials, tested.url.as_deref())?;
        Ok(tested)
    }

    /// Deletes an upload from its host. A deletion page is never requested here: its URL comes
    /// back as [`DeleteOutcome::OpenPage`], for the browser. `snapshot` was taken before `stored`
    /// was read, and goes once the call is admitted.
    pub fn delete(
        &self,
        snapshot: Snapshot<'_>,
        id: &ProviderId,
        stored: Stored,
        deletion: &DeletionHandle,
    ) -> Result<DeleteOutcome> {
        // With uploads off nothing about a hosted copy happens, not even its page in the browser.
        self.client.admit()?;
        if let DeletionHandle::Url { url } = deletion {
            return match crate::http::parse_http_url(url) {
                Some(url) => Ok(DeleteOutcome::OpenPage { url: url.to_string() }),
                None => Err(UploadError::invalid(id, "deletion", "the deletion link is not an http or https address")),
            };
        }
        let (provider, config, destination) = self.admit(id, stored)?;
        drop(snapshot);
        let connection = Connection::open(&self.client, id.clone(), destination.origins, CancelToken::new());
        provider.delete(&connection, deletion, &config).map_err(|e| scrub(e, &config, &connection.concealed().values))
    }

    // ------------------------------------------------------------------------------- secrets

    /// Stores a provider's secret. `key` must name a secret row of the provider, or one value of a
    /// secret `pairs` row (`headers:Authorization`).
    pub fn set_secret(&self, id: &ProviderId, key: &str, value: &str) -> Result<()> {
        self.check_secret_key(id, key)?;
        let value = value.trim();
        if value.is_empty() {
            return Err(UploadError::invalid(id, key, "the value is empty"));
        }
        let _changing = self.changing();
        self.secrets.set(id, key, value)
    }

    pub fn remove_secret(&self, id: &ProviderId, key: &str) -> Result<()> {
        self.check_secret_key(id, key)?;
        let _changing = self.changing();
        self.secrets.remove(id, key)
    }

    /// Renames a name of a secret `pairs` row (`field`), such as a header whose name was corrected:
    /// its value moves to the new key without leaving the core, `save` writes the new name to the
    /// settings, and only then does the old key go. A keychain or a settings file that fails on the
    /// way puts back what the new key held, so the saved name keeps its value. A name with nothing
    /// stored moves nothing. A new name whose key holds a value already (a row another window
    /// added meanwhile) is refused with [`PAIR_TAKEN`], since that value belongs to another row.
    pub fn rename_pair(
        &self,
        id: &ProviderId,
        field: &str,
        from: &str,
        to: &str,
        save: impl FnOnce() -> Result<()>,
    ) -> Result<()> {
        let (old, new) = (pair_secret_key(field, from), pair_secret_key(field, to));
        self.check_secret_key(id, &old)?;
        self.check_secret_key(id, &new)?;
        if old == new {
            return Ok(());
        }
        let _changing = self.changing();
        // Where the store ignores case, a rename in case alone keeps the one item it already is.
        let same_item = self.secrets.ignores_case() && old.to_lowercase() == new.to_lowercase();
        if !same_item && self.secrets.exists(id, &new)? {
            return Err(UploadError::invalid(id, field, PAIR_TAKEN));
        }
        let secret = if same_item { None } else { self.secrets.get(id, &old)? };
        let mut replaced = Vec::new();
        let moved = match &secret {
            Some(secret) => self.write_secrets(id, &[(new.clone(), secret.expose().to_string())], &mut replaced),
            None => Ok(()),
        };
        if let Err(error) = moved.and_then(|()| save()) {
            return Err(self.put_back(id, replaced, error));
        }
        if secret.is_some() {
            // The rename is saved; a value that stays behind under the old name is unused, not wrong.
            let _ = self.secrets.remove(id, &old);
        }
        Ok(())
    }

    /// Whether a secret is stored, without reading it out.
    pub fn secret_status(&self, id: &ProviderId, key: &str) -> Result<bool> {
        self.check_secret_key(id, key)?;
        self.secrets.exists(id, key)
    }

    fn check_secret_key(&self, id: &ProviderId, key: &str) -> Result<()> {
        let description = self.provider(id)?.describe();
        let known = description.settings.iter().any(|field| match &field.input {
            FieldInput::Secret { .. } => field.key == key,
            FieldInput::Pairs { secret_values: true, .. } => {
                key.strip_prefix(&format!("{}:", field.key)).is_some_and(|name| !name.trim().is_empty())
            }
            _ => false,
        });
        if known {
            Ok(())
        } else {
            Err(UploadError::invalid(id, key, "this is not a secret of the provider"))
        }
    }

    // ---------------------------------------------------------------------------------- .sxcu

    /// Reads a ShareX `.sxcu` file into the custom provider: the secret values go to the keychain,
    /// `save` writes the rest to the settings and returns the custom provider's entry it replaced,
    /// and only then do the values go that the replaced entry names and the file does not. A
    /// keychain or a settings file that fails on the way puts back what the keychain held, so the
    /// old configuration keeps working.
    pub fn import_sxcu(
        &self,
        text: &str,
        save: impl FnOnce(&BTreeMap<String, FieldValue>) -> Result<Option<Value>>,
    ) -> Result<SxcuImported> {
        let id = ProviderId::new(crate::providers::CUSTOM);
        let imported = sxcu::read(text).map_err(|e| UploadError::invalid(&id, e.field, e.message))?;
        let provider = self.provider(&id)?;
        let _changing = self.changing();
        let mut replaced = Vec::new();
        let written = self.write_secrets(&id, &imported.secrets, &mut replaced).and_then(|()| save(&imported.values));
        let old = match written {
            Ok(old) => old,
            Err(error) => return Err(self.put_back(&id, replaced, error)),
        };
        let secret_keys: Vec<String> = imported.secrets.iter().map(|(key, _)| key.clone()).collect();
        for field in sxcu::SECRET_PAIR_FIELDS {
            for name in stored_names(old.as_ref(), field) {
                let stale = pair_secret_key(field, &name);
                // Where the store ignores case, such a key is a new one.
                let kept = secret_keys.iter().any(|key| {
                    *key == stale || (self.secrets.ignores_case() && key.to_lowercase() == stale.to_lowercase())
                });
                if !kept {
                    // The import is done; a value that stays behind is unused, not wrong.
                    let _ = self.secrets.remove(&id, &stale);
                }
            }
        }
        let mut config = ProviderConfig { values: imported.values.clone(), ..ProviderConfig::default() };
        for (key, value) in &imported.secrets {
            config.secrets.insert(key.clone(), Secret::new(value.clone()));
        }
        let warnings = provider.validate(&config).into_iter().filter(|i| !i.is_error()).collect();
        Ok(SxcuImported { values: imported.values, secret_keys, warnings })
    }

    /// Saves the custom provider's entry a page sent (`values`, `settings.upload.providers.custom`)
    /// as one transaction under the lock every change to the keychain takes, so an import or a
    /// rename in another window cannot land between its parts. The request URL is checked as an
    /// import checks it (`sxcu::check_request_url`: no user name or password, a written host), and
    /// the `name=value` pairs of its query move to the parameters by the import's rules
    /// (`sxcu::take_query`): their values go to the keychain, then `save` writes the entry it is
    /// handed (the URL without the pairs, the parameters with the moved names in front), and a
    /// keychain or settings file that fails on the way puts back what the keychain held. A URL that
    /// fails the check or whose query cannot move whole is refused: `save` gets `None` and keeps the
    /// entry the settings hold, under its own lock, and nothing reaches the keychain.
    pub fn save_request_url(
        &self,
        values: &Value,
        save: impl FnOnce(Option<Value>) -> Result<()>,
    ) -> Result<RequestUrlSaved> {
        let id = ProviderId::new(crate::providers::CUSTOM);
        let _changing = self.changing();
        let url = values.get("requestUrl").and_then(Value::as_str).map(str::trim).unwrap_or_default();
        if url.is_empty() {
            save(Some(values.clone()))?;
            return Ok(RequestUrlSaved::AsSent);
        }
        if let Err(reason) = sxcu::check_request_url(url) {
            save(None)?;
            return Ok(RequestUrlSaved::Refused(reason.to_string()));
        }
        let mut names = stored_names(Some(values), "parameters");
        let before = names.len();
        let mut secrets = Vec::new();
        let url = match sxcu::take_query(url, &mut names, &mut secrets) {
            Ok(url) => url,
            Err(reason) => {
                save(None)?;
                // The import's reasons ask for a change in the file; a typed address has its own words.
                return Ok(RequestUrlSaved::Refused(reason.replacen("upload.sxcu.", "upload.query.", 1)));
            }
        };
        if secrets.is_empty() {
            save(Some(values.clone()))?;
            return Ok(RequestUrlSaved::AsSent);
        }
        let moved = names[..names.len() - before].to_vec();
        let mut entry = match values {
            Value::Object(map) => map.clone(),
            _ => serde_json::Map::new(),
        };
        entry.insert("requestUrl".into(), Value::String(url));
        entry.insert("parameters".into(), Value::from(names));
        let mut replaced = Vec::new();
        if let Err(error) =
            self.write_secrets(&id, &secrets, &mut replaced).and_then(|()| save(Some(Value::Object(entry))))
        {
            return Err(self.put_back(&id, replaced, error));
        }
        Ok(RequestUrlSaved::Moved(moved))
    }

    /// Stores each value, noting in `replaced` what its key held before, in memory and before the
    /// write: a store that fails halfway through a write may have replaced the item already.
    fn write_secrets(
        &self,
        id: &ProviderId,
        secrets: &[(String, String)],
        replaced: &mut Vec<(String, Option<Secret>)>,
    ) -> Result<()> {
        for (key, value) in secrets {
            replaced.push((key.clone(), self.secrets.get(id, key)?));
            self.secrets.set(id, key, if value.is_empty() { EMPTY_PAIR_VALUE } else { value })?;
        }
        Ok(())
    }

    /// Gives each key of `replaced` back what it held, after a write that could not finish, and
    /// returns `failed`, the error that stopped it. A key that cannot get its old value back (or
    /// keeps a value it did not have) turns the answer into a keychain error that names it, since
    /// the settings may now pair that name with the wrong value or none.
    fn put_back(&self, id: &ProviderId, replaced: Vec<(String, Option<Secret>)>, failed: UploadError) -> UploadError {
        let mut lost: Vec<String> = Vec::new();
        for (key, before) in replaced.into_iter().rev() {
            let restored = match &before {
                Some(secret) => self.secrets.set(id, &key, secret.expose()),
                None => self.secrets.remove(id, &key),
            };
            if restored.is_err() && !lost.contains(&key) {
                lost.push(key);
            }
        }
        if lost.is_empty() {
            return failed;
        }
        UploadError::Keychain(format!(
            "{failed}; the earlier value of {} could not be put back, so check that row in Settings",
            lost.join(", ")
        ))
    }
}

/// The names a stored entry of the settings keeps for a `pairs` row.
fn stored_names(values: Option<&Value>, field: &str) -> Vec<String> {
    match values.and_then(|values| values.get(field)).cloned().map(serde_json::from_value::<FieldValue>) {
        Some(Ok(FieldValue::Names(names))) => names,
        Some(Ok(FieldValue::Pairs(pairs))) => pairs.into_iter().map(|pair| pair.name).collect(),
        _ => Vec::new(),
    }
}

/// A name of a secret `pairs` row with nothing in the keychain.
const PAIR_VALUE_MISSING: &str = "upload.issue.pairMissing";

/// The provider's own checks, the required rows of its form, and a value for every name of a
/// secret `pairs` row: a request would otherwise leave without that header or argument.
fn full_validation(provider: &dyn Provider, config: &ProviderConfig) -> Vec<Issue> {
    let mut issues = Vec::new();
    for field in provider.describe().settings.iter().filter(|f| f.required) {
        let present = match &field.input {
            FieldInput::Secret { .. } => config.secrets.contains_key(&field.key),
            FieldInput::Toggle { .. } | FieldInput::Select { .. } | FieldInput::Number { .. } => true,
            _ => match config.value(&field.key) {
                Some(FieldValue::Text(text)) => !text.trim().is_empty(),
                Some(_) => true,
                // A row never typed in holds the default the form shows, and the provider sends
                // that default; only a row the user emptied is missing.
                None => matches!(
                    &field.input,
                    FieldInput::Text { default: Some(default), .. } | FieldInput::Url { default: Some(default), .. }
                        if !default.trim().is_empty()
                ),
            },
        };
        if !present {
            issues.push(Issue::error(&field.key, "upload.issue.required"));
        }
    }
    for issue in provider.validate(config) {
        if !issues.iter().any(|i| i.field == issue.field && i.is_error()) {
            issues.push(issue);
        }
    }
    for field in provider.describe().settings {
        if !matches!(field.input, FieldInput::Pairs { secret_values: true, .. }) {
            continue;
        }
        for name in config.names(&field.key) {
            if !name.trim().is_empty() && !config.secrets.contains_key(&pair_secret_key(&field.key, &name)) {
                issues.push(Issue::error(&field.key, PAIR_VALUE_MISSING).with("name", name));
            }
        }
    }
    issues
}

/// Cuts every secret out of an error's text, so a host that echoes a key back cannot carry it into
/// a toast, a log or an event: the secrets of `config` and the values `written` that the request
/// carried in their place (`Connection::conceal`), in any encoding a host writes them back in
/// (`redact`). A host's reason is shortened only afterwards, since a cut through a secret would
/// leave a piece no match finds, and a reason that quotes a secret too short to cut out goes whole.
pub fn scrub(error: UploadError, config: &ProviderConfig, written: &[String]) -> UploadError {
    let secrets = call_secrets(config, written);
    let clean = |text: String| secrets.mask(&text);
    match error {
        UploadError::Provider { provider, status, reason } => {
            let reason = match secrets.cut(&reason) {
                Some(reason) => crate::shorten(&reason),
                None => HIDDEN_REASON.to_string(),
            };
            UploadError::Provider { provider, status, reason }
        }
        UploadError::InvalidConfig { provider, field, reason } => {
            UploadError::InvalidConfig { provider, field: clean(field), reason: clean(reason) }
        }
        UploadError::Network(reason) => UploadError::Network(clean(reason)),
        UploadError::HostNotAllowed { provider, host } => UploadError::HostNotAllowed { provider, host: clean(host) },
        UploadError::Keychain(reason) => UploadError::Keychain(clean(reason)),
        UploadError::Io(io) => UploadError::Io(std::io::Error::new(io.kind(), clean(io.to_string()))),
        other => other,
    }
}

/// The reason a toast shows in place of a host's text that quoted a short secret.
const HIDDEN_REASON: &str = "the host's answer is not shown, because it quotes a value Glimpsfy sent as a secret";

fn call_secrets(config: &ProviderConfig, written: &[String]) -> Redacted {
    Redacted::new(config.secrets.values().map(Secret::expose).chain(written.iter().map(String::as_str)))
}

/// Refuses a link a host gave (the upload's link, its deletion link, a test's link) that carries
/// a credential of the call, in any part of it, the path included: the user shares the link and
/// the history keeps it on disk, so cutting the credential out would only break the link. Only
/// credentials count, not every value the keychain holds: the custom form keeps a folder name or
/// a format in the keychain too, and a host's link may repeat such a value and still be fine.
/// A credential is a secret row's value, a value sent in a header or in the address's user name
/// or password, or one sent under a name like `token` or `api_key` (`redact::credential_name`).
fn refuse_secret_links<'a>(
    provider: &ProviderId,
    config: &ProviderConfig,
    written: &[String],
    links: impl IntoIterator<Item = &'a str>,
) -> Result<()> {
    let credentials: Vec<&str> = config
        .secrets
        .iter()
        .filter(|(key, _)| stored_credential(key))
        .map(|(_, secret)| secret.expose())
        .chain(written.iter().map(String::as_str))
        .collect();
    if links.into_iter().any(|link| crate::redact::link_carries(link, &credentials)) {
        return Err(UploadError::SecretInLink { provider: provider.clone() });
    }
    Ok(())
}

/// Whether a value the keychain holds under `key` is a credential: a secret row's value always
/// is, and a pair's value (`field:name`) is when it goes in a header or its name says so. What a
/// template value became on the wire comes from the connection (`Connection::conceal_credential`).
fn stored_credential(key: &str) -> bool {
    match key.split_once(':') {
        None => true,
        Some((field, name)) => field == "headers" || crate::redact::credential_name(name),
    }
}

// ----------------------------------------------------------------------------------- random

static COUNTER: AtomicU64 = AtomicU64::new(0);

/// A random 64-bit number. The standard library seeds its hasher keys from the system's
/// randomness, which is all an upload id, a multipart boundary or an object key suffix needs.
fn random_u64() -> u64 {
    RandomState::new().hash_one((COUNTER.fetch_add(1, Ordering::Relaxed), Instant::now()))
}

/// `len` random characters from `a–z` and `0–9`.
pub(crate) fn random_token(len: usize) -> String {
    const ALPHABET: &[u8] = b"abcdefghijklmnopqrstuvwxyz0123456789";
    let mut out = String::with_capacity(len);
    while out.len() < len {
        let mut n = random_u64();
        for _ in 0..12 {
            out.push(ALPHABET[(n % 36) as usize] as char);
            n /= 36;
        }
    }
    out.truncate(len);
    out
}

/// A random index below `len` (0 when `len` is 0).
pub(crate) fn random_index(len: usize) -> usize {
    if len == 0 {
        0
    } else {
        (random_u64() % len as u64) as usize
    }
}
