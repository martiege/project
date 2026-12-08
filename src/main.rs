mod config;
mod create;
mod git_env;
mod git_status;
mod init;
mod manifest;
mod projects;

use std::io::{self, Write};
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::process::Command;

use anyhow::{Context, Result, bail};
use clap::{Parser, Subcommand, ValueEnum};
use serde::Serialize;

use projects::Project;

#[derive(Parser)]
#[command(version, about = "Manage multi-repository project workspaces")]
struct Cli {
    /// Directory containing project workspaces [env: PROJECTS_DIR].
    #[arg(short = 'p', long, global = true)]
    projects_dir: Option<PathBuf>,
    #[command(subcommand)]
    command: Commands,
}

#[derive(Subcommand)]
enum Commands {
    /// List project directories, including those without a valid .projinit repository.
    List {
        #[arg(long, value_enum, default_value_t = ListFormat::Text)]
        format: ListFormat,
    },
    /// Print the root of the current or named project.
    Root { name: Option<String> },
    /// Print the .projinit directory of the current or named project.
    ConfigDir { name: Option<String> },
    /// Create a project-specific .projinit repository.
    New {
        name: String,
        #[arg(short, long)]
        user: Option<String>,
        /// Do not push the new .projinit repository.
        #[arg(long)]
        no_push: bool,
        /// Override the template repository [env: PROJECT_INIT_REPO].
        #[arg(long)]
        template: Option<String>,
        /// Override the destination remote URL.
        #[arg(long)]
        remote: Option<String>,
    },
    /// Clone a project's existing .projinit repository.
    Clone {
        name: String,
        #[arg(short, long)]
        user: Option<String>,
        /// Override the .projinit remote URL.
        #[arg(long)]
        remote: Option<String>,
    },
    /// Initialize missing repositories, directories and symlinks.
    Init {
        name: Option<String>,
        #[arg(long)]
        dry_run: bool,
        #[arg(short, long)]
        verbose: bool,
        /// Run the project's original init.sh instead of the shared initializer.
        #[arg(long)]
        legacy: bool,
    },
    /// Validate a project manifest.
    Validate {
        name: Option<String>,
        #[arg(short, long)]
        verbose: bool,
    },
    /// Check registered repositories and their local branches.
    Status {
        name: Option<String>,
        #[arg(long, conflicts_with = "name")]
        all: bool,
        /// Fetch remotes before comparing branches; never merge or pull.
        #[arg(long)]
        refresh: bool,
        /// Show detailed information (the default for status).
        #[arg(short, long)]
        verbose: bool,
        #[arg(long, value_enum, default_value_t = StatusFormat::Text)]
        format: StatusFormat,
    },
    /// Open the existing project tmux script, or a shell if it is absent.
    Open {
        name: String,
        /// Optional session name passed to the legacy tmux script.
        #[arg(long)]
        session: Option<String>,
    },
}

#[derive(Clone, Copy, ValueEnum)]
enum ListFormat {
    Text,
    Json,
    Names,
    Nul,
}

#[derive(Clone, Copy, ValueEnum)]
enum StatusFormat {
    Text,
    Json,
}

#[derive(Serialize)]
struct ProjectStatus {
    name: String,
    path: PathBuf,
    valid: bool,
    repositories: Vec<git_status::RepositoryStatus>,
    errors: Vec<String>,
}

fn projects_dir(option: Option<PathBuf>, config: &config::Config) -> Result<PathBuf> {
    if let Some(path) = option
        .or_else(|| std::env::var_os("PROJECTS_DIR").map(PathBuf::from))
        .or_else(|| config.projects_dir.clone())
    {
        return Ok(path);
    }
    let home = std::env::var_os("HOME").context("HOME is not set; specify --projects-dir")?;
    Ok(PathBuf::from(home).join("projects"))
}

fn select(projects_dir: &Path, name: Option<&str>) -> Result<Project> {
    match name {
        Some(name) => projects::named(projects_dir, name),
        None => projects::current(projects_dir),
    }
}

fn create_options(
    projects_dir: &Path,
    config: &config::Config,
    user: Option<String>,
    template: Option<String>,
    remote: Option<String>,
) -> create::CreateOptions {
    create::CreateOptions {
        projects_dir: projects_dir.to_owned(),
        gitlab_user: user
            .or_else(|| std::env::var("GITLAB_USER").ok())
            .or_else(|| config.git_user.clone()),
        gitlab_host: std::env::var("GITLAB_HOST")
            .ok()
            .or_else(|| config.git_host.clone()),
        template_repo: template
            .or_else(|| std::env::var("PROJECT_INIT_REPO").ok())
            .or_else(|| config.template_repo.clone()),
        remote_override: remote,
    }
}

