{ config, pkgs, ... }:

let
  vscodeDir = "${config.dotfiles.path}/nix/home/k0ch4nx/files/vscode";
  extensions = import ../vscode-extensions.nix { inherit pkgs; };
in
{
  programs.vscode = {
    enable = true;

    profiles.default = {
      inherit extensions;

      userSettings = config.lib.file.mkOutOfStoreSymlink "${vscodeDir}/settings.json";
    };
  };

  home.file."${config.home.homeDirectory}/Library/Application Support/Code/User/settings.json".force =
    true;
}
