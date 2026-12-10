//! Hover a dependency in package.json to see its latest version, like VS Code.
//! Nothing else is drawn: no labels, no problems.
//!
//! Hovers get 50 ms, so the registry is never asked from a hover. Lookups run
//! from events (opening, focusing or saving a package.json) and from a timer a
//! hover sets on a cache miss, for about a second per call so hovers can
//! interleave.
//! Results live in plugin storage for an hour.

mod manifest;
mod npmrc;
mod semver;

use std::collections::{HashMap, VecDeque};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use manifest::Dependency;
use npmrc::{DEFAULT_REGISTRY, Registries};
use openidea_plugin::hover::{Hover, HoverProvider};
use openidea_plugin::providers::Document;
use openidea_plugin::{
    Context, Error, Event, EventKind, HttpRequest, Invocation, LogLevel, Plugin, Position, Range,
    host, register_plugin,
};
use semver::{Spec, Status, Version};

const FRESH_FOR_SECS: u64 = 60 * 60;
const KEY_PREFIX: &str = "pkg:";
const TIMER: &str = "lookup";
const TIMER_DELAY_MS: u32 = 250;
// Hovers wait while a batch runs and are dropped after 50 ms, so batches stay
// short. Event and timer calls are cut off at 5 s: the last request gives up
// before 4.5 s.
const BATCH_START_LIMIT_MS: u32 = 1_000;
const BATCH_END_LIMIT_MS: u32 = 4_500;
const REQUEST_TIMEOUT_MS: u32 = 4_000;
const DESCRIPTION_MAX_CHARS: usize = 300;
/// After a failed lookup a registry is left alone this long: an unreachable
/// host (an internal registry with the VPN off) would otherwise hold every
/// batch, and the hovers waiting behind it, for the full request timeout.
const REST_AFTER_FAILURE: Duration = Duration::from_secs(60);

#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct Info {
    /// `None`: the registry doesn't know the package.
    latest: Option<String>,
    description: Option<String>,
    homepage: Option<String>,
    at: u64,
}

impl Info {
    fn fresh(&self) -> bool {
        now().saturating_sub(self.at) < FRESH_FOR_SECS
    }

    fn to_json(&self) -> String {
        serde_json::json!({ "v": self.latest, "d": self.description, "h": self.homepage, "at": self.at }).to_string()
    }

    fn from_json(text: &str) -> Option<Info> {
        let json: serde_json::Value = serde_json::from_str(text).ok()?;
        let s = |k: &str| json[k].as_str().map(str::to_string);
        Some(Info {
            latest: s("v"),
            description: s("d"),
            homepage: s("h"),
            at: json["at"].as_u64()?,
        })
    }
}

