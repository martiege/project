//! Inspect the working tree and all local branches of a Git repository.

use std::ffi::{OsStr, OsString};
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

use serde::Serialize;

#[derive(Debug, Clone, Serialize)]
pub struct RepositoryStatus {
    pub label: String,
    pub path: PathBuf,
    pub state: RepositoryState,
    pub dirty: bool,
    pub tracked_changes: bool,
    pub untracked: bool,
    pub branches: Vec<BranchStatus>,
    pub refresh: RefreshStatus,
    pub errors: Vec<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum RepositoryState {
    Ready,
    Missing,
    Invalid,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum RefreshStatus {
    NotRequested,
    Succeeded,
    Failed,
    NoRemotes,
}

#[derive(Debug, Clone, Serialize)]
pub struct BranchStatus {
    pub name: String,
    pub current: bool,
    pub upstream: Option<String>,
    pub ahead: Option<u64>,
    pub behind: Option<u64>,
}

/// Inspect exactly `path`, optionally fetching its configured remotes first.
///
/// `dirty` includes tracked and untracked changes, reported separately by
/// `tracked_changes` and `untracked`. Missing or unavailable upstreams have
/// unknown ahead/behind counts; command failures are reported in `errors`.
pub fn inspect_repository(label: &str, path: &Path, refresh: bool) -> RepositoryStatus {
    let mut result = RepositoryStatus {
        label: label.to_owned(),
        path: path.to_path_buf(),
        state: RepositoryState::Invalid,
        dirty: false,
        tracked_changes: false,
        untracked: false,
        branches: Vec::new(),
        refresh: if refresh {
            RefreshStatus::Failed
        } else {
            RefreshStatus::NotRequested
        },
        errors: Vec::new(),
    };

    match std::fs::metadata(path) {
        Ok(metadata) if metadata.is_dir() => {}
        Ok(_) => {
            result
                .errors
                .push("repository path is not a directory".into());
            return result;
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            result.state = RepositoryState::Missing;
            result
                .errors
                .push(format!("repository path does not exist: {error}"));
            return result;
        }
        Err(error) => {
            result
                .errors
                .push(format!("cannot access repository path: {error}"));
            return result;
        }
    }

    let root = git(
        path,
        &["rev-parse", "--is-inside-work-tree", "--show-prefix"],
    );
    match root {
        Ok(output) if output == b"true\n\n" => result.state = RepositoryState::Ready,
        Ok(_) => {
            result
                .errors
                .push("path is not the root of a Git working tree".into());
            return result;
        }
        Err(error) => {
            result
                .errors
                .push(format!("cannot inspect repository root: {error}"));
            return result;
        }
    }

    if refresh {
        refresh_remotes(path, &mut result);
    }
    inspect_worktree(path, &mut result);
    inspect_branches(path, &mut result);
    if matches!(result.refresh, RefreshStatus::Failed) {
        // A failed refresh leaves remote-tracking refs potentially stale.
        for branch in &mut result.branches {
            branch.ahead = None;
            branch.behind = None;
        }
    }
    result
}

fn command(path: &Path, program: &str) -> Command {
    let mut command = Command::new(program);
    command.current_dir(path);
    crate::git_env::sanitize(&mut command);
    command
        .stdin(Stdio::null())
        .env("LC_ALL", "C")
        .env("GIT_OPTIONAL_LOCKS", "0")
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GIT_ASKPASS", "false")
        .env("SSH_ASKPASS", "false")
        .env("SSH_ASKPASS_REQUIRE", "force");
    command
}

fn checked_output(output: std::io::Result<Output>) -> Result<Vec<u8>, String> {
    let output = output.map_err(|error| error.to_string())?;
    if output.status.success() {
        Ok(output.stdout)
    } else {
        let stderr = String::from_utf8_lossy(&output.stderr);
        let detail = stderr.trim();
        if detail.is_empty() {
            Err(format!("command exited with {}", output.status))
        } else {
            Err(format!(
                "{}: {}",
                output.status,
                crate::git_env::redact_urls(detail)
            ))
        }
    }
}

fn git(path: &Path, args: &[&str]) -> Result<Vec<u8>, String> {
    checked_output(command(path, "git").args(args).output())
}

fn refresh_remotes(path: &Path, result: &mut RepositoryStatus) {
    let remotes = match git(path, &["remote"]) {
        Ok(remotes) => remotes,
        Err(error) => {
            result.errors.push(format!("cannot list remotes: {error}"));
            return;
        }
    };
    let names: Vec<_> = remotes
        .split(|&byte| byte == b'\n')
        .filter(|name| !name.is_empty())
        .collect();
    if names.is_empty() {
        result.refresh = RefreshStatus::NoRemotes;
        return;
    }

    for name in &names {
        if names.iter().any(|other| {
            other
                .strip_prefix(*name)
                .is_some_and(|suffix| suffix.starts_with(b"/"))
        }) {
            result.errors.push(format!(
                "cannot safely refresh overlapping remote names under {}",
                String::from_utf8_lossy(name)
            ));
            return;
        }
    }

    let mut failed = false;
    for name in names {
        let name_os = bytes_to_os(name);
        let mut refspec = OsString::from("+refs/heads/*:refs/remotes/");
        refspec.push(&name_os);
        refspec.push("/*");
        // GNU timeout also terminates subprocesses such as SSH and credential helpers.
        let output = command(path, "timeout")
            .args(["--signal=TERM", "--kill-after=5s", "30s", "git"])
            .args([
                "-c",
                "core.hooksPath=/dev/null",
                "-c",
                "gc.auto=0",
                "-c",
                "maintenance.auto=false",
                "-c",
                "fetch.writeCommitGraph=false",
            ])
            .args([
                "fetch",
                "--no-write-fetch-head",
                "--no-tags",
                "--prune",
                "--no-prune-tags",
                "--no-recurse-submodules",
                "--no-auto-maintenance",
                "--refmap=",
                "--",
            ])
            .arg(&name_os)
            .arg(refspec)
            .output();
        if let Err(error) = checked_output(output) {
            failed = true;
            result.errors.push(format!(
                "fetch {} failed: {error}",
                String::from_utf8_lossy(name)
            ));
        }
    }
    result.refresh = if failed {
        RefreshStatus::Failed
    } else {
        RefreshStatus::Succeeded
    };
}

fn inspect_worktree(path: &Path, result: &mut RepositoryStatus) {
    match git(
        path,
        &[
            "status",
            "--porcelain=v1",
            "-z",
            "--untracked-files=normal",
            "--ignore-submodules=dirty",
        ],
    ) {
        Ok(output) => {
            let mut records = output.split(|&byte| byte == 0);
            while let Some(record) = records.next() {
                if record.is_empty() {
                    continue;
                }
                if record.len() < 3 || record[2] != b' ' {
                    result.errors.push("invalid output from git status".into());
                    break;
                }
                result.dirty = true;
                if &record[..2] == b"??" {
                    result.untracked = true;
                } else {
                    result.tracked_changes = true;
                }
                // In -z mode renames and copies have a second, NUL-terminated path.
                if (record[0] == b'R'
                    || record[0] == b'C'
                    || record[1] == b'R'
                    || record[1] == b'C')
                    && records.next().is_none_or(|name| name.is_empty())
                {
                    result
                        .errors
                        .push("invalid rename output from git status".into());
                    break;
                }
            }
        }
        Err(error) => result
            .errors
            .push(format!("cannot inspect working tree: {error}")),
    }
}

fn inspect_branches(path: &Path, result: &mut RepositoryStatus) {
    let output = match git(
        path,
        &[
            "for-each-ref",
            "--format=%(refname)%00%(HEAD)%00%(upstream:short)%00%(upstream)%00%(upstream:remotename)%00",
            "refs/heads/",
        ],
    ) {
        Ok(output) => output,
        Err(error) => {
            result
                .errors
                .push(format!("cannot list local branches: {error}"));
            return;
        }
    };
    for line in output
        .split(|&byte| byte == b'\n')
        .filter(|line| !line.is_empty())
    {
        let fields: Vec<_> = line.split(|&byte| byte == 0).collect();
        if fields.len() != 6 || !fields[5].is_empty() || !fields[0].starts_with(b"refs/heads/") {
            result
                .errors
                .push("invalid output from git for-each-ref".into());
            continue;
        }
        let mut branch = BranchStatus {
            name: String::from_utf8_lossy(&fields[0][b"refs/heads/".len()..]).into_owned(),
            current: fields[1] == b"*",
            upstream: (!fields[2].is_empty())
                .then(|| String::from_utf8_lossy(fields[2]).into_owned()),
            ahead: None,
            behind: None,
        };
        if !fields[3].is_empty() {
            let mut fetched_prefix = b"refs/remotes/".to_vec();
            fetched_prefix.extend_from_slice(fields[4]);
            fetched_prefix.push(b'/');
            if matches!(result.refresh, RefreshStatus::Succeeded)
                && fields[4] != b"."
                && !fields[3].starts_with(&fetched_prefix)
            {
                result.errors.push(format!(
                    "cannot refresh nonstandard upstream for branch {} safely",
                    branch.name
                ));
                result.branches.push(branch);
                continue;
            }
            let mut range = bytes_to_os(fields[0]);
            range.push("...");
            range.push(bytes_to_os(fields[3]));
            let output = checked_output(
                command(path, "git")
                    .args(["rev-list", "--left-right", "--count"])
                    .arg(range)
                    .output(),
            );
            match output {
                Ok(counts) => {
                    let text = String::from_utf8_lossy(&counts);
                    let counts: Vec<_> = text.split_whitespace().collect();
                    if counts.len() == 2
                        && let (Ok(ahead), Ok(behind)) = (counts[0].parse(), counts[1].parse())
                    {
                        branch.ahead = Some(ahead);
                        branch.behind = Some(behind);
                    }
                    if branch.ahead.is_none() {
                        result.errors.push(format!(
                            "invalid divergence counts for branch {}",
                            branch.name
                        ));
                    }
                }
                Err(error) => result.errors.push(format!(
                    "cannot compare branch {} with its upstream: {error}",
                    branch.name
                )),
            }
        }
        result.branches.push(branch);
    }
}

#[cfg(unix)]
fn bytes_to_os(bytes: &[u8]) -> OsString {
    use std::os::unix::ffi::OsStrExt;
    OsStr::from_bytes(bytes).to_os_string()
}

#[cfg(not(unix))]
fn bytes_to_os(bytes: &[u8]) -> OsString {
    OsStr::new(&String::from_utf8_lossy(bytes).into_owned()).to_os_string()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering};

    static NEXT_DIR: AtomicU64 = AtomicU64::new(0);

    struct Fixture(PathBuf);

    impl Fixture {
        fn new() -> Self {
            let path = std::env::temp_dir().join(format!(
                "project-git-status-{}-{}",
                std::process::id(),
                NEXT_DIR.fetch_add(1, Ordering::Relaxed)
            ));
            std::fs::create_dir(&path).expect("create fixture directory");
            Self(path)
        }
    }

    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn run(path: &Path, args: &[&str]) {
        let output = Command::new("git")
            .current_dir(path)
            .args(args)
            .env("GIT_TERMINAL_PROMPT", "0")
            .output()
            .expect("run git");
        assert!(
            output.status.success(),
            "git {args:?}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
    }

    fn init(path: &Path) {
        run(path, &["init", "-b", "main"]);
        run(path, &["config", "user.name", "Test User"]);
        run(path, &["config", "user.email", "test@example.com"]);
        run(path, &["config", "commit.gpgsign", "false"]);
        run(path, &["config", "tag.gpgsign", "false"]);
        std::fs::write(path.join("tracked"), "initial\n").expect("write tracked file");
        run(path, &["add", "tracked"]);
        run(path, &["commit", "-m", "initial"]);
    }

    #[test]
    fn roots_worktrees_and_working_tree_status() {
        let fixture = Fixture::new();
        init(&fixture.0);
        std::fs::create_dir(fixture.0.join("nested")).expect("create nested directory");
        assert!(matches!(
            inspect_repository("nested", &fixture.0.join("nested"), false).state,
            RepositoryState::Invalid
        ));
        assert!(matches!(
            inspect_repository("missing", &fixture.0.join("missing"), false).state,
            RepositoryState::Missing
        ));

        let clean = inspect_repository("root", &fixture.0, true);
        assert!(matches!(clean.state, RepositoryState::Ready));
        assert!(matches!(clean.refresh, RefreshStatus::NoRemotes));
        assert!(!clean.dirty);
        assert!(!clean.tracked_changes && !clean.untracked);
        assert!(clean.errors.is_empty(), "{:?}", clean.errors);
        assert_eq!(clean.branches.len(), 1);
        assert_eq!(clean.branches[0].name, "main");
        assert!(clean.branches[0].current);
        assert!(clean.branches[0].ahead.is_none());

        std::fs::write(fixture.0.join("untracked space"), "new\n").expect("write untracked file");
        let untracked = inspect_repository("root", &fixture.0, false);
        assert!(untracked.dirty && untracked.untracked && !untracked.tracked_changes);
        std::fs::remove_file(fixture.0.join("untracked space")).expect("remove untracked file");

        std::fs::write(fixture.0.join("tracked"), "changed\n").expect("modify tracked file");
        let unstaged = inspect_repository("root", &fixture.0, false);
        assert!(unstaged.dirty && unstaged.tracked_changes && !unstaged.untracked);
        run(&fixture.0, &["add", "tracked"]);
        let staged = inspect_repository("root", &fixture.0, false);
        assert!(staged.dirty && staged.tracked_changes && !staged.untracked);
        std::fs::write(fixture.0.join("untracked space"), "new\n").expect("write untracked file");
        let changed = inspect_repository("root", &fixture.0, false);
        assert!(changed.dirty && changed.tracked_changes && changed.untracked);
        assert!(matches!(changed.refresh, RefreshStatus::NotRequested));
        assert!(changed.errors.is_empty(), "{:?}", changed.errors);

        let worktree = fixture.0.join("linked worktree");
        run(
            &fixture.0,
            &["worktree", "add", "-b", "linked", "linked worktree"],
        );
        let linked = inspect_repository("linked", &worktree, false);
        assert!(matches!(linked.state, RepositoryState::Ready));
        assert!(
            linked
                .branches
                .iter()
                .any(|branch| branch.name == "linked" && branch.current)
        );
        assert!(linked.errors.is_empty(), "{:?}", linked.errors);
    }

    #[test]
    fn all_branches_upstreams_and_fetch() {
        let fixture = Fixture::new();
        let remote = fixture.0.join("remote.git");
        std::fs::create_dir(&remote).expect("create remote");
        run(&remote, &["init", "--bare"]);
        let repo = fixture.0.join("repo");
        std::fs::create_dir(&repo).expect("create repository");
        init(&repo);
        run(&repo, &["remote", "add", "origin", "../remote.git"]);
        run(&repo, &["push", "-u", "origin", "main"]);
        run(&repo, &["branch", "other", "main"]);
        run(&repo, &["branch", "--set-upstream-to=origin/main", "other"]);
        std::fs::write(repo.join("tracked"), "second\n").expect("modify tracked file");
        run(&repo, &["commit", "-am", "second"]);

        let status = inspect_repository("repo", &repo, true);
        assert!(
            matches!(status.refresh, RefreshStatus::Succeeded),
            "{:?}",
            status.errors
        );
        assert!(status.errors.is_empty(), "{:?}", status.errors);
        let main = status
            .branches
            .iter()
            .find(|branch| branch.name == "main")
            .expect("main branch");
        assert_eq!((main.ahead, main.behind), (Some(1), Some(0)));
        let other = status
            .branches
            .iter()
            .find(|branch| branch.name == "other")
            .expect("other branch");
        assert!(!other.current);
        assert_eq!((other.ahead, other.behind), (Some(0), Some(0)));

        run(&repo, &["push", "origin", "main"]);
        std::fs::write(repo.join(".git/FETCH_HEAD"), "sentinel\n").expect("write FETCH_HEAD");
        run(
            &repo,
            &[
                "config",
                "--add",
                "remote.origin.fetch",
                "+refs/heads/*:refs/heads/*",
            ],
        );
        let updated = inspect_repository("repo", &repo, true);
        assert!(updated.errors.is_empty(), "{:?}", updated.errors);
        let other = updated
            .branches
            .iter()
            .find(|branch| branch.name == "other")
            .expect("other branch");
        assert_eq!((other.ahead, other.behind), (Some(0), Some(1)));
        assert_eq!(
            std::fs::read(repo.join(".git/FETCH_HEAD")).expect("read FETCH_HEAD"),
            b"sentinel\n"
        );

        run(&remote, &["update-ref", "-d", "refs/heads/main"]);
        run(&repo, &["tag", "local-only"]);
        run(&repo, &["config", "remote.origin.pruneTags", "true"]);
        let missing = inspect_repository("repo", &repo, true);
        assert!(matches!(missing.refresh, RefreshStatus::Succeeded));
        assert!(missing.branches.iter().any(|branch| branch.name == "other"));
        run(&repo, &["rev-parse", "--verify", "refs/tags/local-only"]);
        let main = missing
            .branches
            .iter()
            .find(|branch| branch.name == "main")
            .expect("main branch");
        assert_eq!(main.upstream.as_deref(), Some("origin/main"));
        assert_eq!((main.ahead, main.behind), (None, None));
        assert!(!missing.errors.is_empty());

        run(&repo, &["push", "origin", "main"]);
        run(&repo, &["remote", "set-url", "origin", "../absent.git"]);
        let failed = inspect_repository("repo", &repo, true);
        assert!(matches!(failed.refresh, RefreshStatus::Failed));
        assert!(!failed.errors.is_empty());
        assert!(
            failed
                .branches
                .iter()
                .all(|branch| branch.ahead.is_none() && branch.behind.is_none())
        );
    }

    #[cfg(unix)]
    #[test]
    fn non_utf8_paths_and_renames() {
        use std::os::unix::ffi::OsStrExt;

        let fixture = Fixture::new();
        let repo = fixture.0.join(OsStr::from_bytes(b"repo \xff"));
        std::fs::create_dir(&repo).expect("create repository");
        init(&repo);
        run(&repo, &["mv", "tracked", "renamed file"]);
        std::fs::write(repo.join(OsStr::from_bytes(b"untracked \xfe")), b"new")
            .expect("write non-UTF-8 path");
        let status = inspect_repository("repo", &repo, false);
        assert!(matches!(status.state, RepositoryState::Ready));
        assert!(status.dirty && status.tracked_changes && status.untracked);
        assert!(status.errors.is_empty(), "{:?}", status.errors);
    }

    #[cfg(unix)]
    #[test]
    fn ssh_transport_configuration() {
        const MODE: &str = "PROJECT_GIT_STATUS_SSH_TEST_MODE";
        if let Ok(mode) = std::env::var(MODE) {
            let fixture = Fixture::new();
            init(&fixture.0);
            std::fs::write(
                fixture.0.join("config-ssh"),
                "printf config > config-marker\nexit 1\n",
            )
            .expect("write configured SSH command");
            std::fs::write(
                fixture.0.join("env-ssh"),
                "printf env > env-marker\nexit 1\n",
            )
            .expect("write environment SSH command");
            run(
                &fixture.0,
                &["config", "core.sshCommand", "sh ./config-ssh"],
            );
            run(
                &fixture.0,
                &["remote", "add", "origin", "ssh://example.invalid/repo"],
            );
            let status = inspect_repository("root", &fixture.0, true);
            assert!(matches!(status.refresh, RefreshStatus::Failed));
            assert!(!status.errors.is_empty());
            assert!(fixture.0.join(format!("{mode}-marker")).exists());
            let other = if mode == "config" { "env" } else { "config" };
            assert!(!fixture.0.join(format!("{other}-marker")).exists());
            return;
        }

        // Isolate environment overrides from concurrently running tests.
        for mode in ["config", "env"] {
            let mut child = Command::new(std::env::current_exe().expect("test executable"));
            child
                .args(["ssh_transport_configuration", "--nocapture"])
                .env(MODE, mode)
                .env_remove("GIT_SSH")
                .env_remove("GIT_SSH_VARIANT")
                .env_remove("GIT_SSH_COMMAND");
            if mode == "env" {
                child.env("GIT_SSH_COMMAND", "sh ./env-ssh");
            }
            let output = child.output().expect("run isolated SSH test");
            assert!(
                output.status.success(),
                "{}\n{}",
                String::from_utf8_lossy(&output.stdout),
                String::from_utf8_lossy(&output.stderr)
            );
        }
    }
}
