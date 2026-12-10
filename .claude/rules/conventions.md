# Working in openidea-kit

- Public repo, MIT. No organisation-specific names anywhere: code, tests, docs or commit
  messages. That means no internal registry hosts, private npm scopes or company names.
  Tests use `npm.acme.test` and `@acme/*`.
- Commits use the repo-local git identity that is already configured. Never set or pass
  another one. Commit subjects: `fix(<plugin>): …`, `feat(<plugin>): …`, `docs: …`, `ci: …`,
  `chore: …`.
- Before every commit run `cargo fmt --all`, then
  `cargo clippy --workspace --all-targets -- -D warnings`, then `cargo test --workspace`.
  CI runs the same checks and then `openidea-plugin check` on each plugin.
- Code comments are in English, and only where something is non-obvious.
- When behaviour changes, update everything that describes it:
  - the plugin's `README.md` (it is packed into the plugin);
  - `plugin.toml`: `description`, `change-notes` and `[capabilities.reasons]`;
  - the root `README.md` and `README.zh-CN.md`.
- If `gh` is logged in to several accounts, run it as the owner:
  `GH_TOKEN="$(gh auth token -u wjw-gavin)" gh …`. Git pushes go over SSH.
- The publisher signing key never goes into the repo, logs or command output. CI reads it
  from the `OPENIDEA_PUBLISHER_KEY` Actions secret.
- Committing, pushing and tagging in this repo follow from the owner asking for the change
  or the release.
- Anything on the community registry (`l0ng-ai/openidea-plugins`) is outward-facing. That
  covers pushing to a PR branch, opening or editing a PR, and commenting or replying to a
  review. Prepare it locally, show it to the owner, and act only after their explicit go
  for that step.
