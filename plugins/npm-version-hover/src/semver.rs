//! Just enough of npm's semver for one version per dependency: an optional
//! `^`, `~`, `>=` or `=` and a version. Anything fancier is left alone.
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

impl Version {
    pub fn parse(text: &str) -> Option<Version> {
        let text = text.split('+').next()?;
        let (core, pre) = match text.split_once('-') {
            Some((core, pre)) if !pre.is_empty() => (core, Some(pre.to_string())),
            Some(_) => return None,
            None => (text, None),
        };
        let mut parts = core.split('.');
        let mut number = |required: bool| -> Option<u64> {
            match parts.next() {
                Some(p) if !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit()) => p.parse().ok(),
                None if !required => Some(0),
                _ => None,
            }
        };
        let version = Version {
            major: number(true)?,
            minor: number(false)?,
            patch: number(false)?,
            pre,
        };
        if parts.next().is_some() {
            return None;
        }
        Some(version)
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

impl Ord for Version {
    fn cmp(&self, other: &Self) -> Ordering {
        (self.major, self.minor, self.patch)
            .cmp(&(other.major, other.minor, other.patch))
            .then_with(|| match (&self.pre, &other.pre) {
                (None, None) => Ordering::Equal,
                (None, Some(_)) => Ordering::Greater,
                (Some(_), None) => Ordering::Less,
                (Some(a), Some(b)) => a.cmp(b),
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
    pub base: Version,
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
        Some(Spec {
            prefix,
            base: Version::parse(rest)?,
        })
    }

    pub fn allows(&self, v: &Version) -> bool {
        let b = &self.base;
        match self.prefix {
            ">=" => v >= b,
            "^" => {
                v >= b
                    && if b.major > 0 {
                        v.major == b.major
                    } else if b.minor > 0 {
                        v.major == 0 && v.minor == b.minor
                    } else {
                        v.major == 0 && v.minor == 0 && v.patch == b.patch
                    }
            }
            "~" => v >= b && v.major == b.major && v.minor == b.minor,
            _ => v == b,
        }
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
        assert_eq!(v("1").to_string(), "1.0.0");
        assert_eq!(v("2.0.0-beta.1+sha").to_string(), "2.0.0-beta.1");
        assert!(v("2.0.0-beta.1") < v("2.0.0"));
        assert!(v("1.10.0") > v("1.9.9"));
        assert!(Version::parse("1.x").is_none());
        assert!(Version::parse("1.2.3.4").is_none());
    }

    #[test]
    fn leaves_specs_it_does_not_understand_alone() {
        for spec in [
            "latest",
            "*",
            "workspace:^1.0.0",
            "npm:react@18",
            "github:a/b",
            "1.x",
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
    }

    #[test]
    fn names_the_size_of_an_update() {
        assert_eq!(v("50.0.6").bump(&v("67.5.0")), "major");
        assert_eq!(v("3.4.29").bump(&v("3.5.47")), "minor");
        assert_eq!(v("5.1.0").bump(&v("5.1.3")), "patch");
    }
}
