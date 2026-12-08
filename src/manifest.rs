use std::collections::HashMap;
use std::fs;
use std::path::{Component, Path, PathBuf};

use anyhow::{Context, Result, bail};
use serde::{Deserialize, Deserializer, Serialize};

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct Manifest {
    #[serde(default, deserialize_with = "deserialize_version")]
    pub version: Option<String>,
    pub project_name: String,
    pub description: Option<String>,
    #[serde(default, deserialize_with = "null_as_default")]
    pub repositories: Vec<Repository>,
    #[serde(default, deserialize_with = "null_as_default")]
    pub symlinks: Vec<Symlink>,
    #[serde(default, deserialize_with = "null_as_default")]
    pub directories: Vec<PathBuf>,
}

fn null_as_default<'de, D, T>(deserializer: D) -> Result<T, D::Error>
where
    D: Deserializer<'de>,
    T: Deserialize<'de> + Default,
{
    Ok(Option::<T>::deserialize(deserializer)?.unwrap_or_default())
}

fn deserialize_version<'de, D>(deserializer: D) -> Result<Option<String>, D::Error>
where
    D: Deserializer<'de>,
{
    use serde::de::Error;

    match Option::<serde_yaml_ng::Value>::deserialize(deserializer)? {
        None => Ok(None),
        Some(serde_yaml_ng::Value::String(value)) => Ok(Some(value)),
        Some(serde_yaml_ng::Value::Number(value)) => Ok(Some(value.to_string())),
        Some(_) => Err(D::Error::custom("version must be a string or number")),
    }
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct Repository {
    pub path: PathBuf,
    pub repo: String,
    pub branch: Option<String>,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct Symlink {
    pub path: PathBuf,
    pub target: PathBuf,
    pub description: Option<String>,
}

/// Load and validate a YAML project manifest.
pub fn load(path: &Path) -> Result<Manifest> {
    let data = fs::read(path).with_context(|| format!("reading manifest {}", path.display()))?;
    let manifest: Manifest = serde_yaml_ng::from_slice(&data)
        .with_context(|| format!("parsing manifest {}", path.display()))?;
    validate(&manifest).with_context(|| format!("validating manifest {}", path.display()))?;
    Ok(manifest)
}

/// Validate required fields and ensure declared destinations are compatible.
pub fn validate(manifest: &Manifest) -> Result<()> {
    if manifest.project_name.trim().is_empty() {
        bail!("project_name must not be empty");
    }

    let mut destinations: HashMap<PathBuf, &str> = HashMap::new();
    for (path, kind) in manifest
        .repositories
        .iter()
        .map(|repo| (&repo.path, "repository"))
        .chain(manifest.symlinks.iter().map(|link| (&link.path, "symlink")))
        .chain(manifest.directories.iter().map(|path| (path, "directory")))
    {
        let normalized = destination(path)
            .with_context(|| format!("invalid {kind} destination {}", path.display()))?;
        if let Some(previous) = destinations.get(&normalized) {
            if kind == "directory" && (*previous == "directory" || *previous == "repository") {
                continue;
            }
            bail!(
                "duplicate destination {} declared as {previous} and {kind}",
                path.display()
            );
        }
        destinations.insert(normalized, kind);
    }

    for repo in &manifest.repositories {
        if repo.repo.trim().is_empty() {
            bail!("repository {} has an empty repo URL", repo.path.display());
        }
    }
    for link in &manifest.symlinks {
        if link.target.as_os_str().is_empty() {
            bail!("symlink {} has an empty target", link.path.display());
        }
        let path = destination(&link.path)?;
        if let Some((child, kind)) = destinations
            .iter()
            .find(|(other, _)| other.as_path() != path && other.starts_with(&path))
        {
            bail!(
                "{kind} destination {} is inside symlink destination {}",
                child.display(),
                link.path.display()
            );
        }
    }
    Ok(())
}

pub(crate) fn destination(path: &Path) -> Result<PathBuf> {
    let mut normalized = PathBuf::new();
    for component in path.components() {
        match component {
            Component::Normal(part) => normalized.push(part),
            Component::CurDir => {}
            Component::ParentDir | Component::RootDir | Component::Prefix(_) => {
                bail!("destination must be relative and cannot contain '..'");
            }
        }
    }
    if normalized.as_os_str().is_empty() {
        bail!("destination must not be empty or the project root");
    }
    Ok(normalized)
}
