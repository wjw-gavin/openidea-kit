//! Registry lines of `.npmrc` files: `registry=` and `@scope:registry=`.

pub const DEFAULT_REGISTRY: &str = "https://registry.npmjs.org/";

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Registries {
    default: Option<String>,
    scopes: Vec<(String, String)>,
}

fn normalize(url: &str) -> Option<String> {
    let url = url.trim().trim_matches('"');
    // `${NPM_REGISTRY}` and friends come from an environment the plugin can't see.
    if !(url.starts_with("https://") || url.starts_with("http://")) || url.contains("${") {
        return None;
    }
    let (scheme, rest) = url.split_once("://")?;
    let (authority, path) = rest.split_once('/').unwrap_or((rest, ""));
    // The plugin doesn't log in: credentials in the URL must not reach the
    // hover, the log or the cache keys.
    let host = authority
        .rsplit_once('@')
        .map_or(authority, |(_, host)| host);
    if host.is_empty() {
        return None;
    }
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
        for line in text.lines() {
            let line = line.trim();
            if line.starts_with('#') || line.starts_with(';') {
                continue;
            }
            let Some((key, value)) = line.split_once('=') else {
                continue;
            };
            let Some(url) = normalize(value) else {
                continue;
            };
            let key = key.trim();
            if key == "registry" {
                self.default = Some(url);
            } else if let Some(scope) = key.strip_suffix(":registry").filter(|s| s.starts_with('@'))
            {
                self.scopes.retain(|(s, _)| s != scope);
                self.scopes.push((scope.to_string(), url));
            }
        }
    }

    pub fn for_package(&self, name: &str) -> &str {
        let scope = name
            .starts_with('@')
            .then(|| name.split('/').next())
            .flatten();
        scope
            .and_then(|scope| {
                self.scopes
                    .iter()
                    .find(|(s, _)| s == scope)
                    .map(|(_, url)| url.as_str())
            })
            .or(self.default.as_deref())
            .unwrap_or(DEFAULT_REGISTRY)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scoped_registries_win_over_the_default() {
        let mut r = Registries::default();
        r.merge("@acme:registry=https://npm.acme.test/api/npm/repo\nstrict-ssl=false\n# registry=https://ignored/\n");
        assert_eq!(
            r.for_package("@acme/ui"),
            "https://npm.acme.test/api/npm/repo/"
        );
        assert_eq!(r.for_package("vue"), DEFAULT_REGISTRY);
        assert_eq!(r.for_package("@vitejs/plugin-vue"), DEFAULT_REGISTRY);
        r.merge("registry = https://mirror.example.com\n@acme:registry=${ACME_REGISTRY}\n@corp:registry=https://me:s3cret@npm.corp.test/repo\n");
        assert_eq!(r.for_package("@corp/x"), "https://npm.corp.test/repo/");
        assert_eq!(r.for_package("vue"), "https://mirror.example.com/");
        assert_eq!(
            r.for_package("@acme/ui"),
            "https://npm.acme.test/api/npm/repo/"
        );
    }
}
