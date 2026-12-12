{ pkgs, ... }:
{
  languages.rust = {
    enable = true;
    channel = "stable";
  };

  git-hooks.hooks.conventional-commits = {
    enable = true;
    name = "Conventional Commits";
    entry = "${pkgs.cocogitto}/bin/cog verify --file";
    language = "system";
    stages = [ "commit-msg" ];
    always_run = true;
  };
}
