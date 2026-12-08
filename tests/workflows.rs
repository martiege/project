//! End-to-end tests for the `project` CLI.
//!
//! Fixture manifests assume `manifest.yaml` has a `project_name` string and a
//! `repositories` list of `{path, repo}` entries. All lists are optional.
//! All URLs in these tests are local paths; subprocesses cannot use network Git
//! protocols or read the caller's Git configuration.

use std::collections::BTreeMap;
use std::ffi::OsStr;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use serde_json::{Value, json};
use tempfile::TempDir;

struct Fixture {
    temp: TempDir,
    projects: PathBuf,
    home: PathBuf,
}

impl Fixture {
    fn new() -> Self {
        let temp = tempfile::tempdir().expect("create temporary fixture");
        let projects = temp.path().join("projects");
        let home = temp.path().join("home");
        fs::create_dir(&projects).expect("create projects directory");
        fs::create_dir(&home).expect("create isolated home");
        Self {
            temp,
            projects,
            home,
        }
    }

    fn command(&self, program: impl AsRef<OsStr>, cwd: &Path) -> Command {
        let mut command = Command::new(program);
        command
            .env_clear()
            .env("PATH", std::env::var_os("PATH").expect("PATH is required"))
            .env("HOME", &self.home)
            .env("XDG_CONFIG_HOME", self.home.join("config"))
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_CONFIG_GLOBAL", self.home.join("no-gitconfig"))
            .env("GIT_TERMINAL_PROMPT", "0")
            .env("GIT_ALLOW_PROTOCOL", "file")
            .env("GIT_SSH_COMMAND", "false")
            .env("GIT_AUTHOR_NAME", "Test User")
            .env("GIT_AUTHOR_EMAIL", "test@example.invalid")
            .env("GIT_COMMITTER_NAME", "Test User")
            .env("GIT_COMMITTER_EMAIL", "test@example.invalid")
            .env("LC_ALL", "C")
            .current_dir(cwd);
        command
    }

    fn git(&self, cwd: &Path, args: &[&str]) -> String {
        let output = self
            .command("git", cwd)
            .args(args)
            .output()
            .expect("run git");
        assert_success(&output, &format!("git {args:?} in {}", cwd.display()));
        String::from_utf8(output.stdout)
            .expect("UTF-8 Git output")
            .trim()
            .to_owned()
    }

    fn repository(&self, path: &Path) {
        fs::create_dir_all(path).expect("create repository directory");
        self.git(path, &["init", "-b", "main"]);
        self.git(path, &["config", "user.name", "Test User"]);
        self.git(path, &["config", "user.email", "test@example.invalid"]);
        self.git(path, &["config", "commit.gpgsign", "false"]);
        fs::write(path.join("tracked.txt"), "initial\n").expect("write tracked file");
        self.git(path, &["add", "tracked.txt"]);
        self.git(path, &["commit", "-m", "initial"]);
    }

    fn bare_remote(&self, name: &str) -> PathBuf {
        let path = self.temp.path().join(name);
        fs::create_dir(&path).expect("create bare remote directory");
        self.git(&path, &["init", "--bare", "-b", "main"]);
        path
    }

    fn configure_identity(&self, repo: &Path) {
        self.git(repo, &["config", "user.name", "Test User"]);
        self.git(repo, &["config", "user.email", "test@example.invalid"]);
        self.git(repo, &["config", "commit.gpgsign", "false"]);
    }

    fn project(&self, name: &str, manifest: &str) -> PathBuf {
        let project = self.projects.join(name);
        let config = project.join(".projinit");
        self.repository(&config);
        fs::write(config.join("manifest.yaml"), manifest).expect("write manifest");
        self.git(&config, &["add", "manifest.yaml"]);
        self.git(&config, &["commit", "-m", "add manifest"]);
        project
    }

