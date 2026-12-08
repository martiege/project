use std::ffi::OsStr;
use std::fs;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use anyhow::{Context, Result, anyhow, bail};

/// Settings for creating or cloning a project configuration repository.
pub struct CreateOptions {
    pub projects_dir: PathBuf,
    pub gitlab_user: Option<String>,
    pub gitlab_host: Option<String>,
    pub template_repo: Option<String>,
    pub remote_override: Option<String>,
}

/// Create a project configuration from the template, optionally pushing it.
///
/// Returns the path to the new `.projinit` repository. A failed push leaves
/// that repository in place so the user can retry it.
pub fn new_project(name: &str, options: &CreateOptions, push: bool) -> Result<PathBuf> {
    check_destination(name, options)?;
    let template = options.template_repo.as_deref().filter(|value| !value.trim().is_empty())
        .context("project template is required: specify --template, PROJECT_INIT_REPO, or template_repo in the config")?;
    let remote = project_remote(name, options);
    if push && remote.is_none() {
        bail!(
            "no project remote configured: specify --remote or configure both GITLAB_HOST and GITLAB_USER (git_host and git_user in the config), or use --no-push"
        );
    }
    let (project, init, project_created) = prepare_destination(name, options)?;
    if let (true, Some(remote)) = (push, remote.as_deref()) {
        match remote_has_refs(remote) {
            Some(true) => {
                let error = anyhow!(
                    "remote already has Git refs; inspect the existing repository or use `project clone {name}` (with the same --remote if applicable) instead of creating a new one"
                );
                return Err(cleanup_failed_setup(
                    error,
                    &project,
                    &init,
                    project_created,
                ));
            }
            Some(false) => {}
            None => eprintln!(
                "warning: could not determine whether the remote already has refs; continuing with push, which may create a separate branch. Inspect the remote or use --no-push if unsure"
            ),
        }
    }
    let setup = (|| {
        git(
            None,
            [
                OsStr::new("clone"),
                OsStr::new("--"),
                OsStr::new(template),
                init.as_os_str(),
            ],
        )
        .context("failed to clone project template")?;
        fs::remove_dir_all(init.join(".git")).context("failed to remove template Git history")?;
        git(Some(&init), ["init"]).context("failed to initialize project Git repository")?;
        update_manifest(&init.join("manifest.yaml"), name)?;
        git(Some(&init), ["add", "--all"]).context("failed to stage project configuration")?;
        git(
            Some(&init),
            ["commit", "-m", "Initial project configuration"],
        )
        .context(
            "failed to commit project configuration (check your Git user.name and user.email)",
        )?;
        if let Some(remote) = remote.as_deref() {
            git(Some(&init), ["remote", "add", "--", "origin", remote])
                .context("failed to configure project remote")?;
        }
        Ok(())
    })();
    if let Err(error) = setup {
        return Err(cleanup_failed_setup(
            error,
            &project,
            &init,
            project_created,
        ));
    }

    if push {
        git(Some(&init), ["push", "--set-upstream", "origin", "HEAD"]).with_context(|| {
            format!(
                "failed to push project configuration; the local repository remains at {}. Check the remote, then retry `git push --set-upstream origin HEAD` from that directory. If the remote already has history, inspect it or use `project -p <other-projects-dir> clone {name}` (with the same --remote if applicable) to clone it separately; do not force-push",
                init.display()
            )
        })?;
    }
    Ok(init)
}

/// Clone an existing project's configuration repository.
///
/// Returns the path to the cloned `.projinit` repository.
pub fn clone_project(name: &str, options: &CreateOptions) -> Result<PathBuf> {
    check_destination(name, options)?;
    let remote = project_remote(name, options).context(
        "no project remote configured: specify --remote or configure both GITLAB_HOST and GITLAB_USER (git_host and git_user in the config)",
    )?;
    let (project, init, project_created) = prepare_destination(name, options)?;
    if let Err(error) = git(
        None,
        [
            OsStr::new("clone"),
            OsStr::new("--"),
            OsStr::new(&remote),
            init.as_os_str(),
        ],
    )
    .context("failed to clone project configuration")
    {
        return Err(cleanup_failed_setup(
            error,
            &project,
            &init,
            project_created,
        ));
    }
    Ok(init)
}

fn validate_name(name: &str) -> Result<()> {
    if name.is_empty()
        || !name
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || c == b'_' || c == b'-')
    {
        bail!("invalid project name {name:?}: use only ASCII letters, digits, '_' and '-'");
    }
    Ok(())
}

fn existing_configuration(init: &Path, name: &str) -> anyhow::Error {
    anyhow!(
        "{} already exists; this project is already initialized or has an existing configuration. Use `project init {name}` or `project open {name}`, or choose another name to clone",
        init.display(),
    )
}

