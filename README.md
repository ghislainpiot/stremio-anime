# stremio-anime

## Development

Install Nix and devenv. From the repository root, run `devenv shell`.
This also installs the Git hook that checks commit messages against
Conventional Commits.

To load the environment automatically, install direnv and enable its hook
in your shell. Review `.envrc`, then run `direnv allow` in the repository
root. Repeat this step when `.envrc` changes.
