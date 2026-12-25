---
name: pre-release-review
description: Review a plugin in this repo the way the openidea-plugins registry maintainer does, before tagging a release or after a registry review comes back. Covers a full-source read, differential tests against the reference implementation, untrusted-text and failure-path checks, docs, and an end-to-end test in the IDE.
---

# Pre-release review

The goal is that the registry maintainer finds nothing. `.claude/rules/review-bar.md`
explains what they check and why this matters.

1. **Read.** Diff against the last release (`git diff <name>-v<previous>..`). For each
   changed path, also read the code around it: providers, network, cache, permissions,
   file lookups and rendering.
2. **Reference semantics.** List every input the plugin interprets by another tool's rules:
   version ranges, config files, URLs. For each one, name the reference implementation and
   run a differential test against it (see below). Fix every mismatch, either by matching
   the reference or by declining the input.
3. **Untrusted text.** Follow each value from the network or from project files to the
   Markdown or UI it ends up in. Check:
   - escaping;
   - that it stays on one line and can't start a list or a heading;
   - backticks inside inline code;
   - links;
   - cutting long text, with an ellipsis.
4. **Failure paths.** Each of these must give a clear message and must not block other
   work:
   - the host is unreachable, or slow;
   - the host answers 404, or 401/403;
   - the response is invalid JSON;
   - the registry is plain `http://`;
   - a URL contains credentials;
   - the file starts with a byte order mark;
   - `node_modules` is missing;
   - the project is a monorepo or uses workspaces.
5. **Tests.** Regression tests go through the rendering path. Run
   `cargo fmt --all --check`, then
   `cargo clippy --workspace --all-targets -- -D warnings`, then `cargo test --workspace`.
   The tests must not use the network.
6. **Docs.** Check that all of these match the behaviour:
   - the plugin README: what it does, why it needs each capability, its limits, the FAQ;
   - `plugin.toml`: the description, capability reasons and change-notes;
   - the root `README.md` and `README.zh-CN.md`.
7. **In the IDE.** Build and install it: link it, or use an unsigned package to test the
   permission flow (see `.claude/rules/openidea-platform.md`). Then have the owner try the
   real cases:
   - the first hover after the plugin starts;
   - a private registry, before and after approval;
   - the VPN off, with a package that was never looked up. Packages looked up earlier keep
     answering from the cache; that is by design.

   Afterwards the plugin's statistics should show no errors and no late calls. Don't tag
   a release until the owner says this test passed.

## Differential test against npm's semver

- `semver-diff/gen.js` uses the semver package that npm itself runs. It generates
  thousands of range strings and versions, including malformed ones, and records for each:
  - whether npm accepts the version or range;
  - how pairs of versions order;
  - `satisfies` for each range and version;
  - `minVersion` for each range.
- `semver-diff/differential.rs` is an `#[ignore]`d test module. It checks
  `Version::parse`, `Ord`, `Spec::parse`, `Spec::base` and `Spec::allows` against those
  records.

```sh
SEMVER="$(npm root -g)/npm/node_modules/semver"   # the semver npm itself runs
OUT=<scratchpad>/semver-cases.json
node .claude/skills/pre-release-review/semver-diff/gen.js "$SEMVER" "$OUT"
cat .claude/skills/pre-release-review/semver-diff/differential.rs \
  >> plugins/npm-version-hover/src/semver.rs                     # temporary
SEMVER_CASES="$OUT" cargo test -q -p npm-version-hover --lib against_node_semver \
  -- --ignored --nocapture
```

The test should print `0 problems`. The only valid npm ranges that stay unclassified are
the `*`, `x` and `1.x.3` forms; they fall back to "Declared …". Before committing, remove
the appended module, which sits between its `TEMP-DIFF` markers, and delete the case
file. When the parser learns a new form, extend the generator.

Other reference libraries follow the same pattern: generate cases with the reference,
compare them in a throwaway Rust test, and never commit the generated cases.
