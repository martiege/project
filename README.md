# project

`project` manages workspaces containing multiple independent Git repositories.
Each project directory has its own `.projinit` Git repository, containing a
legacy `manifest.yaml` and, optionally, `init.sh` and `tmux.sh` scripts.

## Commands

```sh
project list                          # show project directories and validity
project list --format json            # structured discovery output
project root                          # find the current project
project config-dir                    # find the current .projinit directory
project new my-project                # create .projinit and attempt to push it
project new my-project --no-push      # create locally only
project clone my-project              # clone an existing .projinit
project validate my-project           # check its manifest
project init my-project --dry-run     # preview initialization
project init my-project               # initialize missing items
project init my-project --legacy      # run its existing init.sh
project status my-project             # inspect local state
project status --all --refresh        # fetch and inspect every project
project status --all --format json    # structured status output
project open my-project               # run its existing tmux.sh
```

Pass `--projects-dir DIR`, or set `PROJECTS_DIR`, to override `~/projects`.
Other existing environment settings include `GITLAB_USER`, `GITLAB_HOST`,
`PROJECT_INIT_REPO`, `DRY_RUN=true` and `VERBOSE=true`. See `project --help`
and the individual subcommand help for options.

## Configuration

Configuration is optional for listing, initializing and inspecting existing
projects. To configure creation and cloning, create
`~/.config/project/config.toml` (or `$XDG_CONFIG_HOME/project/config.toml`
when `XDG_CONFIG_HOME` is an absolute path):

```toml
projects_dir = "/home/example/projects" # optional; defaults to ~/projects
git_host = "git.example.invalid"
git_user = "example"
template_repo = "git@git.example.invalid:example/project-init.git"
```

Only set values you need; paths are used as written, so use an absolute path
for `projects_dir`. Command-line options take precedence over environment
variables, which take precedence over the configuration file. `GITLAB_HOST`,
`GITLAB_USER` and `PROJECT_INIT_REPO` remain supported for existing setups.
No personal host, user or template is built into the application.

`new` needs a template through `--template`, `PROJECT_INIT_REPO`, or
`template_repo`. With the default push behavior it also needs a destination:
provide `--remote`, or both `git_host` and `git_user`. `clone` needs the same
destination information. `new --no-push` with a template does not need a
remote, although cloning the template itself can still require network access.
Set your Git author identity using your normal Git configuration.

Do not put credentials in configuration URLs: configuration files may be
readable by other users, and URLs can appear in command output and logs.

### Home Manager

The flake exports `homeManagerModules.default`. Once this flake is added as an
input and `inputs` is available to Home Manager modules, for example:

```nix
{ config, inputs, ... }: {
  imports = [ inputs.project.homeManagerModules.default ];

  programs.project = {
    enable = true;
    settings = {
      projects_dir = "${config.home.homeDirectory}/projects";
      git_host = "git.example.invalid";
      git_user = "example";
      template_repo = "git@git.example.invalid:example/project-init.git";
    };
  };
}
```

Settings are optional. If none are set, enabling the module installs the
package without managing a configuration file. Home Manager-generated files
are stored in the Nix store, so never put credentials in these settings.

`new` and `clone` can work in an existing project directory if it does not yet
have `.projinit`. They refuse to overwrite an existing `.projinit`. The new
command preserves the previous push-by-default workflow; if a push fails, the
local configuration remains available for recovery. Before pushing, it checks
for existing remote refs and suggests cloning when it finds them. If this check
fails, it warns that the remote's state is unknown and still attempts the push.

The initializer reads the existing manifest format and does not update
existing repositories. Legacy scripts are left untouched. If a project has a
custom `init.sh`, use `--legacy` until its behavior has been reviewed. When a
project has no tmux script, `open` starts a shell in the project directory.
The shared initializer rejects destinations that escape the project or pass
through existing parent symlinks, instead of writing through them.

A minimal manifest is:

```yaml
project_name: example
repositories:
  - path: dev/app
    repo: https://example.invalid/app.git
    branch: main # optional
directories:
  - docs
symlinks:
  - path: data
    target: /path/to/data
```

Repository and link paths are relative to the project root. A relative
symlink target is interpreted relative to the symlink's parent directory.

## Status and safety

Status checks `.projinit` and only the repositories listed in its manifest;
it does not automatically discover nested repositories or submodules. It
inspects the working tree and every local branch, including branches that are
not checked out. A directory is a valid project when `.projinit` is a Git
working-tree root. Missing or invalid repositories, unavailable upstreams, and
failed checks are reported instead of being treated as clean.

Without `--refresh`, ahead/behind counts use the locally cached remote-tracking
refs and may be stale. With `--refresh`, Git fetches remote branches with a
bounded timeout and no prompts, updating standard remote-tracking refs and
pruning refs deleted on the remote. Working trees and local branches are not
pulled, merged or rebased. Status produces
results even when individual repository checks fail; inspect their `errors`
fields and refresh state when consuming JSON.

`project list --format nul` and JSON output are available to external scripts
such as an fzf frontend. Email delivery and scheduling are separate future
integrations.

Project definitions must be trusted: `open` and `init --legacy` execute their
scripts, and initialization clones their configured repositories. Path checks
are not a security sandbox. Review configurations and Git settings before use.

## Development

Enter the Nix development shell with `nix develop`, or allow the included
`.envrc` with direnv. Then run:

```sh
cargo fmt --check
cargo clippy --all-targets -- -D warnings
cargo test
```

The flake provides a Linux package. Run `nix build` to build it and run its
tests, or `nix flake check` to additionally run formatting, Clippy and Home
Manager module checks. While files are untracked, use `nix build path:$PWD`
and `nix flake check path:$PWD` to include them. The Nix package supplies its
runtime tools; a Cargo-only installation also needs Git and GNU `timeout` on
`PATH`, plus tmux and `yq` when used by legacy scripts.

## License

MIT; see [LICENSE](LICENSE).