    fn cli(&self, cwd: &Path, args: &[&str], projects_dir_first: bool) -> Output {
        let mut command = self.command(env!("CARGO_BIN_EXE_project"), cwd);
        if projects_dir_first {
            command.arg("--projects-dir").arg(&self.projects);
        }
        command.args(args);
        if !projects_dir_first {
            command.arg("--projects-dir").arg(&self.projects);
        }
        command.output().expect("run project CLI")
    }

    fn json(&self, args: &[&str], projects_dir_first: bool) -> Value {
        let output = self.cli(self.temp.path(), args, projects_dir_first);
        assert_success(&output, &format!("project {args:?}"));
        serde_json::from_slice(&output.stdout).unwrap_or_else(|error| {
            panic!(
                "invalid JSON: {error}; stdout: {}",
                String::from_utf8_lossy(&output.stdout)
            )
        })
    }
}

fn assert_success(output: &Output, command: &str) {
    assert!(
        output.status.success(),
        "{command} failed ({})\nstdout: {}\nstderr: {}",
        output.status,
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
}

fn assert_error(output: &Output, context: &str) {
    assert!(!output.status.success(), "expected failure: {output:?}");
    let message = format!(
        "{} {}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(
        message.to_lowercase().contains(&context.to_lowercase()),
        "missing {context:?} in error: {message}"
    );
}

fn manifest(name: &str, repositories: &[(&str, &Path)]) -> String {
    let repositories: Vec<_> = repositories
        .iter()
        .map(|(path, url)| json!({"path": path, "repo": url.to_str().expect("UTF-8 fixture path")}))
        .collect();
    serde_yaml_ng::to_string(&json!({"project_name": name, "repositories": repositories}))
        .expect("serialize manifest")
}

fn item<'a>(items: &'a Value, field: &str, value: &str) -> &'a Value {
    items
        .as_array()
        .expect("expected JSON array")
        .iter()
        .find(|item| item[field] == value)
        .unwrap_or_else(|| panic!("no {field}={value:?} in {items}"))
}

fn path_string(path: &Path) -> &str {
    path.to_str().expect("UTF-8 fixture path")
}

// Capture file contents and empty directories, not timestamps, so a dry run
// cannot silently create or alter any project files.
fn snapshot(root: &Path) -> BTreeMap<PathBuf, Option<Vec<u8>>> {
    fn visit(root: &Path, dir: &Path, entries: &mut BTreeMap<PathBuf, Option<Vec<u8>>>) {
        for entry in fs::read_dir(dir).expect("read snapshot directory") {
            let path = entry.expect("read directory entry").path();
            let relative = path
                .strip_prefix(root)
                .expect("fixture-relative path")
                .to_owned();
            let kind = fs::symlink_metadata(&path)
                .expect("snapshot metadata")
                .file_type();
            if kind.is_dir() {
                entries.insert(relative, None);
                visit(root, &path, entries);
            } else if kind.is_symlink() {
                entries.insert(
                    relative,
                    Some(
                        fs::read_link(path)
                            .expect("read link")
                            .as_os_str()
                            .as_encoded_bytes()
                            .to_vec(),
                    ),
                );
            } else {
                entries.insert(relative, Some(fs::read(path).expect("read snapshot file")));
            }
        }
    }
    let mut entries = BTreeMap::new();
    visit(root, root, &mut entries);
    entries
}

#[test]
fn list_distinguishes_git_roots_from_invalid_projects() {
    let f = Fixture::new();
    let valid = f.project("valid", &manifest("valid", &[]));
    let broken = f.project("broken", "not: [valid yaml");
    fs::create_dir(f.projects.join("empty")).unwrap();
    let nested = f.projects.join("nested");
    f.repository(&nested);
    fs::create_dir(nested.join(".projinit")).unwrap();
    fs::write(f.projects.join("not-a-project"), "file").unwrap();

    let list = f.json(&["list", "--format", "json"], true);
    assert_eq!(list.as_array().unwrap().len(), 4, "{list}");
    for (name, path, valid) in [
        ("valid", valid.as_path(), true),
        ("broken", broken.as_path(), true),
        ("empty", f.projects.join("empty").as_path(), false),
        ("nested", nested.as_path(), false),
    ] {
        let project = item(&list, "name", name);
        assert_eq!(project["path"], path_string(path));
        assert_eq!(project["valid"], valid);
    }
}

