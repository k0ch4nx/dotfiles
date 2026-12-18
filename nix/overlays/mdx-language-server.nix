final: prev:
let
  version = "0.7.1";
in
{
  mdx-language-server = prev.buildNpmPackage rec {
    pname = "mdx-language-server";
    inherit version;

    src = prev.fetchurl {
      url = "https://registry.npmjs.org/@mdx-js/language-server/-/language-server-${version}.tgz";
      hash = "sha256-PTi5lJsrIX1iO9bnd8huhxzQH2cFNrb1qjfh/yFCyhg=";
    };

    postPatch = ''
      ln -s ${./mdx-language-server/package-lock.json} package-lock.json
    '';

    npmDepsHash = "sha256-rIDiEZepxfDNJUHg6lhLcb0nf32g+g50DSfxLxfG7eo=";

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
