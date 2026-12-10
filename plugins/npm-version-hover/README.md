# npm Version Hover

Hover a dependency's name or version in `package.json` to see, like VS Code:

- the latest version and the package description;
- whether your range already allows it, and the size of the update (major / minor / patch);
- the version installed in `node_modules`;
- links to the homepage and npm.

Nothing else is drawn in the editor: no end-of-line labels, no warnings. Updating
stays your call.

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
   search Settings for *Private registry*). The Settings entry on the plugin's details
   page only lists the page; it isn't a link.
2. Set **Private registry** to the registry URL from `.npmrc` (or just its host, such as
   `npm.acme.example`).
3. Apply, and approve the host in the dialog that follows.

Until then, hovering a package of that registry tells you which host to set. The
optional permission `net:setting:privateRegistry` must be allowed (it can be ticked when
installing, or later under the plugin's permissions in **Settings › Plugins ›
Installed**); without it the approval fails. The
setting holds one host at a time; changing it asks for approval again. A value that
didn't come through the Settings page (a hand-edited or project settings file) shows
as pending under the plugin's permissions, with an **Approve** button.

Limits:

- `~/.npmrc` is not read: reading outside the project needs a high-risk permission.
  Put the registry lines in the project's `.npmrc`.
- No authentication: registries that need a login to read package metadata are not
  supported. Registries behind a VPN work while the VPN is up.
- `${ENV_VAR}` registry URLs are ignored (the plugin can't see your environment).

## How it checks

OpenIDEA gives a hover 50 ms and has no way to update a hover once shown, so the
plugin never waits for the network while you hover. Every dependency of a
`package.json` is looked up in the background when the file is opened, focused or
saved, or when you first hover one that isn't cached yet (a file that was already
open when the plugin started). That hover says "Looking up…": hover again a moment
later; the hovered package goes first, the rest of the file follows. Answers are
kept for an hour.

Skipped: `file:`, `link:`, `workspace:`, `npm:` aliases, git and URL dependencies.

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