fn inspect_project(project: Project, refresh: bool) -> ProjectStatus {
    let mut result = ProjectStatus {
        name: project.name,
        path: project.path,
        valid: project.valid,
        repositories: Vec::new(),
        errors: Vec::new(),
    };
    let init_path = result.path.join(".projinit");
    result.repositories.push(inspect_registered_repository(
        &result.path,
        ".projinit",
        &init_path,
        refresh,
    ));
    if !result.valid {
        result.errors.push(format!(
            "{} is not a project configuration Git repository",
            init_path.display()
        ));
        return result;
    }
    let manifest_path = init_path.join("manifest.yaml");
    match manifest::load(&manifest_path).and_then(|manifest| {
        manifest::validate(&manifest)?;
        Ok(manifest)
    }) {
        Ok(manifest) => {
            for repo in manifest.repositories {
                let path = result.path.join(&repo.path);
                result.repositories.push(inspect_registered_repository(
                    &result.path,
                    &repo.path.to_string_lossy(),
                    &path,
                    refresh,
                ));
            }
        }
        Err(error) => result.errors.push(format!("{error:#}")),
    }
    result
}

fn inspect_registered_repository(
    root: &Path,
    label: &str,
    path: &Path,
    refresh: bool,
) -> git_status::RepositoryStatus {
    let error = match (std::fs::canonicalize(root), std::fs::canonicalize(path)) {
        (Ok(root), Ok(resolved)) if !resolved.starts_with(&root) => Some(format!(
            "repository {} resolves outside the project root",
            path.display()
        )),
        (Err(error), _) => Some(format!("cannot resolve project root: {error}")),
        (_, Err(error)) if error.kind() != io::ErrorKind::NotFound => {
            Some(format!("cannot resolve repository: {error}"))
        }
        _ => None,
    };
    if let Some(error) = error {
        return git_status::RepositoryStatus {
            label: label.to_owned(),
            path: path.to_owned(),
            state: git_status::RepositoryState::Invalid,
            dirty: false,
            tracked_changes: false,
            untracked: false,
            branches: Vec::new(),
            refresh: if refresh {
                git_status::RefreshStatus::Failed
            } else {
                git_status::RefreshStatus::NotRequested
            },
            errors: vec![error],
        };
    }
    git_status::inspect_repository(label, path, refresh)
}

fn print_status(statuses: &[ProjectStatus]) {
    for project in statuses {
        println!("{} ({})", project.name, project.path.display());
        for error in &project.errors {
            println!("  ERROR: {error}");
        }
        for repo in &project.repositories {
            println!("  {}: {:?}", repo.label, repo.state);
            if repo.tracked_changes {
                println!("    uncommitted changes");
            }
            if repo.untracked {
                println!("    untracked files");
            }
            for branch in &repo.branches {
                match &branch.upstream {
                    Some(upstream) => println!(
                        "    {}{} -> {}: ahead {}, behind {}",
                        if branch.current { "* " } else { "  " },
                        branch.name,
                        upstream,
                        branch
                            .ahead
                            .map_or_else(|| "unknown".to_owned(), |n| n.to_string()),
                        branch
                            .behind
                            .map_or_else(|| "unknown".to_owned(), |n| n.to_string()),
                    ),
                    None => println!(
                        "    {}{}: no upstream",
                        if branch.current { "* " } else { "  " },
                        branch.name
                    ),
                }
            }
            println!("    remote check: {:?}", repo.refresh);
            for error in &repo.errors {
                println!("    ERROR: {error}");
            }
        }
    }
}

fn legacy_init(project: &Project, dry_run: bool, verbose: bool) -> Result<()> {
    let script = project.path.join(".projinit/init.sh");
    let mut command = Command::new(&script);
    git_env::sanitize(&mut command);
    let status = command
        .env("DRY_RUN", dry_run.to_string())
        .env("VERBOSE", verbose.to_string())
        .status()
        .with_context(|| format!("cannot run legacy initializer {}", script.display()))?;
    if !status.success() {
        bail!(
            "legacy initializer {} failed with {status}",
            script.display()
        );
    }
    Ok(())
}

