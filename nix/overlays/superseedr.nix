final: prev:
let
  version = "1.0.18";
in
{
  superseedr = prev.rustPlatform.buildRustPackage {
    pname = "superseedr";
    inherit version;

    src = prev.fetchFromGitHub {
      owner = "Jagalite";
      repo = "superseedr";
      rev = "v${version}";
      hash = "sha256-OUW24/VpP3BHYwoVuA837rtQegJGV8d5EsJvDsJTqLQ=";
    };

    cargoHash = "sha256-nSf+UZ+NVSRxAIuO5h/i/ZnIJFgrxtE9JV+bbCqh/xw=";

    doCheck = false;

    nativeBuildInputs = [ prev.pkg-config ];
    buildInputs = [
      prev.aws-lc
      prev.openssl
    ];

    meta = with prev.lib; {
      description = "A supercharged BitTorrent client for the terminal";
      homepage = "https://github.com/Jagalite/superseedr";
      license = licenses.gpl3Plus;
      platforms = platforms.unix;
      mainProgram = "superseedr";
    };
  };
}
