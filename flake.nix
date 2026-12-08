{
  description = "Multi-repository project workspace management";

  inputs.nixpkgs.url = "github:NixOS/nixpkgs/nixos-unstable";

  outputs = { self, nixpkgs, ... }:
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
          nativeBuildInputs = [ pkgs.makeWrapper ];
          nativeCheckInputs = [ pkgs.git pkgs.bash ];
          postInstall = ''
            wrapProgram "$out/bin/project" \
              --prefix PATH : ${pkgs.lib.makeBinPath [ pkgs.bash pkgs.coreutils pkgs.git pkgs.openssh pkgs.tmux pkgs.yq ]}
            install -Dm644 LICENSE "$out/share/licenses/project/LICENSE"
          '';

          meta = {
            description = "Manage multi-repository project workspaces";
            mainProgram = "project";
            license = pkgs.lib.licenses.mit;
            platforms = nixpkgs.lib.platforms.linux;
          };
        };
    in
    {
      homeManagerModules.default = import ./nix/home-manager.nix { inherit self; };

      packages = forAllSystems (system: {
        default = packageFor system;
      });

      checks = forAllSystems (system:
        let
          pkgs = nixpkgs.legacyPackages.${system};
          package = packageFor system;
        in
        {
          default = package;
          home-manager = import ./nix/test-home-manager.nix {
            inherit pkgs;
            module = self.homeManagerModules.default;
          };
          fmt = pkgs.runCommand "project-rustfmt" {
            nativeBuildInputs = [ pkgs.cargo pkgs.rustfmt ];
          } ''
            export HOME="$TMPDIR"
            cd ${package.src}
            cargo fmt --all -- --check
            touch "$out"
          '';
          clippy = package.overrideAttrs (old: {
            nativeCheckInputs = (old.nativeCheckInputs or [ ]) ++ [ pkgs.clippy ];
            checkPhase = ''
              runHook preCheck
              cargo clippy --offline --locked --all-targets -- -D warnings
              runHook postCheck
            '';
          });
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
              tmux
              yq
            ];
          };
        });
    };
}
