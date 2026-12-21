{
  lib,
  rustPlatform,
  makeWrapper,
  cloudflared,
  stdenv,
  wl-clipboard,
  xclip,
}:
let
  manifest = (lib.importTOML ../Cargo.toml).package;
  helpers = [
    cloudflared
  ]
  ++ lib.optionals stdenv.hostPlatform.isLinux [
    wl-clipboard
    xclip
  ];
in
rustPlatform.buildRustPackage {
  pname = manifest.name;
  inherit (manifest) version;
  src = lib.fileset.toSource {
    root = ../.;
    fileset = lib.fileset.unions [
      ../Cargo.toml
      ../Cargo.lock
      ../src
      ../fixtures
      (lib.fileset.maybeMissing ../tests)
    ];
  };
  cargoLock.lockFile = ../Cargo.lock;
  nativeBuildInputs = [ makeWrapper ];
  postInstall = ''
    wrapProgram "$out/bin/iristop" --suffix PATH : ${lib.makeBinPath helpers}
  '';
  meta = {
    inherit (manifest) description;
    mainProgram = manifest.name;
  };
}
