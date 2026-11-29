final: prev:
let
  version = "0.20.6";
in
{
  omni = prev.stdenvNoCC.mkDerivation {
    pname = "omni";
    inherit version;

    src = prev.fetchurl {
      url = "https://github.com/hanxiao/omni-macos/releases/download/v${version}/Omni-${version}.dmg";
      hash = "sha256-2cuapLx+ziyBB8imju9U4YR7/NlOH7PXcDbB9AH14Kk=";
    };

    nativeBuildInputs = [ prev._7zz ];

    dontConfigure = true;
    dontBuild = true;
    dontFixup = true;

    unpackPhase = ''
      runHook preUnpack
      7zz x "$src" -o"$TMPDIR/unpack" > /dev/null
      cp -a "$TMPDIR"/unpack/*/Omni.app .
      # 7zz materialises HFS+ extended attributes as sibling files
      find Omni.app -name '*:com.apple.*' -delete
      runHook postUnpack
    '';

    installPhase = ''
      runHook preInstall
      mkdir -p "$out/Applications"
      cp -a Omni.app "$out/Applications"
      runHook postInstall
    '';

    meta = with prev.lib; {
      description = "On-device semantic search over your local files";
      homepage = "https://hanxiao.io/omni/";
      license = licenses.asl20;
      platforms = [ "aarch64-darwin" ];
      sourceProvenance = [ sourceTypes.binaryNativeCode ];
    };
  };
}
