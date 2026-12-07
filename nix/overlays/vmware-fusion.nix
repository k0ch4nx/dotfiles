final: prev:
let
  version = "26H1u1";
  build = "25689522";
in
{
  vmware-fusion = prev.stdenvNoCC.mkDerivation {
    pname = "vmware-fusion";
    inherit version;

    src = prev.fetchurl {
      name = "VMware-Fusion-${version}-${build}_universal.dmg";
      url = "https://archive.org/download/vmwareworkstationarchive/Fusion/26H1/VMware-Fusion-${version}-${build}_universal.dmg";
      hash = "sha256-3xkR+N5lGBikPCDKEFRAPafjlTTxWi4OD51B/89yirg=";
    };

    nativeBuildInputs = [ prev.undmg ];

    dontConfigure = true;
    dontBuild = true;
    dontFixup = true;

    installPhase = ''
      runHook preInstall
      mkdir -p "$out/Applications"
      cp -a . "$out/Applications/VMware Fusion.app"
      runHook postInstall
    '';

    meta = with prev.lib; {
      description = "Desktop hypervisor for running virtual machines on macOS";
      homepage = "https://www.vmware.com/products/desktop-hypervisor/workstation-and-fusion";
      license = licenses.unfree;
      platforms = platforms.darwin;
      sourceProvenance = [ sourceTypes.binaryNativeCode ];
    };
  };
}
