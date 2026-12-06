{
  lib,
  runCommandLocal,
  rustPlatform,
  root,
}:
let
  sourceFiles = [
    "cli.rs"
    "context.rs"
    "exec.rs"
    "flake.rs"
    "http.rs"
    "inventory.rs"
    "main.rs"
    "minecraft/lock.rs"
    "minecraft/mod.rs"
    "minecraft/pack.rs"
    "minecraft/publish.rs"
    "minecraft/remote.rs"
    "minecraft/render.rs"
    "minecraft/tree.rs"
    "plan.rs"
    "platform.rs"
    "prompt.rs"
    "scalr.rs"
    "steps.rs"
    "steps/activate.rs"
    "steps/build.rs"
    "steps/cache_push.rs"
    "steps/cache_touch.rs"
    "steps/flake_lock.rs"
    "steps/gc.rs"
    "steps/neovim.rs"
    "steps/nix_cache.rs"
    "steps/os_update.rs"
    "steps/secrets.rs"
    "steps/tools.rs"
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
      mkdir -p "$(dirname "$out/src/${file}")"
      cp ${copy "bootstrap-${builtins.replaceStrings [ "/" ] [ "-" ] file}" "src/${file}"} "$out/src/${file}"
    '') sourceFiles}
  '';

  cargoLock.lockFile = cargoLock;

  preBuild = ''
    export AWS_LC_SYS_USE_SYSTEM=0
  '';

  meta = {
    inherit (manifest.package) description;
    mainProgram = manifest.package.name;
  };
}
