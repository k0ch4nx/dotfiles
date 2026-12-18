final: prev:
let
  version = "0.29.46";

  assets = {
    aarch64-darwin = {
      name = "plannotator-darwin-arm64";
      hash = "sha256-WnLmDau+uM9NQokeeR9X57aU62RBhK9r2Y1eRb+fYu4=";
    };
    x86_64-linux = {
      name = "plannotator-linux-x64";
      hash = "sha256-QrJ0d3uPTNqQI/47zkZ67+DP58hpgwDG+KRhFET4eSk=";
    };
  };

  system = prev.stdenv.hostPlatform.system;
  asset = assets.${system} or null;
in
if asset == null then
  { }
else
  {
    plannotator = prev.stdenvNoCC.mkDerivation {
      pname = "plannotator";
      inherit version;

      src = prev.fetchurl {
        url = "https://github.com/backnotprop/plannotator/releases/download/v${version}/${asset.name}";
        inherit (asset) hash;
      };

      dontConfigure = true;
      dontBuild = true;
      dontFixup = true;
      dontUnpack = true;

      installPhase = ''
        runHook preInstall
        mkdir -p "$out/bin"
        cp "$src" "$out/bin/plannotator"
        chmod 755 "$out/bin/plannotator"
        runHook postInstall
      '';

      meta = with prev.lib; {
        description = "Annotate and review coding agent plans, diffs, and documents in a local browser UI";
        homepage = "https://plannotator.ai";
        license = with licenses; [
          asl20
          mit
        ];
        mainProgram = "plannotator";
        platforms = builtins.attrNames assets;
        sourceProvenance = [ sourceTypes.binaryNativeCode ];
      };
    };
  }
