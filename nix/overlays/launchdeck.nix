final: prev:
let
  version = "0.1.4";

  src = prev.fetchFromGitHub {
    owner = "sderosiaux";
    repo = "launchdeck";
    tag = "v${version}";
    hash = "sha256-xFYM3BNDRTVlUIPbdUp9HoJAn8QO8tP3/fzaS27jhm0=";
  };
in
{
  launchdeck = prev.rustPlatform.buildRustPackage {
    pname = "launchdeck";
    inherit version src;

    cargoHash = "sha256-9hEfnoBXBFpncEJ9FmRhfCECN/Cgse1qo+liNIfH3kg=";

    doCheck = false;

    meta = with prev.lib; {
      description = "Unified macOS service console for launchd and Homebrew";
      homepage = "https://github.com/sderosiaux/launchdeck";
      license = with licenses; [
        mit
        asl20
      ];
      mainProgram = "launchdeck";
      platforms = platforms.darwin;
    };
  };
}