fn open_project(project: &Project, session: Option<String>) -> Result<()> {
    let script = project.path.join(".projinit/tmux.sh");
    let mut command = if script.is_file() {
        let mut command = Command::new(&script);
        if let Some(session) = session {
            command.arg(session);
        }
        command
    } else {
        let shell = std::env::var_os("SHELL").unwrap_or_else(|| "/bin/sh".into());
        let mut command = Command::new(shell);
        command.current_dir(&project.path);
        command
    };
    let status = command
        .status()
        .with_context(|| format!("cannot open project {}", project.name))?;
    if !status.success() {
        bail!("opening project {} failed with {status}", project.name);
    }
    Ok(())
}

fn run(cli: Cli) -> Result<()> {
    let config = config::Config::load()?;
    let dir = projects_dir(cli.projects_dir, &config)?;
    match cli.command {
        Commands::List { format } => {
            let projects = projects::list(&dir)?;
            match format {
                ListFormat::Json => println!("{}", serde_json::to_string_pretty(&projects)?),
                ListFormat::Names => {
                    for project in projects {
                        println!("{}", project.name);
                    }
                }
                ListFormat::Nul => {
                    let mut out = io::stdout().lock();
                    for project in projects {
                        out.write_all(projects::output_name(&project).as_bytes())?;
                        out.write_all(&[0])?;
                    }
                }
                ListFormat::Text => {
                    for project in projects {
                        println!(
                            "{}\t{}",
                            project.name,
                            if project.valid {
                                "configured"
                            } else {
                                "no .projinit repository"
                            }
                        );
                    }
                }
            }
        }
        Commands::Root { name } => {
            let project = select(&dir, name.as_deref())?;
            println!("{}", project.path.display());
        }
        Commands::ConfigDir { name } => {
            let project = select(&dir, name.as_deref())?;
            projects::require_valid(&project)?;
            println!("{}", project.path.join(".projinit").display());
        }
        Commands::New {
            name,
            user,
            no_push,
            template,
            remote,
        } => {
            let options = create_options(&dir, &config, user, template, remote);
            let path = create::new_project(&name, &options, !no_push)?;
            println!("Created project configuration: {}", path.display());
        }
        Commands::Clone { name, user, remote } => {
            let options = create_options(&dir, &config, user, None, remote);
            let path = create::clone_project(&name, &options)?;
            println!("Cloned project configuration: {}", path.display());
        }
        Commands::Init {
            name,
            dry_run,
            verbose,
            legacy,
        } => {
            let project = select(&dir, name.as_deref())?;
            projects::require_valid(&project)?;
            let dry_run = dry_run || std::env::var("DRY_RUN").is_ok_and(|v| v == "true");
            let verbose = verbose || std::env::var("VERBOSE").is_ok_and(|v| v == "true");
            if legacy {
                legacy_init(&project, dry_run, verbose)?;
            } else {
                let manifest = manifest::load(&project.path.join(".projinit/manifest.yaml"))?;
                manifest::validate(&manifest)?;
                for message in init::initialize(
                    &project.path,
                    &manifest,
                    &init::InitOptions { dry_run, verbose },
                )? {
                    println!("{message}");
                }
            }
        }
        Commands::Validate { name, verbose } => {
            let project = match name.as_deref() {
                Some(path) if Path::new(path).is_dir() => projects::from_path(PathBuf::from(path))?,
                _ => select(&dir, name.as_deref())?,
            };
            projects::require_valid(&project)?;
            let path = project.path.join(".projinit/manifest.yaml");
            let manifest = manifest::load(&path)?;
            manifest::validate(&manifest)?;
            if verbose {
                println!(
                    "{}: {} repositories",
                    manifest.project_name,
                    manifest.repositories.len()
                );
            }
            println!("Valid project manifest: {}", path.display());
        }
        Commands::Status {
            name,
            all,
            refresh,
            verbose: _,
            format,
        } => {
            let projects = if all {
                projects::list(&dir)?
            } else {
                vec![select(&dir, name.as_deref())?]
            };
            let statuses: Vec<_> = projects
                .into_iter()
                .map(|project| inspect_project(project, refresh))
                .collect();
            match format {
                StatusFormat::Text => print_status(&statuses),
                StatusFormat::Json => println!("{}", serde_json::to_string_pretty(&statuses)?),
            }
        }
        Commands::Open { name, session } => {
            let project = projects::named(&dir, &name)?;
            open_project(&project, session)?;
        }
    }
    Ok(())
}

fn main() {
    if let Err(error) = run(Cli::parse()) {
        eprintln!("error: {error:#}");
        std::process::exit(1);
    }
}