#[derive(Default)]
pub struct NpmVersionHover {
    /// Subscribing fails until `events` is granted, so it is retried on each batch.
    subscribed: bool,
    /// (registry, package) still to look up; hovered packages go first.
    queue: VecDeque<(String, String)>,
    /// Cache key → why the last lookup failed (failures are not stored).
    errors: HashMap<String, Failure>,
    /// Registry → until when it is skipped, and why its last lookup failed.
    resting: HashMap<String, (Instant, String)>,
    /// Manifest path → the document version whose packages were queued from a
    /// hover, so a big file isn't walked again on every miss.
    primed: HashMap<String, u64>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum Failure {
    /// The registry's host isn't granted: npmjs refused, or the private
    /// registry not set (or not approved) in the plugin's settings.
    NotAllowed,
    Other(String),
}

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

fn is_manifest(path: &str) -> bool {
    let path = path.replace('\\', "/");
    (path == "package.json" || path.ends_with("/package.json")) && !path.contains("/node_modules/")
}

/// npm package names: URL-safe characters, optionally `@scope/name`. Capitals
/// are refused only for new packages: old ones like `JSONStream` keep them.
fn valid_name(name: &str) -> bool {
    let ok_char = |c: char| c.is_ascii_alphanumeric() || "-._~".contains(c);
    let plain = |s: &str| !s.is_empty() && !s.starts_with('.') && s.chars().all(ok_char);
    if name.len() > 214 {
        return false;
    }
    match name.strip_prefix('@').and_then(|rest| rest.split_once('/')) {
        Some((scope, pkg)) => plain(scope) && plain(pkg),
        None => plain(name),
    }
}

/// Version ranges and dist-tags come from the registry; `file:`, `workspace:`,
/// `npm:` aliases, git URLs and `user/repo` don't.
fn from_registry(spec: &str) -> bool {
    !spec.contains(':') && !spec.contains('/')
}

fn parent(path: &str) -> &str {
    path.rsplit_once('/').map_or("", |(dir, _)| dir)
}

fn host_of(url: &str) -> &str {
    let rest = url.split_once("://").map_or(url, |(_, rest)| rest);
    rest.split('/').next().unwrap_or(rest)
}

/// Plain HTTP is allowed only on this machine (`net:` covers loopback HTTP).
fn insecure(registry: &str) -> bool {
    let Some(rest) = registry.strip_prefix("http://") else {
        return false;
    };
    let authority = rest.split('/').next().unwrap_or(rest);
    let host = match authority.strip_prefix('[') {
        Some(v6) => v6.split(']').next().unwrap_or(v6),
        None => authority.split(':').next().unwrap_or(authority),
    };
    !matches!(host, "localhost" | "127.0.0.1" | "::1")
}

fn cache_key(registry: &str, name: &str) -> String {
    format!("{KEY_PREFIX}{registry}{name}")
}

fn cached(key: &str) -> Option<Info> {
    Info::from_json(&host::storage::get(key).ok()??)
}

/// The `.npmrc` files from the project root down to the manifest's folder.
fn registries_for(manifest_path: &str) -> Registries {
    let mut registries = Registries::default();
    let Some(project) = host::project_of(manifest_path) else {
        return registries;
    };
    let Ok(root) = project.root() else {
        return registries;
    };
    let root = root.trim_end_matches('/');
    let mut dirs = Vec::new();
    let mut dir = parent(manifest_path);
    while dir.len() >= root.len() && dir.starts_with(root) {
        dirs.push(dir);
        if dir.len() == root.len() {
            break;
        }
        dir = parent(dir);
    }
    for dir in dirs.iter().rev() {
        if let Ok(text) = project.read_file(&format!("{dir}/.npmrc")) {
            registries.merge(&text);
        }
    }
    registries
}

/// The nearest `node_modules/<name>` from the manifest up to the project root,
/// as Node resolves it: workspaces hoist dependencies to the root.
fn installed_version(manifest_path: &str, name: &str) -> Option<String> {
    let project = host::project_of(manifest_path)?;
    let root = project.root().ok()?;
    let root = root.trim_end_matches('/');
    let mut dir = parent(manifest_path);
    loop {
        if let Ok(text) = project.read_file(&format!("{dir}/node_modules/{name}/package.json")) {
            let json: serde_json::Value = serde_json::from_str(&text).ok()?;
            return json["version"].as_str().map(str::to_string);
        }
        if dir.len() <= root.len() || !dir.starts_with(root) {
            return None;
        }
        dir = parent(dir);
    }
}

/// Package authors write the homepage: a link target must not be able to end
/// the Markdown link and add its own (an image that phones home, say).
fn safe_url(url: &str) -> bool {
    (url.starts_with("https://") || url.starts_with("http://"))
        && !url
            .chars()
            .any(|c| c.is_whitespace() || c.is_control() || "()<>[]\"'`\\".contains(c))
}

/// `git+https://github.com/a/b.git` → `https://github.com/a/b`.
fn repository_url(json: &serde_json::Value) -> Option<String> {
    let url = json.as_str().or_else(|| json["url"].as_str())?;
    let url = url.strip_prefix("git+").unwrap_or(url);
    let url = url.strip_suffix(".git").unwrap_or(url);
    (url.starts_with("https://") && safe_url(url)).then(|| url.to_string())
}

fn fetch_info(registry: &str, name: &str, timeout_ms: u32) -> Result<Info, Error> {
    // `@scope%2fname`, as the npm CLI asks: some registries want it.
    let path = name.replacen('/', "%2f", 1);
    let mut request =
        HttpRequest::get(&format!("{registry}{path}/latest")).header("Accept", "application/json");
    request.timeout_ms = Some(timeout_ms);
    let response = host::fetch(&request)?;
    match response.status {
        200 => {
            let json: serde_json::Value = serde_json::from_slice(&response.body)
                .map_err(|e| Error::Failed(format!("bad JSON: {e}")))?;
            let homepage = json["homepage"]
                .as_str()
                .filter(|h| safe_url(h))
                .map(str::to_string)
                .or_else(|| repository_url(&json["repository"]));
            let description = json["description"]
                .as_str()
                .map(one_line)
                .filter(|d| !d.is_empty())
                .map(|d| match d.char_indices().nth(DESCRIPTION_MAX_CHARS) {
                    Some((cut, _)) => format!("{}…", d[..cut].trim_end()),
                    None => d,
                });
            Ok(Info {
                latest: json["version"].as_str().map(str::to_string),
                description,
                homepage,
                at: now(),
            })
        }
        404 => Ok(Info {
            at: now(),
            ..Info::default()
        }),
        status => Err(Error::Failed(format!(
            "the registry answered HTTP {status}"
        ))),
    }
}

fn escape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        if "\\`*_[]<>#|".contains(c) {
            out.push('\\');
        }
        out.push(c);
    }
    out
}

