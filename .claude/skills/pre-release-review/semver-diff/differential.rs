
// TEMP-DIFF-START: appended by the pre-release-review skill; remove before committing.
#[cfg(test)]
mod differential {
    use super::*;

    #[test]
    #[ignore]
    fn against_node_semver() {
        let path = std::env::var("SEMVER_CASES").expect("SEMVER_CASES: the file gen.js wrote");
        let d: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
        let mut problems = Vec::new();

        for (v, ok) in d["versions"].as_array().unwrap().iter().zip(d["valid"].as_array().unwrap()) {
            let v = v.as_str().unwrap();
            if Version::parse(v).is_some() != ok.as_bool().unwrap() {
                problems.push(format!("valid({v:?}): npm {ok}"));
            }
        }

        let good: Vec<&str> = d["good"].as_array().unwrap().iter().map(|v| v.as_str().unwrap()).collect();
        let parsed: Vec<Option<Version>> = good.iter().map(|v| Version::parse(v)).collect();
        for (i, row) in d["order"].as_array().unwrap().iter().enumerate() {
            for (j, c) in row.as_str().unwrap().bytes().enumerate() {
                let (Some(a), Some(b)) = (&parsed[i], &parsed[j]) else { continue };
                let want = match c {
                    b'0' => Ordering::Less,
                    b'1' => Ordering::Equal,
                    _ => Ordering::Greater,
                };
                if a.cmp(b) != want {
                    problems.push(format!("cmp({}, {}): npm {want:?}", good[i], good[j]));
                }
            }
        }

        let (mut classified, mut declared) = (0, Vec::new());
        for row in d["ranges"].as_array().unwrap() {
            let r = row["r"].as_str().unwrap();
            let npm_ok = row["ok"].as_bool().unwrap();
            let Some(spec) = Spec::parse(r) else {
                if npm_ok {
                    declared.push(r.to_string());
                }
                continue;
            };
            classified += 1;
            if !npm_ok {
                problems.push(format!("accepted {r:?}, which npm rejects"));
                continue;
            }
            if row["min"].as_str() != Some(spec.base.to_string().as_str()) {
                problems.push(format!("base({r:?}) = {}, npm minVersion {}", spec.base, row["min"]));
            }
            for (k, c) in row["sat"].as_str().unwrap().bytes().enumerate() {
                let Some(v) = &parsed[k] else { continue };
                if spec.allows(v) != (c == b'1') {
                    problems.push(format!("{r:?} allows {}: npm {}", good[k], c == b'1'));
                }
            }
        }

        declared.sort();
        println!(
            "classified {classified} ranges; {} valid npm ranges stay \"Declared\": {:?}",
            declared.len(),
            &declared[..declared.len().min(12)]
        );
        println!("{} problems", problems.len());
        for p in problems.iter().take(40) {
            println!("  {p}");
        }
        assert!(problems.is_empty());
    }
}
// TEMP-DIFF-END
