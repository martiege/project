# project

A planned Rust CLI for managing personal, multi-repository project workspaces.
This repository currently contains only the initial scaffold; project-management
commands are not implemented yet.

## Development

Enter the Nix development shell with `nix develop`. Once the flake files are
tracked by Git, you can also allow the included `.envrc` with direnv. If the
files are still untracked, use `nix develop path:$PWD` instead. Then run:

```sh
cargo fmt --check
cargo clippy --all-targets
cargo test
```

The flake also provides a default package and check.

## Direction

- Keep project definitions in separate `.projinit` Git repositories.
- Support existing manifests, initialization scripts, tmux scripts, and helper
  commands before introducing opt-in alternatives.
- Centralize project discovery, manifest handling, initialization, validation,
  and Git status in the `project` CLI. Keep interactive selection in `proj`.
- Check the `.projinit` repository and repositories explicitly listed in its
  manifest, including the status of all local branches. Do not automatically
  discover nested repositories.
- Preserve the current new-project workflow's push-by-default behavior in its
  compatibility interface.
- Provide structured status output for scripts. Email delivery and scheduling
  are separate future integrations, not part of this initial scaffold.

The project root location, final commands, configuration format, and tmux
integration are still to be decided.
