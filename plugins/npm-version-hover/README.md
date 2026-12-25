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

Each file is read line by line the way npm reads it (comments, quotes, escapes, the
`scope` setting); checked against npm's own `ini` parser and registry choice. Where a
line sets a registry the plugin can't work out, it doesn't guess: that package is not
looked up, and its hover says so, rather than asked on a registry the line didn't name.

With more than one `.npmrc` on the way from the project root to the `package.json`, the
one nearer the `package.json` wins, key by key. That is the plugin's own rule, and the
package managers differ here: npm reads one `.npmrc` per project (in a workspace, the
root's), pnpm the workspace's and the package's. For the packages of a workspace, keep
the registry lines in the root `.npmrc` and they all agree. A nested package that isn't
part of the workspace is a project of its own to npm, which then reads only the `.npmrc`
next to it; the plugin still applies the root's.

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
  Put the registry lines in the project's `.npmrc`. Until then, what only `~/.npmrc`
  sets (a scope's registry, or a mirror as the default `registry`) isn't seen, and those
  packages are asked on the public registry. The same goes for a `.npmrc` above the
  folder you opened: open the workspace root (as well, if you like: a package open as a
  project inside its open workspace gets the workspace's `.npmrc` too).
- No authentication: registries that need a login to read package metadata are not
  supported. Registries behind a VPN work while the VPN is up.
- A registry set through an environment variable (`${NPM_REGISTRY}`) can't be read: the
  plugin can't see your environment. The packages it covers are not looked up. The same
  goes for a registry value that isn't a plain `http(s)` URL: one with a query or a
  `..` in it, say, or an IPv6 address other than `[::1]`. A host, a port, a path and an
  address like `10.0.0.5` are all fine.
- Nothing in the project is looked up when a `.npmrc` has a line the plugin can't follow
  the way npm does: a `[section]` header, a key built from an environment variable
  (other than a `//host/:_authToken` line), or `userconfig`, `globalconfig` or `prefix`,
  which point npm at another config file. A few rare forms do the same, such as `null`
  or a JSON value in quotes under a key that has a dot in it. Nor is anything looked up
  when a `.npmrc` is there but can't be read: it isn't UTF-8 text, is a link out of the
  project, or is larger than 256 KiB.
- A `package.json` outside the open project is not looked up: the plugin reads `.npmrc`
  through the project.
- Registries are asked over HTTPS; plain `http://` only on this machine (`localhost`).
- Yarn 2+ reads scopes from `.yarnrc.yml`, which the plugin doesn't; npm and pnpm use
  `.npmrc`. Recent pnpm also takes registries from `pnpm-workspace.yaml` (a `registries`
  or `registry` key), over `.npmrc`; npm and older pnpm don't. With such a key in that
  file the plugin can't tell which registry is meant, and nothing in the project is
  looked up. Keep the registries in `.npmrc`, which every npm and pnpm reads.
- The registry has to answer `GET /<name>/latest`, as npmjs and Artifactory do.

## How it checks

OpenIDEA gives a hover 50 ms and has no way to update a hover once shown, so the
plugin never waits for the network while you hover. Every dependency of a
`package.json` is looked up in the background when the file is opened, focused or
saved, or when you first hover one that isn't cached yet (a file that was already
open when the plugin started). That hover says "Looking up…": hover again a moment
later; the hovered package goes first, the rest of the file follows. Answers are
kept for an hour. When a registry doesn't answer, or says it is overloaded, it is left
alone for a minute so the rest keep working. When it refuses one package (HTTP 403, an
answer that isn't JSON), only that package waits. Three different packages refused in a
row with no answer in between, and the registry is left alone for a minute as well: one
that wants a login gets a few requests, not one for every dependency. A package whose
lookup failed is asked after the others the next time, so it doesn't keep them waiting.

Ranges are read the way npm reads them, partial ones (`1`, `1.2`, `^0`, `1.x`) and
prereleases included; checked against npm's own `semver`. A range it doesn't model
(`*`, `^1 || ^2`, `>=1 <2`, `1.0.0 - 2.0.0`) is shown as declared, without a verdict.
The installed version comes from the nearest `node_modules`, up to the project root,
where workspaces put it.

Skipped: `file:`, `link:`, `workspace:`, `npm:` aliases, git and URL dependencies, and
what npm takes for a folder or an archive in the project (`..`, `lib-1.0.0.tgz`).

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
hover. When the message names HTTP 401 or 403, the registry wants a login to read
package metadata, which isn't supported. The same goes for "the registry sends the
request on to" another host: that is a redirect, usually to a login page, and the plugin
may only contact the host you approved. A refusal of one package doesn't stop the others
on that registry; "3 packages in a row failed there" is what a package says that wasn't
asked itself because of them.

**A hover says "Not looked up: the project sets this package's registry in a way the plugin can't read".**
`.npmrc` names a registry for this package, but not as a plain URL: through an
environment variable (`@acme:registry=${ACME_REGISTRY}`), for example. npm would ask
that registry; the plugin can't tell which one it is, and asking the public registry
instead would send it the name of a private package. Write the URL out in the project's
`.npmrc`. If every package says this, see the limits above: a `[section]` header, a key
built from an environment variable, a line such as `userconfig=`, a `.npmrc` that can't
be read, or registries in `pnpm-workspace.yaml` switch lookups off for the project.

**A hover says "Not looked up: this file is outside the open project".**
The plugin reads `.npmrc` through the project, so for a `package.json` opened on its own
it can't tell where the packages come from. Open its folder as a project.

**A scoped package says "Not found on registry.npmjs.org".**
If the scope is private, its registry is probably set in `~/.npmrc`, or in a `.npmrc`
above the folder you opened; the plugin reads neither. Add the `@scope:registry=…` line
to the project's `.npmrc`.

**It says `.npmrc` names the registry over plain `http://`.**
The plugin only asks registries over HTTPS, or on this machine. Use the registry's
`https://` address if it has one.

## Permissions

| Permission                    | Why                                                                 |
| ----------------------------- | ------------------------------------------------------------------- |
| `project.read`                | Read `package.json`, `.npmrc`, `pnpm-workspace.yaml` and `node_modules/<name>/package.json` |
| `events`                      | Look up versions when a `package.json` is opened, focused or saved  |
| `storage`                     | Remember each package's latest version for an hour                  |
| `net:registry.npmjs.org`      | Ask the public npm registry                                         |
| `net:setting:privateRegistry` | Optional: ask the private registry you set and approved             |

Only package names are sent to registries.

## Credits

`src/manifest.rs` and `src/semver.rs` are adapted from
[openidea-npm-versions](https://github.com/FJB-ZA/openidea-npm-versions) (MIT).
