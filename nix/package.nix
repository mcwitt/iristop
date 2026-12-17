{
  lib,
  rustPlatform,
  makeWrapper,
  cloudflared,
}:
let
  manifest = (lib.importTOML ../Cargo.toml).package;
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
    wrapProgram "$out/bin/iristop" --suffix PATH : ${lib.makeBinPath [ cloudflared ]}
  '';
  meta = {
    inherit (manifest) description;
    mainProgram = manifest.name;
  };
}
