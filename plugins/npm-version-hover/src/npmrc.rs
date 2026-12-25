//! Registry lines of `.npmrc` files: `registry=` and `@scope:registry=`.
//!
//! A registry line the plugin can't read (`${VAR}`, say) still counts as set:
//! its packages are not looked up, rather than sent to another registry.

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
}

/// A value without its quotes, or without the `; comment` after it.
fn value_of(raw: &str) -> &str {
    let raw = raw.trim();
    for quote in ['"', '\''] {
        let inner = raw
            .strip_prefix(quote)
            .and_then(|rest| rest.strip_suffix(quote));
        if let Some(inner) = inner {
            return inner.trim();
        }
    }
    raw.split([';', '#']).next().unwrap_or(raw).trim()
}

/// A registry URL the plugin can ask: `http(s)`, without credentials, ending
/// in a slash. `None` for `${VAR}`, which comes from an environment the
/// plugin can't see, and for anything else that isn't such a URL.
fn normalize(url: &str) -> Option<String> {
    let (scheme, rest) = url.split_once("://")?;
    let odd = |c: char| c.is_whitespace() || c.is_control();
    if !matches!(scheme, "https" | "http") || url.contains("${") || url.contains(odd) {
        return None;
    }
    let (authority, path) = rest.split_once('/').unwrap_or((rest, ""));
    // The plugin doesn't log in: credentials in the URL must not reach the
    // hover, the log or the cache keys.
    let host = authority
        .rsplit_once('@')
        .map_or(authority, |(_, host)| host);
    if host.is_empty() {
        return None;
    }
    // Lower case, as the IDE names the host in a permission.
    let host = host.to_ascii_lowercase();
    let path = path.trim_end_matches('/');
    Some(if path.is_empty() {
        format!("{scheme}://{host}/")
    } else {
        format!("{scheme}://{host}/{path}/")
    })
}

impl Registries {
    /// Adds the lines of one file; later calls override earlier ones, so read
    /// from the outermost file to the innermost.
    pub fn merge(&mut self, text: &str) {
        // Some editors start the file with a byte order mark.
        for line in text.trim_start_matches('\u{feff}').lines() {
            let line = line.trim();
            if line.starts_with('[') {
                // The keys below a `[section]` are not settings to npm.
                break;
            }
            if line.starts_with(['#', ';']) {
                continue;
            }
            let Some((key, value)) = line.split_once('=') else {
                continue;
            };
            let key = key.trim();
            let scope = key.strip_suffix(":registry").filter(|s| s.starts_with('@'));
            if key != "registry" && scope.is_none() {
                continue;
            }
            // npm takes an empty value for no value.
            let value = value_of(value);
            let setting = (!value.is_empty())
                .then(|| normalize(value).map_or(Setting::Unreadable, Setting::Url));
            match (scope, setting) {
                (None, setting) => self.default = setting,
                (Some(scope), Some(setting)) => {
                    self.scopes.insert(scope.to_string(), setting);
                }
                (Some(scope), None) => {
                    self.scopes.remove(scope);
                }
            }
        }
    }

    pub fn for_package(&self, name: &str) -> Source<'_> {
        let scope = name
            .starts_with('@')
            .then(|| name.split('/').next())
            .flatten();
        let own = scope.and_then(|scope| self.scopes.get(scope));
        match own.or(self.default.as_ref()) {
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
        let registries = from(&[&format!(
            "# comment\n; another\nregistry=https://mirror.example.com\n@acme:registry = {ACME}\nstrict-ssl=false\n"
        )]);
        assert_eq!(registries.for_package("@acme/ui"), Source::Registry(ACME));
        let mirror = Source::Registry("https://mirror.example.com/");
        assert_eq!(registries.for_package("vue"), mirror);
        assert_eq!(registries.for_package("@other/x"), mirror);
        assert_eq!(
            from(&[""]).for_package("@acme/ui"),
            Source::Registry(DEFAULT_REGISTRY)
        );
    }

