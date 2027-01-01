use serde::Deserialize;
use std::{
    collections::HashSet,
    fs::{self, OpenOptions},
    io::Write,
    path::{Path, PathBuf},
};

pub const BUNDLED_CATALOG: &str = include_str!("../models.toml");

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Shard {
    pub name: String,
    #[serde(default)]
    pub at: Option<String>,
    pub size: u64,
    pub sha256: String,
}

impl Shard {
    pub fn repository_path(&self) -> String {
        match self.at.as_deref() {
            Some(directory) => format!("{directory}/{}", self.name),
            None => self.name.clone(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Extra {
    pub id: String,
    pub folder: String,
    pub repo: String,
    pub revision: String,
    pub shard: Shard,
}

impl Extra {
    pub fn local_path(&self, models: &Path) -> PathBuf {
        models.join(&self.folder).join(&self.shard.name)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NemoFit {
    pub experts: u64,
    pub slot_bytes: u64,
    pub mean_bytes: u64,
    pub fixed_bytes: u64,
    pub vram_experts: u64,
    pub head_experts: u64,
    pub head_slot_bytes: u64,
    pub head_mean_bytes: u64,
    #[serde(default)]
    pub sizes: Option<Vec<(u64, u64)>>,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Model {
    pub id: String,
    pub file_id: String,
    pub folder: String,
    pub repo: String,
    pub revision: String,
    #[serde(default)]
    pub fit: Option<NemoFit>,
    pub shards: Vec<Shard>,
    #[serde(default)]
    pub head: Option<Extra>,
    #[serde(default)]
    pub vision: Option<Extra>,
}

impl Model {
    pub fn directory(&self, models: &Path) -> PathBuf {
        models.join(&self.folder)
    }

    pub fn total_size(&self) -> u64 {
        self.shards.iter().map(|shard| shard.size).sum()
    }

    pub fn download_url(&self, shard: &Shard) -> String {
        format!(
            "https://huggingface.co/{}/resolve/{}/{}",
            self.repo,
            self.revision,
            shard.repository_path()
        )
    }
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct CatalogDocument {
    models: Vec<Model>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Catalog {
    models: Vec<Model>,
}

impl Catalog {
    pub fn bundled() -> Result<Self, String> {
        Self::parse(BUNDLED_CATALOG)
    }

    fn with_bundled_fit(mut self) -> Result<Self, String> {
        let bundled = Self::bundled()?;
        for model in &mut self.models {
            if model.fit.is_some() {
                continue;
            }
            if let Some(fit) = bundled.models.iter().find(|candidate| {
                candidate.id == model.id
                    && candidate.file_id == model.file_id
                    && candidate.repo == model.repo
                    && candidate.revision == model.revision
            }) {
                model.fit = fit.fit.clone();
            }
        }
        Ok(self)
    }

    pub fn load(path: &Path) -> Result<Self, String> {
        match fs::read_to_string(path) {
            Ok(source) => {
                let catalog = Self::parse(&source)
                    .map_err(|error| format!("could not load {}: {error}", path.display()))?;
                catalog.with_bundled_fit()
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                let catalog = Self::bundled()
                    .map_err(|error| format!("could not load bundled catalog: {error}"))?;
                write_bundled(path)?;
                Ok(catalog)
            }
            Err(error) => Err(format!("could not read {}: {error}", path.display())),
        }
    }

    pub fn parse(source: &str) -> Result<Self, String> {
        let document: CatalogDocument =
            toml::from_str(source).map_err(|error| format!("could not parse TOML: {error}"))?;
        let catalog = Self {
            models: document.models,
        };
        catalog.validate()?;
        Ok(catalog)
    }

    pub fn models(&self) -> &[Model] {
        &self.models
    }

    pub fn find_model(&self, id: &str) -> Option<&Model> {
        self.models.iter().find(|model| model.id == id)
    }

    fn validate(&self) -> Result<(), String> {
        if self.models.is_empty() {
            return Err("catalog contains no models".to_string());
        }
        let mut ids = HashSet::new();
        let mut file_ids = HashSet::new();
        for (index, model) in self.models.iter().enumerate() {
            let label = if model.id.is_empty() {
                format!("model #{}", index + 1)
            } else {
                format!("model '{}'", model.id)
            };
            for (field, value) in [
                ("id", &model.id),
                ("file_id", &model.file_id),
                ("folder", &model.folder),
                ("repo", &model.repo),
                ("revision", &model.revision),
            ] {
                if value.trim().is_empty() {
                    return Err(format!("{label} has an empty {field}"));
                }
            }
            if !ids.insert(model.id.clone()) {
                return Err(format!("duplicate model id '{}'", model.id));
            }
            if !file_ids.insert(model.file_id.clone()) {
                return Err(format!("duplicate model file_id '{}'", model.file_id));
            }
            if model.shards.is_empty() {
                return Err(format!("{label} has no shards"));
            }
            let mut shard_names = HashSet::new();
            for shard in &model.shards {
                validate_shard(shard, &label)?;
                if !shard_names.insert(shard.name.clone()) {
                    return Err(format!("{label} has duplicate shard name '{}'", shard.name));
                }
            }
            for (kind, extra) in [("head", &model.head), ("vision", &model.vision)] {
                if let Some(extra) = extra {
                    for (field, value) in [
                        ("id", &extra.id),
                        ("folder", &extra.folder),
                        ("repo", &extra.repo),
                        ("revision", &extra.revision),
                    ] {
                        if value.trim().is_empty() {
                            return Err(format!("{label} has an empty {kind} {field}"));
                        }
                    }
                    validate_shard(&extra.shard, &format!("{label} {kind}"))?;
                }
            }
        }
        Ok(())
    }
}

fn validate_shard(shard: &Shard, context: &str) -> Result<(), String> {
    if shard.name.trim().is_empty() {
        return Err(format!("{context} has a shard with an empty name"));
    }
    if shard.size == 0 {
        return Err(format!("{context} shard '{}' has zero size", shard.name));
    }
    if shard.sha256.trim().is_empty() {
        return Err(format!(
            "{context} shard '{}' has an empty sha256",
            shard.name
        ));
    }
    if shard.at.as_deref().is_some_and(|at| at.trim().is_empty()) {
        return Err(format!("{context} shard '{}' has an empty at", shard.name));
    }
    Ok(())
}

fn write_bundled(path: &Path) -> Result<(), String> {
    if let Some(parent) = path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
    {
        fs::create_dir_all(parent)
            .map_err(|error| format!("could not create {}: {error}", parent.display()))?;
    }
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    let mut file = options
        .open(path)
        .map_err(|error| format!("could not initialize {}: {error}", path.display()))?;
    file.write_all(BUNDLED_CATALOG.as_bytes())
        .map_err(|error| format!("could not write {}: {error}", path.display()))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(name: &str) -> PathBuf {
        let path =
            std::env::temp_dir().join(format!("keyhole-control-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(&path).unwrap();
        path
    }

    #[test]
    fn bundled_catalog_contains_all_exact_models() {
        let catalog = Catalog::bundled().unwrap();
        assert_eq!(catalog.models().len(), 6);
        let model = catalog.find_model("nemochonk-gsq-iq3s").unwrap();
        assert_eq!(
            model.file_id,
            "NemoChonk-Nano-95B-A7B-Preview-GSQ-RCO-IQ3_S"
        );
        assert_eq!(model.shards.len(), 1);
        assert!(model.head.is_some());
        assert!(model.vision.is_some());
    }

    #[test]
    fn load_creates_an_editable_default_file() {
        let directory = temp_dir("catalog-default");
        let path = directory.join("models.toml");
        let catalog = Catalog::load(&path).unwrap();
        assert_eq!(catalog.models().len(), 6);
        assert_eq!(fs::read_to_string(&path).unwrap(), BUNDLED_CATALOG);
        fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn load_reads_user_overrides() {
        let directory = temp_dir("catalog-user");
        let path = directory.join("models.toml");
        fs::write(
            &path,
            r#"[[models]]
id = "custom"
file_id = "Custom-Model"
folder = "custom"
repo = "example/custom"
revision = "abc123"

[[models.shards]]
name = "custom.gguf"
size = 123
sha256 = "abc"
"#,
        )
        .unwrap();
        let catalog = Catalog::load(&path).unwrap();
        assert_eq!(catalog.models().len(), 1);
        assert!(catalog.find_model("custom").is_some());
        assert!(catalog.find_model("nemochonk-q4kxl").is_none());
        assert_eq!(
            catalog
                .find_model("custom")
                .unwrap()
                .download_url(&catalog.find_model("custom").unwrap().shards[0]),
            "https://huggingface.co/example/custom/resolve/abc123/custom.gguf"
        );
        fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn old_user_catalog_inherits_bundled_fit_metadata() {
        let directory = temp_dir("catalog-old-fit");
        let path = directory.join("models.toml");
        let source = BUNDLED_CATALOG
            .lines()
            .filter(|line| !line.starts_with("fit = "))
            .collect::<Vec<_>>()
            .join("\n");
        fs::write(&path, source).unwrap();
        let catalog = Catalog::load(&path).unwrap();
        assert!(catalog
            .find_model("nemochonk-gsq-iq3s")
            .unwrap()
            .fit
            .is_some());
        fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn malformed_toml_is_an_error() {
        let directory = temp_dir("catalog-malformed");
        let path = directory.join("models.toml");
        fs::write(&path, "[[models]\n").unwrap();
        let error = Catalog::load(&path).unwrap_err();
        assert!(error.contains("could not parse TOML"));
        fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn duplicate_ids_are_rejected() {
        let source = r#"[[models]]
id = "same"
file_id = "first"
folder = "one"
repo = "example/one"
revision = "one"
[[models.shards]]
name = "one.gguf"
size = 1
sha256 = "one"
[[models]]
id = "same"
file_id = "second"
folder = "two"
repo = "example/two"
revision = "two"
[[models.shards]]
name = "two.gguf"
size = 1
sha256 = "two"
"#;
        assert!(Catalog::parse(source)
            .unwrap_err()
            .contains("duplicate model id"));
    }
}