#[test]
fn init_clones_missing_repositories_preserves_existing_and_is_idempotent() {
    let f = Fixture::new();
    let source = f.temp.path().join("source");
    f.repository(&source);
    let project = f.project(
        "alpha",
        &manifest("alpha", &[("cloned", &source), ("existing", &source)]),
    );
    let existing = project.join("existing");
    f.repository(&existing);
    fs::write(existing.join("local-data"), "keep me").unwrap();
    let original_head = f.git(&existing, &["rev-parse", "HEAD"]);

    let before = snapshot(&project);
    let dry_run = f.cli(&project, &["init", "--dry-run"], false);
    assert_success(&dry_run, "project init --dry-run");
    assert_eq!(snapshot(&project), before, "dry run changed the project");

    let output = f.cli(f.temp.path(), &["init", "alpha"], true);
    assert_success(&output, "project init alpha");
    assert_eq!(
        fs::read_to_string(project.join("cloned/tracked.txt")).unwrap(),
        "initial\n"
    );
    assert_eq!(f.git(&existing, &["rev-parse", "HEAD"]), original_head);
    assert_eq!(
        fs::read_to_string(existing.join("local-data")).unwrap(),
        "keep me"
    );
    let cloned_head = f.git(&project.join("cloned"), &["rev-parse", "HEAD"]);
    fs::write(project.join("cloned/keep"), "local change").unwrap();

    let rerun = f.cli(f.temp.path(), &["init", "alpha"], false);
    assert_success(&rerun, "repeat project init alpha");
    assert_eq!(
        f.git(&project.join("cloned"), &["rev-parse", "HEAD"]),
        cloned_head
    );
    assert_eq!(
        fs::read_to_string(project.join("cloned/keep")).unwrap(),
        "local change"
    );
    assert_eq!(
        fs::read_to_string(existing.join("local-data")).unwrap(),
        "keep me"
    );
    let validate = f.cli(f.temp.path(), &["validate", "alpha"], true);
    assert_success(&validate, "validate minimal manifest");
}

#[test]
fn init_and_validate_allow_all_optional_lists_to_be_omitted() {
    let f = Fixture::new();
    let project = f.project("minimal", "project_name: minimal\n");
    let before = snapshot(&project);
    let validation = f.cli(f.temp.path(), &["validate", "minimal"], true);
    assert_success(&validation, "validate minimal manifest");
    let init = f.cli(f.temp.path(), &["init", "minimal"], false);
    assert_success(&init, "init minimal manifest");
    assert_eq!(snapshot(&project), before);
}

#[test]
fn manifest_can_also_list_a_repository_as_a_directory() {
    let f = Fixture::new();
    let source = f.temp.path().join("source");
    f.repository(&source);
    let definition = format!(
        "{}directories:\n  - code\n",
        manifest("alpha", &[("code", &source)])
    );
    let project = f.project("alpha", &definition);
    let init = f.cli(f.temp.path(), &["init", "alpha"], true);
    assert_success(&init, "init with repository also listed as directory");
    assert_eq!(
        fs::read_to_string(project.join("code/tracked.txt")).unwrap(),
        "initial\n"
    );
}

#[test]
fn validate_accepts_numeric_version_and_empty_yaml_sections() {
    let f = Fixture::new();
    f.project(
        "minimal",
        "version: 1.0\nproject_name: minimal\nrepositories:\nsymlinks:\ndirectories:\n",
    );
    let validation = f.cli(f.temp.path(), &["validate", "minimal"], true);
    assert_success(&validation, "validate legacy YAML with empty sections");
    let init = f.cli(f.temp.path(), &["init", "minimal", "--dry-run"], true);
    assert_success(&init, "init legacy YAML with empty sections");
}

