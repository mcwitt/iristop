{
  self,
  nixpkgs,
  home-manager,
  system,
  pkgs,
}:
let
  package = self.packages.${system}.iristop;
  settings = {
    vim_keys = false;
    shown_boxes = "mem net gpu1 capacity queue proc";
    columns = [
      "name"
      "user"
      "cluster"
      "gpus"
    ];
    widths.user = 8;
    proc_filter = "gpus>=4";
  };
  theme = ''
    theme[main_fg]="#e4e4e4"
    theme[hi_fg]="#6ed2bb"
  '';
  home =
    (home-manager.lib.homeManagerConfiguration {
      inherit pkgs;
      modules = [
        self.homeManagerModules.default
        ({ config, ... }: {
          home = {
            username = "tester";
            homeDirectory = "/home/tester";
            stateVersion = "26.05";
          };
          programs.btop = {
            enable = true;
            themes.stylix = theme;
          };
          programs.iristop = {
            enable = true;
            inherit settings;
            theme = config.programs.btop.themes.stylix;
          };
        })
      ];
    }).config;
  os =
    (nixpkgs.lib.nixosSystem {
      inherit system;
      modules = [
        self.nixosModules.default
        {
          system.stateVersion = "26.05";
          programs.iristop = {
            enable = true;
            inherit settings;
            theme = pkgs.writeText "custom.theme" theme;
          };
        }
      ];
    }).config;
in
{
  inherit package;
  queue = pkgs.runCommand "iristop-queue" { } ''
    cat ${../tests/queue.sql} ${../src/sql/queue.sql} \
      | ${pkgs.duckdb}/bin/duckdb -batch -bail -csv -noheader -nullvalue NULL > rows
    sort rows > "$out"
    diff -u - "$out" <<'EOF'
    amber,heartbeat,NULL,1,NULL,NULL,NULL
    amber,pending,batch,1,4,30000,/ada/train
    blue,heartbeat,NULL,1,NULL,NULL,NULL
    blue,pending,batch,1,4,5000,/ada/train
    EOF
  '';
  modules =
    assert builtins.elem package home.home.packages;
    assert builtins.elem package os.environment.systemPackages;
    pkgs.runCommand "iristop-modules" { } ''
      cmp ${os.environment.etc."iristop/theme.theme".source} ${
        home.xdg.configFile."iristop/theme.theme".source
      }
      cmp ${os.environment.etc."iristop/iristop.toml".source} ${
        home.xdg.configFile."iristop/iristop.toml".source
      }
      touch "$out"
    '';
  demo = pkgs.runCommand "iristop-demo" { } ''
    export XDG_CONFIG_HOME="$TMPDIR/config"
    mkdir -p "$XDG_CONFIG_HOME/iristop"
    ln -s ${home.xdg.configFile."iristop/theme.theme".source} "$XDG_CONFIG_HOME/iristop/theme.theme"
    ln -s ${home.xdg.configFile."iristop/iristop.toml".source} "$XDG_CONFIG_HOME/iristop/iristop.toml"
    ${package}/bin/iristop --demo --snapshot > "$out"
    grep -qF DEMO "$out"
    grep -qF "2 Memory" "$out"
    grep -qF "3 Network" "$out"
    grep -qF "6 HBM  ·  clusters" "$out"
    grep -qF "7 Capacity" "$out"
    grep -qF "8 Queue" "$out"
    grep -qF demo-amber "$out"
    grep -qF 'ada-lov…' "$out"
    grep -qF 'h help' "$out"
    if grep -qF 'tokenize' "$out"; then exit 1; fi
  '';
}
