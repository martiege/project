use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::process::Command;

fn shell() -> std::path::PathBuf {
    std::env::split_paths(&std::env::var_os("PATH").expect("PATH is required"))
        .map(|dir| dir.join("sh"))
        .find(|path| path.is_file())
        .expect("sh is required")
}

fn git_init(path: &Path) {
    fs::create_dir_all(path).unwrap();
    let status = Command::new("git")
        .args(["init", "-q", "-b", "main"])
        .arg(path)
        .status()
        .unwrap();
    assert!(status.success());
}

#[test]
fn navigation_from_a_nested_directory_finds_the_project_and_config() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("projects");
    let project = root.join("phd");
    git_init(&project.join(".projinit"));
    fs::create_dir_all(project.join("docs/meetings/week")).unwrap();

    for (command, expected) in [
        ("root", project.clone()),
        ("config-dir", project.join(".projinit")),
    ] {
        let output = Command::new(env!("CARGO_BIN_EXE_project"))
            .arg("--projects-dir")
            .arg(&root)
            .arg(command)
            .current_dir(project.join("docs/meetings/week"))
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        assert_eq!(
            String::from_utf8(output.stdout).unwrap().trim(),
            expected.to_str().unwrap()
        );
    }
}

#[test]
fn open_runs_the_existing_tmux_script_with_the_requested_session() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("projects");
    let project = root.join("phd");
    git_init(&project.join(".projinit"));
    let script = project.join(".projinit/tmux.sh");
    fs::write(
        &script,
        format!("#!{}\nprintf 'legacy:%s\\n' \"$1\"\n", shell().display()),
    )
    .unwrap();
    fs::set_permissions(&script, fs::Permissions::from_mode(0o755)).unwrap();

    let output = Command::new(env!("CARGO_BIN_EXE_project"))
        .arg("--projects-dir")
        .arg(&root)
        .args(["open", "phd", "--session", "research"])
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(
        String::from_utf8(output.stdout).unwrap(),
        "legacy:research\n"
    );
}

#[test]
fn config_dir_reports_an_invalid_project_instead_of_navigating_to_it() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("projects");
    fs::create_dir_all(root.join("unconfigured/.projinit")).unwrap();

    let output = Command::new(env!("CARGO_BIN_EXE_project"))
        .arg("--projects-dir")
        .arg(root)
        .args(["config-dir", "unconfigured"])
        .output()
        .unwrap();
    assert!(!output.status.success());
    let error = String::from_utf8_lossy(&output.stderr);
    assert!(error.contains("not a Git repository"), "{error}");
    assert!(error.contains("project new"), "{error}");
}
