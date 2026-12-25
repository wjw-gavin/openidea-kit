//! Registry lines of `.npmrc` files: `registry=` and `@scope:registry=`.
//!
//! npm reads these files with its `ini` package, and `top_level` follows that
//! parser line by line: comments, quotes, escapes, lists. Where it can't
//! follow, it says so instead of guessing. A package whose registry is in
//! doubt is not looked up, so its name doesn't go to a registry the files
//! didn't name. `~/.npmrc` is out of reach: what only it sets is not seen.

use std::collections::HashMap;

pub const DEFAULT_REGISTRY: &str = "https://registry.npmjs.org/";

/// Where a package comes from, as far as the project's `.npmrc` files say.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Source<'a> {
    Registry(&'a str),
    /// A registry is set, but not one the plugin can work out.
    Unreadable,
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum Setting {
    Url(String),
    Unreadable,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Registries {
    default: Option<Setting>,
    scopes: HashMap<String, Setting>,
    /// npm's `scope` setting: a package without a registry for its own scope
    /// comes from this scope's.
    fallback: Option<Value>,
    /// A file had a line that could set any key (see `merge`), or couldn't
    /// be read at all.
    unreadable: bool,
}

/// What `ini` makes of a top-level key.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Value {
    Text(String),
    /// Not a string, or one the plugin declines to work out: a bare key,
    /// `true`, a list, a quoted value that may be JSON.
    Other,
}

/// Whitespace as JavaScript's `trim` and `\s` see it, which is what `ini` uses.
fn js_space(c: char) -> bool {
    (c.is_whitespace() && c != '\u{85}') || c == '\u{feff}'
}

/// A number as `JSON.parse` takes it: `-0`, `12`, `1.5`, `1e3`.
fn json_number(text: &str) -> bool {
    let digits = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit());
    let text = text.strip_prefix('-').unwrap_or(text);
    let (mantissa, exponent) = match text.split_once(['e', 'E']) {
        Some((mantissa, exponent)) => (mantissa, Some(exponent)),
        None => (text, None),
    };
    let (whole, fraction) = match mantissa.split_once('.') {
        Some((whole, fraction)) => (whole, Some(fraction)),
        None => (mantissa, None),
    };
    digits(whole)
        && (whole == "0" || !whole.starts_with('0'))
        && fraction.is_none_or(digits)
        && exponent.is_none_or(|e| digits(e.strip_prefix(['+', '-']).unwrap_or(e)))
}

/// `ini`'s `unsafe`: trims, takes the quotes off, and stops at an unescaped
/// `;` or `#`. `None` where `ini` hands the text to `JSON.parse` and the
/// outcome isn't plainly the text itself.
fn unquote(raw: &str) -> Option<String> {
    let val = raw.trim_matches(js_space);
    if val.starts_with('"') && val.ends_with('"') {
        // `JSON.parse` of a string without escapes gives what is between the quotes.
        let inner = val.strip_prefix('"')?.strip_suffix('"')?;
        let plain = !inner.chars().any(|c| c == '"' || c == '\\' || c < ' ');
        return plain.then(|| inner.to_string());
    }
    if val.starts_with('\'') && val.ends_with('\'') {
        let inner = if val.len() < 2 {
            ""
        } else {
            &val[1..val.len() - 1]
        };
        // `JSON.parse` is tried on the inside and its result kept if it works.
        // These three come out like the bare words, which `ini` converts too.
        let json = inner.trim_matches([' ', '\t']);
        if matches!(json, "true" | "false" | "null") {
            return Some(json.to_string());
        }
        // Text that is no JSON value stays as it is: `'npm_…'`, a token.
        let json_like = json.starts_with(['"', '{', '[']) || json_number(json);
        return (!json_like).then(|| inner.to_string());
    }
    let mut out = String::new();
    let mut escaped = false;
    for c in val.chars() {
        if escaped {
            if !"\\;#".contains(c) {
                out.push('\\');
            }
            out.push(c);
            escaped = false;
        } else if c == ';' || c == '#' {
            break;
        } else if c == '\\' {
            escaped = true;
        } else {
            out.push(c);
        }
    }
    if escaped {
        out.push('\\');
    }
    Some(out.trim_matches(js_space).to_string())
}

