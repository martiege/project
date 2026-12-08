{ self }:
{ config, lib, pkgs, ... }:
let
  cfg = config.programs.project;
  settings = lib.filterAttrs (_: value: value != null) cfg.settings;
  toml = pkgs.formats.toml { };
  nullableString = description: lib.mkOption {
    type = lib.types.nullOr lib.types.str;
    default = null;
    inherit description;
  };
in
{
  options.programs.project = {
    enable = lib.mkEnableOption "the project workspace manager";

    package = lib.mkOption {
      type = lib.types.package;
      default = self.packages.${pkgs.stdenv.hostPlatform.system}.default;
      defaultText = lib.literalExpression "inputs.project.packages.\${pkgs.stdenv.hostPlatform.system}.default";
      description = "The project package to install.";
    };

    settings = {
      projects_dir = nullableString "Directory containing project workspaces.";
      git_host = nullableString "Git host used for project configuration repositories.";
      git_user = nullableString "Git namespace used for project configuration repositories.";
      template_repo = nullableString "Git URL of the project initialization template.";
    };
  };

  config = lib.mkIf cfg.enable (lib.mkMerge [
    { home.packages = [ cfg.package ]; }
    (lib.mkIf (settings != { }) {
      xdg.configFile."project/config.toml".source = toml.generate "project-config.toml" settings;
    })
  ]);
}
