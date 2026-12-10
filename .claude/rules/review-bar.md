---
paths:
  - "plugins/**"
---

# The bar a plugin has to clear in registry review

npm-version-hover took three rounds to get listed
([l0ng-ai/openidea-plugins#613](https://github.com/l0ng-ai/openidea-plugins/pull/613)). Each
round, the maintainer did all of the following:

- Read the whole source, with the most attention on:
  - network and capabilities;
  - the cache;
  - permissions;
  - lookups of installed files;
  - Markdown rendering.
- Ran our tests offline in an isolated container, with the pinned SDK and locked
  dependencies.
- Added their own regression tests, which call the real renderer (`render()`) with
  crafted registry data.
- Checked the release itself:
  - the public Release workflow and the tag;
  - the package's SHA-256;
  - its signature against the registered publisher key;
  - the static payload;
  - API compatibility, using the official `openidea-plugin` CLI.

Overlap with an existing plugin is allowed. Describe the difference neutrally.

The two blocking (P2) findings had the same shape: the plugin accepted an input,
classified it, and gave the wrong answer.

- Partial ranges such as `1`, `1.2`, `~1` and `^0` were padded into exact versions.
- Prerelease identifiers were compared as one string, so `beta.10` sorted before `beta.2`.

The maintainer accepted either kind of fix: match the reference semantics exactly, or
decline the input and fall back to a neutral answer. Each round cost a release and about
an hour of review.

## So, before a release

- When the plugin interprets something by another tool's rules (semver, npm and `.npmrc`,
  file formats), it must agree with that tool's reference implementation. If it can't,
  leave the input unclassified.
  - Prove the agreement with a generated differential test against the reference, not a
    handful of hand-picked cases. See the `pre-release-review` skill.
  - Parse as strictly as the reference: whatever it rejects, reject too.
- Regression tests go through the public path: `render()`, or the provider itself. When a
  reviewer gave cases, use their exact inputs.
- Treat text from the network or from project files as untrusted when it goes into
  Markdown:
  - escape it;
  - collapse it to one line, and don't let it start a list or a heading;
  - make sure no backtick in it can end inline code early;
  - accept only `http(s)` links that contain no Markdown-breaking characters;
  - when cutting it short, end with an ellipsis.
- Strip credentials (`https://user:pass@host`) from any URL before it is shown or stored.
- A failing or slow host must not hold up the rest: use bounded timeouts and back off.
- Every capability needs a reason, both in `plugin.toml` and in the README. The README
  also says what is not supported.