#[test]
fn dry_run_does_not_create_declared_directories_or_symlinks() {
    let f = Fixture::new();
    let project = f.project(
        "alpha",
        "project_name: alpha\ndirectories:\n  - generated/deep\nsymlinks:\n  - path: links/example\n    target: ../generated\n",
    );
    let before = snapshot(&project);
    let dry_run = f.cli(f.temp.path(), &["init", "alpha", "--dry-run"], true);
    assert_success(&dry_run, "dry-run directories and symlinks");
    assert_eq!(snapshot(&project), before);
    let init = f.cli(f.temp.path(), &["init", "alpha"], false);
    assert_success(&init, "init directories and symlinks");
    assert!(project.join("generated/deep").is_dir());
    assert_eq!(
        fs::read_link(project.join("links/example")).unwrap(),
        Path::new("../generated")
    );
    let rerun = f.cli(f.temp.path(), &["init", "alpha"], true);
    assert_success(&rerun, "repeat init with directories and symlinks");
}

#[test]
fn status_reports_declared_repos_all_branches_and_broken_manifests() {
    let f = Fixture::new();
    let remote = f.bare_remote("remote.git");
    let project = f.project(
        "alpha",
        &manifest("alpha", &[("code", &remote), ("missing", &remote)]),
    );
    let code = project.join("code");
    f.repository(&code);
    f.git(&code, &["remote", "add", "origin", path_string(&remote)]);
    f.git(&code, &["push", "-u", "origin", "main"]);
    f.git(&code, &["switch", "-c", "feature"]);
    f.git(
        &code,
        &["branch", "--set-upstream-to=origin/main", "feature"],
    );
    fs::write(code.join("tracked.txt"), "feature commit\n").unwrap();
    f.git(&code, &["commit", "-am", "feature"]);
    f.git(&code, &["switch", "main"]);
    f.git(&code, &["branch", "without-upstream"]);
    fs::write(code.join("tracked.txt"), "working tree change\n").unwrap();
    fs::write(code.join("untracked.txt"), "untracked\n").unwrap();
    f.repository(&project.join("unrelated/nested"));
    f.project("broken", "not: [valid yaml");

    let statuses = f.json(&["status", "--all", "--format", "json"], false);
    let alpha = item(&statuses, "name", "alpha");
    assert_eq!(alpha["path"], path_string(&project));
    assert_eq!(alpha["valid"], true);
    assert_eq!(alpha["errors"], json!([]));
    let repos = &alpha["repositories"];
    assert_eq!(repos.as_array().unwrap().len(), 3, "{repos}");
    let config = item(repos, "label", ".projinit");
    assert_eq!(config["path"], path_string(&project.join(".projinit")));
    assert_eq!(config["state"], "ready");
    assert_eq!(config["refresh"], "not_requested");
    let missing = item(repos, "label", "missing");
    assert_eq!(missing["state"], "missing");
    assert!(!missing["errors"].as_array().unwrap().is_empty());
    let code_status = item(repos, "label", "code");
    assert_eq!(code_status["path"], path_string(&code));
    assert_eq!(code_status["state"], "ready");
    assert_eq!(code_status["dirty"], true);
    assert_eq!(code_status["untracked"], true);
    assert_eq!(code_status["errors"], json!([]));
    let branches = &code_status["branches"];
    let main = item(branches, "name", "main");
    assert_eq!(main["current"], true);
    assert_eq!(main["upstream"], "origin/main");
    let feature = item(branches, "name", "feature");
    assert_eq!(feature["current"], false);
    assert_eq!(feature["upstream"], "origin/main");
    assert_eq!(feature["ahead"], 1);
    assert_eq!(feature["behind"], 0);
    let no_upstream = item(branches, "name", "without-upstream");
    assert_eq!(no_upstream["current"], false);
    assert!(no_upstream["upstream"].is_null());
    assert!(no_upstream["ahead"].is_null());
    assert!(no_upstream["behind"].is_null());

    let broken = item(&statuses, "name", "broken");
    assert_eq!(broken["valid"], true);
    assert!(!broken["errors"].as_array().unwrap().is_empty());
    assert_eq!(
        item(&broken["repositories"], "label", ".projinit")["state"],
        "ready"
    );
}

