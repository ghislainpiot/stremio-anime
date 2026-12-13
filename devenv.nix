{ config, pkgs, ... }:
{
  outputs = import ./nix/outputs.nix {
    inherit pkgs;
    revision = config.env.IMAGE_REVISION or null;
  };

  languages.rust = {
    enable = true;
    channel = "stable";
  };

  git-hooks.hooks.rustfmt = {
    enable = true;
    args = [ "--check" ];
  };

  git-hooks.hooks.clippy = {
    enable = true;
    files = ''\.rs$|(^|/)(Cargo\.(toml|lock)|clippy\.toml)$'';
    settings = {
      allFeatures = true;
      denyWarnings = true;
      extraArgs = "--workspace --all-targets";
    };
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
