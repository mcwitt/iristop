# Nix setup

From the iristop checkout, run `nix run . -- --demo` for an offline preview, `nix develop` for the Rust toolchain and `nix flake check` for the package, tests, module evaluations and headless demo. The package includes cloudflared on its runtime search path. The Nix build never uses Iris credentials.

## Add the flake

Add the following input to your configuration flake. For a local checkout, use `git+file:///absolute/path/to/iristop` as the URL.

```nix
inputs.iristop.url = "github:mcwitt/iristop";
```

Both modules build with the host package set and overlays. If your flake already has inputs named `nixpkgs` and `home-manager`, share those pins with the package and checks to avoid extra lock entries.

```nix
inputs.iristop.inputs.nixpkgs.follows = "nixpkgs";
inputs.iristop.inputs.home-manager.follows = "home-manager";
```

The examples below assume the flake's `inputs` attribute set is in scope. You can close over it in a module defined in `outputs`, or pass it through `specialArgs` for NixOS or `extraSpecialArgs` for Home Manager. Choose the module for the scope you want.

## Settings

Both modules expose `programs.iristop.settings` as a freeform TOML attribute set using `pkgs.formats.toml`. Native builds run `iristop --print-config` on the generated file to validate keys and values. Cross builds defer validation until startup. The module passes settings through directly, including nested tables such as `widths`. An empty set installs no configuration file. Replace the example host and cluster labels with your own in a private configuration. Nix store paths are readable by local users. Keep credentials out of these settings.

NixOS writes `/etc/iristop/iristop.toml`. Home Manager writes `$XDG_CONFIG_HOME/iristop/iristop.toml`. User settings override system settings and CLI flags override both. See the [configuration reference](../README.md#configuration) and run `iristop --print-config` to check the result without an Iris session. Menu changes apply to the current session only.

## Home Manager with Stylix

If Stylix already generates the btop theme, the only additional settings you need are the iristop import and `programs.iristop`. Reusing the generated theme keeps both programs in sync when your palette changes.

```nix
{ config, inputs, ... }:
{
  imports = [ inputs.iristop.homeManagerModules.default ];

  programs.btop.enable = true;
  stylix.targets.btop.enable = true;

  programs.iristop = {
    enable = true;
    theme = config.programs.btop.themes.stylix;
    settings = {
      hub_host = "iris.example.org";
      hub_cluster = "demo-hub";
      vim_keys = config.programs.btop.settings.vim_keys or true;
      theme_background = config.programs.btop.settings.theme_background or true;
      proc_sorting = "gpus";
      widths.user = 20;
    };
  };
}
```

Home Manager writes `$XDG_CONFIG_HOME/iristop/theme.theme`. To use an existing btop file instead, set `theme = ./my-colors.theme;`.

## NixOS

```nix
{ inputs, ... }:
{
  imports = [ inputs.iristop.nixosModules.default ];

  programs.iristop = {
    enable = true;
    theme = ./my-colors.theme;
    settings = {
      hub_host = "iris.example.org";
      hub_cluster = "demo-hub";
      cluster = "demo-amber";
      update_ms = 15000;
      shown_boxes = "cpu gpu0 gpu1 mem net capacity queue proc";
      vim_keys = true;
      widths.user = 20;
    };
  };
}
```

This installs the package system-wide and puts the theme at `/etc/iristop/theme.theme`. A user theme takes precedence. Both modules accept a path, a derivation that produces a theme file, or literal btop theme text. The default `theme = null` installs no theme file. You can override `programs.iristop.package` in either module.

For a system-wide Stylix palette without enabling btop, use this expression inside a NixOS module that takes `config` and has Stylix enabled.

```nix
programs.iristop.theme = with config.lib.stylix.colors.withHashtag; ''
  theme[main_bg]="${base00}"
  theme[main_fg]="${base05}"
  theme[hi_fg]="${base0D}"
  theme[cpu_box]="${base0E}"
  theme[proc_box]="${base0D}"
  theme[cpu_start]="${base0B}"
  theme[cpu_mid]="${base0A}"
  theme[cpu_end]="${base08}"
  theme[process_start]="${base0B}"
  theme[process_mid]="${base0A}"
  theme[process_end]="${base08}"
'';
```
