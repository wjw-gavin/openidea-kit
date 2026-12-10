//! Just enough of npm's semver for one version per dependency: an optional
//! `^`, `~`, `>=` or `=` and a version, which may be partial (`1`, `1.2`,
//! `1.x`). Anything fancier is left alone.
//!
//! From openidea-npm-versions (MIT, Francois Bothma), plus `Version::bump`.

use std::cmp::Ordering;
use std::fmt;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Version {
    pub major: u64,
    pub minor: u64,
    pub patch: u64,
    pub pre: Option<String>,
}

/// A version whose trailing parts may be missing or wildcards (`1`, `1.2`,
/// `1.x`, `1.2.*`): zeros stand in for them, and the count says how many
/// were given. A prerelease needs all three.
/// A SemVer number: digits, no leading zero.
fn number(s: &str) -> bool {
    !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit()) && (s == "0" || !s.starts_with('0'))
}

/// Dot-separated SemVer identifiers: `[0-9A-Za-z-]+`, numbers without a
/// leading zero when `numbers_strict` (prerelease, not build metadata).
fn identifiers(s: &str, numbers_strict: bool) -> bool {
    s.split('.').all(|id| {
        !id.is_empty()
            && id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
            && (!numbers_strict || !id.bytes().all(|b| b.is_ascii_digit()) || number(id))
    })
}

fn parse_partial(text: &str) -> Option<(Version, u8)> {
    let (text, build) = match text.split_once('+') {
        Some((text, build)) => (text, Some(build)),
        None => (text, None),
    };
    if build.is_some_and(|b| !identifiers(b, false)) {
        return None;
    }
    let (core, pre) = match text.split_once('-') {
        Some((core, pre)) if identifiers(pre, true) => (core, Some(pre.to_string())),
        Some(_) => return None,
        None => (text, None),
    };
    let mut numbers: Vec<u64> = Vec::new();
    let mut wildcard = false;
    for (i, part) in core.split('.').enumerate() {
        if i == 3 {
            return None;
        }
        if matches!(part, "x" | "X" | "*") {
            wildcard = true;
        } else if !wildcard && number(part) {
            numbers.push(part.parse().ok()?);
        } else {
            return None;
        }
    }
    if numbers.is_empty() || (pre.is_some() && numbers.len() < 3) {
        return None;
    }
    let given = numbers.len() as u8;
    numbers.resize(3, 0);
    let version = Version {
        major: numbers[0],
        minor: numbers[1],
        patch: numbers[2],
        pre,
    };
    Some((version, given))
}

impl Version {
    /// A complete version, as registries publish them.
    pub fn parse(text: &str) -> Option<Version> {
        parse_partial(text)
            .filter(|(_, given)| *given == 3)
            .map(|(v, _)| v)
    }

    fn triple(&self) -> (u64, u64, u64) {
        (self.major, self.minor, self.patch)
    }

    /// How big the step from `self` up to `newer` is.
    pub fn bump(&self, newer: &Version) -> &'static str {
        if newer.major != self.major {
            "major"
        } else if newer.minor != self.minor {
            "minor"
        } else if newer.patch != self.patch {
            "patch"
        } else {
            "prerelease"
        }
    }
}

/// SemVer §11.4: dot-separated identifiers left to right, numbers by value
/// and below words, a longer list above its prefix. Equal only when the
/// strings are, to agree with `PartialEq`.
fn compare_prerelease(a: &str, b: &str) -> Ordering {
    let numeric = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit());
    let (mut a, mut b) = (a.split('.'), b.split('.'));
    loop {
        let (x, y) = match (a.next(), b.next()) {
            (None, None) => return Ordering::Equal,
            (None, Some(_)) => return Ordering::Less,
            (Some(_), None) => return Ordering::Greater,
            (Some(x), Some(y)) => (x, y),
        };
        let order = match (numeric(x), numeric(y)) {
            // By length first: any size, no overflow.
            (true, true) => x.len().cmp(&y.len()).then_with(|| x.cmp(y)),
            (true, false) => Ordering::Less,
            (false, true) => Ordering::Greater,
            (false, false) => x.cmp(y),
        };
        if order != Ordering::Equal {
            return order;
        }
    }
}

impl Ord for Version {
    fn cmp(&self, other: &Self) -> Ordering {
        self.triple()
            .cmp(&other.triple())
            .then_with(|| match (&self.pre, &other.pre) {
                (None, None) => Ordering::Equal,
                (None, Some(_)) => Ordering::Greater,
                (Some(_), None) => Ordering::Less,
                (Some(a), Some(b)) => compare_prerelease(a, b),
            })
    }
}

