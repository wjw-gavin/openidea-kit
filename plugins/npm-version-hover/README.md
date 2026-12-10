# npm Version Hover

Hover a dependency's name or version in `package.json` to see, like VS Code:

- the latest version and the package description;
- whether your range already allows it, and the size of the update (major / minor / patch);
- the version installed in `node_modules`;
- links to the homepage and npm.

Nothing else is drawn in the editor: no end-of-line labels, no warnings. Updating
stays your call.

Compared with [npm Package Versions](https://github.com/FJB-ZA/openidea-npm-versions)
(`fjb-za.npm-versions`), which labels every dependency line with its latest version and
underlines the outdated ones, this plugin stays out of the way until you hover, as VS
Code does. It also asks the private registries your `.npmrc` names, where that plugin
asks the public npm registry. Pick whichever suits you.

```
vue · latest 3.5.47
The progressive JavaScript framework for building modern web UI.
^3.4.29 already allows 3.5.47 (minor update) · installed 3.5.12
Homepage · npm
```

## Private registries

Packages are looked up where npm would install them from: scoped registries come
from the `.npmrc` files between the project root and the `package.json`, for example

```ini
@acme:registry=https://npm.acme.example/api/npm/repo/
```

Public packages need nothing more. For a private registry (an internal Artifactory,
Nexus or Verdaccio, a mirror), the plugin needs your permission to contact its host:

1. In Settings, expand **Plugins** in the sidebar and pick **npm Version Hover** (or
   search Settings for *Private registry*).
2. Set **Private registry** to the registry URL from `.npmrc` (or just its host, such as
   `npm.acme.example`), and apply.
3. A dialog asks "Allow npm Version Hover to connect to npm.acme.example?". Click
   **Allow**: the highlighted default button is **Deny**.

Until then, hovering a package of that registry tells you which host to set. The
setting holds one host at a time; changing it asks for approval again. If it doesn't
work, see the [FAQ](#faq).

Limits:

- `~/.npmrc` is not read: reading outside the project needs a high-risk permission.
  Put the registry lines in the project's `.npmrc`.
- No authentication: registries that need a login to read package metadata are not
  supported. Registries behind a VPN work while the VPN is up.
- `${ENV_VAR}` registry URLs are ignored (the plugin can't see your environment).
- Registries are asked over HTTPS; plain `http://` only on this machine (`localhost`).
- Yarn 2+ reads scopes from `.yarnrc.yml`, which the plugin doesn't; npm and pnpm use
  `.npmrc`.
- The registry has to answer `GET /<name>/latest`, as npmjs and Artifactory do.

## How it checks

OpenIDEA gives a hover 50 ms and has no way to update a hover once shown, so the
plugin never waits for the network while you hover. Every dependency of a
`package.json` is looked up in the background when the file is opened, focused or
saved, or when you first hover one that isn't cached yet (a file that was already
open when the plugin started). That hover says "Looking up…": hover again a moment
later; the hovered package goes first, the rest of the file follows. Answers are
kept for an hour. When a registry doesn't answer, it is left alone for a minute so
the rest keep working.

Ranges are read the way npm reads them, partial ones (`1`, `1.2`, `^0`, `1.x`) and
prereleases included; checked against npm's own `semver`. A range it doesn't model
(`*`, `^1 || ^2`, `>=1 <2`, `1.0.0 - 2.0.0`) is shown as declared, without a verdict.
The installed version comes from the nearest `node_modules`, up to the project root,
where workspaces put it.

Skipped: `file:`, `link:`, `workspace:`, `npm:` aliases, git and URL dependencies.

## FAQ

**I set Private registry, but the hover still says the plugin may not contact it.**
The host is set but not approved: the dialog was closed or answered with **Deny**, its
default button. Open **Settings › Plugins › Installed › npm Version Hover**. Under
Permissions, the `net:setting:privateRegistry` row says the setting now holds your host
and has an **Approve** button: click it. A value that didn't come through the Settings
page (a hand-edited or project settings file) waits there too.

**Approving fails, or there's no Approve button.**
The optional permission `net:setting:privateRegistry` is off. Tick it under the plugin's
Permissions in **Settings › Plugins › Installed** (or when installing), then approve the
host.

**The Settings entry on the plugin's page does nothing. Where is the setting?**
That entry only lists the plugin's settings page. The page is in the Settings sidebar,
under **Plugins › npm Version Hover**; or search Settings for *Private registry*.

**A hover says "Looking up the latest version… hover again in a moment".**
A registry takes longer than the 50 ms a hover gets, and OpenIDEA can't update a hover
once it's shown. Hover again a second later. You see it on the first hover in a file
that was already open when the plugin started; the rest of the file is then looked up
in the background.

**A private package says "Couldn't look it up on … Trying again in a minute".**
The registry didn't answer. For an internal registry, check the VPN. The plugin leaves
that registry alone for a minute, then tries again on the next open, focus, save or
hover. Registries that need a login to read package metadata aren't supported.

**It says `.npmrc` names the registry over plain `http://`.**
The plugin only asks registries over HTTPS, or on this machine. Use the registry's
`https://` address if it has one.

## Permissions

| Permission                    | Why                                                                 |
| ----------------------------- | ------------------------------------------------------------------- |
| `project.read`                | Read `package.json`, `.npmrc` and `node_modules/<name>/package.json` |
| `events`                      | Look up versions when a `package.json` is opened, focused or saved  |
| `storage`                     | Remember each package's latest version for an hour                  |
| `net:registry.npmjs.org`      | Ask the public npm registry                                         |
| `net:setting:privateRegistry` | Optional: ask the private registry you set and approved             |

Only package names are sent to registries.

## Credits

`src/manifest.rs` and `src/semver.rs` are adapted from
[openidea-npm-versions](https://github.com/FJB-ZA/openidea-npm-versions) (MIT).
