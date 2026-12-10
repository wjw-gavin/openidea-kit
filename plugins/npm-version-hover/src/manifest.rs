//! Finds the dependencies of a package.json with the UTF-16 ranges of each name
//! and version string (inside the quotes). Tolerant: a broken file gives what it
//! could read before the damage.
//!
//! Adapted from openidea-npm-versions (MIT, Francois Bothma).

use openidea_plugin::{Position, Range};

pub const SECTIONS: [&str; 4] = [
    "dependencies",
    "devDependencies",
    "peerDependencies",
    "optionalDependencies",
];

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Dependency {
    pub name: String,
    pub spec: String,
    pub name_range: Range,
    pub spec_range: Range,
}

#[derive(Debug)]
enum Token {
    Str(String, Range),
    Punct(char),
    Other,
}

fn tokenize(text: &str) -> Vec<Token> {
    let mut tokens = Vec::new();
    let (mut line, mut col) = (0u32, 0u32);
    let mut chars = text.chars().peekable();
    let advance = |c: char, line: &mut u32, col: &mut u32| {
        if c == '\n' {
            *line += 1;
            *col = 0;
        } else {
            *col += c.len_utf16() as u32;
        }
    };
    while let Some(c) = chars.next() {
        match c {
            '"' => {
                advance(c, &mut line, &mut col);
                let start = Position {
                    line,
                    character: col,
                };
                let mut value = String::new();
                let mut end = start;
                let mut closed = false;
                while let Some(c) = chars.next() {
                    if c == '"' {
                        end = Position {
                            line,
                            character: col,
                        };
                        advance(c, &mut line, &mut col);
                        closed = true;
                        break;
                    }
                    if c == '\n' {
                        break;
                    }
                    advance(c, &mut line, &mut col);
                    if c == '\\' {
                        if let Some(e) = chars.next() {
                            advance(e, &mut line, &mut col);
                            value.push(match e {
                                'n' => '\n',
                                't' => '\t',
                                other => other,
                            });
                        }
                    } else {
                        value.push(c);
                    }
                }
                if !closed {
                    return tokens;
                }
                tokens.push(Token::Str(value, Range { start, end }));
            }
            '{' | '}' | '[' | ']' | ':' | ',' => {
                advance(c, &mut line, &mut col);
                tokens.push(Token::Punct(c));
            }
            // A byte order mark is as good as whitespace.
            c if c.is_whitespace() || c == '\u{feff}' => advance(c, &mut line, &mut col),
            _ => {
                advance(c, &mut line, &mut col);
                while let Some(&n) = chars.peek() {
                    if n.is_whitespace() || "{}[]:,\"".contains(n) {
                        break;
                    }
                    advance(n, &mut line, &mut col);
                    chars.next();
                }
                tokens.push(Token::Other);
            }
        }
    }
    tokens
}

/// Index just past the value starting at `i`.
fn skip_value(tokens: &[Token], mut i: usize) -> usize {
    let mut depth = 0usize;
    while i < tokens.len() {
        match tokens[i] {
            Token::Punct('{') | Token::Punct('[') => depth += 1,
            Token::Punct('}') | Token::Punct(']') => {
                if depth == 0 {
                    return i;
                }
                depth -= 1;
                if depth == 0 {
                    return i + 1;
                }
            }
            _ if depth == 0 => return i + 1,
            _ => {}
        }
        i += 1;
    }
    i
}

pub fn dependencies(text: &str) -> Vec<Dependency> {
    let tokens = tokenize(text);
    let mut out = Vec::new();
    if !matches!(tokens.first(), Some(Token::Punct('{'))) {
        return out;
    }
    let mut i = 1;
    while i < tokens.len() {
        let Token::Str(key, _) = &tokens[i] else {
            if matches!(tokens[i], Token::Punct('}')) {
                break;
            }
            i += 1;
            continue;
        };
        if !matches!(tokens.get(i + 1), Some(Token::Punct(':'))) {
            break;
        }
        let value = i + 2;
        if SECTIONS.contains(&key.as_str()) && matches!(tokens.get(value), Some(Token::Punct('{')))
        {
            let mut j = value + 1;
            while j < tokens.len() {
                match (&tokens[j], tokens.get(j + 1), tokens.get(j + 2)) {
                    (
                        Token::Str(name, name_range),
                        Some(Token::Punct(':')),
                        Some(Token::Str(spec, spec_range)),
                    ) => {
                        out.push(Dependency {
                            name: name.clone(),
                            spec: spec.clone(),
                            name_range: *name_range,
                            spec_range: *spec_range,
                        });
                        j += 3;
                    }
                    (Token::Str(_, _), Some(Token::Punct(':')), _) => {
                        j = skip_value(&tokens, j + 2)
                    }
                    (Token::Punct('}'), _, _) => break,
                    _ => j += 1,
                }
            }
        }
        i = skip_value(&tokens, value);
        if matches!(tokens.get(i), Some(Token::Punct(','))) {
            i += 1;
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn r(l1: u32, c1: u32, l2: u32, c2: u32) -> Range {
        Range {
            start: Position {
                line: l1,
                character: c1,
            },
            end: Position {
                line: l2,
                character: c2,
            },
        }
    }

    #[test]
    fn reads_every_dependency_section_with_name_and_version_ranges() {
        let text = "{\n  \"name\": \"demo\",\n  \"scripts\": { \"dependencies\": \"no\" },\n  \"dependencies\": {\n    \"react\": \"^18.2.0\",\n    \"@types/node\": \"~20.1.0\"\n  },\n  \"devDependencies\": { \"vite\": \"5.0.0\" }\n}\n";
        let deps = dependencies(text);
        let names: Vec<_> = deps
            .iter()
            .map(|d| (d.name.as_str(), d.spec.as_str()))
            .collect();
        assert_eq!(
            names,
            [
                ("react", "^18.2.0"),
                ("@types/node", "~20.1.0"),
                ("vite", "5.0.0")
            ]
        );
        assert_eq!(deps[0].name_range, r(4, 5, 4, 10));
        assert_eq!(deps[0].spec_range, r(4, 14, 4, 21));
        assert_eq!(deps[2].spec_range, r(7, 32, 7, 37));
    }

    #[test]
    fn skips_nested_values_and_survives_broken_files() {
        let text = "{\"dependencies\": {\"a\": {\"x\": 1}, \"b\": \"2.0.0\", \"c\": [1, 2], \"d\": \"3\"}, \"devDependencies\": {\"e\": ";
        let names: Vec<_> = dependencies(text).into_iter().map(|d| d.name).collect();
        assert_eq!(names, ["b", "d"]);
        assert!(dependencies("not json").is_empty());
        let bom = dependencies("\u{feff}{\"dependencies\": {\"a\": \"1.0.0\"}}");
        assert_eq!(bom.len(), 1);
        assert_eq!(
            bom[0].name_range,
            r(0, 20, 0, 21),
            "the mark is one UTF-16 unit"
        );
    }
}
