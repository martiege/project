//! Configuration precedence and Git-environment isolation at the CLI boundary.

use std::ffi::OsStr;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use serde_json::Value;
use tempfile::TempDir;

struct Fixture {
    temp: TempDir,
    home: PathBuf,
    xdg: PathBuf,
}

impl Fixture {
    fn new() -> Self {
        let temp = tempfile::tempdir().unwrap();
        let home = temp.path().join("home");
        let xdg = temp.path().join("xdg");
        fs::create_dir_all(&home).unwrap();
        fs::create_dir_all(&xdg).unwrap();
        Self { temp, home, xdg }
    }

    fn command(&self, program: impl AsRef<OsStr>) -> Command {
        let mut command = Command::new(program);
        command
            .env_clear()
            .env("PATH", std::env::var_os("PATH").expect("PATH is required"))
            .env("HOME", &self.home)
            .env("XDG_CONFIG_HOME", &self.xdg)
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_CONFIG_GLOBAL", self.home.join("no-gitconfig"))
            .env("GIT_ALLOW_PROTOCOL", "file")
            .env("GIT_TERMINAL_PROMPT", "0")
            .env("GIT_SSH_COMMAND", "false")
            .env("GIT_AUTHOR_NAME", "Test User")
            .env("GIT_AUTHOR_EMAIL", "test@example.invalid")
            .env("GIT_COMMITTER_NAME", "Test User")
            .env("GIT_COMMITTER_EMAIL", "test@example.invalid")
            .env("LC_ALL", "C")
            .current_dir(self.temp.path());
        command
    }

    fn cli(&self) -> Command {
        self.command(env!("CARGO_BIN_EXE_project"))
    }

    fn git(&self, path: &Path, args: &[&str]) -> String {
        let output = self
            .command("git")
            .arg("-C")
            .arg(path)
            .args(args)
            .output()
            .unwrap();
        success(&output);
        String::from_utf8(output.stdout).unwrap().trim().to_owned()
    }

    fn repo(&self, path: &Path, manifest: &str, marker: &str) {
        fs::create_dir_all(path).unwrap();
        self.git(path, &["init", "-b", "main"]);
        fs::write(path.join("manifest.yaml"), manifest).unwrap();
        fs::write(path.join("marker"), marker).unwrap();
        self.git(path, &["add", "--all"]);
        self.git(path, &["commit", "-m", "fixture"]);
    }

    fn template(&self, name: &str) -> PathBuf {
        let path = self.temp.path().join(name);
        self.repo(&path, "project_name: template\n", name);
        path
    }

    fn config(&self, root: &Path, contents: &str) -> PathBuf {
        let path = root.join("project/config.toml");
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, contents).unwrap();
        path
    }

    fn list(&self, command: &mut Command) -> Vec<String> {
        let output = command.args(["list", "--format", "json"]).output().unwrap();
        success(&output);
        let values: Vec<Value> = serde_json::from_slice(&output.stdout).unwrap();
        values
            .into_iter()
            .map(|value| value["name"].as_str().unwrap().to_owned())
            .collect()
    }
}

