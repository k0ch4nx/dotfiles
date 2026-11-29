{ pkgs, inputs, ... }:

{
  imports = [
    ../../modules/home/agent-skills.nix
    ../../modules/home/dotfiles.nix
    ../../modules/home/minecraft.nix
    ../../modules/home/secrets.nix
    ./git.nix
    ./neovim.nix
    ./opencode.nix
    ./secrets.nix
    ./shell.nix
    ./ssh.nix
  ];

  home = {
    stateVersion = "26.05";
    enableNixpkgsReleaseCheck = false;

    file.".cache/zsh/.keep".text = "";

    packages = with pkgs; [
      age-plugin-yubikey
      aria2
      asciinema
      bat
      bacon
      bazelisk
      bottom
      bun
      inputs.llm-agents.packages.${pkgs.stdenv.hostPlatform.system}.claude-code
      cloudflared
      cmake
      cocogitto
      dotnet-sdk_11
      eza
      fd
      fastfetch
      (ffmpeg-full.overrideAttrs (_: {
        doCheck = false;
      }))
      gamdl
      gh
      git-cliff
      gitlogue
      google-cloud-sdk
      gradle
      haiti
      hashcat
      hyperfine
      imagemagick
      john
      lazygit
      mpv
      nixfmt
      nodejs_latest
      oh-my-posh
      onefetch
      inputs.llm-agents.packages.${pkgs.stdenv.hostPlatform.system}.opencode2
      (if stdenv.hostPlatform.isLinux then opensshWithKerberos else openssh)
      opentofu
      plannotator
      progress
      python314
      python3Packages.huggingface-hub
      python3Packages.lizard
      rage
      ripgrep
      ripcloc
      rustup
      temurin-bin-25
      tree-sitter
      uv
      yubikey-manager
      zig
      zsh-fzf-tab
    ];

    sessionVariables = {
      EDITOR = "nvim";
      VISUAL = "nvim";
    };
  };

  programs.home-manager.enable = true;

  xdg.enable = true;
}
