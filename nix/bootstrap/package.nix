# Copies only an explicit allowlist of crate files into the Nix store, one by
# one, so nothing else in a checkout (untracked or ignored files, build
# output, secrets) ever reaches the world-readable store. A new module must be
# added to `sourceFiles` deliberately; a unit test checks the list matches
# `src/`. Never interpolate `root` itself: that would copy the whole checkout.
{
  lib,
  runCommandLocal,
  rustPlatform,
  root,
}:
let
  sourceFiles = [
    "cli.rs"
    "inventory.rs"
    "main.rs"
    "plan.rs"
    "platform.rs"
    "prompt.rs"
    "script.rs"
    "steps.rs"
    "testing.rs"
  ];

  copy =
    name: relative:
    builtins.path {
      inherit name;
      path = root + "/${relative}";
    };

  cargoToml = copy "Cargo.toml" "Cargo.toml";
  cargoLock = copy "Cargo.lock" "Cargo.lock";

  manifest = lib.importTOML cargoToml;
in
rustPlatform.buildRustPackage {
  pname = manifest.package.name;
  inherit (manifest.package) version;

  src = runCommandLocal "bootstrap-source" { } ''
    mkdir -p "$out/src"
    cp ${cargoToml} "$out/Cargo.toml"
    cp ${cargoLock} "$out/Cargo.lock"
    ${lib.concatMapStrings (file: ''
      cp ${copy "bootstrap-${file}" "src/${file}"} "$out/src/${file}"
    '') sourceFiles}
  '';

  cargoLock.lockFile = cargoLock;

  meta = {
    inherit (manifest.package) description;
    mainProgram = manifest.package.name;
  };
}