#[test]
fn refresh_fetches_remote_commits_without_changing_checkout() {
    let f = Fixture::new();
    let remote = f.bare_remote("remote.git");
    let project = f.project("alpha", &manifest("alpha", &[("code", &remote)]));
    let code = project.join("code");
    f.repository(&code);
    f.git(&code, &["remote", "add", "origin", path_string(&remote)]);
    f.git(&code, &["push", "-u", "origin", "main"]);
    let other = f.temp.path().join("other-clone");
    f.git(
        f.temp.path(),
        &["clone", path_string(&remote), path_string(&other)],
    );
    f.configure_identity(&other);
    fs::write(other.join("tracked.txt"), "remote update\n").unwrap();
    f.git(&other, &["commit", "-am", "remote update"]);
    f.git(&other, &["push", "origin", "main"]);
    fs::write(code.join("untracked.txt"), "keep\n").unwrap();
    let head = f.git(&code, &["rev-parse", "HEAD"]);
    let worktree = fs::read(code.join("tracked.txt")).unwrap();
    let git_status = f.git(&code, &["status", "--porcelain=v1"]);

    let stale = f.json(&["status", "--all", "--format", "json"], true);
    let stale_repo = item(
        &item(&stale, "name", "alpha")["repositories"],
        "label",
        "code",
    );
    assert_eq!(item(&stale_repo["branches"], "name", "main")["behind"], 0);
    let updated = f.json(&["status", "--all", "--refresh", "--format", "json"], true);
    let repo = item(
        &item(&updated, "name", "alpha")["repositories"],
        "label",
        "code",
    );
    assert_eq!(repo["refresh"], "succeeded", "{repo}");
    assert_eq!(repo["errors"], json!([]));
    let main = item(&repo["branches"], "name", "main");
    assert_eq!(main["ahead"], 0);
    assert_eq!(main["behind"], 1);
    assert_eq!(f.git(&code, &["rev-parse", "HEAD"]), head);
    assert_eq!(f.git(&code, &["branch", "--show-current"]), "main");
    assert_eq!(f.git(&code, &["status", "--porcelain=v1"]), git_status);
    assert_eq!(fs::read(code.join("tracked.txt")).unwrap(), worktree);
    assert_eq!(
        fs::read_to_string(code.join("untracked.txt")).unwrap(),
        "keep\n"
    );
}

#[test]
fn submodule_worktrees_are_checked_only_when_registered() {
    let f = Fixture::new();
    let source = f.temp.path().join("submodule-source");
    f.repository(&source);
    let project = f.project("alpha", &manifest("alpha", &[("parent", &source)]));
    let parent = project.join("parent");
    f.repository(&parent);
    f.git(
        &parent,
        &["submodule", "add", path_string(&source), "nested"],
    );
    f.git(&parent, &["commit", "-am", "add submodule"]);
    fs::write(parent.join("nested/tracked.txt"), "nested changes\n").unwrap();

    let statuses = f.json(&["status", "--all", "--format", "json"], true);
    let repos = &item(&statuses, "name", "alpha")["repositories"];
    assert_eq!(repos.as_array().unwrap().len(), 2);
    assert_eq!(item(repos, "label", "parent")["dirty"], false);

    fs::write(
        project.join(".projinit/manifest.yaml"),
        manifest("alpha", &[("parent", &source), ("parent/nested", &source)]),
    )
    .unwrap();
    let statuses = f.json(&["status", "--all", "--format", "json"], true);
    let repos = &item(&statuses, "name", "alpha")["repositories"];
    assert_eq!(item(repos, "label", "parent")["dirty"], false);
    assert_eq!(item(repos, "label", "parent/nested")["dirty"], true);
}

