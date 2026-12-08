use std::ffi::OsStr;
use std::fs;
use std::os::unix::ffi::OsStrExt;
use std::path::{Component, Path, PathBuf};
use std::process::Command;

use anyhow::{Context, Result, bail};
use serde::Serialize;

#[derive(Debug, Clone, Serialize)]
pub struct Project {
    pub name: String,
    pub path: PathBuf,
    pub valid: bool,
}

pub fn is_git_root(path: &Path) -> bool {
    if !path.is_dir() {
        return false;
    }
    let mut command = Command::new("git");
    crate::git_env::sanitize(&mut command);
    let Ok(output) = command
        .arg("-C")
        .arg(path)
        .args(["rev-parse", "--show-toplevel"])
        .output()
    else {
        return false;
    };
    if !output.status.success() {
        return false;
    }
    let root = output.stdout.strip_suffix(b"\n").unwrap_or(&output.stdout);
    match (
        fs::canonicalize(path),
        fs::canonicalize(OsStr::from_bytes(root)),
    ) {
        (Ok(path), Ok(root)) => path == root,
        _ => false,
    }
}

pub fn from_path(path: PathBuf) -> Result<Project> {
    let path = if path.file_name().is_none() {
        fs::canonicalize(&path)
            .with_context(|| format!("cannot resolve project directory {}", path.display()))?
    } else {
        path
    };
    let name = path
        .file_name()
        .context("project path has no name")?
        .to_string_lossy()
        .into_owned();
    let init = path.join(".projinit");
    let valid = match (fs::canonicalize(&path), fs::canonicalize(&init)) {
        (Ok(root), Ok(config)) => config.starts_with(root) && is_git_root(&init),
        _ => false,
    };
    Ok(Project { name, path, valid })
}

pub fn list(projects_dir: &Path) -> Result<Vec<Project>> {
    let mut projects = Vec::new();
    for entry in fs::read_dir(projects_dir)
        .with_context(|| format!("cannot read projects directory {}", projects_dir.display()))?
    {
        let entry = entry.context("cannot read project directory entry")?;
        if entry.file_type()?.is_dir() {
            projects.push(from_path(entry.path())?);
        }
    }
    projects.sort_by(|a, b| a.name.cmp(&b.name));
    Ok(projects)
}

pub fn named(projects_dir: &Path, name: &str) -> Result<Project> {
    let mut components = Path::new(name).components();
    if !matches!(components.next(), Some(Component::Normal(_))) || components.next().is_some() {
        bail!("project name must be a single directory name: {name:?}");
    }
    let path = projects_dir.join(name);
    if !path.is_dir() {
        bail!("project directory does not exist: {}", path.display());
    }
    from_path(path)
}

pub fn current(projects_dir: &Path) -> Result<Project> {
    let root = fs::canonicalize(projects_dir).with_context(|| {
        format!(
            "cannot locate projects directory {}",
            projects_dir.display()
        )
    })?;
    let current = std::env::current_dir().context("cannot determine current directory")?;
    let relative = current.strip_prefix(&root).with_context(|| {
        format!(
            "current directory {} is not inside {}",
            current.display(),
            root.display()
        )
    })?;
    let Some(Component::Normal(name)) = relative.components().next() else {
        bail!(
            "current directory is not inside a project in {}",
            root.display()
        );
    };
    from_path(root.join(name))
}

pub fn require_valid(project: &Project) -> Result<()> {
    if !project.valid {
        bail!(
            "{} is not a valid project: {} is not a Git repository; use 'project new {}' or 'project clone {}'",
            project.path.display(),
            project.path.join(".projinit").display(),
            project.name,
            project.name
        );
    }
    Ok(())
}

pub fn output_name(project: &Project) -> &OsStr {
    project.path.file_name().unwrap_or_else(|| OsStr::new(""))
}
