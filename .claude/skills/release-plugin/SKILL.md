---
name: release-plugin
description: Release a plugin from this repo and list or update it in the OpenIDEA marketplace. Covers the version bump, CI, the tag and signed release, checking the published package, and the pull request on l0ng-ai/openidea-plugins. Use when the owner asks to release, publish or list a plugin, ship a new version, or answer a registry review.
---

# Releasing a plugin

Run the `pre-release-review` skill first, including the owner's test in the IDE. Don't tag
a release before that test passes.

## 1. Version

- In `plugins/<name>/plugin.toml`, bump `version` and put `<version>: …` at the front of
  `change-notes`. Write that note for users: what changed.
- In `plugins/<name>/Cargo.toml`, bump `version`, then run `cargo test --workspace`. That
  updates `Cargo.lock`; commit it too.
- Commit, push `main`, and wait for CI:
  `gh run watch <run id> -R wjw-gavin/openidea-kit --exit-status`.

## 2. Tag and release

1. Push a tag:
   ```sh
   git tag <name>-v<version>
   git push origin <name>-v<version>
   ```
2. The tag starts the `Release` workflow. It:
   - checks that the tag matches `plugin.toml`;
   - runs the tests and builds the plugin;
   - signs the package with `OPENIDEA_PUBLISHER_KEY`;
   - runs `openidea-plugin check`;
   - publishes `<id>-<version>.oiplugin` and its `.sha256`, with the registry's
     `[[versions]]` entry in the release notes.
3. Once the registry points at a release, never change that release. Ship a new version
   instead.

## 3. Check the release as a stranger would

In an empty scratch directory, without authentication:

```sh
B=https://github.com/wjw-gavin/openidea-kit/releases/download/<name>-v<version>
F=<id>-<version>.oiplugin
curl -sfLO "$B/$F" && curl -sfLO "$B/$F.sha256"
shasum -a 256 "$F"; cat "$F.sha256"            # the two must match
mkdir x && cd x && unzip -q "../$F"
python3 -I -c 'import json; d = json.load(open("SIGNATURE.json")); print(d["publisher"], d.get("public-key") or d.get("publicKey") or d.get("key"))'
grep '^version' plugin.toml
```

The key must equal the one in `publishers/wjw-gavin.toml` in the registry, and the version
must be the new one.

## 4. The registry pull request (l0ng-ai/openidea-plugins)

Work in a clone of the fork `wjw-gavin/openidea-plugins`, with `upstream` set to
`l0ng-ai/openidea-plugins`.

1. Branch from `upstream/main`.
2. Edit `plugins/<id>.toml`:
   - **The plugin is already listed:** add a `[[versions]]` table. Keep the earlier tables,
     because older IDEs install the newest version they can load.
   - **Its first PR isn't merged yet:** replace the pin with a new commit on that PR's
     branch.

   `publishers/wjw-gavin.toml` already exists. `suggest = [...]` lists up to 8
   project-relative paths, without globs. The marketplace suggests the plugin when a
   project has one of them.
3. Validate in PR mode, then in full:
   ```sh
   python3 scripts/registry.py validate --base upstream/main --author wjw-gavin
   python3 scripts/registry.py validate
   ```
   Without `--author`, the first command falsely reports "a new publisher lists its author
   among its owners".
4. Write the PR body from `.github/pull_request_template.md`:
   - `**Plugin:**` the id and the source repository.
   - `**What changed:**` for a new plugin, what it does and why it needs each capability;
     for an update, a link to the release notes.
   - The two checkboxes.
   - For a new plugin, also the package URL, its SHA-256, the publisher key, and the
     capabilities with their reasons.

**Stop.** Show the owner the diff, the PR body and any reply. Wait for an explicit go before
each outward step: pushing, opening or editing the PR, commenting. Keep the drafts in the
scratchpad, not in the repo.

After the push:

- The registry's CI check (`registry`) takes about 14 minutes. Follow it with
  `gh pr checks <pr> -R l0ng-ai/openidea-plugins`.
- A maintainer reviews new publishers and new plugins. An update by an owner needs passing
  checks and a maintainer's merge.
- The marketplace lists it within an hour of the merge.

## 5. Answering a review

1. Reproduce each finding with a test through the rendering path, using the reviewer's
   exact inputs.
2. Look for the whole class of bug, not just this instance: run the differential test, and
   re-read the paths nearby. Every round costs a release and a review.
3. Release a new version (steps 1 to 3) and update the pin.
4. Draft a reply:
   - thank the reviewer;
   - say in one line what was wrong;
   - link the fix commit;
   - give the version;
   - say what the tests and checks now cover.

   Keep it neutral and factual. The owner approves it before it is posted.
