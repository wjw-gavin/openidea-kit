# openidea-kit

[简体中文](./README.zh-CN.md) | English

Plugins for [OpenIDEA](https://github.com/l0ng-ai/openidea), written in Rust and compiled
to sandboxed WebAssembly components — managed as a Cargo workspace monorepo.

## Plugins

| Plugin | Description |
| --- | --- |
| [npm&nbsp;Version&nbsp;Hover](./plugins/npm-version-hover) | Hover a dependency in `package.json` to see its latest version, like VS Code |

## Install

From the marketplace: **Settings › Plugins › Marketplace**, search for the plugin's name,
install, and allow the permissions it asks for.

To try a change, build the plugin and link it:

```bash
scripts/build.sh npm-version-hover
scripts/link.sh npm-version-hover
```

Then in OpenIDEA open **Settings › Plugins › Installed › Linked for development**, select the
plugin, click **Review Permissions…** and **Allow**. A linked plugin is read from this folder
and reloads by itself after every build.

## Layout

```
plugins/<name>/
  plugin.toml           manifest: id, capabilities, contributions
  Cargo.toml            crate (a cdylib built for wasm32-wasip2)
  src/lib.rs            the plugin, with unit tests against the SDK's mock host
  README.md, LICENSE    packed into the plugin
  dist/plugin.wasm      build output (not committed)
scripts/
  build.sh [name…]      release build → plugins/<name>/dist/plugin.wasm
  link.sh [--unlink] <name…>   link into / unlink from the local IDE
  new.sh <name> [title]        scaffold a new plugin
```

Every plugin depends on the [plugin SDK](https://github.com/l0ng-ai/openidea/tree/main/sdk/rust/openidea-plugin)
through `[workspace.dependencies]`, pinned to one OpenIDEA release tag.

## Development

Needs [rustup](https://rustup.rs); `rust-toolchain.toml` adds the `wasm32-wasip2` target.
The first build fetches the SDK from the OpenIDEA repository, which takes a while.

```bash
# Test every plugin (natively, against the SDK's mock host)
cargo test --workspace

# Format and lint
cargo fmt --all
cargo clippy --workspace --all-targets -- -D warnings

# Build every plugin, or the ones named
scripts/build.sh

# Start a new plugin
scripts/new.sh my-plugin "My Plugin"
```

CI runs the same steps, then validates each plugin with the official `openidea-plugin check`.

### Releasing a plugin

Plugins are signed with the publisher key of `wjw-gavin`. The key lives in the
`OPENIDEA_PUBLISHER_KEY` Actions secret (keep an offline copy: a lost key can't be recovered,
only replaced).

1. Bump `version` (and `change-notes`) in `plugins/<name>/plugin.toml`, and `version` in its
   `Cargo.toml`; commit and push.
2. Tag and push: `git tag <name>-v<version> && git push origin <name>-v<version>`.
3. The `Release` workflow tests, builds, signs and checks the plugin, then publishes a GitHub
   release with `<id>-<version>.oiplugin` and its SHA-256. The release notes carry the
   `[[versions]]` entry for the registry.
4. Add that entry to `plugins/<id>.toml` in
   [l0ng-ai/openidea-plugins](https://github.com/l0ng-ai/openidea-plugins) by pull request. The
   marketplace picks it up within the hour of the merge.

### Updating the SDK

Change the tag of `openidea-plugin` in `Cargo.toml` and `OPENIDEA_VERSION` in
`.github/workflows/ci.yml` together, then `cargo update -p openidea-plugin`. A plugin's
`engines.openidea` names the oldest plugin API it needs; see the
[versioning guide](https://github.com/l0ng-ai/openidea/blob/main/docs/en/plugins/versioning.mdx).

## Docs

- [Plugin quickstart](https://github.com/l0ng-ai/openidea/blob/main/docs/en/plugins/quickstart.mdx)
- [Manifest](https://github.com/l0ng-ai/openidea/blob/main/docs/en/plugins/manifest.mdx) ·
  [Capabilities](https://github.com/l0ng-ai/openidea/blob/main/docs/en/plugins/capabilities.mdx) ·
  [Language features](https://github.com/l0ng-ai/openidea/blob/main/docs/en/plugins/guides/language-features.mdx)
- [Full API reference (`plugins/README.md`)](https://github.com/l0ng-ai/openidea/blob/main/plugins/README.md)

## License

[MIT](./LICENSE)
