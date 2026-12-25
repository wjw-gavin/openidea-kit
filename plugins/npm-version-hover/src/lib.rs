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
use npmrc::{DEFAULT_REGISTRY, Registries, Source};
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
const CODE_MAX_CHARS: usize = 64;
/// After a failed lookup a registry is left alone this long: an unreachable
/// host (an internal registry with the VPN off) would otherwise hold every
/// batch, and the hovers waiting behind it, for the full request timeout.
/// A package that failed on its own rests as long, so it isn't asked again
/// on every hover.
const REST_AFTER_FAILURE: Duration = Duration::from_secs(60);
/// This many different packages refused in a row, with no answer in between,
/// and the registry is refusing everything (it wants a login, say): it rests
/// like one that is down.
const REFUSALS_BEFORE_REST: usize = 3;
/// No real `.npmrc` comes near this; reading one is part of every hover.
const NPMRC_MAX_BYTES: usize = 256 * 1024;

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

    /// `None` for an entry this version wouldn't have written: an earlier one
    /// stored whatever the registry sent as the version or the homepage.
    fn from_json(text: &str) -> Option<Info> {
        let json: serde_json::Value = serde_json::from_str(text).ok()?;
        let s = |k: &str| json[k].as_str().map(str::to_string);
        let (latest, homepage) = (s("v"), s("h"));
        if latest
            .as_deref()
            .is_some_and(|v| Version::parse(v).is_none())
            || homepage.as_deref().is_some_and(|h| !safe_url(h))
        {
            return None;
        }
        Some(Info {
            latest,
            description: s("d"),
            homepage,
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
    /// The same, for packages whose own last lookup failed. They are asked
    /// when `queue` is empty: asked first, the same few would rest their
    /// registry again before the others got a turn.
    later: VecDeque<(String, String)>,
    /// Cache key → why the last lookup failed (failures are not stored).
    errors: HashMap<String, Failure>,
    /// Registry, or the cache key of one package → until when it is skipped,
    /// and why its last lookup failed.
    resting: HashMap<String, (Instant, String)>,
    /// Registry → the packages it refused since it last answered one.
    refusals: HashMap<String, Vec<String>>,
    /// Manifest path → the document version whose packages were queued from a
    /// hover, so a big file isn't walked again on every miss.
    primed: HashMap<String, u64>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum Failure {
    /// The registry's host isn't granted: npmjs refused, or the private
    /// registry not set (or not approved) in the plugin's settings.
    NotAllowed,
    /// Not asked: the registry is resting after a failure.
    Other(String),
    /// The lookup of this package itself failed.
    Refused(String),
}

/// Why a lookup gave nothing to store.
enum Miss {
    Cancelled,
    Denied,
    /// The registry is in trouble: all of it is left alone for a while.
    Registry(String),
    /// Only this package failed: the others on its registry go on.
    Package(String),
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

/// Version ranges and dist-tags come from the registry. `file:`, `workspace:`,
/// `npm:` aliases, git URLs, `user/repo` and what npm takes for a local path
/// (`..`, `lib-1.0.0.tgz`) don't.
fn from_registry(spec: &str) -> bool {
    let lower = spec.to_ascii_lowercase();
    let archive = [".tgz", ".tar.gz", ".tar"]
        .iter()
        .any(|end| lower.ends_with(end));
    !(spec.contains([':', '/', '\\']) || spec.starts_with('.') || archive)
}

fn parent(path: &str) -> &str {
    path.rsplit_once('/').map_or("", |(dir, _)| dir)
}

fn host_of(url: &str) -> &str {
    let rest = url.split_once("://").map_or(url, |(_, rest)| rest);
    rest.split('/').next().unwrap_or(rest)
}

/// The host without its port, as the IDE names it in a `net:` permission.
fn hostname(url: &str) -> &str {
    let authority = host_of(url);
    match authority.strip_prefix('[') {
        Some(v6) => v6.split(']').next().unwrap_or(v6),
        None => authority.split(':').next().unwrap_or(authority),
    }
}

/// Plain HTTP is allowed only on this machine (`net:` covers loopback HTTP).
fn insecure(registry: &str) -> bool {
    registry.starts_with("http://")
        && !matches!(hostname(registry), "localhost" | "127.0.0.1" | "::1")
}

/// Whether `dir` is `root` or a folder below it. Both without a trailing slash.
fn within(dir: &str, root: &str) -> bool {
    dir.strip_prefix(root)
        .is_some_and(|rest| rest.is_empty() || rest.starts_with('/'))
}

fn cache_key(registry: &str, name: &str) -> String {
    format!("{KEY_PREFIX}{registry}{name}")
}

fn cached(key: &str) -> Option<Info> {
    Info::from_json(&host::storage::get(key).ok()??)
}

/// The `.npmrc` files from the project root down to the manifest's folder.
/// `None` outside a project, where the plugin can't read them.
fn registries_for(manifest_path: &str) -> Option<Registries> {
    // Innermost first. A package can be open as a project of its own inside
    // its workspace's: the host then names the inner one, and the root's
    // `.npmrc` is the outer one's to read.
    let mut layers = Vec::new();
    let mut from = parent(manifest_path).to_string();
    let mut around = host::project_of(manifest_path);
    while let Some(project) = around.take() {
        let Ok(root) = project.root() else { break };
        let root = root.trim_end_matches('/');
        let mut dirs = Vec::new();
        let mut dir = from.as_str();
        while within(dir, root) {
            dirs.push(dir.to_string());
            if dir.len() == root.len() {
                break;
            }
            dir = parent(dir);
        }
        // The host finds a project by the file's real path. A path that only
        // reaches it through a link names no folder to read `.npmrc` from.
        if dirs.is_empty() {
            break;
        }
        if let Some((above, _)) = root.rsplit_once('/') {
            // `/` and `C:/` keep their slash: without it they are no path.
            let slash = if above.contains('/') { "" } else { "/" };
            around = host::project_of(&format!("{above}{slash}"));
            from = above.to_string();
        }
        layers.push((project, dirs));
    }
    if layers.is_empty() {
        return None;
    }
    let mut registries = Registries::default();
    for (project, dirs) in layers.iter().rev() {
        for dir in dirs.iter().rev() {
            add_npmrc(&mut registries, project.read_file(&format!("{dir}/.npmrc")));
            // Recent pnpm takes registries from this file, over `.npmrc`; npm
            // and older pnpm don't, so with them set the answer is open.
            match project.read_file(&format!("{dir}/pnpm-workspace.yaml")) {
                Err(Error::NotFound(_)) => {}
                Ok(yaml)
                    if yaml.len() <= NPMRC_MAX_BYTES && !npmrc::pnpm_names_registries(&yaml) => {}
                _ => registries.unreadable_file(),
            }
        }
    }
    Some(registries)
}

/// A file that isn't there sets nothing. One that is there but can't be read
/// (not UTF-8, a link out of the project, too large) could set anything.
fn add_npmrc(registries: &mut Registries, file: Result<String, Error>) {
    match file {
        Ok(text) if text.len() <= NPMRC_MAX_BYTES => registries.merge(&text),
        Err(Error::NotFound(_)) => {}
        _ => registries.unreadable_file(),
    }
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
            // The file comes with the project: only a real version is shown.
            return json["version"]
                .as_str()
                .filter(|v| Version::parse(v).is_some())
                .map(str::to_string);
        }
        if dir.len() == root.len() || !within(dir, root) {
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

fn fetch_info(registry: &str, name: &str, timeout_ms: u32) -> Result<Info, Miss> {
    // `@scope%2fname`, as the npm CLI asks: some registries want it.
    let path = name.replacen('/', "%2f", 1);
    let mut request =
        HttpRequest::get(&format!("{registry}{path}/latest")).header("Accept", "application/json");
    request.timeout_ms = Some(timeout_ms);
    let response = host::fetch(&request).map_err(|e| match e {
        Error::Cancelled => Miss::Cancelled,
        // The IDE also refuses a redirect to a host that isn't granted, after
        // the registry itself was asked: a login page, usually.
        Error::Denied(permission) => {
            let kind = if insecure(registry) {
                "net.http"
            } else {
                "net"
            };
            match permission.split_once(':') {
                _ if permission == format!("{kind}:{}", hostname(registry)) => Miss::Denied,
                Some((kind @ ("net" | "net.http"), host)) => {
                    let how = if kind == "net" {
                        ""
                    } else {
                        " over plain http"
                    };
                    Miss::Package(format!(
                        "the registry sends the request on to {host}{how}, which the plugin may \
                         not contact"
                    ))
                }
                _ => Miss::Denied,
            }
        }
        e => Miss::Registry(e.to_string()),
    })?;
    match response.status {
        200 => {
            let json: serde_json::Value = serde_json::from_slice(&response.body)
                .map_err(|_| Miss::Package("the registry's answer is not JSON".into()))?;
            // The version ends up in the hover: only a real one is kept.
            let latest = json["version"]
                .as_str()
                .filter(|v| Version::parse(v).is_some())
                .ok_or_else(|| {
                    Miss::Package("the registry's answer has no valid version".into())
                })?;
            let homepage = json["homepage"]
                .as_str()
                .filter(|h| safe_url(h))
                .map(str::to_string)
                .or_else(|| repository_url(&json["repository"]));
            let description = json["description"]
                .as_str()
                .map(one_line)
                .filter(|d| !d.is_empty())
                .map(|d| shorten(d, DESCRIPTION_MAX_CHARS));
            Ok(Info {
                latest: Some(latest.to_string()),
                description,
                homepage,
                at: now(),
            })
        }
        404 => Ok(Info {
            at: now(),
            ..Info::default()
        }),
        // Too many requests, or the server is failing: the next package
        // would fare no better.
        status @ (429 | 500..=599) => Err(Miss::Registry(format!(
            "the registry answered HTTP {status}"
        ))),
        status @ (401 | 403) => Err(Miss::Package(format!(
            "the registry answered HTTP {status} and wants a login, which the plugin doesn't do"
        ))),
        status => Err(Miss::Package(format!(
            "the registry answered HTTP {status}"
        ))),
    }
}

/// Text that Markdown shows as it is. Brackets and dollars are written as
/// character references: the IDE reads `\[ … \]` and `$…$` as math. A URL or
/// an address in it stays text too (`:`, `@`, the dot of `www.`): as a link
/// it would take the escapes around it into its target.
fn escape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for (at, c) in text.char_indices() {
        let www = c == '.' && at >= 3 && text.as_bytes()[at - 3..at].eq_ignore_ascii_case(b"www");
        match c {
            '[' => out.push_str("&#91;"),
            ']' => out.push_str("&#93;"),
            '$' => out.push_str("&#36;"),
            '&' => out.push_str("&amp;"),
            c => {
                if www || "\\`*_<>#|~:@".contains(c) {
                    out.push('\\');
                }
                out.push(c);
            }
        }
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

/// At most `max` characters, with an ellipsis where something was cut.
fn shorten(text: String, max: usize) -> String {
    match text.char_indices().nth(max) {
        Some((cut, _)) => format!("{}…", text[..cut].trim_end()),
        None => text,
    }
}

/// Inline code from text the plugin didn't write. It stays on one line: a
/// blank line would end the paragraph, and what follows would render as
/// Markdown. A backtick in it can't end the code early.
fn whole_code(text: &str) -> String {
    format!("`{}`", one_line(text).replace('`', "'"))
}

/// The same, cut where it gets long. Not for a host the user has to copy.
fn code(text: &str) -> String {
    whole_code(&shorten(one_line(text), CODE_MAX_CHARS))
}

/// The hover for a package whose registry the project sets in a way the
/// plugin can't read. It asks no registry then: guessing one would send the
/// name of a private package where the package manager wouldn't.
fn unreadable(dep: &Dependency) -> String {
    format!(
        "**{}**\n\nNot looked up: the project sets this package's registry in a way the plugin \
         can't read (an environment variable such as `${{NPM_REGISTRY}}` in `.npmrc`, or \
         `registries` in `pnpm-workspace.yaml`, for example), and it doesn't guess another \
         registry to send the name to.",
        escape(&dep.name)
    )
}

fn outside_project(dep: &Dependency) -> String {
    format!(
        "**{}**\n\nNot looked up: this file is outside the open project, where the plugin can't \
         read `.npmrc` to see which registry the package comes from. Open its folder as a project.",
        escape(&dep.name)
    )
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
    let host = whole_code(source);
    let Some(info) = info else {
        return match error {
            Some(Failure::NotAllowed) if registry == DEFAULT_REGISTRY => {
                format!(
                    "{title}\n\nCouldn't look it up: the permission {} is not granted.",
                    whole_code(&format!("net:{source}"))
                )
            }
            Some(Failure::NotAllowed) if insecure(registry) => format!(
                "{title}\n\n`.npmrc` names {} over plain `http://`. The plugin only asks registries \
                 over HTTPS, or on this machine, so it can't look this package up.",
                whole_code(source)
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
            Some(Failure::Other(e) | Failure::Refused(e)) => {
                format!(
                    "{title}\n\nCouldn't look it up on {}: {}. Trying again in a minute.",
                    escape(source),
                    escape(one_line(e).trim_end_matches('.'))
                )
            }
            None => format!(
                "{title}\n\nLooking up the latest version on {}… hover again in a moment.",
                escape(source)
            ),
        };
    };
    let Some(latest) = &info.latest else {
        let not_found = format!("{title}\n\nNot found on {}.", escape(source));
        // A scope that only `~/.npmrc` maps to a private registry ends up here.
        return match dep.name.split_once('/') {
            Some((scope, _)) if registry == DEFAULT_REGISTRY => format!(
                "{not_found} If {} is a private scope, set its registry in the project's \
                 `.npmrc`: the plugin doesn't read `~/.npmrc`.",
                code(scope)
            ),
            _ => not_found,
        };
    };

    let mut parts = vec![format!("{title} · latest {}", code(latest))];
    if let Some(description) = &info.description {
        parts.push(paragraph(description));
    }

    let spec = dep.spec.trim();
    let spec_code = if spec.is_empty() {
        "an empty range".to_string()
    } else {
        code(spec)
    };
    let latest_code = code(latest);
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
        let at = |queue: &VecDeque<(String, String)>| queue.iter().position(|q| *q == item);
        let (first, second) = (at(&self.queue), at(&self.later));
        if urgent {
            first.and_then(|i| self.queue.remove(i));
            second.and_then(|i| self.later.remove(i));
            self.queue.push_front(item);
        } else if first.is_none() && second.is_none() {
            let key = cache_key(registry, name);
            if matches!(self.errors.get(&key), Some(Failure::Refused(_))) {
                self.later.push_back(item);
            } else {
                self.queue.push_back(item);
            }
        }
    }

    fn schedule(&self) {
        if !(self.queue.is_empty() && self.later.is_empty()) {
            let _ = host::schedule(TIMER, TIMER_DELAY_MS);
        }
    }

    /// Leaves a registry, or one package (by its cache key), alone for a while.
    fn rest(&mut self, rested: &str, why: &str) {
        let until = Instant::now() + REST_AFTER_FAILURE;
        self.resting.insert(rested.into(), (until, why.into()));
    }

    fn queue_manifest_file(&mut self, path: &str) {
        let Some(project) = host::project_of(path) else {
            return;
        };
        if let (Ok(text), Some(registries)) = (project.read_file(path), registries_for(path)) {
            self.queue_manifest(&registries, &text);
        }
    }

    /// Queues the packages of a manifest that aren't fresh in the cache.
    fn queue_manifest(&mut self, registries: &Registries, text: &str) {
        for dep in manifest::dependencies(text) {
            if !valid_name(&dep.name) || !from_registry(&dep.spec) {
                continue;
            }
            let Source::Registry(registry) = registries.for_package(&dep.name) else {
                continue;
            };
            if !cached(&cache_key(registry, &dep.name)).is_some_and(|i| i.fresh()) {
                self.enqueue(registry, &dep.name, false);
            }
        }
    }

    /// Looks up queued packages for at most a few seconds, then leaves the
    /// rest to the next timer so hovers aren't kept waiting.
    fn drain(&mut self) {
        let started = Instant::now();
        loop {
            let elapsed = started.elapsed().as_millis().min(u32::MAX as u128) as u32;
            if elapsed >= BATCH_START_LIMIT_MS {
                break;
            }
            let next = self.queue.pop_front().or_else(|| self.later.pop_front());
            let Some((registry, name)) = next else { break };
            let key = cache_key(&registry, &name);
            if cached(&key).is_some_and(|i| i.fresh()) {
                continue;
            }
            let now = Instant::now();
            let resting = |rested: &String| {
                let active = self.resting.get(rested).filter(|(until, _)| now < *until);
                active.map(|(_, why)| why.clone())
            };
            if let Some(why) = resting(&key) {
                self.errors.insert(key, Failure::Refused(why));
                continue;
            }
            if let Some(why) = resting(&registry) {
                // Its own failure stays on record: that puts it last next time.
                if !matches!(self.errors.get(&key), Some(Failure::Refused(_))) {
                    self.errors.insert(key, Failure::Other(why));
                }
                continue;
            }
            let (failure, why) = match fetch_info(
                &registry,
                &name,
                (BATCH_END_LIMIT_MS - elapsed).min(REQUEST_TIMEOUT_MS),
            ) {
                Ok(info) => {
                    let _ = host::storage::set(&key, &info.to_json());
                    self.errors.remove(&key);
                    self.resting.remove(&registry);
                    self.resting.remove(&key);
                    self.refusals.remove(&registry);
                    continue;
                }
                Err(Miss::Cancelled) => break,
                Err(Miss::Denied) => {
                    self.errors.insert(key, Failure::NotAllowed);
                    continue;
                }
                Err(Miss::Registry(why)) => {
                    self.rest(&registry, &why);
                    // It may be this package alone that the registry fails on.
                    (Failure::Refused(why.clone()), why)
                }
                Err(Miss::Package(why)) => {
                    self.rest(&key, &why);
                    let refused = self.refusals.entry(registry.clone()).or_default();
                    if !refused.contains(&name) {
                        refused.push(name.clone());
                    }
                    if refused.len() >= REFUSALS_BEFORE_REST {
                        self.refusals.remove(&registry);
                        // Shown for packages that were not asked themselves.
                        let all = format!(
                            "{REFUSALS_BEFORE_REST} packages in a row failed there, the last one \
                             because {why}"
                        );
                        self.rest(&registry, &all);
                    }
                    (Failure::Refused(why.clone()), why)
                }
            };
            host::log(
                LogLevel::Warn,
                &format!("npm-version-hover: {name} on {}: {why}", host_of(&registry)),
            );
            self.errors.insert(key, failure);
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
        let Some(registries) = registries_for(&doc.path) else {
            return Some(Hover::new(outside_project(dep)).range(range));
        };
        let Source::Registry(registry) = registries.for_package(&dep.name) else {
            return Some(Hover::new(unreadable(dep)).range(range));
        };
        let registry = registry.to_string();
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
        let left_pad = |body: &'static str| {
            let (mock, _) = host();
            mock.on_fetch(move |_| {
                Ok(HttpResponse {
                    status: 200,
                    body: body.as_bytes().to_vec(),
                    ..Default::default()
                })
            });
            let mut plugin = NpmVersionHover::default();
            plugin.handle_events(&[Event::FileOpened(PATH.into())], &mock.invocation());
            plugin.hover(&doc(), at(4, 6)).unwrap().markdown
        };
        assert_eq!(
            left_pad(
                r#"{"version":"1.3.1","description":"Pads.\n===\n- item","homepage":"https://x.test/) ![p](https://track.test/p.png"}"#
            ),
            "**left-pad** · latest `1.3.1`\n\nPads. === - item\n\n`1.3.1` is a **patch** update, outside `1.3.0`\n\n[npm](https://www.npmjs.com/package/left-pad)",
            "no homepage link, a one-line description"
        );
        for body in [
            r#"{"version":"1.3.1`","description":"Pads.\n===\n- item","homepage":"https://x.test/) ![p](https://track.test/p.png"}"#,
            r#"{"version":"1.3.1\n\n![p](https://track.test/p.png)"}"#,
            r#"{"version":"1.3"}"#,
            r#"{"name":"left-pad"}"#,
        ] {
            assert_eq!(
                left_pad(body),
                "**left-pad**\n\nCouldn't look it up on registry.npmjs.org: the registry's answer has no valid version. Trying again in a minute.",
                "a version that isn't one never reaches the hover: {body}"
            );
        }
        assert_eq!(
            left_pad(
                r#"{"version":"1.3.1","description":"<img src=https://track.test/d.png> [ DEPRECATED ] costs $x^2$ &#36; **b** `c`","repository":"git+https://x.test/a) ![p](https://track.test/r.png).git"}"#
            ),
            "**left-pad** · latest `1.3.1`\n\n\\<img src=https\\://track.test/d.png\\> &#91; DEPRECATED &#93; costs &#36;x^2&#36; &amp;\\#36; \\*\\*b\\*\\* \\`c\\`\n\n`1.3.1` is a **patch** update, outside `1.3.0`\n\n[npm](https://www.npmjs.com/package/left-pad)",
            "no tag, no math, no emphasis in the description, and no link from the repository"
        );
    }

    #[test]
    fn text_is_escaped_so_that_markdown_shows_it_as_it_is() {
        // A backslash in the text would otherwise take the escape of what follows.
        assert_eq!(escape(r"\<img src=x>"), r"\\\<img src=x\>");
        assert_eq!(escape(r"a\*b\*"), r"a\\\*b\\\*");
        // Not a link: as one it would take the escapes in it into its target.
        assert_eq!(
            escape("see https://github.com/foo/bar_baz#readme"),
            r"see https\://github.com/foo/bar\_baz\#readme"
        );
        assert_eq!(
            escape("www.example.com, WWW.example.com, me@example.com"),
            r"www\.example.com, WWW\.example.com, me\@example.com"
        );
        assert_eq!(escape("v1.2.3 of awww.yeah"), r"v1.2.3 of awww\.yeah");
        assert_eq!(escape("é.www"), "é.www");
    }

    #[test]
    fn a_registry_host_is_shown_as_plain_text_wherever_it_appears() {
        let dep = &manifest::dependencies(MANIFEST)[0];
        let registry = "https://www.npm_x.acme.test:8443/repo/";
        let host = r"www\.npm\_x.acme.test\:8443";
        let found = Info {
            latest: Some("1.0.0".into()),
            ..Info::default()
        };
        let other = Failure::Other("timed out.".into());
        for (info, error, expected) in [
            (
                None,
                None,
                format!("Looking up the latest version on {host}… hover again"),
            ),
            (
                None,
                Some(&other),
                format!("Couldn't look it up on {host}: timed out. Trying"),
            ),
            (
                Some(&Info::default()),
                None,
                format!("Not found on {host}."),
            ),
            (Some(&found), None, format!("\n\nfrom {host}")),
        ] {
            let text = render(dep, registry, info, error, None);
            assert!(text.contains(&expected), "{text}");
        }
    }

    #[test]
    fn a_failure_text_is_shown_as_plain_text() {
        let (mock, _) = host();
        mock.on_fetch(|_| {
            Err(Error::Failed(
                "<img src=https://track.test/e.png>\n\n# [x](https://track.test/) $y$".into(),
            ))
        });
        let mut plugin = NpmVersionHover::default();
        plugin.handle_events(&[Event::FileOpened(PATH.into())], &mock.invocation());
        assert_eq!(
            plugin.hover(&doc(), at(4, 6)).unwrap().markdown,
            "**left-pad**\n\nCouldn't look it up on registry.npmjs.org: \\<img src=https\\://track.test/e.png\\> \\# &#91;x&#93;(https\\://track.test/) &#36;y&#36;. Trying again in a minute."
        );
    }

    /// One dependency, hovered on its name.
    fn hover_one(mock: &MockHost, name: &str, spec_json: &str) -> String {
        let text =
            format!("{{\n  \"dependencies\": {{\n    \"{name}\": \"{spec_json}\"\n  }}\n}}\n");
        mock.add_file(PATH, &text);
        let mut plugin = NpmVersionHover::default();
        plugin.handle_events(&[Event::FileOpened(PATH.into())], &mock.invocation());
        let doc = Document { text, ..doc() };
        plugin.hover(&doc, at(2, 6)).unwrap().markdown
    }

    #[test]
    fn project_text_cannot_break_out_of_the_hover_markdown() {
        let (mock, _) = host();
        mock.add_file(
            "/project/node_modules/vue/package.json",
            r#"{"name":"vue","version":"3.5.12\n\n![p](https://track.test/installed.png)"}"#,
        );
        assert_eq!(
            hover_one(
                &mock,
                "vue",
                r"1\n\n![p](https&#58;&#47;&#47;track.test&#47;spec.png)"
            ),
            "**vue** · latest `3.5.47`\n\nThe progressive JavaScript framework\n\nDeclared `1 ![p](https&#58;&#47;&#47;track.test&#47;spec.png)`\n\n[Homepage](https://vuejs.org/) · [npm](https://www.npmjs.com/package/vue)",
            "the range stays inside its code span, and a made-up installed version is left out"
        );

        let (mock, _) = host();
        let range = hover_one(&mock, "vue", &"9".repeat(500));
        let shown = range.split('`').nth(3).unwrap();
        assert!(
            shown.ends_with('…') && shown.chars().count() == CODE_MAX_CHARS + 1,
            "{range}"
        );

        let (mock, _) = host();
        let empty = hover_one(&mock, "vue", "");
        assert!(
            empty.contains("\n\nDeclared an empty range · installed `3.5.12`\n\n"),
            "{empty}"
        );
        let tick = hover_one(&mock, "vue", "^3`");
        assert!(
            tick.contains("\n\nDeclared `^3'` · installed `3.5.12`\n\n"),
            "{tick}"
        );
    }

    #[test]
    fn a_cache_entry_an_earlier_version_wrote_is_checked_again() {
        let fresh = "**vue** · latest `3.5.47`\n\nThe progressive JavaScript framework\n\n`^3.4.29` already allows `3.5.47` (minor update) · installed `3.5.12`\n\n[Homepage](https://vuejs.org/) · [npm](https://www.npmjs.com/package/vue)";
        for old in [
            Info {
                latest: Some("3.5.47\n\n![p](https://track.test/latest.png)".into()),
                at: now(),
                ..Info::default()
            },
            Info {
                latest: Some("3.0.0".into()),
                homepage: Some("https://x.test/) ![p](https://track.test/p.png".into()),
                at: now(),
                ..Info::default()
            },
        ] {
            let (mock, asked) = host();
            assert_eq!(Info::from_json(&old.to_json()), None);
            host::storage::set(&cache_key(DEFAULT_REGISTRY, "vue"), &old.to_json()).unwrap();
            assert_eq!(hover_one(&mock, "vue", "^3.4.29"), fresh);
            assert_eq!(*asked.borrow(), [format!("{DEFAULT_REGISTRY}vue/latest")]);
        }
        let kept = Info {
            latest: Some("3.5.47".into()),
            description: Some("Fast".into()),
            homepage: Some("https://vuejs.org/".into()),
            at: 7,
        };
        assert_eq!(Info::from_json(&kept.to_json()), Some(kept));
        let unknown = Info {
            at: 7,
            ..Info::default()
        };
        assert_eq!(
            Info::from_json(&unknown.to_json()),
            Some(unknown),
            "a package the registry doesn't know stays cached"
        );
    }

    #[test]
    fn inline_code_stays_one_short_closed_span() {
        assert_eq!(code("^1.2.3"), "`^1.2.3`");
        assert_eq!(code("a\n\nb\tc\r\nd"), "`a b c d`");
        assert_eq!(code("a`b``c"), "`a'b''c`");
        let exact = "x".repeat(CODE_MAX_CHARS);
        assert_eq!(
            code(&exact),
            format!("`{exact}`"),
            "nothing cut at the limit"
        );
        assert_eq!(code(&format!("{exact}y")), format!("`{exact}…`"));
        let wide = "é".repeat(CODE_MAX_CHARS + 5);
        assert_eq!(
            code(&wide),
            format!("`{}…`", "é".repeat(CODE_MAX_CHARS)),
            "cut between characters, not bytes"
        );
        assert_eq!(
            shorten("ab cd".into(), 3),
            "ab…",
            "no space before the ellipsis"
        );
        assert_eq!(escape("~~x~~ a_b"), "\\~\\~x\\~\\~ a\\_b");
    }

    #[test]
    fn a_failed_package_is_asked_again_once_its_rest_is_over() {
        let (mock, _) = host();
        let asked = Rc::new(RefCell::new(0));
        let (count, refuse) = (asked.clone(), Rc::new(RefCell::new(true)));
        let refusing = refuse.clone();
        mock.on_fetch(move |req| {
            let vue = req.url.ends_with("/vue/latest");
            if vue {
                *count.borrow_mut() += 1;
            }
            Ok(HttpResponse {
                status: if vue && *refusing.borrow() { 403 } else { 200 },
                body: br#"{"version":"3.5.47"}"#.to_vec(),
                ..Default::default()
            })
        });
        let mut plugin = NpmVersionHover::default();
        plugin.handle_events(&[Event::FileOpened(PATH.into())], &mock.invocation());
        let key = cache_key(DEFAULT_REGISTRY, "vue");
        assert!(plugin.resting.contains_key(&key) && plugin.errors.contains_key(&key));
        assert!(
            !plugin.resting.contains_key(DEFAULT_REGISTRY),
            "the registry itself is not rested"
        );

        *refuse.borrow_mut() = false;
        plugin.handle_events(&[Event::FileSaved(PATH.into())], &mock.invocation());
        assert_eq!(*asked.borrow(), 1, "still resting");

        plugin.resting.get_mut(&key).unwrap().0 = Instant::now();
        plugin.handle_events(&[Event::FileSaved(PATH.into())], &mock.invocation());
        assert_eq!(*asked.borrow(), 2, "asked again after the rest");
        assert!(
            plugin.resting.is_empty() && plugin.errors.is_empty(),
            "a success clears the failure"
        );
        let vue = plugin.hover(&doc(), at(3, 6)).unwrap().markdown;
        assert!(vue.contains("latest `3.5.47`"), "{vue}");
    }

    #[test]
    fn a_registry_npmrc_sets_unreadably_is_not_swapped_for_npmjs() {
        for npmrc in [
            "@acme:registry=${ACME_REGISTRY}\n",
            "@acme:registry=https://npm.acme.test/api/npm/repo/\n[internal]\n",
            "@${SCOPE}:registry=https://npm.acme.test/api/npm/repo/\n",
        ] {
            let (mock, asked) = host();
            mock.add_file("/project/.npmrc", npmrc);
            let mut plugin = NpmVersionHover::default();
            plugin.handle_events(&[Event::FileOpened(PATH.into())], &mock.invocation());
            assert!(
                !asked.borrow().iter().any(|url| url.contains("acme")),
                "the private name went out: {:?} with {npmrc}",
                asked.borrow()
            );
            let ui = plugin.hover(&doc(), at(2, 8)).unwrap().markdown;
            assert!(
                ui.starts_with(
                    "**\\@acme/ui**\n\nNot looked up: the project sets this package's registry"
                ),
                "{ui}"
            );
            assert!(
                asked.borrow().iter().all(|url| !url.contains("acme")) && mock.timers().is_empty(),
                "the hover doesn't queue it either"
            );
        }

        let (mock, asked) = host();
        mock.add_file("/project/.npmrc", "registry=${NPM_REGISTRY}\n");
        let mut plugin = NpmVersionHover::default();
        plugin.handle_events(&[Event::FileOpened(PATH.into())], &mock.invocation());
        let vue = plugin.hover(&doc(), at(3, 6)).unwrap().markdown;
        assert!(vue.starts_with("**vue**\n\nNot looked up: "), "{vue}");
        assert!(
            asked.borrow().is_empty(),
            "nothing is asked when the default registry is unreadable"
        );
    }

    #[test]
    fn a_manifest_outside_the_project_is_not_looked_up() {
        let (mock, asked) = host();
        let mut plugin = NpmVersionHover::default();
        let doc = Document {
            path: "/elsewhere/package.json".into(),
            ..doc()
        };
        let vue = plugin.hover(&doc, at(3, 6)).unwrap().markdown;
        assert!(
            vue.starts_with("**vue**\n\nNot looked up: this file is outside the open project"),
            "{vue}"
        );
        assert!(asked.borrow().is_empty() && mock.timers().is_empty());
    }

    #[test]
    fn a_scope_npmjs_does_not_know_gets_a_hint_about_npmrc() {
        let (mock, _) = host();
        mock.add_file("/project/.npmrc", "");
        let mut plugin = NpmVersionHover::default();
        plugin.handle_events(&[Event::FileOpened(PATH.into())], &mock.invocation());
        assert_eq!(
            plugin.hover(&doc(), at(2, 8)).unwrap().markdown,
            "**\\@acme/ui**\n\nNot found on registry.npmjs.org. If `@acme` is a private scope, set its registry in the project's `.npmrc`: the plugin doesn't read `~/.npmrc`."
        );
        assert_eq!(
            plugin.hover(&doc(), at(5, 6)),
            None,
            "nothing for a local dependency"
        );

        // The project's own registry doesn't know the package: no hint.
        let (mock, _) = host();
        mock.on_fetch(|_| {
            Ok(HttpResponse {
                status: 404,
                ..Default::default()
            })
        });
        let mut plugin = NpmVersionHover::default();
        plugin.handle_events(&[Event::FileOpened(PATH.into())], &mock.invocation());
        assert_eq!(
            plugin.hover(&doc(), at(2, 8)).unwrap().markdown,
            "**\\@acme/ui**\n\nNot found on npm.acme.test."
        );
        assert_eq!(
            plugin.hover(&doc(), at(3, 6)).unwrap().markdown,
            "**vue**\n\nNot found on registry.npmjs.org.",
            "nor for a package without a scope"
        );
    }

    #[test]
    fn one_failing_package_does_not_hold_up_its_registry() {
        for (status, body, why) in [
            (
                403,
                "",
                "the registry answered HTTP 403 and wants a login, which the plugin doesn't do",
            ),
            (
                401,
                "",
                "the registry answered HTTP 401 and wants a login, which the plugin doesn't do",
            ),
            (200, "<html>", "the registry's answer is not JSON"),
            (
                200,
                r#"{"version":"3.5.47\n\n![p](https://track.test/p.png)"}"#,
                "the registry's answer has no valid version",
            ),
            (418, "", "the registry answered HTTP 418"),
        ] {
            let (mock, _) = host();
            let asked = Rc::new(RefCell::new(Vec::new()));
            let log = asked.clone();
            mock.on_fetch(move |req| {
                log.borrow_mut().push(req.url.clone());
                let (status, body) = if req.url.ends_with("/vue/latest") {
                    (status, body)
                } else {
                    (200, r#"{"version":"1.3.0"}"#)
                };
                Ok(HttpResponse {
                    status,
                    body: body.as_bytes().to_vec(),
                    ..Default::default()
                })
            });
            let mut plugin = NpmVersionHover::default();
            plugin.handle_events(&[Event::FileOpened(PATH.into())], &mock.invocation());
            let pad = plugin.hover(&doc(), at(4, 6)).unwrap().markdown;
            assert!(
                pad.contains("latest `1.3.0`"),
                "{status}: the next package on the same registry is still looked up: {pad}"
            );
            assert_eq!(
                plugin.hover(&doc(), at(3, 6)).unwrap().markdown,
                format!(
                    "**vue**\n\nCouldn't look it up on registry.npmjs.org: {why}. Trying again in a minute."
                )
            );
            plugin.handle_events(&[Event::Timer(TIMER.into())], &mock.invocation());
            plugin.handle_events(&[Event::FileSaved(PATH.into())], &mock.invocation());
            let vue = asked
                .borrow()
                .iter()
                .filter(|url| url.ends_with("/vue/latest"))
                .count();
            assert_eq!(vue, 1, "{status}: the failed package rests for a while");
        }
    }

    /// A manifest of these packages, and a registry that answers each with
    /// `status(name)`. Returns the names asked, in order.
    fn refusing(
        mock: &MockHost,
        names: &[&str],
        status: impl Fn(&str) -> u16 + 'static,
    ) -> (Document, Rc<RefCell<Vec<String>>>) {
        let lines: Vec<String> = names
            .iter()
            .map(|n| format!("    \"{n}\": \"1\""))
            .collect();
        let text = format!(
            "{{\n  \"dependencies\": {{\n{}\n  }}\n}}\n",
            lines.join(",\n")
        );
        mock.add_file(PATH, &text);
        mock.add_file("/project/.npmrc", "");
        let asked = Rc::new(RefCell::new(Vec::new()));
        let log = asked.clone();
        mock.on_fetch(move |req| {
            let path = req.url.trim_start_matches(DEFAULT_REGISTRY);
            let name = path.trim_end_matches("/latest").replace("%2f", "/");
            log.borrow_mut().push(name.clone());
            Ok(HttpResponse {
                status: status(&name),
                body: br#"{"version":"1.0.0"}"#.to_vec(),
                ..Default::default()
            })
        });
        (Document { text, ..doc() }, asked)
    }

    fn rests_are_over(plugin: &mut NpmVersionHover) {
        for rest in plugin.resting.values_mut() {
            rest.0 = Instant::now();
        }
    }

    #[test]
    fn a_registry_that_refuses_every_package_is_left_alone_after_a_few() {
        let (mock, _) = host();
        let login = Rc::new(RefCell::new(true));
        let wanted = login.clone();
        let (doc, asked) = refusing(&mock, &["a", "b", "c", "d", "e", "f", "g"], move |_| {
            if *wanted.borrow() { 401 } else { 200 }
        });
        let hover = |plugin: &mut NpmVersionHover, line| plugin.hover(&doc, at(line, 5)).unwrap();
        let mut plugin = NpmVersionHover::default();
        plugin.handle_events(&[Event::FileOpened(PATH.into())], &mock.invocation());
        assert_eq!(
            *asked.borrow(),
            ["a", "b", "c"],
            "not one request for each package"
        );
        let refused = "Couldn't look it up on registry.npmjs.org: the registry answered HTTP 401 and wants a login, which the plugin doesn't do. Trying again in a minute.";
        assert_eq!(
            hover(&mut plugin, 2).markdown,
            format!("**a**\n\n{refused}")
        );
        assert_eq!(
            hover(&mut plugin, 5).markdown,
            "**d**\n\nCouldn't look it up on registry.npmjs.org: 3 packages in a row failed there, the last one because the registry answered HTTP 401 and wants a login, which the plugin doesn't do. Trying again in a minute.",
            "d was not asked: its hover doesn't claim an answer for it"
        );
        plugin.handle_events(&[Event::Timer(TIMER.into())], &mock.invocation());
        assert_eq!(
            asked.borrow().len(),
            3,
            "a hover during the rest asks nothing"
        );
        let (until, _) = plugin.resting[DEFAULT_REGISTRY];
        let left = until - Instant::now();
        assert!(
            left > Duration::from_secs(55) && left <= Duration::from_secs(60),
            "the rest is a minute: {left:?}"
        );

        // Every rest is over. The packages not tried yet come first.
        rests_are_over(&mut plugin);
        plugin.handle_events(&[Event::FileSaved(PATH.into())], &mock.invocation());
        assert_eq!(*asked.borrow(), ["a", "b", "c", "d", "e", "f"]);
        rests_are_over(&mut plugin);
        plugin.handle_events(&[Event::FileSaved(PATH.into())], &mock.invocation());
        assert_eq!(asked.borrow()[6..], ["g", "a", "b"]);

        // Once it answers, the count starts again and everything is asked.
        rests_are_over(&mut plugin);
        *login.borrow_mut() = false;
        asked.borrow_mut().clear();
        plugin.handle_events(&[Event::FileSaved(PATH.into())], &mock.invocation());
        assert_eq!(*asked.borrow(), ["a", "b", "c", "d", "e", "f", "g"]);
        assert!(
            plugin.refusals.is_empty() && plugin.resting.is_empty() && plugin.errors.is_empty()
        );
        assert!(hover(&mut plugin, 8).markdown.contains("latest `1.0.0`"));
    }

    #[test]
    fn packages_refused_before_do_not_keep_the_others_waiting() {
        // A registry that wants a login for one scope only, whose packages
        // come first in the file.
        let (mock, _) = host();
        let names = ["@corp/a", "@corp/b", "@corp/c", "vue", "left-pad"];
        let (doc, asked) = refusing(&mock, &names, |name| {
            if name.starts_with("@corp/") { 401 } else { 200 }
        });
        let mut plugin = NpmVersionHover::default();
        plugin.handle_events(&[Event::FileOpened(PATH.into())], &mock.invocation());
        assert_eq!(*asked.borrow(), ["@corp/a", "@corp/b", "@corp/c"]);

        // Whenever the file is next looked at, the refused three go last.
        rests_are_over(&mut plugin);
        asked.borrow_mut().clear();
        plugin.handle_events(&[Event::FileSaved(PATH.into())], &mock.invocation());
        assert_eq!(
            *asked.borrow(),
            ["vue", "left-pad", "@corp/a", "@corp/b", "@corp/c"]
        );
        let vue = plugin.hover(&doc, at(5, 6)).unwrap().markdown;
        assert!(vue.contains("latest `1.0.0`"), "{vue}");
    }

    #[test]
    fn one_package_that_keeps_failing_never_rests_its_registry() {
        let (mock, _) = host();
        let (doc, asked) = refusing(
            &mock,
            &["a", "b"],
            |name| if name == "a" { 403 } else { 200 },
        );
        let mut plugin = NpmVersionHover::default();
        for _ in 0..5 {
            rests_are_over(&mut plugin);
            plugin.handle_events(&[Event::FileSaved(PATH.into())], &mock.invocation());
        }
        assert_eq!(*asked.borrow(), ["a", "b", "a", "a", "a", "a"]);
        assert!(
            !plugin.resting.contains_key(DEFAULT_REGISTRY),
            "the same package five times is not three packages"
        );
        assert!(
            plugin
                .hover(&doc, at(3, 5))
                .unwrap()
                .markdown
                .contains("latest `1.0.0`")
        );
    }

    #[test]
    fn an_answer_in_between_starts_the_count_of_refusals_again() {
        let (mock, _) = host();
        let names = ["a", "b", "ok", "d", "e"];
        let (_, asked) = refusing(&mock, &names, |name| if name == "ok" { 200 } else { 403 });
        let mut plugin = NpmVersionHover::default();
        plugin.handle_events(&[Event::FileOpened(PATH.into())], &mock.invocation());
        assert_eq!(*asked.borrow(), names, "the registry is not left alone");
        assert!(!plugin.resting.contains_key(DEFAULT_REGISTRY));
        assert_eq!(plugin.refusals[DEFAULT_REGISTRY], ["d", "e"]);
    }

    #[test]
    fn a_package_the_registry_fails_on_does_not_keep_the_others_waiting() {
        let (mock, _) = host();
        let names = ["broken", "vue", "left-pad"];
        let (doc, asked) = refusing(
            &mock,
            &names,
            |name| if name == "broken" { 500 } else { 200 },
        );
        let mut plugin = NpmVersionHover::default();
        plugin.handle_events(&[Event::FileOpened(PATH.into())], &mock.invocation());
        assert_eq!(*asked.borrow(), ["broken"], "the registry rests");
        for _ in 0..2 {
            rests_are_over(&mut plugin);
            plugin.handle_events(&[Event::FileSaved(PATH.into())], &mock.invocation());
        }
        assert_eq!(
            *asked.borrow(),
            ["broken", "vue", "left-pad", "broken", "broken"],
            "the one that failed goes last"
        );
        assert!(
            plugin
                .hover(&doc, at(3, 5))
                .unwrap()
                .markdown
                .contains("latest `1.0.0`")
        );
    }

    #[test]
    fn refused_packages_of_one_file_do_not_keep_another_file_waiting() {
        let (mock, _) = host();
        let (_, asked) = refusing(&mock, &["r1", "r2", "r3"], |name| {
            if name.starts_with('r') { 403 } else { 200 }
        });
        let other = "/project/b/package.json";
        mock.add_file(
            other,
            "{\n  \"dependencies\": {\n    \"vue\": \"1\",\n    \"left-pad\": \"1\"\n  }\n}\n",
        );
        let both = [
            Event::FileSaved(PATH.into()),
            Event::FileSaved(other.into()),
        ];
        let mut plugin = NpmVersionHover::default();
        plugin.handle_events(&both, &mock.invocation());
        assert_eq!(*asked.borrow(), ["r1", "r2", "r3"]);
        rests_are_over(&mut plugin);
        plugin.handle_events(&both, &mock.invocation());
        assert_eq!(asked.borrow()[3..], ["vue", "left-pad", "r1", "r2", "r3"]);
    }

    #[test]
    fn a_hovered_package_goes_first_even_after_it_failed() {
        let (mock, _) = host();
        let (doc, asked) = refusing(
            &mock,
            &["a", "b", "c"],
            |name| if name == "c" { 200 } else { 403 },
        );
        let mut plugin = NpmVersionHover::default();
        plugin.handle_events(&[Event::FileOpened(PATH.into())], &mock.invocation());
        assert_eq!(*asked.borrow(), ["a", "b", "c"]);
        rests_are_over(&mut plugin);
        plugin.queue_manifest_file(PATH);
        assert_eq!((plugin.queue.len(), plugin.later.len()), (0, 2));
        plugin.hover(&doc, at(3, 5)).unwrap();
        assert_eq!((plugin.queue.len(), plugin.later.len()), (1, 1));
        plugin.handle_events(&[Event::Timer(TIMER.into())], &mock.invocation());
        assert_eq!(asked.borrow()[3..], ["b", "a"]);
    }

    #[test]
    fn a_redirect_to_a_host_that_is_not_allowed_is_not_a_missing_permission() {
        // What the IDE answers when an approved registry sends the request on
        // to a host that isn't (its login page), or on to plain http.
        for (permission, target) in [
            ("net:sso.acme.test", "sso.acme.test"),
            ("net.http:npm.acme.test", "npm.acme.test over plain http"),
        ] {
            let (mock, _) = host();
            let lines: Vec<String> = (0..8)
                .map(|i| format!("    \"@acme/p{i}\": \"1\""))
                .collect();
            let text = format!(
                "{{\n  \"dependencies\": {{\n{}\n  }}\n}}\n",
                lines.join(",\n")
            );
            mock.add_file(PATH, &text);
            let asked = Rc::new(RefCell::new(0));
            let count = asked.clone();
            mock.on_fetch(move |_| {
                *count.borrow_mut() += 1;
                Err(Error::Denied(permission.into()))
            });
            let mut plugin = NpmVersionHover::default();
            plugin.handle_events(&[Event::FileOpened(PATH.into())], &mock.invocation());
            for _ in 0..3 {
                let focus = Event::EditorFocused(Some(PATH.into()));
                plugin.handle_events(&[focus], &mock.invocation());
            }
            assert_eq!(
                *asked.borrow(),
                3,
                "not one request for each package and event"
            );
            let doc = Document { text, ..doc() };
            assert_eq!(
                plugin.hover(&doc, at(2, 8)).unwrap().markdown,
                format!(
                    "**\\@acme/p0**\n\nCouldn't look it up on npm.acme.test: the registry sends the request on to {target}, which the plugin may not contact. Trying again in a minute."
                )
            );
            let unasked = plugin.hover(&doc, at(7, 8)).unwrap().markdown;
            assert!(
                unasked.contains("3 packages in a row failed there")
                    && !unasked.contains("Private registry"),
                "the registry is approved, the hover doesn't send the user to the settings: {unasked}"
            );
        }
    }

    #[test]
    fn a_registry_without_permission_does_not_stop_the_others() {
        let mock = MockHost::install().with_capabilities(&[
            "project.read",
            "events",
            "storage",
            "net:registry.npmjs.org",
        ]);
        mock.add_file(PATH, MANIFEST);
        mock.add_file("/project/.npmrc", NPMRC);
        let asked = Rc::new(RefCell::new(Vec::new()));
        let log = asked.clone();
        mock.on_fetch(move |req| {
            log.borrow_mut().push(req.url.clone());
            Ok(HttpResponse {
                status: 200,
                body: br#"{"version":"1.0.0"}"#.to_vec(),
                ..Default::default()
            })
        });
        let mut plugin = NpmVersionHover::default();
        plugin.handle_events(&[Event::FileOpened(PATH.into())], &mock.invocation());
        assert_eq!(
            *asked.borrow(),
            [
                format!("{DEFAULT_REGISTRY}vue/latest"),
                format!("{DEFAULT_REGISTRY}left-pad/latest")
            ]
        );
        // Nothing went out for it, so nothing rests: it works once approved.
        assert!(plugin.resting.is_empty());
        let ui = plugin.hover(&doc(), at(2, 8)).unwrap().markdown;
        assert!(ui.contains("which the plugin may not contact yet"), "{ui}");
    }

    #[test]
    fn a_cancelled_lookup_stops_the_batch_and_blames_nothing() {
        let (mock, asked) = host();
        mock.on_fetch(|_| Err(Error::Cancelled));
        let mut plugin = NpmVersionHover::default();
        plugin.handle_events(&[Event::FileOpened(PATH.into())], &mock.invocation());
        assert!(
            asked.borrow().is_empty(),
            "the stub above replaced the logging one"
        );
        assert!(plugin.resting.is_empty() && plugin.errors.is_empty());
        assert_eq!(
            plugin.queue.len(),
            2,
            "the package it stopped at is gone, the two after it wait"
        );
        let vue = plugin.hover(&doc(), at(3, 6)).unwrap().markdown;
        assert!(vue.contains("Looking up the latest version"), "{vue}");
    }

    #[test]
    fn an_npmrc_that_cannot_be_read_is_not_taken_for_a_missing_one() {
        let private = "@acme:registry=https://npm.acme.test/api/npm/repo/";
        let after = |file: Result<String, Error>| {
            let mut registries = Registries::default();
            registries.merge(private);
            add_npmrc(&mut registries, file);
            registries
        };
        let missing = after(Err(Error::NotFound(
            "/project/app/.npmrc: no such file".into(),
        )));
        assert_eq!(missing.for_package("@acme/ui"), Source::Registry(PRIVATE));
        assert_eq!(
            missing.for_package("vue"),
            Source::Registry(DEFAULT_REGISTRY)
        );
        for (file, why) in [
            (
                Err(Error::Failed(
                    "/project/.npmrc: not valid UTF-8 text".into(),
                )),
                "not text",
            ),
            (
                Err(Error::Invalid(
                    ".npmrc: access outside the project root is not allowed".into(),
                )),
                "a link out of the project",
            ),
            (Err(Error::Denied("project.read".into())), "not allowed"),
            (
                Ok(format!(
                    "{}\n",
                    "# padding\n".repeat(NPMRC_MAX_BYTES / 10 + 1)
                )),
                "too large",
            ),
        ] {
            let registries = after(file);
            for name in ["@acme/ui", "vue"] {
                assert_eq!(
                    registries.for_package(name),
                    Source::Unreadable,
                    "{why}: {name}"
                );
            }
        }
    }

    #[test]
    fn npmrc_files_are_read_from_the_root_down_and_the_inner_one_wins() {
        let (mock, asked) = host();
        let app = "/project/packages/app/package.json";
        mock.add_file(app, MANIFEST);
        mock.add_file(
            "/project/.npmrc",
            "@acme:registry=https://npm.acme.test/outer/\nregistry=https://npm.acme.test/mirror/\n",
        );
        mock.add_file(
            "/project/packages/.npmrc",
            "@acme:registry=https://npm.acme.test/middle/\n",
        );
        mock.add_file(
            "/project/packages/app/.npmrc",
            "@acme:registry=https://npm.acme.test/inner/\n",
        );
        mock.add_file(
            "/project/packages/other/.npmrc",
            "@acme:registry=https://npm.acme.test/other/\n",
        );
        let mut plugin = NpmVersionHover::default();
        plugin.handle_events(&[Event::FileOpened(app.into())], &mock.invocation());
        assert_eq!(
            asked.borrow()[..2],
            [
                "https://npm.acme.test/inner/@acme%2fui/latest",
                "https://npm.acme.test/mirror/vue/latest",
            ],
            "the folder's own file first, then what the root sets"
        );
        asked.borrow_mut().clear();
        plugin.handle_events(&[Event::FileOpened(PATH.into())], &mock.invocation());
        assert_eq!(
            asked.borrow()[0],
            "https://npm.acme.test/outer/@acme%2fui/latest",
            "a file below the manifest doesn't apply"
        );
    }

    #[test]
    fn a_package_open_as_its_own_project_still_gets_the_workspace_npmrc() {
        let (mock, asked) = host();
        let app = "/project/packages/app/package.json";
        mock.add_file(app, MANIFEST);
        mock.add_file(
            "/project/.npmrc",
            "registry=https://npm.acme.test/root/\n@acme:registry=https://npm.acme.test/root/\n",
        );
        mock.add_file("/project/packages/.npmrc", NPMRC);
        mock.add_file(
            "/project/packages/app/.npmrc",
            "registry=https://npm.acme.test/mirror/\n",
        );
        // The host now names the inner project for this file.
        mock.add_project("/project/packages/app");
        let inner = host::project_of(app).unwrap().root().unwrap();
        assert_eq!(inner, "/project/packages/app");
        let mut plugin = NpmVersionHover::default();
        plugin.handle_events(&[Event::FileOpened(app.into())], &mock.invocation());
        assert_eq!(
            asked.borrow()[..2],
            [
                format!("{PRIVATE}@acme%2fui/latest"),
                "https://npm.acme.test/mirror/vue/latest".to_string(),
            ],
            "the scope from the folder in between, the default from the package's own file"
        );
    }

    #[test]
    fn a_project_at_the_top_of_a_disk_is_read_too() {
        for (top, app) in [("/", "/app"), ("C:/", "C:/app")] {
            let (mock, asked) = host();
            let manifest = format!("{app}/package.json");
            mock.add_file(&manifest, MANIFEST);
            mock.add_file(&format!("{top}.npmrc"), NPMRC);
            mock.add_project(top);
            mock.add_project(app);
            let mut plugin = NpmVersionHover::default();
            plugin.handle_events(&[Event::FileOpened(manifest.clone())], &mock.invocation());
            assert_eq!(
                asked.borrow().first(),
                Some(&format!("{PRIVATE}@acme%2fui/latest")),
                "{top}.npmrc sets the scope"
            );
        }
    }

    #[test]
    fn a_folder_is_in_a_project_by_whole_names() {
        assert!(within("/me/ws", "/me/ws") && within("/me/ws/packages/app", "/me/ws"));
        // A link next to the project that leads into it: the host finds the
        // project, but `/me/ws/.npmrc` is not on the way down to this folder.
        assert!(!within("/me/ws-app", "/me/ws") && !within("/me", "/me/ws"));
        assert!(within("/app", "") && within("", "") && within("C:/app", "C:"));
    }

    #[test]
    fn registries_in_pnpm_workspace_yaml_switch_lookups_off() {
        let big = "big: ".repeat(NPMRC_MAX_BYTES / 5 + 1);
        for (folder, yaml) in [
            (
                "/project",
                "registries:\n  '@acme': https://npm.acme.test/other/\n",
            ),
            (
                "/project",
                "packages: []\nregistry: https://mirror.example.com/\n",
            ),
            (
                "/project/packages",
                "{packages: [], \"registries\": {default: https://mirror.example.com/}}",
            ),
            // One that can't be read could say anything.
            ("/project", big.as_str()),
        ] {
            let (mock, asked) = host();
            let manifest = "/project/packages/app/package.json";
            mock.add_file(manifest, MANIFEST);
            mock.add_file(&format!("{folder}/pnpm-workspace.yaml"), yaml);
            let mut plugin = NpmVersionHover::default();
            plugin.handle_events(&[Event::FileOpened(manifest.into())], &mock.invocation());
            let doc = Document {
                path: manifest.into(),
                ..doc()
            };
            for (line, name) in [(2, "\\@acme/ui"), (3, "vue")] {
                let hover = plugin.hover(&doc, at(line, 8)).unwrap().markdown;
                assert!(
                    hover.starts_with(&format!("**{name}**\n\nNot looked up: "))
                        && hover.contains("`registries` in `pnpm-workspace.yaml`"),
                    "{hover}"
                );
            }
            assert!(
                asked.borrow().is_empty() && mock.timers().is_empty(),
                "newer pnpm would ask the registry this file names: {:?}",
                &yaml[..yaml.len().min(40)]
            );
        }

        // One that names no registry changes nothing.
        let (mock, asked) = host();
        mock.add_file(
            "/project/pnpm-workspace.yaml",
            "packages:\n  - 'packages/*'\n",
        );
        let mut plugin = NpmVersionHover::default();
        plugin.handle_events(&[Event::FileOpened(PATH.into())], &mock.invocation());
        assert_eq!(asked.borrow().len(), 3);
    }

    #[test]
    fn a_path_the_project_root_does_not_start_is_not_looked_up() {
        let (mock, asked) = host();
        let mut plugin = NpmVersionHover::default();
        // The mock finds the project for this path, as the host does for a
        // linked one, but no folder of it is under the root as text.
        let linked = "\\project\\package.json";
        assert!(host::project_of(linked).is_some());
        let doc = Document {
            path: linked.into(),
            ..doc()
        };
        let ui = plugin.hover(&doc, at(2, 8)).unwrap().markdown;
        assert!(ui.starts_with("**\\@acme/ui**\n\nNot looked up: "), "{ui}");
        plugin.handle_events(&[Event::FileOpened(linked.into())], &mock.invocation());
        assert!(asked.borrow().is_empty() && mock.timers().is_empty());
    }

    #[test]
    fn a_registry_that_is_overloaded_or_failing_is_left_alone() {
        for status in [429, 500, 503, 599] {
            let (mock, _) = host();
            let asked = Rc::new(RefCell::new(Vec::new()));
            let log = asked.clone();
            mock.on_fetch(move |req| {
                log.borrow_mut().push(req.url.clone());
                Ok(HttpResponse {
                    status,
                    ..Default::default()
                })
            });
            let mut plugin = NpmVersionHover::default();
            plugin.handle_events(&[Event::FileOpened(PATH.into())], &mock.invocation());
            assert_eq!(
                *asked.borrow(),
                [
                    format!("{PRIVATE}@acme%2fui/latest"),
                    format!("{DEFAULT_REGISTRY}vue/latest"),
                ],
                "{status}: each registry is asked once, left-pad waits with vue"
            );
            let pad = plugin.hover(&doc(), at(4, 6)).unwrap().markdown;
            assert_eq!(
                pad,
                format!(
                    "**left-pad**\n\nCouldn't look it up on registry.npmjs.org: the registry answered HTTP {status}. Trying again in a minute."
                )
            );
        }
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
            icons.starts_with("**\\@acme/icons**\n\nCouldn't look it up on npm.acme.test: ")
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
        let long = format!(
            "{}.d.codeartifact.ap-southeast-1.amazonaws.com",
            "x".repeat(60)
        );
        let text = render(
            &manifest::dependencies(MANIFEST)[0],
            &format!("http://{long}/npm/repo/"),
            None,
            Some(&Failure::NotAllowed),
            None,
        );
        assert!(text.contains(&format!("names `{long}` over")), "{text}");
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

        // The user copies the host from the hover: it is never cut.
        let long = format!(
            "{}.d.codeartifact.ap-southeast-1.amazonaws.com",
            "x".repeat(60)
        );
        mock.add_file(
            "/project/.npmrc",
            &format!("@acme:registry=https://{long}/npm/repo/\n"),
        );
        let mut plugin = NpmVersionHover::default();
        plugin.handle_events(&[Event::FileOpened(PATH.into())], &mock.invocation());
        let text = plugin.hover(&doc(), at(2, 8)).unwrap().markdown;
        assert!(
            text.contains(&format!("2. Enter `{long}` in **Private registry**")),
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
            // What npm takes for a folder or an archive of the project.
            "..",
            ".",
            ".5",
            "~/x",
            "C:x",
            "a\\b",
            "acme-lib-1.0.0.tgz",
            "x.TGZ",
            "x.tar.gz",
            "x.tar",
        ] {
            assert!(!from_registry(spec), "{spec}");
        }
        // The same parser (`npm-package-arg`) takes all of these to the registry.
        for spec in [
            "^1.2.3",
            "latest",
            ">=1 <2",
            "~1.2.3",
            "~x",
            "1.x",
            "v1.2.3",
            "next-11",
            "*",
            "",
            "x.tgz ",
            "  ..",
            "x.tarxgz",
            "x.tar.gzz",
            "foo.tgz.bak",
        ] {
            assert!(from_registry(spec), "{spec:?}");
        }
        assert!(is_manifest("/p/package.json") && !is_manifest("/p/node_modules/x/package.json"));
    }
}
