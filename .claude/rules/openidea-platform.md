---
paths:
  - "plugins/**"
  - "scripts/**"
---

# The OpenIDEA plugin host: what it allows

These facts were learned on OpenIDEA 0.1.59 (plugin API 1.22). The SDK's cargo checkout
under `~/.cargo/git/checkouts/openidea-*/` holds the whole OpenIDEA repo. That includes
`docs/en/plugins/`, `sdk/rust/openidea-plugin/src/` (with the mock host in `mock.rs`) and
the frontend. Search it before guessing.

## Providers

- Editor providers (hover, completion and the like) have 50 ms. Later results are dropped
  and counted as slow calls in the plugin's statistics, and the call is interrupted at
  500 ms. Never touch the network in a provider: fetch on events and answer from storage.
- A hover can't be updated or refreshed once it is shown. On a cache miss, return a short
  "Looking up…" and queue the work; the user hovers again.
- Links in hover Markdown can't run commands. `hover-actions` are buttons at the line edge,
  not inside the hover.
- A file that was already open when the plugin started sends no `file-opened` event. Treat
  the first provider call for such a file as the trigger.

## Network and timers

- `host::fetch` blocks the plugin, and `fetch_stream` also waits for the response headers,
  so requests can't run concurrently. Providers wait while a batch runs, so:
  - keep batches short: stop starting new requests after about 1 s;
  - back off a host that fails: an unreachable internal host costs the full timeout on
    every request.
- `net:<host>` allows HTTPS to that host on any port. Plain HTTP is allowed only to
  loopback.
- `host::schedule(id, ms)` sets a one-shot timer that fires `Event::Timer`:
  - delay between 250 ms and 24 h;
  - at most 16 pending;
  - setting the same id again replaces the timer.

## Settings and permissions

- `net:setting:<key>` takes the host from the setting's value; a bare host or a URL both
  work. Applying the setting asks "Allow … to connect to …?", and **Deny is the highlighted
  default button**.
  - A denied host shows as pending, with an **Approve** button, under the plugin's
    Permissions.
  - Approving needs the optional capability turned on, and it restarts the plugin.
  - Say all this in the plugin's hints and README.
- A plugin's settings page is under **Plugins** in the Settings sidebar, and Settings search
  finds it. The "Settings" entry on the plugin's details page is not a link, so point users
  to the sidebar.
- Reading outside the project (for example `~/.npmrc`) needs a high-risk capability. Avoid
  it.

## Installing a build to try it

- `scripts/link.sh <name>` links the build for development. It reloads after every build.
  The IDE loads installed packages first and ignores a linked folder with the same id, so
  linking does nothing while the plugin is installed from the marketplace.
- The IDE refuses a signed package whose publisher is not yet in the market index
  ("unknown publisher"). To try the real install and permission flow before the listing,
  or a new build of a plugin that is already installed:
  1. Copy the package folder without `SIGNATURE.json`: `plugin.toml`, `README.md`,
     `LICENSE`, `icon.svg`, `settings.schema.json` and `dist/plugin.wasm`. Keep the copy
     under the repo's `dist/`, which git ignores.
  2. Use the gear menu › **Install Plugin from Package File…** and pick the copy's
     `plugin.toml`. The dialog warns that the package is unsigned.

  Over an installed version this is an update (tried from 0.1.2 to 0.1.3).
- Plugin data on macOS:
  - `~/Library/Application Support/ai.l0ng.openidea/plugins/` holds `grants.json`,
    `links.json`, and `.data/<id>/storage/` (the data behind `host::storage`).
  - Settings are in `~/Library/Application Support/ai.l0ng.openidea/settings.toml`.
  - Edit `grants.json` and `links.json` only while the IDE is closed.

## Tests

Unit tests run natively against the SDK's mock host (`openidea_plugin::mock`). Its project
root is `/project`, and `on_fetch` stubs the network. Tests must never reach the network:
the registry maintainer runs them offline.
