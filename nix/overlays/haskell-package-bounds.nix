final: prev: {
  haskellPackages = prev.haskellPackages.override {
    overrides = _: super: {
      language-docker = prev.haskell.lib.doJailbreak super.language-docker;
      spdx = prev.haskell.lib.doJailbreak super.spdx;
    };
  };
}
