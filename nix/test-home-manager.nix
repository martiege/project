{ pkgs, module }:
let
  lib = pkgs.lib;
  stub = { lib, ... }: {
    options.home.packages = lib.mkOption {
      type = lib.types.listOf lib.types.package;
      default = [ ];
    };
    options.xdg.configFile = lib.mkOption {
      type = lib.types.attrsOf (lib.types.submodule {
        options.source = lib.mkOption { type = lib.types.path; };
      });
      default = { };
    };
  };
  evaluate = config: (lib.evalModules {
    modules = [ stub module config ];
    specialArgs = { inherit pkgs; };
  }).config;
  disabled = evaluate { };
  enabled = evaluate {
    programs.project = {
      enable = true;
      package = pkgs.hello;
    };
  };
  configured = evaluate {
    programs.project = {
      enable = true;
      package = pkgs.hello;
      settings = {
        projects_dir = "/home/example/projects";
        git_host = "git.example.invalid";
        git_user = "example";
        template_repo = "https://example.invalid/template.git";
      };
    };
  };
in
assert disabled.home.packages == [ ];
assert disabled.xdg.configFile == { };
assert enabled.home.packages == [ pkgs.hello ];
assert enabled.xdg.configFile == { };
assert configured.home.packages == [ pkgs.hello ];
pkgs.runCommand "project-home-manager-test" { nativeBuildInputs = [ pkgs.python3 ]; } ''
  python3 - ${configured.xdg.configFile."project/config.toml".source} <<'PY'
  import pathlib
  import sys
  import tomllib

  with pathlib.Path(sys.argv[1]).open("rb") as file:
      settings = tomllib.load(file)
  assert settings == {
      "projects_dir": "/home/example/projects",
      "git_host": "git.example.invalid",
      "git_user": "example",
      "template_repo": "https://example.invalid/template.git",
  }, settings
  PY
  touch "$out"
''
