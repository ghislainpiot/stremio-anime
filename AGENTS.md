# Development

Use `devenv shell -- <command>` if direnv has not loaded the environment.
After a change to the shell, run `devenv shell -- true`.

## Git

Use the `gp/` prefix for branches. Write short, imperative Conventional
Commit titles with a component. For example, `chore(dev): update devenv`.

Keep this component list current.

- `dev` covers the Cargo workspace, development environment, Git hooks, and
  setup instructions.
- `container` covers the Nix package, Docker image, Compose and release checks.
- `addon` covers the local Stremio Anime server, catalog and playback routes.
- `sdk` covers the Stremio protocol, handlers, and HTTP adapters.
- `inspect` covers the inspection CLI, fixture add-on, and end-to-end checks.
- `debrid` covers the account client, provider adapters, and diagnostics.
- `providers` covers anime catalogs, release feeds and verified file inventories.
- `playback` covers anime file matching and Stremio stream choices.
- `decisions` covers model choices, structured output, and live model checks.
- `benchmark` covers the offline task packs, scorer, adapters, and reports.
