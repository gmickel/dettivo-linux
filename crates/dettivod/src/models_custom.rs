//! The model service's custom models and cache discovery: `add_custom`
//! links or copies a local file in and puts it into the catalogue the
//! store serves, and `discover` takes in catalogue models the Hugging
//! Face cache already holds. Both hash outside the service's lock, so a
//! status request never waits behind gigabytes of hashing.

use std::path::{Path, PathBuf};

use dettivo_speech::custom::{self, AddError, Added};
use dettivo_speech::hf_cache::{self, Discovered};
use dettivo_speech::models::ModelStore;

use crate::models::{ModelError, Models};

impl Models {
    /// Registers the file at `source` as a custom `provider` model.
    pub fn add_custom(
        &self,
        provider: &str,
        source: &Path,
        id: Option<&str>,
        display_name: Option<&str>,
    ) -> Result<Added, ModelError> {
        let added = custom::add(&self.store(), provider, source, id, display_name).map_err(
            |e| match e {
                AddError::Invalid(m) => ModelError::Invalid(m),
                AddError::Io(m) => ModelError::Io(m),
            },
        )?;
        self.refresh_custom();
        Ok(added)
    }

    /// Reads the custom models on disk into the store's catalogue again.
    pub fn refresh_custom(&self) {
        let mut g = self.lock();
        let root = g.store.root().to_path_buf();
        let catalogue = g.store.catalogue().clone().with_custom(&root);
        g.store = ModelStore::new(root, catalogue);
    }

    /// The speech catalogue models missing here that the Hugging Face
    /// cache holds with the catalogue's checksum, placed when `apply`;
    /// `var` reads the environment that names the cache.
    pub fn discover(
        &self,
        apply: bool,
        var: impl Fn(&str) -> Option<String>,
    ) -> Result<(Option<PathBuf>, Vec<Discovered>), ModelError> {
        let Some(hub) = hf_cache::hub_dir(var) else {
            return Ok((None, Vec::new()));
        };
        let store = self.store();
        let providers = store.catalogue().download_providers();
        let entries: Vec<_> = store
            .catalogue()
            .models
            .iter()
            .filter(|m| providers.contains(&m.provider))
            .cloned()
            .collect();
        let found = hf_cache::discover(&store, &entries, &hub, apply)
            .map_err(|e| ModelError::Io(format!("{}: {e}", hub.display())))?;
        Ok((Some(hub), found))
    }
}