fn success(output: &Output) {
    assert!(
        output.status.success(),
        "command failed: {}\nstdout: {}\nstderr: {}",
        output.status,
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
}

fn error(output: &Output, hints: &[&str]) {
    assert!(!output.status.success(), "expected failure: {output:?}");
    let message = String::from_utf8_lossy(&output.stderr).to_lowercase();
    assert!(
        hints
            .iter()
            .any(|hint| message.contains(&hint.to_lowercase())),
        "error should mention one of {hints:?}: {message}"
    );
}

fn text(path: &Path) -> &str {
    path.to_str().unwrap()
}

fn project_dir(root: &Path, name: &str) {
    fs::create_dir_all(root.join(name)).unwrap();
}

#[test]
fn list_resolves_cli_then_environment_then_xdg_config_then_home_default() {
    let f = Fixture::new();
    let fallback = f.home.join("projects");
    let configured = f.temp.path().join("configured");
    let environment = f.temp.path().join("environment");
    let explicit = f.temp.path().join("explicit");
    for (root, name) in [
        (&fallback, "fallback"),
        (&configured, "configured"),
        (&environment, "environment"),
        (&explicit, "explicit"),
    ] {
        project_dir(root, name);
    }

    assert_eq!(f.list(&mut f.cli()), ["fallback"]);
    f.config(&f.xdg, &format!("projects_dir = {:?}\n", text(&configured)));
    assert_eq!(f.list(&mut f.cli()), ["configured"]);
    let mut env_command = f.cli();
    env_command.env("PROJECTS_DIR", &environment);
    assert_eq!(f.list(&mut env_command), ["environment"]);
    let mut cli_command = f.cli();
    cli_command
        .env("PROJECTS_DIR", &environment)
        .arg("--projects-dir")
        .arg(&explicit);
    assert_eq!(f.list(&mut cli_command), ["explicit"]);
}

#[test]
fn default_config_location_and_xdg_override_are_distinct() {
    let f = Fixture::new();
    let home_projects = f.temp.path().join("home-config-projects");
    let xdg_projects = f.temp.path().join("xdg-projects");
    project_dir(&home_projects, "home-config");
    project_dir(&xdg_projects, "xdg-config");
    project_dir(&f.home.join("projects"), "fallback");
    f.config(
        &f.home.join(".config"),
        &format!("projects_dir = {:?}\n", text(&home_projects)),
    );
    assert_eq!(f.list(&mut f.cli()), ["fallback"]);
    f.config(
        &f.xdg,
        &format!("projects_dir = {:?}\n", text(&xdg_projects)),
    );
    assert_eq!(
        f.list(f.cli().env_remove("XDG_CONFIG_HOME")),
        ["home-config"]
    );
    assert_eq!(f.list(&mut f.cli()), ["xdg-config"]);
    let mut relative_xdg = f.cli();
    relative_xdg.env("XDG_CONFIG_HOME", "relative/path");
    assert_eq!(f.list(&mut relative_xdg), ["home-config"]);
}

#[test]
fn config_path_that_is_a_directory_is_an_error_not_an_absent_config() {
    let f = Fixture::new();
    project_dir(&f.home.join("projects"), "fallback");
    let path = f.xdg.join("project/config.toml");
    fs::create_dir_all(&path).unwrap();
    let output = f.cli().arg("list").output().unwrap();
    error(&output, &["config"]);
    let message = String::from_utf8_lossy(&output.stderr);
    assert!(
        message.contains(text(&path)),
        "missing config path: {message}"
    );
}

#[test]
fn invalid_config_reports_file_and_problem_instead_of_silently_falling_back() {
    for contents in ["projects_dir = [\n", "projects_dir = 42\n"] {
        let f = Fixture::new();
        project_dir(&f.home.join("projects"), "fallback");
        let path = f.config(&f.xdg, contents);
        let output = f.cli().arg("list").output().unwrap();
        error(&output, &["config"]);
        let message = String::from_utf8_lossy(&output.stderr);
        assert!(
            message.contains(text(&path)),
            "missing config path: {message}"
        );
        assert!(
            message.to_lowercase().contains("toml")
                || message.to_lowercase().contains("parse")
                || message.to_lowercase().contains("invalid")
                || message.to_lowercase().contains("expected"),
            "missing parse detail: {message}"
        );
    }
}

#[test]
fn list_and_status_need_no_git_host_user_or_template() {
    let f = Fixture::new();
    let root = f.home.join("projects");
    let init = root.join("alpha/.projinit");
    f.repo(&init, "project_name: alpha\n", "status fixture");
    assert_eq!(f.list(&mut f.cli()), ["alpha"]);
    let output = f
        .cli()
        .args(["status", "alpha", "--format", "json"])
        .output()
        .unwrap();
    success(&output);
    let status: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(status[0]["name"], "alpha");
    assert_eq!(status[0]["valid"], true);
    assert_eq!(status[0]["errors"], serde_json::json!([]));
}

#[test]
fn new_requires_template_and_default_push_requires_destination_without_personal_defaults() {
    let f = Fixture::new();
    let root = f.home.join("projects");
    project_dir(&root, "existing");
    fs::write(root.join("existing/keep"), "untouched").unwrap();
    let missing_template = f
        .cli()
        .args(["new", "existing", "--no-push"])
        .output()
        .unwrap();
    error(&missing_template, &["template", "project_init_repo"]);
    assert!(!root.join("existing/.projinit").exists());
    assert_eq!(
        fs::read_to_string(root.join("existing/keep")).unwrap(),
        "untouched"
    );

    let template = f.template("template");
    let missing_remote = f
        .cli()
        .args(["new", "without-remote", "--template", text(&template)])
        .output()
        .unwrap();
    error(
        &missing_remote,
        &[
            "--remote",
            "gitlab_host",
            "gitlab_user",
            "git_host",
            "git_user",
        ],
    );
    assert!(!root.join("without-remote/.projinit").exists());

    let clone = f.cli().args(["clone", "without-remote"]).output().unwrap();
    error(
        &clone,
        &[
            "--remote",
            "gitlab_host",
            "gitlab_user",
            "git_host",
            "git_user",
        ],
    );
    assert!(!root.join("without-remote/.projinit").exists());
}

#[test]
fn already_initialized_projects_are_reported_before_missing_settings() {
    let f = Fixture::new();
    let init = f.home.join("projects/existing/.projinit");
    f.repo(&init, "project_name: existing\n", "keep");
    let before = git_state(&f, &init);
    for args in [
        vec!["new", "existing", "--no-push"],
        vec!["clone", "existing"],
    ] {
        let output = f.cli().args(args).output().unwrap();
        error(&output, &["already"]);
        let message = String::from_utf8_lossy(&output.stderr);
        assert!(message.contains("project init existing"), "{message}");
        assert!(message.contains("project open existing"), "{message}");
        assert_eq!(git_state(&f, &init), before);
    }
}

#[test]
fn no_push_with_local_template_needs_neither_destination_nor_network() {
    let f = Fixture::new();
    let template = f.template("local-template");
    let output = f
        .cli()
        .args(["new", "alpha", "--no-push", "--template", text(&template)])
        .output()
        .unwrap();
    success(&output);
    let init = f.home.join("projects/alpha/.projinit");
    assert_eq!(
        fs::read_to_string(init.join("marker")).unwrap(),
        "local-template"
    );
    assert_eq!(f.git(&init, &["rev-parse", "--show-toplevel"]), text(&init));
    let remotes = f.git(&init, &["remote", "-v"]);
    assert!(
        remotes.is_empty(),
        "no remote should be configured: {remotes}"
    );
}

#[test]
fn template_and_user_precedence_and_configured_host_are_used() {
    let f = Fixture::new();
    let root = f.temp.path().join("configured-projects");
    let config_template = f.template("config-template");
    let env_template = f.template("env-template");
    let cli_template = f.template("cli-template");
    f.config(&f.xdg, &format!("projects_dir = {:?}\ngit_host = \"config.example.invalid\"\ngit_user = \"config-user\"\ntemplate_repo = {:?}\n", text(&root), text(&config_template)));
    for (name, env, cli, marker, host, user) in [
        (
            "config",
            false,
            false,
            "config-template",
            "config.example.invalid",
            "config-user",
        ),
        (
            "env",
            true,
            false,
            "env-template",
            "env.example.invalid",
            "env-user",
        ),
        (
            "cli",
            true,
            true,
            "cli-template",
            "env.example.invalid",
            "cli-user",
        ),
    ] {
        let mut command = f.cli();
        command.args(["new", name, "--no-push"]);
        if env {
            command
                .env("PROJECT_INIT_REPO", &env_template)
                .env("GITLAB_HOST", "env.example.invalid")
                .env("GITLAB_USER", "env-user");
        }
        if cli {
            command.args(["--template", text(&cli_template), "--user", "cli-user"]);
        }
        success(&command.output().unwrap());
        let init = root.join(name).join(".projinit");
        assert_eq!(fs::read_to_string(init.join("marker")).unwrap(), marker);
        assert_eq!(
            f.git(&init, &["remote", "get-url", "origin"]),
            format!("git@{host}:{user}/{name}.projinit.git")
        );
    }
}

#[test]
fn configured_template_and_explicit_remote_push_without_global_git_config() {
    let f = Fixture::new();
    let root = f.temp.path().join("configured");
    let template = f.template("template");
    let remote = f.temp.path().join("remote.git");
    fs::create_dir(&remote).unwrap();
    f.git(&remote, &["init", "--bare", "-b", "main"]);
    f.config(
        &f.xdg,
        &format!(
            "projects_dir = {:?}\ntemplate_repo = {:?}\n",
            text(&root),
            text(&template)
        ),
    );
    let output = f
        .cli()
        .args(["new", "alpha", "--remote", text(&remote)])
        .output()
        .unwrap();
    success(&output);
    let init = root.join("alpha/.projinit");
    let branch = f.git(&init, &["branch", "--show-current"]);
    assert_eq!(
        f.git(&remote, &["rev-parse", &format!("refs/heads/{branch}")]),
        f.git(&init, &["rev-parse", "HEAD"])
    );
}

#[test]
fn initialization_does_not_print_credentials_in_repository_urls() {
    let f = Fixture::new();
    let init = f.home.join("projects/alpha/.projinit");
    let url = "https://someone:password@example.invalid/repo.git?token=secret";
    let manifest = format!("project_name: alpha\nrepositories:\n  - path: code\n    repo: {url}\n");
    f.repo(&init, &manifest, "config");

    let output = f
        .cli()
        .args(["init", "alpha", "--dry-run"])
        .output()
        .unwrap();
    success(&output);
    let text = String::from_utf8_lossy(&output.stdout);
    assert!(text.contains("[redacted]"), "{text}");
    assert!(!text.contains("password"), "{text}");
    assert!(!text.contains("secret"), "{text}");
}

#[derive(Debug, PartialEq, Eq)]
struct GitState {
    head: String,
    head_file: Vec<u8>,
    config: Vec<u8>,
    index: Vec<u8>,
    worktree: Vec<u8>,
}

fn git_state(f: &Fixture, repo: &Path) -> GitState {
    GitState {
        head: f.git(repo, &["rev-parse", "HEAD"]),
        head_file: fs::read(repo.join(".git/HEAD")).unwrap(),
        config: fs::read(repo.join(".git/config")).unwrap(),
        index: fs::read(repo.join(".git/index")).unwrap(),
        worktree: fs::read(repo.join("marker")).unwrap(),
    }
}

fn poison(command: &mut Command, external: &Path, kind: &str) {
    match kind {
        "git-dir" => {
            command.env("GIT_DIR", external.join(".git"));
        }
        "work-tree" => {
            command
                .env("GIT_DIR", external.join(".git"))
                .env("GIT_WORK_TREE", external);
        }
        "index" => {
            command.env("GIT_INDEX_FILE", external.join(".git/index"));
        }
        "common-dir" => {
            command.env("GIT_COMMON_DIR", external.join(".git"));
        }
        "objects" => {
            command
                .env("GIT_OBJECT_DIRECTORY", external.join(".git/objects"))
                .env(
                    "GIT_ALTERNATE_OBJECT_DIRECTORIES",
                    external.join(".git/objects"),
                );
        }
        "shallow" => {
            command.env("GIT_SHALLOW_FILE", external.join(".git/HEAD"));
        }
        _ => unreachable!(),
    }
}

fn assert_git_environment_isolated(kind: &str) {
    let f = Fixture::new();
    let template = f.template("template");
    let external = f.template("unrelated");
    let source = f.template("source");
    let root = f.home.join("projects");
    let before = git_state(&f, &external);

    let mut new = f.cli();
    poison(&mut new, &external, kind);
    let output = new
        .args(["new", "created", "--no-push", "--template", text(&template)])
        .output()
        .unwrap();
    assert_eq!(
        git_state(&f, &external),
        before,
        "new changed unrelated repository with {kind}"
    );
    success(&output);
    let created = root.join("created/.projinit");
    assert_eq!(
        f.git(&created, &["rev-parse", "--show-toplevel"]),
        text(&created)
    );
    assert_eq!(
        fs::read_to_string(created.join("marker")).unwrap(),
        "template"
    );

    let mut clone = f.cli();
    poison(&mut clone, &external, kind);
    let output = clone
        .args(["clone", "cloned", "--remote", text(&source)])
        .output()
        .unwrap();
    assert_eq!(
        git_state(&f, &external),
        before,
        "clone changed unrelated repository with {kind}"
    );
    success(&output);
    let cloned = root.join("cloned/.projinit");
    assert_eq!(
        f.git(&cloned, &["rev-parse", "--show-toplevel"]),
        text(&cloned)
    );
    assert_eq!(
        f.git(&cloned, &["rev-parse", "HEAD"]),
        f.git(&source, &["rev-parse", "HEAD"])
    );

    let project_init = root.join("initialized/.projinit");
    let manifest = format!(
        "project_name: initialized\nrepositories:\n  - path: code\n    repo: {:?}\n",
        text(&source)
    );
    f.repo(&project_init, &manifest, "project config");
    let mut init = f.cli();
    poison(&mut init, &external, kind);
    let output = init.args(["init", "initialized"]).output().unwrap();
    assert_eq!(
        git_state(&f, &external),
        before,
        "init changed unrelated repository with {kind}"
    );
    success(&output);
    let checkout = root.join("initialized/code");
    assert_eq!(
        f.git(&checkout, &["rev-parse", "--show-toplevel"]),
        text(&checkout)
    );
    assert_eq!(
        f.git(&checkout, &["rev-parse", "HEAD"]),
        f.git(&source, &["rev-parse", "HEAD"])
    );
}

#[test]
fn inherited_git_dir_cannot_redirect_new_clone_or_init() {
    assert_git_environment_isolated("git-dir");
}

#[test]
fn inherited_git_work_tree_cannot_redirect_new_clone_or_init() {
    assert_git_environment_isolated("work-tree");
}

#[test]
fn inherited_git_index_file_cannot_redirect_new_clone_or_init() {
    assert_git_environment_isolated("index");
}

#[test]
fn inherited_git_common_dir_cannot_redirect_new_clone_or_init() {
    assert_git_environment_isolated("common-dir");
}

#[test]
fn inherited_git_object_directories_cannot_redirect_new_clone_or_init() {
    assert_git_environment_isolated("objects");
}

#[test]
fn inherited_git_shallow_file_cannot_redirect_new_clone_or_init() {
    assert_git_environment_isolated("shallow");
}