#[test]
fn refresh_does_not_follow_a_registered_repository_outside_the_project() {
    use std::os::unix::fs::symlink;

    let f = Fixture::new();
    let remote = f.bare_remote("remote.git");
    let external = f.temp.path().join("external");
    f.repository(&external);
    f.git(
        &external,
        &["remote", "add", "origin", path_string(&remote)],
    );
    f.git(&external, &["push", "-u", "origin", "main"]);
    let tracked_before = f.git(&external, &["rev-parse", "refs/remotes/origin/main"]);
    let other = f.temp.path().join("other");
    f.git(
        f.temp.path(),
        &["clone", path_string(&remote), path_string(&other)],
    );
    f.configure_identity(&other);
    fs::write(other.join("tracked.txt"), "remote update\n").unwrap();
    f.git(&other, &["commit", "-am", "remote update"]);
    f.git(&other, &["push", "origin", "main"]);

    let project = f.project("alpha", &manifest("alpha", &[("code", &remote)]));
    symlink(&external, project.join("code")).unwrap();
    let unconfigured = f.projects.join("external-config");
    fs::create_dir(&unconfigured).unwrap();
    symlink(project.join(".projinit"), unconfigured.join(".projinit")).unwrap();

    let statuses = f.json(&["status", "--all", "--refresh", "--format", "json"], true);
    let repo = item(
        &item(&statuses, "name", "alpha")["repositories"],
        "label",
        "code",
    );
    assert_eq!(repo["state"], "invalid");
    assert!(
        repo["errors"]
            .to_string()
            .contains("outside the project root")
    );
    assert_eq!(
        f.git(&external, &["rev-parse", "refs/remotes/origin/main"]),
        tracked_before
    );
    let config = item(&statuses, "name", "external-config");
    assert_eq!(config["valid"], false);
    assert_eq!(
        item(&config["repositories"], "label", ".projinit")["state"],
        "invalid"
    );
}

#[test]
fn refresh_does_not_prune_overlapping_remotes_tracking_refs() {
    let f = Fixture::new();
    let remote = f.bare_remote("remote.git");
    let project = f.project("alpha", &manifest("alpha", &[("code", &remote)]));
    let code = project.join("code");
    f.repository(&code);
    f.git(&code, &["remote", "add", "origin", path_string(&remote)]);
    f.git(&code, &["push", "-u", "origin", "main"]);
    let absent = f.temp.path().join("absent.git");
    // Git's `remote add` rejects this overlap, but it can occur in an
    // existing configuration edited by other tools or older Git versions.
    f.git(
        &code,
        &["config", "remote.origin/team.url", path_string(&absent)],
    );
    f.git(
        &code,
        &["update-ref", "refs/remotes/origin/team/main", "HEAD"],
    );
    let reference = f.git(&code, &["rev-parse", "refs/remotes/origin/team/main"]);

    let statuses = f.json(&["status", "--all", "--refresh", "--format", "json"], true);
    let repo = item(
        &item(&statuses, "name", "alpha")["repositories"],
        "label",
        "code",
    );
    assert_eq!(repo["refresh"], "failed");
    assert!(
        repo["errors"]
            .to_string()
            .contains("overlapping remote names")
    );
    assert_eq!(
        f.git(&code, &["rev-parse", "refs/remotes/origin/team/main"]),
        reference
    );
}