impl PartialOrd for Version {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl fmt::Display for Version {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}.{}.{}", self.major, self.minor, self.patch)?;
        if let Some(pre) = &self.pre {
            write!(f, "-{pre}")?;
        }
        Ok(())
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Spec {
    /// `^`, `~`, `>=`, `=` or empty.
    pub prefix: &'static str,
    /// The lowest version allowed: the declared one, zeros for missing parts.
    pub base: Version,
    /// How many of major, minor and patch were declared (1–3): `1.x` has 1.
    pub given: u8,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Status {
    UpToDate,
    /// Newer, and the declared range already allows it.
    InRange,
    /// Newer, outside the declared range.
    Outdated,
}

impl Spec {
    pub fn parse(spec: &str) -> Option<Spec> {
        let spec = spec.trim();
        let (prefix, rest) = [">=", "^", "~", "="]
            .iter()
            .find_map(|p| spec.strip_prefix(p).map(|rest| (*p, rest)))
            .unwrap_or(("", spec));
        let rest = rest.trim_start();
        let rest = rest.strip_prefix('v').unwrap_or(rest);
        if !rest.starts_with(|c: char| c.is_ascii_digit()) {
            return None;
        }
        let (base, given) = parse_partial(rest)?;
        Some(Spec {
            prefix,
            base,
            given,
        })
    }

    /// The first major.minor.patch past the range, as npm desugars it
    /// (`^0.2` is `<0.3.0-0`, `~1` is `<2.0.0-0`); `None` when unbounded.
    fn upper(&self) -> Option<(u64, u64, u64)> {
        let b = &self.base;
        let next_major = (b.major + 1, 0, 0);
        let next_minor = (b.major, b.minor + 1, 0);
        let next_patch = (b.major, b.minor, b.patch + 1);
        Some(match (self.prefix, self.given) {
            (">=", _) => return None,
            ("^", 1) => next_major,
            ("^", _) if b.major > 0 => next_major,
            ("^", 2) => next_minor,
            ("^", _) if b.minor > 0 => next_minor,
            ("^", _) => next_patch,
            ("~", 1) => next_major,
            ("~", _) => next_minor,
            (_, 1) => next_major,
            (_, 2) => next_minor,
            _ => next_patch,
        })
    }

    pub fn allows(&self, v: &Version) -> bool {
        let b = &self.base;
        // Like npm, a prerelease only matches a range naming a prerelease of
        // the same major.minor.patch.
        if v.pre.is_some() && !(b.pre.is_some() && v.triple() == b.triple()) {
            return false;
        }
        if matches!(self.prefix, "" | "=") && self.given == 3 {
            return v == b;
        }
        v >= b && self.upper().is_none_or(|upper| v.triple() < upper)
    }

    pub fn status(&self, latest: &Version) -> Status {
        if latest <= &self.base {
            Status::UpToDate
        } else if self.allows(latest) {
            Status::InRange
        } else {
            Status::Outdated
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn v(s: &str) -> Version {
        Version::parse(s).unwrap()
    }

    #[test]
    fn parses_and_orders_versions() {
        assert_eq!(v("1.2.3").to_string(), "1.2.3");
        assert!(Version::parse("1").is_none() && Version::parse("1.2").is_none());
        assert_eq!(v("2.0.0-beta.1+sha").to_string(), "2.0.0-beta.1");
        assert!(v("2.0.0-beta.1") < v("2.0.0"));
        assert!(v("1.10.0") > v("1.9.9"));
        // The precedence example of SemVer §11.4, in order.
        let ordered = [
            "1.0.0-alpha",
            "1.0.0-alpha.1",
            "1.0.0-alpha.beta",
            "1.0.0-beta",
            "1.0.0-beta.2",
            "1.0.0-beta.11",
            "1.0.0-rc.1",
            "1.0.0",
        ];
        for pair in ordered.windows(2) {
            assert!(v(pair[0]) < v(pair[1]), "{} < {}", pair[0], pair[1]);
        }
        assert!(v("1.2.0-beta.10") > v("1.2.0-beta.2"));
        assert!(v("1.2.0-beta.100000000000000000000") > v("1.2.0-beta.99"));
        assert!(Version::parse("1.x").is_none());
        assert!(Version::parse("1.2.3.4").is_none());
        for bad in [
            "01.2.3",
            "1.2.3-01",
            "1.2.3-beta..1",
            "1.2.3-be_ta",
            "1.2.3-",
            "1.2.3+",
        ] {
            assert!(Version::parse(bad).is_none(), "{bad}");
        }
        assert_eq!(v("1.2.3-0.x-1+build.007").to_string(), "1.2.3-0.x-1");
    }

    #[test]
    fn leaves_specs_it_does_not_understand_alone() {
        for spec in [
            "latest",
            "*",
            "workspace:^1.0.0",
            "npm:react@18",
            "github:a/b",
            "x",
            "1.x.3",
            "1.2-beta",
            "^1 || ^2",
            ">=1 <2",
            "1.0.0 - 2.0.0",
            "file:../x",
            "",
        ] {
            assert!(Spec::parse(spec).is_none(), "{spec}");
        }
        assert_eq!(Spec::parse("v1.2.3").unwrap().prefix, "");
        assert_eq!(Spec::parse(">= 1.2.3").unwrap().prefix, ">=");
    }

    #[test]
    fn classifies_like_npm_ranges() {
        let s = |t: &str| Spec::parse(t).unwrap();
        assert_eq!(s("^18.2.0").status(&v("18.3.1")), Status::InRange);
        assert_eq!(s("^18.2.0").status(&v("19.0.0")), Status::Outdated);
        assert_eq!(s("^0.3.1").status(&v("0.3.5")), Status::InRange);
        assert_eq!(s("^0.3.1").status(&v("0.4.0")), Status::Outdated);
        assert_eq!(s("^0.0.3").status(&v("0.0.4")), Status::Outdated);
        assert_eq!(s("~1.2.0").status(&v("1.2.9")), Status::InRange);
        assert_eq!(s("~1.2.0").status(&v("1.3.0")), Status::Outdated);
        assert_eq!(s("1.2.0").status(&v("1.2.1")), Status::Outdated);
        assert_eq!(s(">=1.2.0").status(&v("9.0.0")), Status::InRange);
        assert_eq!(s("^2.0.0").status(&v("2.0.0")), Status::UpToDate);
        assert_eq!(s("^3.0.0-rc.1").status(&v("2.9.0")), Status::UpToDate);
        assert_eq!(
            s("^1.2.0-beta.1").status(&v("1.2.0-beta.2")),
            Status::InRange
        );
        assert_eq!(s("^1.2.0").status(&v("1.3.0-beta.1")), Status::Outdated);
        assert_eq!(
            s("^1.2.0-beta.2").status(&v("1.2.0-beta.10")),
            Status::InRange
        );
        assert_eq!(
            s("1.2.0-beta.2").status(&v("1.2.0-beta.10")),
            Status::Outdated
        );
        assert_eq!(
            s("^1.2.0-beta.10").status(&v("1.2.0-beta.2")),
            Status::UpToDate
        );
    }

    #[test]
    fn partial_versions_cover_what_npm_lets_them_cover() {
        let s = |t: &str| Spec::parse(t).unwrap();
        for (spec, inside, outside) in [
            ("1", "1.9.0", "2.0.0"),
            ("1.2", "1.2.9", "1.3.0"),
            ("1.x", "1.9.0", "2.0.0"),
            ("1.2.*", "1.2.9", "1.3.0"),
            ("=1", "1.9.0", "2.0.0"),
            ("~1", "1.9.0", "2.0.0"),
            ("~1.2", "1.2.9", "1.3.0"),
            ("^1", "1.9.0", "2.0.0"),
            ("^1.2", "1.9.0", "2.0.0"),
            ("^1.x", "1.9.0", "2.0.0"),
            ("^0", "0.3.0", "1.0.0"),
            ("^0.0", "0.0.9", "0.1.0"),
            ("^0.2", "0.2.9", "0.3.0"),
        ] {
            assert_eq!(
                s(spec).status(&v(inside)),
                Status::InRange,
                "{spec} {inside}"
            );
            assert_eq!(
                s(spec).status(&v(outside)),
                Status::Outdated,
                "{spec} {outside}"
            );
        }
        assert_eq!(s("1").status(&v("1.0.0")), Status::UpToDate);
        assert_eq!(s(">=1").status(&v("5.0.0")), Status::InRange);
    }

    #[test]
    fn names_the_size_of_an_update() {
        assert_eq!(v("50.0.6").bump(&v("67.5.0")), "major");
        assert_eq!(v("3.4.29").bump(&v("3.5.47")), "minor");
        assert_eq!(v("5.1.0").bump(&v("5.1.3")), "patch");
    }
}