/// The top-level keys of an ini file as npm's parser sets them, each with its
/// last value. `None` when a line could set a key the plugin can't name: a
/// `[section]`, or a quoted key it declines.
fn top_level(text: &str) -> Option<Vec<(String, Value)>> {
    enum Slot {
        One(Value),
        List,
    }
    let mut keys: Vec<(String, Slot)> = Vec::new();
    // Where each key is in `keys`, so a file of many keys is still one pass.
    let mut seen: HashMap<String, usize> = HashMap::new();
    for line in text.split(['\r', '\n']) {
        let content = line.trim_start_matches(js_space);
        if content.is_empty() || content.starts_with([';', '#']) {
            continue;
        }
        if let Some(rest) = line.strip_prefix('[')
            && let Some((_, after)) = rest.split_once(']')
            && after.chars().all(js_space)
        {
            // A section nests every later key, and its name can replace a
            // top-level key.
            return None;
        }
        let (key, value) = match line.split_once('=') {
            // `ini` skips a line that starts with `=`, and one with a line
            // separator in its value.
            Some(("", _)) => continue,
            Some((_, value)) if value.contains(['\u{2028}', '\u{2029}']) => continue,
            Some((key, value)) => (key, Some(value)),
            None => (line, None),
        };
        // `ini` throws on a key that is JSON's `null`: npm can't load the file.
        let inside = key.trim_matches(js_space).strip_prefix('\'');
        let inside = inside.and_then(|rest| rest.strip_suffix('\''));
        if inside.is_some_and(|json| json.trim_matches([' ', '\t']) == "null") {
            return None;
        }
        let key = unquote(key)?;
        let (key, list) = match key.strip_suffix("[]") {
            Some(name) if !name.is_empty() => (name.to_string(), true),
            _ => (key, false),
        };
        if key == "__proto__" {
            continue;
        }
        let value = value.map(unquote);
        // A quoted value the plugin declines may be any JSON: a list, an
        // object, `null`.
        let json = matches!(value, Some(None));
        if key.contains('.') && (json || value == Some(Some("null".into()))) {
            // `ini` files a dotted key under its first part when the value
            // is `null` or an object.
            return None;
        }
        let value = match value {
            Some(Some(text)) if !matches!(text.as_str(), "true" | "false" | "null") => {
                Value::Text(text)
            }
            _ => Value::Other,
        };
        let slot = match seen.get(&key) {
            // Once a list, always a list: `ini` appends later plain values.
            Some(&at) if matches!(keys[at].1, Slot::List) => Slot::List,
            _ if list || json => Slot::List,
            _ => Slot::One(value),
        };
        match seen.get(&key) {
            Some(&at) => keys[at].1 = slot,
            None => {
                seen.insert(key.clone(), keys.len());
                keys.push((key, slot));
            }
        }
    }
    let value = |slot| match slot {
        Slot::One(value) => value,
        Slot::List => Value::Other,
    };
    Some(keys.into_iter().map(|(k, slot)| (k, value(slot))).collect())
}

/// The host of a registry URL, as a URL parser would give it back: lower
/// case, without the scheme's own port. `None` for a host a parser rewrites
/// (an address in octal or hex, a name that isn't ASCII) or refuses.
fn plain_host(authority: &str, scheme: &str) -> Option<String> {
    const LOOPBACK_V6: &str = "[::1]";
    let (name, port) = match authority.strip_prefix(LOOPBACK_V6) {
        Some("") => (LOOPBACK_V6, None),
        Some(rest) => (LOOPBACK_V6, Some(rest.strip_prefix(':')?)),
        None => match authority.split_once(':') {
            Some((name, port)) => (name, Some(port)),
            None => (authority, None),
        },
    };
    if name != LOOPBACK_V6 {
        let labels: Vec<&str> = name.split('.').collect();
        let label = |l: &&str| {
            (1..=63).contains(&l.len())
                && l.chars()
                    .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
        };
        if name.len() > 253 || !labels.iter().all(label) {
            return None;
        }
        // A name that ends in a number is an IPv4 address to a parser, which
        // also reads `010` as octal and `127.1` as `127.0.0.1`.
        if labels.last()?.starts_with(|c: char| c.is_ascii_digit()) {
            let part = |l: &&str| l.parse::<u8>().is_ok_and(|n| n.to_string() == **l);
            if labels.len() != 4 || !labels.iter().all(part) {
                return None;
            }
        }
    }
    let name = name.to_ascii_lowercase();
    let Some(port) = port else {
        return Some(name);
    };
    if port.starts_with('0') || !port.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let port: u16 = port.parse().ok()?;
    let default = if scheme == "https" { 443 } else { 80 };
    Some(if port == default {
        name
    } else {
        format!("{name}:{port}")
    })
}

