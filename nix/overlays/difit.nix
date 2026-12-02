final: prev:
let
  pname = "difit";
  version = "5.0.12";
  pnpm = prev.pnpm_11;
  pnpmConfigHook = prev.pnpmConfigHook.override { inherit pnpm; };
  fetchPnpmDeps = prev.fetchPnpmDeps.override { inherit pnpm; };
in
{
  difit = prev.stdenvNoCC.mkDerivation (finalAttrs: {
    inherit pname version;

    src = prev.fetchFromGitHub {
      owner = "yoshiko-pg";
      repo = "difit";
      rev = "v${version}";
      hash = "sha256-1EoC5t+8KjNmwKg5lFLig26tzCnp2byhkeGjctVdRls=";
    };

    pnpmDeps = fetchPnpmDeps {
      inherit (finalAttrs) pname version src;
      hash = "sha256-mEThd++/miDYbF9Sv1uGe+cUPsjqWZUeEvj0WWJAUNI=";
      fetcherVersion = 5;
    };

    nativeBuildInputs = [
      prev.nodejs_latest
      pnpm
      pnpmConfigHook
      prev.pnpmBuildHook
      prev.makeBinaryWrapper
    ];

    pnpmBuildScript = "build:cli";

    installPhase = ''
      runHook preInstall

      rm -f node_modules/.pnpm/node_modules/difit-vscode
      mkdir -p "$out/lib/${pname}" "$out/bin"
      cp -r dist node_modules package.json "$out/lib/${pname}/"
      makeBinaryWrapper ${prev.nodejs_latest}/bin/node "$out/bin/${pname}" \
        --set NODE_PATH "$out/lib/${pname}/node_modules" \
        --add-flags "$out/lib/${pname}/dist/cli/index.js"

      runHook postInstall
    '';

    meta = with prev.lib; {
      description = "Git diff review viewer with a GitHub-style interface";
      homepage = "https://github.com/yoshiko-pg/difit";
      license = licenses.mit;
      mainProgram = "difit";
      platforms = platforms.unix;
    };
  });
}