fn check_destination(name: &str, options: &CreateOptions) -> Result<()> {
    validate_name(name)?;
    let project = options.projects_dir.join(name);
    match fs::symlink_metadata(&project) {
        Ok(metadata) if !metadata.file_type().is_dir() => bail!(
            "project path {} already exists but is not a directory (symlinks are not allowed)",
            project.display()
        ),
        Ok(_) => {
            let init = project.join(".projinit");
            match fs::symlink_metadata(&init) {
                Ok(_) => return Err(existing_configuration(&init, name)),
                Err(error) if error.kind() == ErrorKind::NotFound => {}
                Err(error) => {
                    return Err(error).with_context(|| format!("checking {}", init.display()));
                }
            }
        }
        Err(error) if error.kind() == ErrorKind::NotFound => {}
        Err(error) => return Err(error).with_context(|| format!("checking {}", project.display())),
    }
    Ok(())
}

fn project_remote(name: &str, options: &CreateOptions) -> Option<String> {
    if let Some(remote) = &options.remote_override {
        return (!remote.trim().is_empty()).then(|| remote.clone());
    }
    let host = options
        .gitlab_host
        .as_deref()
        .filter(|value| !value.trim().is_empty())?;
    let user = options
        .gitlab_user
        .as_deref()
        .filter(|value| !value.trim().is_empty())?;
    Some(format!("git@{host}:{user}/{name}.projinit.git"))
}

fn remote_has_refs(remote: &str) -> Option<bool> {
    let mut command = Command::new("timeout");
    crate::git_env::sanitize(&mut command);
    let status = command
        .args([
            "--signal=TERM",
            "--kill-after=2s",
            "5s",
            "git",
            "ls-remote",
            "--exit-code",
            "--refs",
            "--",
            remote,
        ])
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GIT_ASKPASS", "false")
        .env("SSH_ASKPASS_REQUIRE", "never")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .ok()?;
    match status.code() {
        Some(0) => Some(true),
        Some(2) => Some(false),
        _ => None,
    }
}

fn prepare_destination(name: &str, options: &CreateOptions) -> Result<(PathBuf, PathBuf, bool)> {
    validate_name(name)?;
    fs::create_dir_all(&options.projects_dir).with_context(|| {
        format!(
            "failed to create projects directory {}",
            options.projects_dir.display()
        )
    })?;
    let project = options.projects_dir.join(name);
    let project_created = match fs::create_dir(&project) {
        Ok(()) => true,
        Err(error) if error.kind() == ErrorKind::AlreadyExists => {
            let metadata = fs::symlink_metadata(&project)
                .with_context(|| format!("failed to inspect project path {}", project.display()))?;
            if !metadata.file_type().is_dir() {
                bail!(
                    "project path {} already exists but is not a directory (symlinks are not allowed)",
                    project.display()
                );
            }
            false
        }
        Err(error) => {
            return Err(error).with_context(|| {
                format!("failed to create project directory {}", project.display())
            });
        }
    };
    let init = project.join(".projinit");
    match fs::create_dir(&init) {
        Ok(()) => Ok((project, init, project_created)),
        Err(error) if error.kind() == ErrorKind::AlreadyExists => {
            Err(existing_configuration(&init, name))
        }
        Err(error) => Err(error).with_context(|| {
            format!(
                "failed to create configuration directory {}",
                init.display()
            )
        }),
    }
}

fn cleanup_failed_setup(
    error: anyhow::Error,
    project: &Path,
    init: &Path,
    project_created: bool,
) -> anyhow::Error {
    // Only the exclusively created configuration directory is removed; an existing
    // project directory and its other contents must survive a failed operation.
    let cleanup = match fs::symlink_metadata(init) {
        Ok(metadata) if metadata.file_type().is_dir() => fs::remove_dir_all(init),
        Ok(_) => fs::remove_file(init),
        Err(err) if err.kind() == ErrorKind::NotFound => Ok(()),
        Err(err) => Err(err),
    };
    if let Err(cleanup_error) = cleanup {
        return error.context(format!(
            "could not remove incomplete configuration {}: {cleanup_error}",
            init.display()
        ));
    }
    // Never recursively remove the project directory; it may already have existed
    // or have acquired unrelated files while Git was running.
    if project_created {
        let _ = fs::remove_dir(project);
    }
    error
}

fn git<I, S>(directory: Option<&Path>, args: I) -> Result<()>
where
    I: IntoIterator<Item = S>,
    S: AsRef<OsStr>,
{
    let mut command = Command::new("git");
    crate::git_env::sanitize(&mut command);
    if let Some(directory) = directory {
        command.arg("-C").arg(directory);
    }
    command.args(args);
    let output = command.output().context("could not execute git")?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        let stdout = String::from_utf8_lossy(&output.stdout);
        let detail = if stderr.trim().is_empty() {
            stdout.trim()
        } else {
            stderr.trim()
        };
        bail!(
            "git exited with {}: {}",
            output.status,
            crate::git_env::redact_urls(detail)
        );
    }
    Ok(())
}