/// One line: a newline could start a list or a heading.
fn one_line(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Text from a registry as a paragraph of its own: Markdown escaped, and a
/// leading `-`, `+` or `1.` kept from turning it into a list.
fn paragraph(text: &str) -> String {
    let text = escape(&one_line(text));
    let digits = text.bytes().take_while(u8::is_ascii_digit).count();
    let marker = match text.as_bytes().get(digits) {
        Some(b'-' | b'+') if digits == 0 => Some(0),
        Some(b'.' | b')') if digits > 0 => Some(digits),
        _ => None,
    };
    match marker {
        Some(at) => format!("{}\\{}", &text[..at], &text[at..]),
        None => text,
    }
}

/// Inline code that a backtick in `text` can't end early.
fn code(text: &str) -> String {
    format!("`{}`", text.replace('`', "'"))
}

fn render(
    dep: &Dependency,
    registry: &str,
    info: Option<&Info>,
    error: Option<&Failure>,
    installed: Option<&str>,
) -> String {
    let title = format!("**{}**", escape(&dep.name));
    let source = host_of(registry);
    let host = code(source);
    let Some(info) = info else {
        return match error {
            Some(Failure::NotAllowed) if registry == DEFAULT_REGISTRY => {
                format!(
                    "{title}\n\nCouldn't look it up: the permission {} is not granted.",
                    code(&format!("net:{source}"))
                )
            }
            Some(Failure::NotAllowed) if insecure(registry) => format!(
                "{title}\n\n`.npmrc` names {} over plain `http://`. The plugin only asks registries \
                 over HTTPS, or on this machine, so it can't look this package up.",
                code(source)
            ),
            Some(Failure::NotAllowed) => format!(
                "{title}\n\nThis package comes from the private registry {host} (set in `.npmrc`), \
                 which the plugin may not contact yet. To allow it:\n\n\
                 1. In Settings, expand **Plugins** in the sidebar and pick **npm Version Hover**, or search Settings for *Private registry*.\n\
                 2. Enter {host} in **Private registry** and apply.\n\
                 3. In the dialog that follows, click **Allow** (the default button is Deny).\n\n\
                 Already set? Approve it under the plugin's permissions in Settings › Plugins › Installed, \
                 turning on the optional permission `net:setting:privateRegistry` first if it is off."
            ),
            Some(Failure::Other(e)) => {
                format!(
                    "{title}\n\nCouldn't look it up on {}: {}. Trying again in a minute.",
                    escape(source),
                    escape(e.trim_end_matches('.'))
                )
            }
            None => format!(
                "{title}\n\nLooking up the latest version on {}… hover again in a moment.",
                escape(source)
            ),
        };
    };
    let Some(latest) = &info.latest else {
        return format!("{title}\n\nNot found on {}.", escape(source));
    };

    let mut parts = vec![format!("{title} · latest {}", code(latest))];
    if let Some(description) = &info.description {
        parts.push(paragraph(description));
    }

    let spec = dep.spec.trim();
    let (spec_code, latest_code) = (code(spec), code(latest));
    let status = match (Spec::parse(spec), Version::parse(latest)) {
        (Some(s), Some(v)) => match s.status(&v) {
            Status::UpToDate => format!("{spec_code} is up to date"),
            Status::InRange => format!(
                "{spec_code} already allows {latest_code} ({} update)",
                s.base.bump(&v)
            ),
            Status::Outdated => format!(
                "{latest_code} is a **{}** update, outside {spec_code}",
                s.base.bump(&v)
            ),
        },
        _ => format!("Declared {spec_code}"),
    };
    parts.push(match installed {
        Some(v) => format!("{status} · installed {}", code(v)),
        None => status,
    });

    let mut links = Vec::new();
    if let Some(home) = &info.homepage {
        links.push(format!("[Homepage]({home})"));
    }
    if registry == DEFAULT_REGISTRY {
        links.push(format!("[npm](https://www.npmjs.com/package/{})", dep.name));
    } else {
        links.push(format!("from {}", escape(source)));
    }
    parts.push(links.join(" · "));
    parts.join("\n\n")
}

/// Whether `at` is on the string at `range`, quotes included.
fn on(range: &Range, at: Position) -> bool {
    at.line == range.start.line
        && at.line == range.end.line
        && at.character + 1 >= range.start.character
        && at.character <= range.end.character + 1
}

impl NpmVersionHover {
    fn subscribe(&mut self) {
        if self.subscribed {
            return;
        }
        let globs = ["package.json", "**/package.json"];
        let paths = ["file-opened", "file-saved"]
            .iter()
            .all(|kind| host::subscribe_paths(kind, &globs).is_ok());
        self.subscribed = paths && host::subscribe(EventKind::EditorFocused).is_ok();
    }

    fn enqueue(&mut self, registry: &str, name: &str, urgent: bool) {
        let item = (registry.to_string(), name.to_string());
        if let Some(i) = self.queue.iter().position(|q| *q == item) {
            if !urgent {
                return;
            }
            self.queue.remove(i);
        }
        if urgent {
            self.queue.push_front(item);
        } else {
            self.queue.push_back(item);
        }
    }

    fn schedule(&self) {
        if !self.queue.is_empty() {
            let _ = host::schedule(TIMER, TIMER_DELAY_MS);
        }
    }

    fn queue_manifest_file(&mut self, path: &str) {
        let Some(project) = host::project_of(path) else {
            return;
        };
        if let Ok(text) = project.read_file(path) {
            self.queue_manifest(&registries_for(path), &text);
        }
    }

    /// Queues the packages of a manifest that aren't fresh in the cache.
    fn queue_manifest(&mut self, registries: &Registries, text: &str) {
        for dep in manifest::dependencies(text) {
            if !valid_name(&dep.name) || !from_registry(&dep.spec) {
                continue;
            }
            let registry = registries.for_package(&dep.name).to_string();
            if !cached(&cache_key(&registry, &dep.name)).is_some_and(|i| i.fresh()) {
                self.enqueue(&registry, &dep.name, false);
            }
        }
    }

    /// Looks up queued packages for at most a few seconds, then leaves the
    /// rest to the next timer so hovers aren't kept waiting.
    fn drain(&mut self) {
        let started = Instant::now();
        while let Some((registry, name)) = self.queue.front().cloned() {
            let elapsed = started.elapsed().as_millis().min(u32::MAX as u128) as u32;
            if elapsed >= BATCH_START_LIMIT_MS {
                break;
            }
            self.queue.pop_front();
            let key = cache_key(&registry, &name);
            if cached(&key).is_some_and(|i| i.fresh()) {
                continue;
            }
            if let Some((until, why)) = self.resting.get(&registry)
                && Instant::now() < *until
            {
                self.errors.insert(key, Failure::Other(why.clone()));
                continue;
            }
            match fetch_info(
                &registry,
                &name,
                (BATCH_END_LIMIT_MS - elapsed).min(REQUEST_TIMEOUT_MS),
            ) {
                Ok(info) => {
                    let _ = host::storage::set(&key, &info.to_json());
                    self.errors.remove(&key);
                    self.resting.remove(&registry);
                }
                Err(Error::Cancelled) => break,
                Err(Error::Denied(_)) => {
                    self.errors.insert(key, Failure::NotAllowed);
                }
                Err(e) => {
                    host::log(
                        LogLevel::Warn,
                        &format!("npm-version-hover: {name} on {}: {e}", host_of(&registry)),
                    );
                    self.resting.insert(
                        registry.clone(),
                        (Instant::now() + REST_AFTER_FAILURE, e.to_string()),
                    );
                    self.errors.insert(key, Failure::Other(e.to_string()));
                }
            }
        }
        self.schedule();
    }
}

impl Plugin for NpmVersionHover {
    fn activate(&mut self, _ctx: &Context) -> Result<(), Error> {
        self.subscribe();
        Ok(())
    }

    fn run_command(
        &mut self,
        id: &str,
        _ctx: &Invocation,
        _arg: Option<&str>,
    ) -> Result<Option<String>, Error> {
        Err(Error::NotFound(id.into()))
    }

    fn handle_events(&mut self, events: &[Event], _ctx: &Invocation) {
        self.subscribe();
        let mut manifests: Vec<&str> = Vec::new();
        for event in events {
            match event {
                Event::FileOpened(p) | Event::FileSaved(p) | Event::EditorFocused(Some(p))
                    if is_manifest(p) && !manifests.contains(&p.as_str()) =>
                {
                    manifests.push(p)
                }
                _ => {}
            }
        }
        for path in manifests {
            self.queue_manifest_file(path);
        }
        self.drain();
    }
}

impl HoverProvider for NpmVersionHover {
    fn hover(&mut self, doc: &Document, at: Position) -> Option<Hover> {
        if !is_manifest(&doc.path) {
            return None;
        }
        let deps = manifest::dependencies(&doc.text);
        let (dep, range) = deps.iter().find_map(|d| {
            [d.name_range, d.spec_range]
                .into_iter()
                .find(|r| on(r, at))
                .map(|r| (d, r))
        })?;
        if !valid_name(&dep.name) || !from_registry(&dep.spec) {
            return None;
        }
        let registries = registries_for(&doc.path);
        let registry = registries.for_package(&dep.name).to_string();
        let key = cache_key(&registry, &dep.name);
        let info = cached(&key);
        if !info.as_ref().is_some_and(Info::fresh) {
            // A file open before the plugin started sends no event: the first
            // miss looks up the whole file, the hovered package first.
            if self.primed.get(&doc.path) != Some(&doc.version) {
                self.primed.insert(doc.path.clone(), doc.version);
                self.queue_manifest(&registries, &doc.text);
            }
            self.enqueue(&registry, &dep.name, true);
            self.schedule();
        }
        let installed = installed_version(&doc.path, &dep.name);
        let markdown = render(
            dep,
            &registry,
            info.as_ref(),
            self.errors.get(&key),
            installed.as_deref(),
        );
        Some(Hover::new(markdown).range(range))
    }
}

register_plugin!(NpmVersionHover, hover);

#[cfg(test)]
mod tests {
    use super::*;
    use openidea_plugin::HttpResponse;
    use openidea_plugin::mock::MockHost;
    use std::cell::RefCell;
    use std::rc::Rc;

    const PATH: &str = "/project/package.json";
    const MANIFEST: &str = "{\n  \"dependencies\": {\n    \"@acme/ui\": \"^50.0.6\",\n    \"vue\": \"^3.4.29\",\n    \"left-pad\": \"1.3.0\",\n    \"local\": \"file:../local\"\n  }\n}\n";
    const NPMRC: &str = "@acme:registry=https://npm.acme.test/api/npm/repo/\nstrict-ssl=false\n";
    const PRIVATE: &str = "https://npm.acme.test/api/npm/repo/";

    fn host() -> (MockHost, Rc<RefCell<Vec<String>>>) {
        let mock = MockHost::install().with_capabilities(&[
            "project.read",
            "events",
            "storage",
            "net:registry.npmjs.org",
            "net:npm.acme.test",
        ]);
        mock.add_file(PATH, MANIFEST);
        mock.add_file("/project/.npmrc", NPMRC);
        mock.add_file(
            "/project/node_modules/vue/package.json",
            "{\"name\":\"vue\",\"version\":\"3.5.12\"}",
        );
        let asked = Rc::new(RefCell::new(Vec::new()));
        let log = asked.clone();
        mock.on_fetch(move |req| {
            log.borrow_mut().push(req.url.clone());
            let body = if req.url == format!("{PRIVATE}@acme%2fui/latest") {
                r#"{"name":"@acme/ui","version":"67.5.0","description":"ACME UI kit"}"#
            } else if req.url == format!("{DEFAULT_REGISTRY}vue/latest") {
                r#"{"name":"vue","version":"3.5.47","description":"The progressive JavaScript framework","homepage":"https://vuejs.org/"}"#
            } else if req.url == format!("{DEFAULT_REGISTRY}left-pad/latest") {
                r#"{"name":"left-pad","version":"1.3.0","repository":{"url":"git+https://github.com/left-pad/left-pad.git"}}"#
            } else {
                return Ok(HttpResponse { status: 404, ..Default::default() });
            };
            Ok(HttpResponse { status: 200, body: body.as_bytes().to_vec(), ..Default::default() })
        });
        (mock, asked)
    }

    fn doc() -> Document {
        Document {
            path: PATH.into(),
            language: "json".into(),
            version: 1,
            text: MANIFEST.into(),
        }
    }

    fn at(line: u32, character: u32) -> Position {
        Position { line, character }
    }

    #[test]
    fn opening_a_manifest_looks_up_each_registry_package_once_in_its_registry() {
        let (mock, asked) = host();
        let mut plugin = NpmVersionHover::default();
        plugin.handle_events(&[Event::FileOpened(PATH.into())], &mock.invocation());
        assert_eq!(
            *asked.borrow(),
            [
                format!("{PRIVATE}@acme%2fui/latest"),
                format!("{DEFAULT_REGISTRY}vue/latest"),
                format!("{DEFAULT_REGISTRY}left-pad/latest"),
            ],
            "scoped packages go to the .npmrc registry, file: specs nowhere"
        );
        plugin.handle_events(&[Event::FileSaved(PATH.into())], &mock.invocation());
        assert_eq!(
            asked.borrow().len(),
            3,
            "fresh cache entries are not asked again"
        );
        assert!(mock.timers().is_empty(), "nothing left in the queue");
    }

    #[test]
    fn hover_shows_latest_status_installed_and_links() {
        let (mock, _) = host();
        let mut plugin = NpmVersionHover::default();
        plugin.handle_events(&[Event::FileOpened(PATH.into())], &mock.invocation());

        let vue = plugin.hover(&doc(), at(3, 6)).expect("hover on the name");
        assert_eq!(
            vue.markdown,
            "**vue** · latest `3.5.47`\n\nThe progressive JavaScript framework\n\n`^3.4.29` already allows `3.5.47` (minor update) · installed `3.5.12`\n\n[Homepage](https://vuejs.org/) · [npm](https://www.npmjs.com/package/vue)"
        );
        assert_eq!(
            plugin.hover(&doc(), at(3, 14)).unwrap().markdown,
            vue.markdown,
            "the version string too"
        );

        let bridge = plugin.hover(&doc(), at(2, 8)).unwrap().markdown;
        assert!(
            bridge.contains("`67.5.0` is a **major** update, outside `^50.0.6`"),
            "{bridge}"
        );
        assert!(bridge.ends_with("from npm.acme.test"), "{bridge}");

        let pad = plugin.hover(&doc(), at(4, 6)).unwrap().markdown;
        assert!(
            pad.contains("`1.3.0` is up to date")
                && pad.contains("[Homepage](https://github.com/left-pad/left-pad)"),
            "{pad}"
        );

        assert!(
            plugin.hover(&doc(), at(5, 6)).is_none(),
            "file: dependencies are not looked up"
        );
        assert!(
            plugin.hover(&doc(), at(1, 6)).is_none(),
            "section keys get no hover"
        );
    }

    #[test]
    fn a_hover_on_a_miss_looks_up_the_whole_file_hovered_package_first() {
        let (mock, asked) = host();
        let mut plugin = NpmVersionHover::default();
        let first = plugin.hover(&doc(), at(3, 6)).unwrap().markdown;
        assert!(first.contains("Looking up"), "{first}");
        assert!(
            asked.borrow().is_empty(),
            "a hover never asks the registry itself"
        );
        assert!(mock.timers().contains_key(TIMER));
        plugin.handle_events(&[Event::Timer(TIMER.into())], &mock.invocation());
        assert_eq!(
            *asked.borrow(),
            [
                format!("{DEFAULT_REGISTRY}vue/latest"),
                format!("{PRIVATE}@acme%2fui/latest"),
                format!("{DEFAULT_REGISTRY}left-pad/latest"),
            ],
            "a file open before the plugin started still gets looked up"
        );
        assert!(
            plugin
                .hover(&doc(), at(3, 6))
                .unwrap()
                .markdown
                .contains("latest `3.5.47`")
        );
    }

    #[test]
    fn a_stale_entry_is_shown_while_it_is_looked_up_again() {
        let (mock, asked) = host();
        let old = Info {
            latest: Some("3.0.0".into()),
            at: now() - FRESH_FOR_SECS - 1,
            ..Info::default()
        };
        host::storage::set(&cache_key(DEFAULT_REGISTRY, "vue"), &old.to_json()).unwrap();
        let mut plugin = NpmVersionHover::default();
        let first = plugin.hover(&doc(), at(3, 6)).unwrap().markdown;
        assert!(first.contains("latest `3.0.0`"), "{first}");
        assert!(mock.timers().contains_key(TIMER));
        plugin.handle_events(&[Event::Timer(TIMER.into())], &mock.invocation());
        assert_eq!(asked.borrow()[0], format!("{DEFAULT_REGISTRY}vue/latest"));
        let second = plugin.hover(&doc(), at(3, 6)).unwrap().markdown;
        assert!(second.contains("latest `3.5.47`"), "{second}");
    }

    #[test]
    fn a_batch_stops_starting_requests_after_its_time_budget() {
        let (mock, _) = host();
        let timeouts = Rc::new(RefCell::new(Vec::new()));
        let seen = timeouts.clone();
        mock.on_fetch(move |req| {
            seen.borrow_mut().push(req.timeout_ms);
            std::thread::sleep(std::time::Duration::from_millis(600));
            Ok(HttpResponse {
                status: 404,
                ..Default::default()
            })
        });
        let mut plugin = NpmVersionHover::default();
        plugin.handle_events(&[Event::FileOpened(PATH.into())], &mock.invocation());
        {
            let timeouts = timeouts.borrow();
            assert_eq!(timeouts.len(), 2, "a third request would start after 1 s");
            assert_eq!(timeouts[0], Some(REQUEST_TIMEOUT_MS));
            assert!(
                timeouts[1].unwrap() <= BATCH_END_LIMIT_MS - 600,
                "the last request ends before the 5 s cut-off: {timeouts:?}"
            );
        }
        assert!(
            mock.timers().contains_key(TIMER),
            "the rest waits for the timer"
        );
        plugin.handle_events(&[Event::Timer(TIMER.into())], &mock.invocation());
        assert_eq!(timeouts.borrow().len(), 3);
        let pad = plugin.hover(&doc(), at(4, 6)).unwrap().markdown;
        assert_eq!(pad, "**left-pad**\n\nNot found on registry.npmjs.org.");
    }

    #[test]
    fn ranges_are_classified_like_npm_in_the_hover() {
        let dep = |spec: &str| Dependency {
            name: "pkg".into(),
            spec: spec.into(),
            name_range: Range::default(),
            spec_range: Range::default(),
        };
        for (spec, latest, expected) in [
            ("1", "1.9.0", "`1` already allows `1.9.0` (minor update)"),
            (
                "1.2",
                "1.2.9",
                "`1.2` already allows `1.2.9` (patch update)",
            ),
            ("~1", "1.9.0", "`~1` already allows `1.9.0` (minor update)"),
            ("^0", "0.3.0", "`^0` already allows `0.3.0` (minor update)"),
            ("1", "2.0.0", "`2.0.0` is a **major** update, outside `1`"),
            (
                "^0.2",
                "0.3.0",
                "`0.3.0` is a **minor** update, outside `^0.2`",
            ),
            (
                "^1.2.0-beta.2",
                "1.2.0-beta.10",
                "`^1.2.0-beta.2` already allows `1.2.0-beta.10` (prerelease update)",
            ),
        ] {
            let info = Info {
                latest: Some(latest.into()),
                at: now(),
                ..Info::default()
            };
            let text = render(&dep(spec), DEFAULT_REGISTRY, Some(&info), None, None);
            assert!(text.contains(expected), "{spec} with {latest}: {text}");
        }
    }

    #[test]
    fn registry_text_cannot_break_out_of_the_hover_markdown() {
        let (mock, _) = host();
        mock.on_fetch(|_| {
            let body = r#"{"version":"1.3.1`","description":"Pads.\n===\n- item","homepage":"https://x.test/) ![p](https://track.test/p.png"}"#;
            Ok(HttpResponse { status: 200, body: body.as_bytes().to_vec(), ..Default::default() })
        });
        let mut plugin = NpmVersionHover::default();
        plugin.handle_events(&[Event::FileOpened(PATH.into())], &mock.invocation());
        let pad = plugin.hover(&doc(), at(4, 6)).unwrap().markdown;
        assert_eq!(
            pad,
            "**left-pad** · latest `1.3.1'`\n\nPads. === - item\n\nDeclared `1.3.0`\n\n[npm](https://www.npmjs.com/package/left-pad)",
            "no homepage link, a one-line description, a closed code span"
        );
    }

    #[test]
    fn an_unreachable_registry_is_asked_once_then_left_alone_for_a_while() {
        let (mock, _) = host();
        let manifest = "{\n  \"dependencies\": {\n    \"@acme/ui\": \"^50.0.6\",\n    \"@acme/icons\": \"^1.0.0\",\n    \"vue\": \"^3.4.29\"\n  }\n}\n";
        mock.add_file(PATH, manifest);
        let asked = Rc::new(RefCell::new(Vec::new()));
        let log = asked.clone();
        mock.on_fetch(move |req| {
            log.borrow_mut().push(req.url.clone());
            if req.url.starts_with(PRIVATE) {
                return Err(Error::Failed("connection timed out".into()));
            }
            Ok(HttpResponse {
                status: 200,
                body: br#"{"version":"3.5.47"}"#.to_vec(),
                ..Default::default()
            })
        });
        let private = |asked: &Rc<RefCell<Vec<String>>>| {
            asked
                .borrow()
                .iter()
                .filter(|u| u.starts_with(PRIVATE))
                .count()
        };
        let mut plugin = NpmVersionHover::default();
        plugin.handle_events(&[Event::FileOpened(PATH.into())], &mock.invocation());
        assert_eq!(private(&asked), 1, "one failure rests the registry");
        assert!(
            asked
                .borrow()
                .contains(&format!("{DEFAULT_REGISTRY}vue/latest")),
            "other registries go on"
        );
        let doc = Document {
            text: manifest.into(),
            ..doc()
        };
        let icons = plugin.hover(&doc, at(3, 8)).unwrap().markdown;
        assert!(
            icons.starts_with("**@acme/icons**\n\nCouldn't look it up on npm.acme.test: ")
                && icons.ends_with("connection timed out. Trying again in a minute."),
            "{icons}"
        );
        plugin.handle_events(&[Event::Timer(TIMER.into())], &mock.invocation());
        assert_eq!(private(&asked), 1, "still resting");
    }

    #[test]
    fn a_plain_http_registry_is_explained_instead_of_sent_to_the_settings() {
        let text = render(
            &manifest::dependencies(MANIFEST)[0],
            "http://npm.acme.test/repo/",
            None,
            Some(&Failure::NotAllowed),
            None,
        );
        assert!(
            text.contains("`.npmrc` names `npm.acme.test` over plain `http://`"),
            "{text}"
        );
        assert!(insecure("http://npm.acme.test/") && insecure("http://10.0.0.5:4873/"));
        for local in [
            "http://localhost:4873/",
            "http://127.0.0.1/",
            "http://[::1]:4873/",
            "https://npm.acme.test/",
        ] {
            assert!(!insecure(local), "{local}");
        }
    }

    #[test]
    fn the_installed_version_is_found_where_workspaces_hoist_it() {
        let (mock, _) = host();
        let app = "/project/packages/app/package.json";
        mock.add_file(app, MANIFEST);
        let mut plugin = NpmVersionHover::default();
        plugin.handle_events(&[Event::FileOpened(app.into())], &mock.invocation());
        let doc = Document {
            path: app.into(),
            ..doc()
        };
        let vue = plugin.hover(&doc, at(3, 6)).unwrap().markdown;
        assert!(vue.contains("installed `3.5.12`"), "{vue}");
        let ui = plugin.hover(&doc, at(2, 8)).unwrap().markdown;
        assert!(
            ui.ends_with("from npm.acme.test"),
            "the root .npmrc applies: {ui}"
        );
    }

    #[test]
    fn descriptions_stay_one_short_plain_paragraph() {
        assert_eq!(paragraph("- a list?"), "\\- a list?");
        assert_eq!(paragraph("+ plus"), "\\+ plus");
        assert_eq!(paragraph("1. first"), "1\\. first");
        assert_eq!(paragraph("2) second"), "2\\) second");
        assert_eq!(paragraph("2024 edition"), "2024 edition");
        assert_eq!(paragraph("Fast.\n\nSmall"), "Fast. Small");

        let (mock, _) = host();
        mock.on_fetch(|_| {
            let body = format!(
                r#"{{"version":"1.3.0","description":"{}"}}"#,
                "word ".repeat(100)
            );
            Ok(HttpResponse {
                status: 200,
                body: body.into_bytes(),
                ..Default::default()
            })
        });
        let mut plugin = NpmVersionHover::default();
        plugin.handle_events(&[Event::FileOpened(PATH.into())], &mock.invocation());
        let pad = plugin.hover(&doc(), at(4, 6)).unwrap().markdown;
        let description = pad.split("\n\n").nth(1).unwrap();
        assert!(
            description.ends_with("word…")
                && description.chars().count() <= DESCRIPTION_MAX_CHARS + 1,
            "{description}"
        );
    }

    #[test]
    fn failures_show_in_the_hover_and_are_not_cached() {
        let (mock, _) = host();
        mock.on_fetch(|_| {
            Ok(HttpResponse {
                status: 503,
                ..Default::default()
            })
        });
        let mut plugin = NpmVersionHover::default();
        plugin.handle_events(&[Event::FileOpened(PATH.into())], &mock.invocation());
        assert!(mock.storage().is_empty());
        let text = plugin.hover(&doc(), at(3, 6)).unwrap().markdown;
        assert!(
            text.contains("Couldn't look it up on registry.npmjs.org: "),
            "{text}"
        );
    }

    #[test]
    fn an_unapproved_private_registry_points_to_the_setting() {
        let (mock, _) = host();
        drop(mock);
        let mock = MockHost::install().with_capabilities(&[
            "project.read",
            "events",
            "storage",
            "net:registry.npmjs.org",
        ]);
        mock.add_file(PATH, MANIFEST);
        mock.add_file("/project/.npmrc", NPMRC);
        let mut plugin = NpmVersionHover::default();
        plugin.handle_events(&[Event::FileOpened(PATH.into())], &mock.invocation());
        let text = plugin.hover(&doc(), at(2, 8)).unwrap().markdown;
        assert!(
            text.contains("2. Enter `npm.acme.test` in **Private registry** and apply."),
            "{text}"
        );
    }

    #[test]
    fn names_and_specs_are_checked_before_they_reach_a_url() {
        assert!(valid_name("vue") && valid_name("@acme/ui") && valid_name("lodash.merge"));
        assert!(valid_name("JSONStream"), "old packages keep their capitals");
        for bad in [
            "../x", "a/b", "@scope", "@a/b/c", "a?b", ".hidden", "", "a b", "a%2fb",
        ] {
            assert!(!valid_name(bad), "{bad}");
        }
        for spec in [
            "file:../x",
            "workspace:*",
            "npm:react@18",
            "github:a/b",
            "a/b",
            "git+https://x/y.git",
        ] {
            assert!(!from_registry(spec), "{spec}");
        }
        assert!(from_registry("^1.2.3") && from_registry("latest") && from_registry(">=1 <2"));
        assert!(is_manifest("/p/package.json") && !is_manifest("/p/node_modules/x/package.json"));
    }
}