/// A registry URL the plugin can ask and show: `http(s)`, without credentials,
/// ending in a slash. `None` for anything else: `${VAR}`, which comes from an
/// environment the plugin can't see, and whatever a URL parser could read
/// differently from how it is written (a query, a backslash, `..`).
fn normalize(url: &str) -> Option<String> {
    let (scheme, rest) = url.split_once("://")?;
    // A parser ends the host at `?`, `#` or `\`, wherever they are.
    if !matches!(scheme, "https" | "http") || url.contains("${") || url.contains(['?', '#', '\\']) {
        return None;
    }
    let (authority, path) = rest.split_once('/').unwrap_or((rest, ""));
    // The plugin doesn't log in: credentials in the URL must not reach the
    // hover, the log or the cache keys.
    let host = authority
        .rsplit_once('@')
        .map_or(authority, |(_, host)| host);
    let host = plain_host(host, scheme)?;
    // The host is shown in hovers and the path is requested as written:
    // neither may hold what could break out of Markdown or of the URL.
    let plain = |c: char| c.is_ascii_alphanumeric() || "-._~!$&*+,;=:@%".contains(c);
    let odd = |part: &str| matches!(part, "." | "..") || !part.chars().all(plain);
    if path.split('/').any(odd) || path.to_ascii_lowercase().contains("%2e") {
        return None;
    }
    // npm takes every slash off the end before it adds the package's path.
    let path = path.trim_end_matches('/');
    let slash = if path.is_empty() { "" } else { "/" };
    Some(format!("{scheme}://{host}/{path}{slash}"))
}

/// Whether a `pnpm-workspace.yaml` has `registries` or `registry` as a key,
/// in block or flow style, quoted or not. This is no YAML parser: a line that
/// only looks like it counts as well.
pub fn pnpm_names_registries(yaml: &str) -> bool {
    let key = |line: &str, word: &str| {
        line.match_indices(word).any(|(at, _)| {
            let before = line[..at].chars().next_back();
            let after = line[at + word.len()..].trim_start_matches(['"', '\'']);
            before.is_none_or(|c| c.is_whitespace() || "{,\"'".contains(c))
                && after.trim_start().starts_with(':')
        })
    };
    yaml.split(['\r', '\n'])
        .filter(|line| !line.trim_start().starts_with('#'))
        .any(|line| key(line, "registries") || key(line, "registry"))
}

impl Registries {
    /// A file that exists but can't be read may set any key.
    pub fn unreadable_file(&mut self) {
        self.unreadable = true;
    }

    /// Adds one file. Later calls override earlier ones key by key, so read
    /// from the outermost file to the innermost.
    pub fn merge(&mut self, text: &str) {
        let Some(keys) = top_level(text) else {
            self.unreadable = true;
            return;
        };
        for (key, value) in keys {
            // npm fills `${VAR}` in a key from the environment, so such a key
            // could be any setting. A `//host/:_authToken` line can't turn
            // into a registry key.
            if key.contains("${") {
                self.unreadable |= !key.starts_with("//");
                continue;
            }
            // These name another config file, which npm then reads as well.
            if matches!(key.as_str(), "userconfig" | "globalconfig" | "prefix") {
                self.unreadable = true;
                continue;
            }
            // npm trims a value once more after `ini`, quotes gone.
            let value = match value {
                Value::Text(text) => Value::Text(text.trim_matches(js_space).to_string()),
                other => other,
            };
            let setting = match &value {
                Value::Text(url) => normalize(url).map_or(Setting::Unreadable, Setting::Url),
                Value::Other => Setting::Unreadable,
            };
            if key == "registry" {
                self.default = Some(setting);
            } else if key == "scope" {
                self.fallback = match value {
                    Value::Text(scope) if scope.is_empty() => None,
                    Value::Text(scope) if scope.contains("${") => Some(Value::Other),
                    value => Some(value),
                };
            } else if let Some(scope) = key.strip_suffix(":registry").filter(|s| s.starts_with('@'))
            {
                // npm falls back to the default registry for a scope set to nothing.
                if value == Value::Text(String::new()) {
                    self.scopes.remove(scope);
                } else {
                    self.scopes.insert(scope.to_string(), setting);
                }
            }
        }
    }