#[test]
fn new_in_existing_directory_preserves_data_and_no_push_needs_no_network() {
    let f = Fixture::new();
    let template = f.temp.path().join("template");
    f.repository(&template);
    fs::write(template.join("manifest.yaml"), manifest("template", &[])).unwrap();
    fs::write(template.join("template-marker"), "from template").unwrap();
    f.git(&template, &["add", "manifest.yaml", "template-marker"]);
    f.git(&template, &["commit", "-m", "template"]);
    let project = f.projects.join("alpha");
    fs::create_dir(&project).unwrap();
    fs::write(project.join("existing-data"), "keep").unwrap();

    let output = f.cli(
        f.temp.path(),
        &[
            "new",
            "alpha",
            "--no-push",
            "--template",
            path_string(&template),
        ],
        true,
    );
    assert_success(&output, "project new --no-push with local template");
    assert_eq!(
        fs::read_to_string(project.join("existing-data")).unwrap(),
        "keep"
    );
    assert_eq!(
        fs::read_to_string(project.join(".projinit/template-marker")).unwrap(),
        "from template"
    );
    let created_manifest: serde_yaml_ng::Value =
        serde_yaml_ng::from_slice(&fs::read(project.join(".projinit/manifest.yaml")).unwrap())
            .expect("parse created manifest");
    assert_eq!(created_manifest["project_name"].as_str(), Some("alpha"));
    assert_eq!(
        f.git(
            &project.join(".projinit"),
            &["rev-parse", "--show-toplevel"]
        ),
        path_string(&project.join(".projinit"))
    );

    let before = snapshot(&project);
    let duplicate = f.cli(
        f.temp.path(),
        &[
            "new",
            "alpha",
            "--no-push",
            "--template",
            path_string(&template),
        ],
        false,
    );
    assert_error(&duplicate, ".projinit");
    assert_eq!(
        snapshot(&project),
        before,
        "duplicate new changed existing data"
    );
}

#[test]
fn clone_into_existing_directory_preserves_data() {
    let f = Fixture::new();
    let config = f.temp.path().join("config-source");
    f.repository(&config);
    fs::write(config.join("manifest.yaml"), manifest("alpha", &[])).unwrap();
    f.git(&config, &["add", "manifest.yaml"]);
    f.git(&config, &["commit", "-m", "manifest"]);
    let remote = f.bare_remote("config.git");
    f.git(&config, &["remote", "add", "origin", path_string(&remote)]);
    f.git(&config, &["push", "-u", "origin", "main"]);
    let project = f.projects.join("alpha");
    fs::create_dir(&project).unwrap();
    fs::write(project.join("existing-data"), "keep").unwrap();

    let output = f.cli(
        f.temp.path(),
        &["clone", "alpha", "--remote", path_string(&remote)],
        false,
    );
    assert_success(&output, "project clone into existing directory");
    assert_eq!(
        fs::read_to_string(project.join("existing-data")).unwrap(),
        "keep"
    );
    assert_eq!(
        fs::read(project.join(".projinit/manifest.yaml")).unwrap(),
        fs::read(config.join("manifest.yaml")).unwrap()
    );
    assert_eq!(
        f.git(&project.join(".projinit"), &["rev-parse", "HEAD"]),
        f.git(&config, &["rev-parse", "HEAD"])
    );
}

#[test]
fn new_pushes_by_default_to_an_empty_remote() {
    let f = Fixture::new();
    let template = f.temp.path().join("template");
    f.repository(&template);
    fs::write(template.join("manifest.yaml"), manifest("template", &[])).unwrap();
    f.git(&template, &["add", "manifest.yaml"]);
    f.git(&template, &["commit", "-m", "template"]);
    let remote = f.bare_remote("empty.git");

    let output = f.cli(
        f.temp.path(),
        &[
            "new",
            "alpha",
            "--template",
            path_string(&template),
            "--remote",
            path_string(&remote),
        ],
        true,
    );
    assert_success(&output, "project new pushes by default");
    let config = f.projects.join("alpha/.projinit");
    let branch = f.git(&config, &["branch", "--show-current"]);
    assert_eq!(
        f.git(&remote, &["rev-parse", &format!("refs/heads/{branch}")]),
        f.git(&config, &["rev-parse", "HEAD"])
    );
}

