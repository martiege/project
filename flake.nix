{
  description = "Multi-repository project workspace management";

  inputs.nixpkgs.url = "github:NixOS/nixpkgs/nixos-unstable";

  outputs = { nixpkgs, ... }:
    let
      systems = [ "x86_64-linux" "aarch64-linux" ];
      forAllSystems = nixpkgs.lib.genAttrs systems;
      packageFor = system:
        let
          pkgs = nixpkgs.legacyPackages.${system};
        in
        pkgs.rustPlatform.buildRustPackage {
          pname = "project";
          version = "0.1.0";
          src = pkgs.lib.cleanSourceWith {
            src = ./.;
            filter = path: type:
              let
                name = baseNameOf path;
              in
              pkgs.lib.cleanSourceFilter path type
              && name != "target"
              && name != ".direnv"
              && name != "result"
              && !(pkgs.lib.hasPrefix "result-" name);
          };
          cargoLock.lockFile = ./Cargo.lock;

          meta = {
            description = "Manage multi-repository project workspaces";
            mainProgram = "project";
            platforms = nixpkgs.lib.platforms.linux;
          };
        };
    in
    {
      packages = forAllSystems (system: {
        default = packageFor system;
      });

      checks = forAllSystems (system: {
        default = packageFor system;
      });

      devShells = forAllSystems (system:
        let
          pkgs = nixpkgs.legacyPackages.${system};
        in
        {
          default = pkgs.mkShell {
            packages = with pkgs; [
              bashInteractive
              cargo
              clippy
              git
              rustc
              rustfmt
            ];
          };
        });
    };
}
