#!/bin/sh
# Scaffolds a new plugin under plugins/<name>: a command plugin with one test.
#
#   scripts/new.sh my-plugin "My Plugin"
set -eu
cd "$(dirname "$0")/.."

name=${1:-}
title=${2:-$name}
if ! echo "$name" | grep -Eq '^[a-z][a-z0-9-]*$'; then
  echo "usage: scripts/new.sh <name: lowercase, digits, -> [display name]" >&2
  exit 1
fi
dir="plugins/$name"
if [ -e "$dir" ]; then
  echo "$dir already exists" >&2
  exit 1
fi
mkdir -p "$dir/src"

cat > "$dir/Cargo.toml" <<EOF
[package]
name = "$name"
version = "0.1.0"
edition.workspace = true
license.workspace = true
repository.workspace = true
publish.workspace = true

[lib]
crate-type = ["cdylib", "rlib"]

[dependencies]
openidea-plugin.workspace = true
EOF

cat > "$dir/plugin.toml" <<EOF
id = "wjw-gavin.$name"
name = "$title"
version = "0.1.0"
description = "TODO: what $title does."
authors = ["Gavin"]
homepage = "https://github.com/wjw-gavin/openidea-kit/tree/main/plugins/$name"
license = "MIT"
categories = ["tools"]
engines.openidea = "^1.21"
wasm = "dist/plugin.wasm"

[capabilities]
required = []

[[contributes.commands]]
id = "hello"
title = "Say Hello"
category = "$title"
EOF

cat > "$dir/src/lib.rs" <<'EOF'
use openidea_plugin::{Error, Invocation, NotificationLevel, Plugin, host, register_plugin};

#[derive(Default)]
pub struct Main;

impl Plugin for Main {
    fn run_command(
        &mut self,
        id: &str,
        _ctx: &Invocation,
        _arg: Option<&str>,
    ) -> Result<Option<String>, Error> {
        match id {
            "hello" => {
                host::notify(NotificationLevel::Info, "Hello", "Hello from OpenIDEA!");
                Ok(None)
            }
            _ => Err(Error::NotFound(id.into())),
        }
    }
}

register_plugin!(Main);

#[cfg(test)]
mod tests {
    use super::*;
    use openidea_plugin::mock::MockHost;

    #[test]
    fn unknown_commands_are_refused() {
        let mock = MockHost::install();
        assert!(Main.run_command("nope", &mock.invocation(), None).is_err());
        assert!(Main.run_command("hello", &mock.invocation(), None).is_ok());
    }
}
EOF

cat > "$dir/README.md" <<EOF
# $title

TODO: what it does and how to use it.
EOF

cp LICENSE "$dir/LICENSE"
echo "created $dir: scripts/build.sh $name && scripts/link.sh $name"