    #[test]
    fn the_usual_ways_to_write_a_line_are_read() {
        for line in [
            format!("@acme:registry={ACME}"),
            format!("  @acme:registry  =  {ACME}  "),
            format!("@acme:registry={ACME} ; internal"),
            format!("@acme:registry={ACME} # internal"),
            format!("@acme:registry=\"{ACME}\""),
            format!("@acme:registry='{ACME}'"),
            format!("\u{feff}@acme:registry={ACME}"),
            format!("@acme:registry={ACME}\r\nregistry=https://mirror.example.com/\r\n"),
            "@acme:registry=https://npm.acme.test/api/npm/repo".to_string(),
            "@acme:registry=https://npm.acme.test/api/npm/repo//".to_string(),
            "@acme:registry=https://NPM.Acme.Test/api/npm/repo/".to_string(),
            "@acme:registry=https://me:s3cret@npm.acme.test/api/npm/repo/".to_string(),
        ] {
            assert_eq!(
                from(&[&line]).for_package("@acme/ui"),
                Source::Registry(ACME),
                "{line:?}"
            );
        }
        // A commented line sets nothing, nor does one below a section.
        for file in [
            format!("# @acme:registry={ACME}"),
            format!(";@acme:registry={ACME}"),
            format!("[internal]\n@acme:registry={ACME}"),
        ] {
            assert_eq!(
                from(&[&file]).for_package("@acme/ui"),
                Source::Registry(DEFAULT_REGISTRY),
                "{file:?}"
            );
        }
    }

    #[test]
    fn a_registry_the_plugin_cannot_work_out_is_not_replaced_by_another() {
        for value in [
            "${ACME_REGISTRY}",
            "https://${ACME_HOST}/repo/",
            "https://npm.acme.test/${REPO}/",
            "npm.acme.test",
            "ftp://npm.acme.test/",
            "https://",
            "https://npm.acme.test/a b/",
        ] {
            let registries = from(&[&format!(
                "registry=https://mirror.example.com/\n@acme:registry={value}\n"
            )]);
            assert_eq!(
                registries.for_package("@acme/ui"),
                Source::Unreadable,
                "{value}"
            );
            assert_eq!(
                registries.for_package("vue"),
                Source::Registry("https://mirror.example.com/"),
                "the others are not affected: {value}"
            );
        }
        let registries =
            from(&["registry=${NPM_REGISTRY}\n@acme:registry=https://npm.acme.test/\n"]);
        assert_eq!(registries.for_package("vue"), Source::Unreadable);
        assert_eq!(
            registries.for_package("@acme/ui"),
            Source::Registry("https://npm.acme.test/")
        );
    }

    #[test]
    fn inner_files_and_later_lines_win() {
        let outer = format!("@acme:registry={ACME}\nregistry=https://mirror.example.com/\n");
        let inner = "@acme:registry=https://npm.acme.test/inner/\n";
        assert_eq!(
            from(&[&outer, inner]).for_package("@acme/ui"),
            Source::Registry("https://npm.acme.test/inner/")
        );
        assert_eq!(
            from(&[&format!(
                "@acme:registry=https://old.example.com/\n@acme:registry={ACME}\n"
            )])
            .for_package("@acme/ui"),
            Source::Registry(ACME)
        );
        // A readable line replaces an unreadable one, and the other way round.
        assert_eq!(
            from(&["@acme:registry=${X}\n", &outer]).for_package("@acme/ui"),
            Source::Registry(ACME)
        );
        assert_eq!(
            from(&[&outer, "@acme:registry=${X}\n"]).for_package("@acme/ui"),
            Source::Unreadable
        );
        // An empty value takes the setting back.
        let cleared = from(&[&outer, "@acme:registry=\nregistry=\n"]);
        assert_eq!(
            cleared.for_package("@acme/ui"),
            Source::Registry(DEFAULT_REGISTRY)
        );
        assert_eq!(
            cleared.for_package("vue"),
            Source::Registry(DEFAULT_REGISTRY)
        );
    }
}