#[test]
fn new_does_not_overwrite_existing_remote_history() {
    let f = Fixture::new();
    let template = f.temp.path().join("template");
    f.repository(&template);
    fs::write(template.join("manifest.yaml"), manifest("template", &[])).unwrap();
    f.git(&template, &["add", "manifest.yaml"]);
    f.git(&template, &["commit", "-m", "template"]);
    let remote = f.bare_remote("existing.git");
    let existing = f.temp.path().join("existing");
    f.repository(&existing);
    f.git(
        &existing,
        &["remote", "add", "origin", path_string(&remote)],
    );
    f.git(&existing, &["push", "origin", "main:main", "main:master"]);
    let remote_head = f.git(&remote, &["rev-parse", "refs/heads/main"]);

    let output = f.cli(
        f.temp.path(),
        &[
            "new",
            "alpha",
            "--template",
            path_string(&template),
            "--remote",
            path_string(&remote),
        ],
        true,
    );
    assert_error(&output, "already");
    let message = String::from_utf8_lossy(&output.stderr);
    assert!(message.contains("clone"), "{message}");
    assert!(!f.projects.join("alpha/.projinit").exists());
    assert_eq!(
        f.git(&remote, &["rev-parse", "refs/heads/main"]),
        remote_head
    );
    assert_eq!(
        f.git(&remote, &["rev-parse", "refs/heads/master"]),
        remote_head
    );
}

#[test]
fn failed_push_preserves_the_local_project_for_recovery() {
    let f = Fixture::new();
    let template = f.temp.path().join("template");
    f.repository(&template);
    fs::write(template.join("manifest.yaml"), manifest("template", &[])).unwrap();
    f.git(&template, &["add", "manifest.yaml"]);
    f.git(&template, &["commit", "-m", "template"]);
    let missing_remote = f.temp.path().join("missing.git");

    let output = f.cli(
        f.temp.path(),
        &[
            "new",
            "alpha",
            "--template",
            path_string(&template),
            "--remote",
            path_string(&missing_remote),
        ],
        true,
    );
    assert_error(&output, "push");
    assert!(f.projects.join("alpha/.projinit/manifest.yaml").is_file());
}

#[test]
fn init_and_validate_report_actionable_errors_without_overwriting_data() {
    let f = Fixture::new();
    let source = f.temp.path().join("source");
    f.repository(&source);
    let project = f.project(
        "collision",
        &manifest("collision", &[("occupied", &source)]),
    );
    fs::write(project.join("occupied"), "precious data").unwrap();
    let collision = f.cli(f.temp.path(), &["init", "collision"], true);
    assert_error(&collision, "occupied");
    assert_eq!(
        fs::read_to_string(project.join("occupied")).unwrap(),
        "precious data"
    );

    let broken = f.project("broken", "not: [valid yaml");
    let before = snapshot(&broken);
    let validation = f.cli(f.temp.path(), &["validate", "broken"], false);
    assert_error(&validation, "manifest");
    let init = f.cli(f.temp.path(), &["init", "broken"], true);
    assert_error(&init, "manifest");
    assert_eq!(snapshot(&broken), before);
}

#[test]
fn init_rejects_paths_that_escape_the_project() {
    use std::os::unix::fs::symlink;

    let f = Fixture::new();
    let outside = f.temp.path().join("outside");
    fs::create_dir(&outside).unwrap();
    fs::write(outside.join("keep"), "important").unwrap();

    let traversal = f.project(
        "traversal",
        "project_name: traversal\ndirectories:\n  - ../outside/new\n",
    );
    let result = f.cli(f.temp.path(), &["init", "traversal"], true);
    assert_error(&result, "relative");
    assert!(!outside.join("new").exists());
    assert!(traversal.is_dir());

    let through_link = f.project(
        "link",
        "project_name: link\ndirectories:\n  - external/new\n",
    );
    symlink(&outside, through_link.join("external")).unwrap();
    let result = f.cli(f.temp.path(), &["init", "link"], true);
    assert_error(&result, "symlink");
    assert!(!outside.join("new").exists());
    assert_eq!(
        fs::read_to_string(outside.join("keep")).unwrap(),
        "important"
    );
}
