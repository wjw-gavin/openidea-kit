# openidea-kit

[简体中文](./README.zh-CN.md) | English

Plugins for [OpenIDEA](https://github.com/l0ng-ai/openidea), written in Rust and compiled
to sandboxed WebAssembly components — managed as a Cargo workspace monorepo.

## Plugins

| Plugin                                           | Description                                                                                                |
| ------------------------------------------------ | ---------------------------------------------------------------------------------------------------------- |
| [npm Version Hover](./plugins/npm-version-hover) | Hover a dependency in `package.json` for its latest version, like VS Code; private registries via `.npmrc` |

## Install

The plugins aren't on the marketplace yet. Build one and link it:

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