    pub fn for_package(&self, name: &str) -> Source<'_> {
        if self.unreadable {
            return Source::Unreadable;
        }
        let own = name
            .starts_with('@')
            .then(|| name.split('/').next())
            .flatten()
            .and_then(|scope| self.scopes.get(scope));
        let setting = match (own, &self.fallback) {
            (Some(own), _) => Some(own),
            (None, None) => None,
            (None, Some(Value::Text(scope))) if scope.starts_with('@') => self.scopes.get(scope),
            (None, Some(Value::Text(scope))) => self.scopes.get(&format!("@{scope}")),
            (None, Some(Value::Other)) => return Source::Unreadable,
        };
        match setting.or(self.default.as_ref()) {
            Some(Setting::Url(url)) => Source::Registry(url),
            Some(Setting::Unreadable) => Source::Unreadable,
            None => Source::Registry(DEFAULT_REGISTRY),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ACME: &str = "https://npm.acme.test/api/npm/repo/";

    fn from(files: &[&str]) -> Registries {
        let mut registries = Registries::default();
        for file in files {
            registries.merge(file);
        }
        registries
    }

    #[test]
    fn scoped_registries_win_over_the_default() {
        let mut r = from(&[
            "@acme:registry=https://npm.acme.test/api/npm/repo\nstrict-ssl=false\n# registry=https://ignored/\n",
        ]);
        assert_eq!(r.for_package("@acme/ui"), Source::Registry(ACME));
        assert_eq!(r.for_package("vue"), Source::Registry(DEFAULT_REGISTRY));
        assert_eq!(
            r.for_package("@vitejs/plugin-vue"),
            Source::Registry(DEFAULT_REGISTRY)
        );
        r.merge("registry = https://mirror.example.com\n@corp:registry=https://me:s3cret@npm.corp.test/repo\n");
        assert_eq!(
            r.for_package("@corp/x"),
            Source::Registry("https://npm.corp.test/repo/")
        );
        assert_eq!(
            r.for_package("vue"),
            Source::Registry("https://mirror.example.com/")
        );
        assert_eq!(r.for_package("@acme/ui"), Source::Registry(ACME));
    }

    #[test]
    fn lines_are_read_the_way_npm_reads_them() {
        for (line, why) in [
            (
                "@acme:registry=https://npm.acme.test/api/npm/repo/ ; internal",
                "a comment after the value",
            ),
            (
                "@acme:registry=https://npm.acme.test/api/npm/repo/ # internal",
                "a # comment after the value",
            ),
            (
                "@acme:registry='https://npm.acme.test/api/npm/repo/'",
                "single quotes",
            ),
            (
                "@acme:registry = \"https://npm.acme.test/api/npm/repo/\"",
                "double quotes",
            ),
            (
                "\u{feff}@acme:registry=https://npm.acme.test/api/npm/repo/",
                "a byte order mark",
            ),
            (
                "'@acme:registry'=https://npm.acme.test/api/npm/repo/\r\n",
                "a quoted key",
            ),
        ] {
            assert_eq!(
                from(&[line]).for_package("@acme/ui"),
                Source::Registry(ACME),
                "{why}"
            );
        }
        assert_eq!(
            from(&["registry=https://npm.acme.test/a\\;b"]).for_package("vue"),
            Source::Registry("https://npm.acme.test/a;b/"),
            "an escaped ; is part of the value"
        );
    }

    /// The expected values are what `ini.parse` returns for each file; the
    /// differential test in the pre-release-review skill covers thousands more.
    #[test]
    fn keys_and_values_come_out_as_ini_parses_them() {
        let text = |value: &str| Value::Text(value.into());
        for (file, expected) in [
            ("a=b ; c", Some(vec![("a", text("b"))])),
            ("a=b\\;c", Some(vec![("a", text("b;c"))])),
            ("a = 'x' ; c", Some(vec![("a", text("'x'"))])),
            ("a='x'", Some(vec![("a", text("x"))])),
            ("a=\"x\"", Some(vec![("a", text("x"))])),
            ("a='", Some(vec![("a", text(""))])),
            ("a=", Some(vec![("a", text(""))])),
            ("a==b", Some(vec![("a", text("=b"))])),
            ("a=trailing\\", Some(vec![("a", text("trailing\\"))])),
            ("'a'=1", Some(vec![("a", text("1"))])),
            ("a=1\r\na=2", Some(vec![("a", text("2"))])),
            ("\u{feff}a=b", Some(vec![("a", text("b"))])),
            ("\u{a0}a\u{a0}=\u{a0}b\u{a0}", Some(vec![("a", text("b"))])),
            // U+0085 is whitespace to Rust, not to JavaScript.
            ("\u{85}a=b", Some(vec![("\u{85}a", text("b"))])),
            ("a", Some(vec![("a", Value::Other)])),
            ("a=true", Some(vec![("a", Value::Other)])),
            ("a=\"true\"", Some(vec![("a", Value::Other)])),
            ("a=null", Some(vec![("a", Value::Other)])),
            ("a[]=1\na=2", Some(vec![("a", Value::Other)])),
            ("a='[1]'\na=2", Some(vec![("a", Value::Other)])),
            // Only a line that starts with the bracket is a section.
            (" [s]", Some(vec![("[s]", Value::Other)])),
            ("=x", Some(vec![])),
            ("a=x\u{2028}y", Some(vec![])),
            ("__proto__=x", Some(vec![])),
            ("; a=b\n# a=b\n\n", Some(vec![])),
            ("[s]", None),
            ("a=b\n[s] \nc=d", None),
            ("a.b=null", None),
            ("\"a\\u0062\"=1", None),
        ] {
            let expected = expected.map(|keys| {
                keys.into_iter()
                    .map(|(k, v)| (k.to_string(), v))
                    .collect::<Vec<_>>()
            });
            assert_eq!(top_level(file), expected, "{file:?}");
        }
        // Declined, where `ini` has the string "x": allowed, and never the other way round.
        assert_eq!(
            top_level("a='\"x\"'"),
            Some(vec![("a".to_string(), Value::Other)])
        );
    }

    /// `ini` hands what is inside single quotes to `JSON.parse` and keeps the
    /// text when that fails.
    #[test]
    fn a_value_in_single_quotes_is_json_only_when_it_parses() {
        let text = |t: &str| Value::Text(t.to_string());
        let token = "//npm.acme.test/:_authToken";
        for (file, expected) in [
            ("a='token'", Some(vec![("a", text("token"))])),
            // A token under a key with dots: this used to switch the project off.
            (
                "//npm.acme.test/:_authToken='npm_abc123'",
                Some(vec![(token, text("npm_abc123"))]),
            ),
            ("'fund'=false", Some(vec![("fund", Value::Other)])),
            ("'true'=x", Some(vec![("true", text("x"))])),
            // `ini` throws on these two.
            ("'null'=x", None),
            ("a=b\n ' null'", None),
            ("null=x", Some(vec![("null", text("x"))])),
            ("a=' true '", Some(vec![("a", Value::Other)])),
            ("a='true x'", Some(vec![("a", text("true x"))])),
            ("a='\u{a0}null'", Some(vec![("a", text("\u{a0}null"))])),
            ("a.b='null'", None),
            ("a.b='\tnull '", None),
            ("a.b='nullable'", Some(vec![("a.b", text("nullable"))])),
            ("a='123abc'", Some(vec![("a", text("123abc"))])),
            ("a='-1.5e3'", Some(vec![("a", Value::Other)])),
            ("a.b='7'", None),
        ] {
            let expected = expected.map(|keys| {
                keys.into_iter()
                    .map(|(k, v)| (k.to_string(), v))
                    .collect::<Vec<_>>()
            });
            assert_eq!(top_level(file), expected, "{file:?}");
        }
        for number in ["0", "-0", "12", "1.5", "-1.5e3", "1E+2", "0.0e-0", "10"] {
            assert!(json_number(number), "{number}");
        }
        for text in [
            "", "-", "01", "1.", ".5", "1e", "1e+", "+1", "1.5.2", "0x10", "1_0", "1 2",
            "Infinity", "١",
        ] {
            assert!(!json_number(text), "{text}");
        }
    }

    #[test]
    fn a_pnpm_workspace_file_that_names_registries_is_told_apart() {
        for yaml in [
            "registries:\n  default: https://mirror.example.com/\n",
            "packages: []\r\nregistries: {default: https://mirror.example.com/}\r\n",
            "\"registries\":\n  '@acme': https://npm.acme.test/\n",
            "'registries' :\n",
            "{packages: [], registries: {default: https://mirror.example.com/}}",
            "{\n  packages: [],\n  \"registries\":{}\n}",
            "registry: https://mirror.example.com/\n",
            // Under another key pnpm ignores it. Counted all the same.
            "catalog:\n  registry: ^1.0.0\n",
        ] {
            assert!(pnpm_names_registries(yaml), "{yaml:?}");
        }
        for yaml in [
            "",
            "packages:\n  - 'packages/*'\n",
            "# registries: in .npmrc\n  # registry: too\n",
            "registrySupportsTimeField: true\n",
            "'@acme:registry': https://npm.acme.test/\n",
            "myregistry: x\nregistry-url: y\nnpmRegistries: z\n",
            "onlyBuiltDependencies:\n  - registries\n  - registry\n",
        ] {
            assert!(!pnpm_names_registries(yaml), "{yaml:?}");
        }
    }

    #[test]
    fn registry_urls_are_kept_only_in_a_form_the_plugin_can_ask_and_show() {
        for (value, expected) in [
            ("https://npm.acme.test", Some("https://npm.acme.test/")),
            // npm takes every slash off the end before it adds the package's path.
            (
                "https://npm.acme.test/repo//",
                Some("https://npm.acme.test/repo/"),
            ),
            ("https://npm.acme.test//", Some("https://npm.acme.test/")),
            (
                "https://npm.acme.test//repo",
                Some("https://npm.acme.test//repo/"),
            ),
            (
                "https://npm_x.acme-1.test/~u/-/_x.y",
                Some("https://npm_x.acme-1.test/~u/-/_x.y/"),
            ),
            ("http://[::1]/", Some("http://[::1]/")),
            // The environment could put anything there, a host included.
            ("https://${USER}:${PASS}@npm.acme.test/", None),
            ("https://npm.acme.test/a/%2E%2E/b", None),
            ("http://[::1]x/", None),
            ("http://[::1]:x/", None),
            ("https://npm.acme.0x1f/", None),
            ("https://npm.acme.3/", None),
            (
                "https://NPM.Acme.Test/Repo",
                Some("https://npm.acme.test/Repo/"),
            ),
            ("https://npm.acme.test:443/", Some("https://npm.acme.test/")),
            ("http://npm.acme.test:80/", Some("http://npm.acme.test/")),
            (
                "https://npm.acme.test:8443/",
                Some("https://npm.acme.test:8443/"),
            ),
            ("https://10.0.0.5:4873/", Some("https://10.0.0.5:4873/")),
            ("https://a@b@npm.acme.test/", Some("https://npm.acme.test/")),
            // A URL parser finds another host in each of these than the text
            // before the first slash suggests, or rewrites the host.
            ("https://npm.acme.test?x@evil.test/", None),
            ("https://npm.acme.test#x@evil.test/", None),
            ("https://npm.acme.test\\@evil.test/", None),
            ("https://npm.acme.test/repo?x=1", None),
            ("https://npm.acme.test/repo#x", None),
            ("https://127.1/", None),
            ("https://010.0.0.1/", None),
            ("https://0x7f.0.0.1/", None),
            ("https://2130706433/", None),
            ("https://1.2.3.256/", None),
            ("https://[::ffff:7f00:1]/", None),
            ("https://[0:0:0:0:0:0:0:1]/", None),
            ("https://npm.acme.test./", None),
            ("https://npm..acme.test/", None),
            ("https://npm.acmé.test/", None),
            ("https://npm.acme.test%2eevil.test/", None),
            ("https://npm.acme.test:/", None),
            ("https://npm.acme.test:0443/", None),
            ("https://npm.acme.test:99999/", None),
            ("https://npm.acme.test:+443/", None),
            ("https://npm.acme.test/a/../b", None),
            ("https://npm.acme.test/a/./b", None),
            ("https://npm.acme.test/a/%2E%2e/b", None),
            ("https://npm.acme.test/a{b}", None),
            ("https://npm.acme.test/a|b", None),
            ("http://localhost:4873", Some("http://localhost:4873/")),
            ("http://[::1]:4873/", Some("http://[::1]:4873/")),
            (
                "https://me:s3cret@npm.acme.test/repo",
                Some("https://npm.acme.test/repo/"),
            ),
            (
                "https://me:p(ss@npm.acme.test/",
                Some("https://npm.acme.test/"),
            ),
            ("", None),
            ("npm.acme.test", None),
            ("//npm.acme.test/", None),
            ("ftp://npm.acme.test/", None),
            ("HTTPS://npm.acme.test/", None),
            ("https://", None),
            ("https:///repo", None),
            ("https://user@/repo", None),
            ("https://${HOST}/repo/", None),
            ("https://npm.acme.test/${REPO}/", None),
            ("https://npm.acme.test/a b", None),
            ("https://npm.acme.test/a`b", None),
            ("https://npm.acme.test/[x]", None),
            (
                "https://npm.acme.test/) ![p](https://track.test/p.png",
                None,
            ),
            ("https://npm.acme.test\u{2028}/", None),
        ] {
            assert_eq!(normalize(value).as_deref(), expected, "{value:?}");
        }
        let label = |len: usize| format!("https://{}.test/", "a".repeat(len));
        assert_eq!(normalize(&label(63)), Some(label(63)));
        assert_eq!(normalize(&label(64)), None, "no DNS name has such a part");
        let name = |len: usize| format!("https://{}/", &vec!["a".repeat(61); 5].join(".")[..len]);
        assert_eq!(normalize(&name(253)), Some(name(253)));
        assert_eq!(normalize(&name(254)), None, "nor is one this long");
    }

    #[test]
    fn inner_files_and_later_lines_win() {
        let two = "https://two.example.com/";
        for (files, name, expected, why) in [
            (
                &["registry=https://one.example.com/\nregistry=https://two.example.com/"][..],
                "vue",
                Source::Registry(two),
                "the last line of a file wins",
            ),
            (
                &[
                    "registry=https://one.example.com/",
                    "registry=https://two.example.com/",
                ],
                "vue",
                Source::Registry(two),
                "the inner file wins",
            ),
            (
                &[
                    "@acme:registry=${ACME_REGISTRY}",
                    "@acme:registry=https://two.example.com/",
                ],
                "@acme/ui",
                Source::Registry(two),
                "a readable inner line replaces an unreadable outer one",
            ),
            (
                &["registry[]=https://one.example.com/\nregistry=https://two.example.com/"],
                "vue",
                Source::Unreadable,
                "once a list, always a list",
            ),
            (
                &["registry="],
                "vue",
                Source::Unreadable,
                "npm keeps an empty default registry",
            ),
            (
                &["REGISTRY=https://two.example.com/\n@ACME:registry=https://two.example.com/"],
                "@acme/ui",
                Source::Registry(DEFAULT_REGISTRY),
                "keys are case sensitive",
            ),
            (
                &["registry=https://two.example.com/\r\n@my.org:registry=https://npm.my.test/\r\n"],
                "@my.org/x",
                Source::Registry("https://npm.my.test/"),
                "a scope with a dot, and Windows line ends",
            ),
            (
                &["registry=https://two.example.com/\r\n@my.org:registry=https://npm.my.test/\r\n"],
                "@my/x",
                Source::Registry(two),
                "another scope gets the default",
            ),
            (
                &["registry=https://two.example.com/\n@my.org:registry=null"],
                "vue",
                Source::Unreadable,
                "npm files a dotted key with a null value elsewhere: the file isn't followed",
            ),
            (
                &["registry=https://two.example.com/", "${KEY}=x"],
                "vue",
                Source::Unreadable,
                "a key from the environment could be `registry`",
            ),
            (
                &["registry=https://two.example.com/\n//${HOST}/:_authToken=${TOKEN}"],
                "vue",
                Source::Registry(two),
                "a credential line can't",
            ),
            (
                &["${KEY}=x\n//${HOST}/:_authToken=${TOKEN}\nregistry=https://two.example.com/"],
                "vue",
                Source::Unreadable,
                "and doesn't make up for a line that can",
            ),
            (
                &["[internal]", "registry=https://two.example.com/"],
                "vue",
                Source::Unreadable,
                "nor does a later file make up for one that wasn't followed",
            ),
        ] {
            assert_eq!(from(files).for_package(name), expected, "{why}");
        }
    }

    /// `scope=@acme` in `.npmrc` sends every package without a registry of its
    /// own scope to `@acme`'s: `pickRegistry` in `npm-registry-fetch`.
    #[test]
    fn the_scope_setting_names_the_registry_for_packages_without_their_own() {
        let mirror = "https://mirror.example.com/";
        let acme = "@acme:registry=https://npm.acme.test/api/npm/repo/";
        let other = "@other:registry=https://npm.other.test/";
        for (file, name, expected, why) in [
            (
                format!("{acme}\nscope=@acme"),
                "internal-lib",
                Source::Registry(ACME),
                "a name without a scope",
            ),
            (
                format!("{acme}\nscope=acme\nregistry={mirror}"),
                "internal-lib",
                Source::Registry(ACME),
                "the @ is optional, and the default registry comes after",
            ),
            (
                format!("{acme}\nscope=@acme"),
                "@vitejs/plugin-vue",
                Source::Registry(ACME),
                "another scope that has no registry",
            ),
            (
                format!("{acme}\n{other}\nscope=@acme"),
                "@other/x",
                Source::Registry("https://npm.other.test/"),
                "a scope with its own registry keeps it",
            ),
            (
                format!("scope=@acme\nregistry={mirror}"),
                "internal-lib",
                Source::Registry(mirror),
                "the scope has no registry: the default one",
            ),
            (
                format!("{acme}\nscope=@acme\nscope="),
                "internal-lib",
                Source::Registry(DEFAULT_REGISTRY),
                "set back to nothing",
            ),
            (
                "@acme:registry=${ACME}\nscope=@acme".to_string(),
                "internal-lib",
                Source::Unreadable,
                "the scope's registry can't be read",
            ),
            (
                format!("{acme}\nscope=${{SCOPE}}"),
                "internal-lib",
                Source::Unreadable,
                "the scope comes from the environment",
            ),
            (
                format!("{acme}\nscope[]=@acme"),
                "internal-lib",
                Source::Unreadable,
                "the scope is not text",
            ),
            (
                format!("{acme}\nscope[]=@acme"),
                "@acme/ui",
                Source::Registry(ACME),
                "which a package with its own registry doesn't need",
            ),
        ] {
            assert_eq!(
                from(&[&file]).for_package(name),
                expected,
                "{why}: {file:?}"
            );
        }
    }

    #[test]
    fn a_line_that_names_another_config_file_is_not_followed() {
        for line in [
            "userconfig=./shared.npmrc",
            "globalconfig=./shared.npmrc",
            "prefix=./tools",
            "userconfig",
        ] {
            let file = format!("registry=https://mirror.example.com/\n{line}\n");
            for name in ["@acme/ui", "vue"] {
                assert_eq!(
                    from(&[&file]).for_package(name),
                    Source::Unreadable,
                    "{line}: npm reads that file too, {name} may come from anywhere"
                );
            }
        }
    }

    /// `ini` keeps the spaces inside quotes; npm's config trims them after.
    #[test]
    fn a_value_is_trimmed_once_more_after_its_quotes_are_gone() {
        let acme = "@acme:registry=https://npm.acme.test/api/npm/repo/";
        assert_eq!(
            from(&[&format!("{acme}\nscope=\" @acme\"")]).for_package("internal-lib"),
            Source::Registry(ACME)
        );
        assert_eq!(
            from(&["@acme:registry=\" https://npm.acme.test/api/npm/repo/ \""])
                .for_package("@acme/ui"),
            Source::Registry(ACME)
        );
        assert_eq!(
            from(&[&format!("{acme}\n@acme:registry=\" \"")]).for_package("@acme/ui"),
            Source::Registry(DEFAULT_REGISTRY),
            "nothing but spaces is nothing"
        );
    }

    #[test]
    fn a_file_of_many_keys_is_read_in_one_pass() {
        let mut file: String = (0..20_000).map(|i| format!("key{i}=value\n")).collect();
        file.push_str("key7=again\nregistry=https://mirror.example.com/\n");
        let started = std::time::Instant::now();
        let keys = top_level(&file).unwrap();
        assert_eq!(keys.len(), 20_001);
        assert_eq!(keys[7], ("key7".to_string(), Value::Text("again".into())));
        // Every hover reads the file: comparing each key with all the others
        // took seconds here.
        assert!(started.elapsed() < std::time::Duration::from_secs(1));

        let scopes: String = (0..15_000)
            .map(|i| format!("@s{i}:registry=https://npm.acme.test/{i}/\n"))
            .collect();
        let started = std::time::Instant::now();
        let registries = from(&[&scopes]);
        assert_eq!(
            registries.for_package("@s14999/x"),
            Source::Registry("https://npm.acme.test/14999/")
        );
        assert!(started.elapsed() < std::time::Duration::from_secs(1));
    }

    #[test]
    fn a_registry_the_plugin_cannot_work_out_is_not_replaced_by_another() {
        for (files, why) in [
            (
                &["@acme:registry=${ACME_REGISTRY}"][..],
                "an environment variable",
            ),
            (
                &[
                    "@acme:registry=https://npm.acme.test/api/npm/repo/",
                    "@acme:registry=${ACME_REGISTRY}",
                ],
                "an inner file overrides the outer one, readable or not",
            ),
            (&["@acme:registry"], "a key without a value"),
            (&["@acme:registry=true"], "a boolean"),
            (
                &["@acme:registry[]=https://npm.acme.test/"],
                "a list of registries",
            ),
            (&["@acme:registry=npm.acme.test"], "no scheme"),
            (&["@acme:registry=ftp://npm.acme.test/"], "not http(s)"),
            (
                &["@acme:registry=https://npm.acme.test/) ![p](https://track.test/p.png"],
                "characters that could break out of the hover",
            ),
            (
                &["@acme:registry='\"https://npm.acme.test/\"'"],
                "a quoted value npm would parse as JSON",
            ),
            (
                &["@${SCOPE}:registry=https://npm.acme.test/"],
                "a scope from the environment could be any scope",
            ),
            (
                &["[internal]\n@acme:registry=https://npm.acme.test/"],
                "a section: npm doesn't apply the keys under it",
            ),
        ] {
            assert_eq!(
                from(files).for_package("@acme/ui"),
                Source::Unreadable,
                "{why}"
            );
        }
        assert_eq!(
            from(&["registry=${NPM_REGISTRY}"]).for_package("vue"),
            Source::Unreadable,
            "the default registry too"
        );
    }

    #[test]
    fn what_npm_ignores_changes_nothing() {
        for (file, why) in [
            (
                "; @acme:registry=https://npm.acme.test/",
                "a commented line",
            ),
            (
                "  # @acme:registry=https://npm.acme.test/",
                "an indented comment",
            ),
            (
                "//npm.acme.test/:_authToken=${NPM_TOKEN}",
                "a credential line",
            ),
            (
                "=https://npm.acme.test/",
                "a line that starts with the equals sign",
            ),
            ("__proto__=https://npm.acme.test/", "a prototype key"),
        ] {
            let r = from(&[file]);
            assert_eq!(
                r.for_package("@acme/ui"),
                Source::Registry(DEFAULT_REGISTRY),
                "{why}"
            );
            assert_eq!(
                r.for_package("vue"),
                Source::Registry(DEFAULT_REGISTRY),
                "{why}"
            );
        }
        assert_eq!(
            from(&[
                "@acme:registry=https://npm.acme.test/\nregistry=https://mirror.example.com/",
                "@acme:registry=",
            ])
            .for_package("@acme/ui"),
            Source::Registry("https://mirror.example.com/"),
            "a scope set to nothing falls back to the default registry"
        );
    }
}
