use std::fs::{self, Metadata};
use std::io::ErrorKind;
use std::os::unix::fs::symlink;
use std::path::Path;
use std::process::Command;

use anyhow::{Context, Result, bail};

use crate::manifest::{Manifest, destination, validate};

pub struct InitOptions {
    pub dry_run: bool,
    pub verbose: bool,
}

/// Initialize the declared workspace, returning a description of each action.
pub fn initialize(root: &Path, manifest: &Manifest, options: &InitOptions) -> Result<Vec<String>> {
    validate(manifest).context("invalid manifest")?;
    prepare_root(root, options.dry_run)?;
    let mut actions = Vec::new();

    for repo in &manifest.repositories {
        let relative = destination(&repo.path)?;
        prepare_parents(root, &relative, options.dry_run)?;
        let path = root.join(relative);
        if let Some(metadata) = metadata(&path)? {
            if !metadata.file_type().is_dir() || !is_checkout(&path)? {
                bail!(
                    "repository destination {} exists but is not a Git checkout root",
                    path.display()
                );
            }
            actions.push(format!("Skipped existing repository {}", path.display()));
            continue;
        }

        let repo_display = crate::git_env::redact_urls(&repo.repo);
        let mut action = format!("Clone {} into {}", repo_display, path.display());
        if let Some(branch) = repo.branch.as_ref().filter(|branch| !branch.is_empty()) {
            action.push_str(&format!(" (branch {branch})"));
        }
        if options.dry_run {
            actions.push(format!("Would {action}"));
            continue;
        }
        let mut command = Command::new("git");
        crate::git_env::sanitize(&mut command);
        command.arg("clone");
        if let Some(branch) = repo.branch.as_ref().filter(|branch| !branch.is_empty()) {
            command.arg("--branch").arg(branch);
        }
        let output = command
            .arg("--")
            .arg(&repo.repo)
            .arg(&path)
            .output()
            .with_context(|| {
                format!(
                    "starting git to clone {} into {}",
                    repo_display,
                    path.display()
                )
            })?;
        if !output.status.success() {
            bail!(
                "failed to clone {} into {}: {}",
                repo_display,
                path.display(),
                crate::git_env::redact_urls(String::from_utf8_lossy(&output.stderr).trim())
            );
        }
        actions.push(action);
    }

    for link in &manifest.symlinks {
        let relative = destination(&link.path)?;
        prepare_parents(root, &relative, options.dry_run)?;
        let path = root.join(relative);
        if let Some(existing) = metadata(&path)? {
            if !existing.file_type().is_symlink() {
                bail!(
                    "symlink destination {} exists and is not a symlink",
                    path.display()
                );
            }
            let target = fs::read_link(&path)
                .with_context(|| format!("reading symlink {}", path.display()))?;
            if target != link.target {
                bail!(
                    "symlink {} points to {}, expected {}",
                    path.display(),
                    target.display(),
                    link.target.display()
                );
            }
            if options.verbose {
                actions.push(format!("Skipped existing symlink {}", path.display()));
            }
            continue;
        }
        let mut action = format!(
            "Create symlink {} -> {}",
            path.display(),
            link.target.display()
        );
        if let (true, Some(description)) = (options.verbose, &link.description) {
            action.push_str(&format!(" ({description})"));
        }
        if options.dry_run {
            actions.push(format!("Would {action}"));
        } else {
            symlink(&link.target, &path).with_context(|| {
                format!(
                    "creating symlink {} -> {}",
                    path.display(),
                    link.target.display()
                )
            })?;
            actions.push(action);
        }
    }

    for dir in &manifest.directories {
        let relative = destination(dir)?;
        prepare_parents(root, &relative, options.dry_run)?;
        let path = root.join(relative);
        if let Some(existing) = metadata(&path)? {
            if !existing.file_type().is_dir() {
                bail!(
                    "directory destination {} exists and is not a directory",
                    path.display()
                );
            }
            if options.verbose {
                actions.push(format!("Skipped existing directory {}", path.display()));
            }
            continue;
        }
        let action = format!("Create directory {}", path.display());
        if options.dry_run {
            actions.push(format!("Would {action}"));
        } else {
            fs::create_dir(&path)
                .with_context(|| format!("creating directory {}", path.display()))?;
            actions.push(action);
        }
    }
    Ok(actions)
}

fn metadata(path: &Path) -> Result<Option<Metadata>> {
    match fs::symlink_metadata(path) {
        Ok(metadata) => Ok(Some(metadata)),
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error).with_context(|| format!("checking {}", path.display())),
    }
}

fn prepare_root(root: &Path, dry_run: bool) -> Result<()> {
    match metadata(root)? {
        Some(existing) if existing.file_type().is_dir() => Ok(()),
        Some(_) => bail!(
            "project root {} exists and is not a directory",
            root.display()
        ),
        None if dry_run => Ok(()),
        None => fs::create_dir_all(root)
            .with_context(|| format!("creating project root {}", root.display())),
    }
}

fn prepare_parents(root: &Path, destination: &Path, dry_run: bool) -> Result<()> {
    let mut current = root.to_path_buf();
    if let Some(parent) = destination.parent() {
        for component in parent.components() {
            current.push(component.as_os_str());
            match metadata(&current)? {
                Some(existing) if existing.file_type().is_dir() => {}
                Some(_) => bail!(
                    "parent {} is not a directory (symlink traversal is not allowed)",
                    current.display()
                ),
                None if dry_run => {}
                None => fs::create_dir(&current)
                    .with_context(|| format!("creating parent directory {}", current.display()))?,
            }
        }
    }
    Ok(())
}

fn is_checkout(path: &Path) -> Result<bool> {
    if metadata(&path.join(".git"))?.is_none() {
        return Ok(false);
    }
    let mut command = Command::new("git");
    crate::git_env::sanitize(&mut command);
    let output = command
        .arg("-C")
        .arg(path)
        .args(["rev-parse", "--show-toplevel"])
        .output()
        .with_context(|| format!("running git to inspect {}", path.display()))?;
    if !output.status.success() {
        return Ok(false);
    }
    // Git's output is a path, so preserve non-UTF-8 bytes and strip only its newline.
    use std::os::unix::ffi::OsStrExt;
    let top = output.stdout.strip_suffix(b"\n").unwrap_or(&output.stdout);
    let top = Path::new(std::ffi::OsStr::from_bytes(top));
    let expected =
        fs::canonicalize(path).with_context(|| format!("resolving checkout {}", path.display()))?;
    let actual = fs::canonicalize(top)
        .with_context(|| format!("resolving Git checkout root {}", top.display()))?;
    Ok(expected == actual)
}
