{ home }:
{
  config,
  lib,
  pkgs,
  ...
}:
let
  cfg = config.programs.iristop;
  format = pkgs.formats.toml { };
  settingsFile = "iristop/iristop.toml";
  rawSettings = format.generate "iristop.toml" cfg.settings;
  settingsSource =
    if pkgs.stdenv.buildPlatform.canExecute pkgs.stdenv.hostPlatform then
      pkgs.runCommandLocal "iristop.toml" { } ''
        ${lib.getExe cfg.package} --config ${rawSettings} --print-config > /dev/null
        cp ${rawSettings} "$out"
      ''
    else
      rawSettings;
  themeFile = "iristop/theme.theme";
  themeSource =
    if builtins.isPath cfg.theme || lib.isStorePath cfg.theme then
      cfg.theme
    else
      pkgs.writeText "iristop.theme" cfg.theme;
in
{
  options.programs.iristop = {
    enable = lib.mkEnableOption "iristop, the read-only Iris job monitor";
    package = lib.mkOption {
      type = lib.types.package;
      default = pkgs.callPackage ./package.nix { };
      defaultText = lib.literalExpression "pkgs.callPackage ./package.nix { }";
      description = "The iristop package to install.";
    };
    settings = lib.mkOption {
      type = format.type;
      default = { };
      example = lib.literalExpression ''
        {
          vim_keys = true;
          proc_sorting = "sm";
          widths.user = 20;
        }
      '';
      description = ''
        Settings written to `iristop/iristop.toml`. Use `iristop --print-config`
        to inspect the current values. The application validates the keys.
      '';
    };
    theme = lib.mkOption {
      type = with lib.types; nullOr (either path lines);
      default = null;
      example = lib.literalExpression "./solarized.theme";
      description = ''
        A btop theme file or its contents. Leave null to skip writing a theme.
      '';
    };
  };

  config = lib.mkIf cfg.enable (
    if home then
      {
        home.packages = [ cfg.package ];
        xdg.configFile.${settingsFile} = lib.mkIf (cfg.settings != { }) { source = settingsSource; };
        xdg.configFile.${themeFile} = lib.mkIf (cfg.theme != null) { source = themeSource; };
      }
    else
      {
        environment.systemPackages = [ cfg.package ];
        environment.etc.${settingsFile} = lib.mkIf (cfg.settings != { }) { source = settingsSource; };
        environment.etc.${themeFile} = lib.mkIf (cfg.theme != null) { source = themeSource; };
      }
  );
}
