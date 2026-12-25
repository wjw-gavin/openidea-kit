
// TEMP-DIFF-START: appended by the pre-release-review skill; remove before committing.
#[cfg(test)]
mod differential {
    use super::*;

    #[test]
    #[ignore]
    fn against_npm_ini() {
        let path = std::env::var("NPMRC_CASES").expect("NPMRC_CASES: the file gen.js wrote");
        let d: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
        let names: Vec<&str> = d["names"].as_array().unwrap().iter().map(|n| n.as_str().unwrap()).collect();
        let mut problems = Vec::new();
        let (mut read, mut files_declined, mut values_declined) = (0, 0, 0);
        let (mut asked, mut not_asked, mut refused) = (0, 0, 0);

        for case in d["cases"].as_array().unwrap() {
            let text = case["text"].as_str().unwrap();
            // `ini` threw: npm can't load the file, so the plugin must not read it either.
            let Some(want) = case["top"].as_array() else {
                refused += 1;
                if top_level(text).is_some() {
                    problems.push(format!("read {text:?}, which ini refuses"));
                }
                continue;
            };
            // What the plugin declines must be something it is known to decline.
            let quoted = text.contains(['\'', '"']);

            match top_level(text) {
                None => {
                    files_declined += 1;
                    // A section, a quoted key or value, or `null` under a dotted key.
                    if !(quoted || text.contains('[') || text.contains("null")) {
                        problems.push(format!("declined {text:?} for no known reason"));
                    }
                }
                Some(got) => {
                    read += 1;
                    if got.len() != want.len() {
                        problems.push(format!("{text:?}: keys {got:?}, npm {want:?}"));
                    }
                    for pair in want {
                        let (key, npm) = (pair[0].as_str().unwrap(), pair[1].as_str());
                        match got.iter().find(|(k, _)| k == key).map(|(_, v)| v) {
                            None => problems.push(format!("{text:?}: no key {key:?}, npm {npm:?}")),
                            Some(Value::Text(mine)) if npm != Some(mine) => {
                                problems.push(format!("{text:?}: {key:?} = {mine:?}, npm {npm:?}"))
                            }
                            Some(Value::Other) if npm.is_some() => {
                                values_declined += 1;
                                if !quoted {
                                    problems.push(format!("{text:?}: declined {key:?}, npm {npm:?}"));
                                }
                            }
                            Some(_) => {}
                        }
                    }
                }
            }

            // The registry the plugin asks is the one npm's request goes to
            // (as `new URL` in Node reads it), or none.
            let mut registries = Registries::default();
            registries.merge(text);
            for (name, npm) in names.iter().zip(case["pick"].as_array().unwrap()) {
                match registries.for_package(name) {
                    Source::Unreadable => not_asked += 1,
                    Source::Registry(mine) => {
                        asked += 1;
                        if npm.as_str() != Some(mine) {
                            problems.push(format!("{text:?}: {name} from {mine}, npm asks {npm}"));
                        }
                    }
                }
            }
        }

        println!("{}", d["versions"].as_str().unwrap());
        println!(
            "read {read} files like ini; declined {files_declined} files (sections, quoted keys, \
             null or JSON under a dotted key) and {values_declined} quoted values"
        );
        println!("registry picks: {asked} the same as npm's, {not_asked} left unasked");
        println!("{refused} files that ini refuses");
        println!("{} problems", problems.len());
        for p in problems.iter().take(40) {
            println!("  {p}");
        }
        assert!(problems.is_empty());
    }
}
// TEMP-DIFF-END