fn update_manifest(path: &Path, name: &str) -> Result<()> {
    let metadata = fs::symlink_metadata(path)
        .with_context(|| format!("failed to inspect template manifest {}", path.display()))?;
    if !metadata.file_type().is_file() {
        bail!(
            "template manifest {} must be a regular file, not a symlink",
            path.display()
        );
    }
    let contents = fs::read_to_string(path)
        .with_context(|| format!("failed to read template manifest {}", path.display()))?;
    let updated = replace_project_name(&contents, name)
        .with_context(|| format!("failed to update template manifest {}", path.display()))?;
    fs::write(path, updated)
        .with_context(|| format!("failed to write template manifest {}", path.display()))
}

fn replace_project_name(contents: &str, name: &str) -> Result<String> {
    let yaml: serde_yaml_ng::Value = serde_yaml_ng::from_str(contents).context("invalid YAML")?;
    if !yaml
        .get("project_name")
        .is_some_and(serde_yaml_ng::Value::is_string)
    {
        bail!("template manifest must have a string project_name");
    }
    let mut result = String::with_capacity(contents.len() + name.len());
    let mut found = false;
    for line in contents.split_inclusive('\n') {
        let Some(rest) = line.strip_prefix("project_name") else {
            result.push_str(line);
            continue;
        };
        let rest = rest.trim_start_matches([' ', '\t']);
        let Some(value) = rest.strip_prefix(':') else {
            result.push_str(line);
            continue;
        };
        if found {
            bail!("template manifest has multiple project_name entries");
        }
        found = true;
        let line_end = value.trim_end_matches(['\r', '\n']);
        let leading = line_end.len() - line_end.trim_start_matches([' ', '\t']).len();
        let scalar = &line_end[leading..];
        let comment = scalar_comment(scalar)?;
        let old_value = &scalar[..comment];
        let single_line: serde_yaml_ng::Value = serde_yaml_ng::from_str(old_value.trim())
            .context("project_name must be a simple, single-line scalar")?;
        if Some(&single_line) != yaml.get("project_name") {
            bail!("project_name must be a simple, single-line scalar");
        }
        let trailing = old_value.len() - old_value.trim_end_matches([' ', '\t']).len();
        result.push_str(&line[..line.len() - value.len()]);
        result.push_str(&line_end[..leading]);
        result.push('"');
        result.push_str(name);
        result.push('"');
        result.push_str(&old_value[old_value.len() - trailing..]);
        result.push_str(&scalar[comment..]);
        result.push_str(&value[line_end.len()..]);
    }
    if !found {
        bail!("template manifest must have a top-level project_name on its own line");
    }
    Ok(result)
}

fn scalar_comment(value: &str) -> Result<usize> {
    if value.starts_with(['|', '>', '&', '*', '!']) {
        bail!("project_name must be a simple, single-line scalar");
    }
    let mut quote = None;
    let mut escaped = false;
    let mut chars = value.char_indices().peekable();
    while let Some((index, c)) = chars.next() {
        match quote {
            Some('"') if escaped => escaped = false,
            Some('"') if c == '\\' => escaped = true,
            Some('\'') if c == '\'' && chars.peek().is_some_and(|(_, next)| *next == '\'') => {
                chars.next();
            }
            Some(q) if c == q => quote = None,
            Some(_) => {}
            None if index == 0 && (c == '\'' || c == '"') => quote = Some(c),
            None if c == '#'
                && (index == 0 || value.as_bytes()[index - 1].is_ascii_whitespace()) =>
            {
                return Ok(index);
            }
            None => {}
        }
    }
    if quote.is_some() {
        bail!("project_name must be a simple, single-line scalar");
    }
    Ok(value.len())
}

#[cfg(test)]
mod tests {
    use super::{replace_project_name, validate_name};

    #[test]
    fn preserves_comments_and_line_endings() {
        let input =
            "# heading\r\nproject_name: \"old # name\"  # keep\r\ndescription: foo # other\r\n";
        assert_eq!(
            replace_project_name(input, "new-name").unwrap(),
            "# heading\r\nproject_name: \"new-name\"  # keep\r\ndescription: foo # other\r\n"
        );
    }

    #[test]
    fn rejects_unsafe_names_and_multiline_scalars() {
        for name in ["", ".", "../escape", "a/b", "å"] {
            assert!(validate_name(name).is_err());
        }
        assert!(replace_project_name("project_name: |\n  old\n", "new").is_err());
    }
}
