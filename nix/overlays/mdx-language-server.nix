final: prev:
let
  version = "0.8.0";
in
{
  mdx-language-server = prev.buildNpmPackage rec {
    pname = "mdx-language-server";
    inherit version;

    src = prev.fetchurl {
      url = "https://registry.npmjs.org/@mdx-js/language-server/-/language-server-${version}.tgz";
      hash = "sha256-Lokomc9416Fi76bzRoo23hmFrKtoNFk8k1eUssdLFl4=";
    };

    postPatch = ''
      ln -s ${./mdx-language-server/package-lock.json} package-lock.json
    '';

    npmDepsHash = "sha256-DtNs5Ya1U85g7vZ9TsGyjk2NCFP7IkCTCDq/OP8EPTQ=";

    dontNpmBuild = true;

    meta = with prev.lib; {
      description = "Language server for MDX";
      homepage = "https://github.com/mdx-js/mdx-analyzer/tree/main/packages/language-server";
      changelog = "https://github.com/mdx-js/mdx-analyzer/blob/@mdx-js/language-server@${version}/packages/language-server/CHANGELOG.md";
      license = licenses.mit;
      maintainers = with maintainers; [ ThaoTranLePhuong ];
      mainProgram = "mdx-language-server";
    };
  };
}
