// Generates .npmrc cases with the packages npm itself runs, for differential.rs.
// Usage: node gen.js <npm's node_modules> <out.json>
//
// For each generated file it records what `ini.parse` makes of the top-level
// keys, and where `npm-registry-fetch` then sends the request for a few names.
const root = process.argv[2];
const out = process.argv[3];
const ini = require(`${root}/ini`);
const { pickRegistry } = require(`${root}/npm-registry-fetch`);
const legacy = require("url");

const names = ["@acme/ui", "@my.org/x", "vue"];
const keys = [
  "registry", "@acme:registry", "@my.org:registry", " registry ", "\tregistry", "\"registry\"", "'registry'",
  "'@acme:registry'", "\"@acme:registry\"", "registry[]", "@acme:registry[]", "__proto__", "__proto__[]",
  "strict-ssl", "//npm.acme.test/:_authToken", "@${SCOPE}:registry", "${KEY}", "re;gistry", "re#gistry",
  "regi\\stry", "registry\\", "[]", "a[]", "\"a\\\"b\"", "\"re\\u0067istry\"", "'123'", "'true'",
  "'\"registry\"'", "\ufeffregistry", "\u00a0registry\u3000", "\u2028registry", "\u0085registry", "",
  "REGISTRY", "@acme:registry ", "'", "\"", "scope", "scope[]", "'scope'",
  "userconfig", "globalconfig", "prefix", "'fund'", "'null'", "'-1'", "//npm.acme.test/:always-auth",
];
const seps = ["=", " = ", "  =", "=  ", "", "=="];
const urls = ["https://npm.acme.test/api/npm/repo/", "https://mirror.example.com", "http://localhost:4873/", "https://me:s3cret@npm.corp.test/repo"];
// Registry URLs that a URL parser reads differently from how they look, or rewrites.
const odd = [
  "https://npm.acme.test?x@evil.test/", "https://npm.acme.test\\#x@evil.test/", "https://npm.acme.test\\@evil.test/",
  "https://npm.acme.test/repo?x=1", "https://a@b@npm.acme.test/repo", "https://a:b@npm.acme.test:8443/repo/",
  "https://us/er@npm.acme.test/", "https://NPM.Acme.Test/Repo", "HTTPS://npm.acme.test/", "https:/npm.acme.test/",
  "https:npm.acme.test", "https:///npm.acme.test/x", "//npm.acme.test/", "npm.acme.test", "ftp://npm.acme.test/",
  "https://npm.acme.test:443/", "http://npm.acme.test:80/x", "https://npm.acme.test:80/", "https://npm.acme.test:0443/",
  "https://npm.acme.test:/", "https://npm.acme.test:99999/", "https://npm.acme.test:4x/", "https://npm.acme.test:+443/",
  "https://127.1/", "https://010.0.0.1/", "https://0x7f.0.0.1/", "https://2130706433/", "https://1.2.3.4/x",
  "https://1.2.3.256/", "https://1.2.3/", "https://npm.acme.3/", "https://npm.acme.0x1f/", "http://[::1]:4873/",
  "http://[::1]/", "http://[0:0:0:0:0:0:0:1]:4873/", "https://[::ffff:7f00:1]/", "https://[::1/", "https://npm.acme.test./",
  "https://npm..acme.test/", "https://.npm.acme.test/", "https://npm.acm\u00e9.test/", "https://npm.acme.test%2eevil.test/",
  "https://npm_x.acme-1.test/", `https://${"a".repeat(63)}.test/`, `https://${"a".repeat(64)}.test/`,
  "https://npm.acme.test/a/../b", "https://npm.acme.test/a/./b/", "https://npm.acme.test/a/%2E%2e/b", "https://npm.acme.test/..",
  "https://npm.acme.test/a{b}", "https://npm.acme.test/a|b", "https://npm.acme.test/a^b", "https://npm.acme.test/a%20b",
  "https://npm.acme.test/a%zz", "https://npm.acme.test/a b", "https://npm.acme.test/a\tb", "https://npm.acme.test/~u/-/_x.y/",
  "https://npm.acme.test/repo//", "https://npm.acme.test//", "https://npm.acme.test//repo", "https://npm.acme.test/a:b@c/",
  "https://npm.acme.test/\u00e9", "https://npm.acme.test/a'b", "https://npm.acme.test/(a)", "https://npm.acme.test/[a]",
  "https://npm.acme.test/a!$&*+,=b/", "https://", "https://@/x", "https://user@/x", "https://:8443/",
];
const values = [
  ...urls,
  ...odd,
  "@acme", "acme", "@my.org", "@none", "@", "@ACME", "\" @acme\"", "' @acme '", "\"\t@acme\u00a0\"",
  "\" https://npm.acme.test/api/npm/repo/ \"", "' https://mirror.example.com '", "\"  \"", "' '", "undefined", "./shared.npmrc",
  ...urls.slice(0, 2).flatMap((u) => [`${u} ; c`, `${u} # c`, `${u};c`, `${u}#c`, `'${u}'`, `"${u}"`, ` ${u} `, `'${u}' ; c`, `"${u}" # c`, `'${u}`, `${u}"`, `\ufeff${u}\u00a0`, `\u0085${u}\u0085`]),
  "\"https://npm.acme.test/\\u002f\"", "\"a\\\"b\"", "\"a\"b\"", "'a'b'", "'\"https://x.test/\"'", "'{\"a\":1}'", "'[1]'",
  "'123'", "'-1'", "'true'", "'false'", "'null'", "'token'", "'fine'", "'not json'", "' x'", "'\tx'", "''", "\"\"", "'", "\"",
  "true", "false", "null", " true ", "\"true\"", "TRUE", "truex", "",
  // Single quotes: `ini` keeps the JSON value when the inside parses, the text when it doesn't.
  "'npm_abc123'", "' true'", "'null '", "'\tfalse\t'", "'\u00a0true'", "'true x'", "'nullable'", "'nul'", "'123abc'",
  "'1e3'", "'1.'", "'01'", "'-'", "'-0'", "'1.5e+3 '", "'0x10'", "'.5'", "'1e'", "'1E-2'", "'+1'", "'0.0'", "'-01'",
  "https://npm.acme.test/a\\;b", "https://npm.acme.test/a\\#b", "a\\\\b", "a\\b", "trailing\\", "\\", "\\;", ";", "#",
  "${NPM_REGISTRY}", "https://${HOST}/repo/", "\\${X}", "x\u2028y", "x\u2029", "\u2028x", "a=b", "=", "x\ty",
];
const others = [
  "; c", "# c", "  ; c", "\t# c", "\u00a0; c", "\ufeff# c", ";", "#", "", " ", "\t",
  "[s]", "[s] ", "[s]\t\u00a0", " [s]", "[s]x", "[registry]", "[@acme:registry]", "[a.b]", "[registry.x]", "[]",
  "[__proto__]", "[s", "s]", "[s]]", "\ufeff[s]", "[s] ; c", "['s']", "[\"registry\"]",
  "=x", " = x", "==", "x\u2028=y",
];
const eols = ["\n", "\r\n", "\r", "\n\n", "\n\r\n"];

// A fixed seed: the cases are the same on every run.
let seed = 0x5eed1e55;
const random = () => {
  seed = (seed + 0x6d2b79f5) | 0;
  let t = Math.imul(seed ^ (seed >>> 15), 1 | seed);
  t = (t + Math.imul(t ^ (t >>> 7), 61 | t)) ^ t;
  return ((t ^ (t >>> 14)) >>> 0) / 4294967296;
};
const pick = (list) => list[Math.floor(random() * list.length)];
const line = () => (random() < 0.2 ? pick(others) : pick(keys) + pick(seps) + pick(values));

const texts = new Set();
for (const k of keys) for (const s of seps) for (const v of values) texts.add(k + s + v);
for (const o of others) {
  texts.add(o);
  for (const u of urls) {
    texts.add(`${o}\n@acme:registry=${u}`);
    texts.add(`@acme:registry=${u}\n${o}`);
    texts.add(`@acme:registry=${u}\n${o}\nregistry=${u}`);
  }
}
for (const u of urls.concat(odd)) {
  for (const scope of ["@acme", "acme", "@none", "", "true", "'@acme'", "${SCOPE}"]) {
    texts.add(`@acme:registry=${u}\nscope=${scope}`);
    texts.add(`scope=${scope}\nregistry=${u}`);
  }
}
while (texts.size < 60000) {
  let text = random() < 0.1 ? "\ufeff" : "";
  for (let n = 1 + Math.floor(random() * 5); n > 0; n--) text += line() + pick(eols);
  texts.add(text);
}

const shape = (value) => (typeof value === "string" ? value : null);

// What npm's config does to these values between `ini` and the request.
// UNKNOWN: npm fails, or takes the value from a file the plugin can't see.
const UNKNOWN = Symbol("unknown");
const words = { true: true, false: false, null: null, undefined: undefined };
const options = (parsed) => {
  // These name another config file, which npm reads as well.
  if (["userconfig", "globalconfig", "prefix"].some((key) => key in parsed)) return null;
  const opts = {};
  for (const [key, value] of Object.entries(parsed)) {
    // parse-field.js: a string is trimmed, and where the key's type isn't
    // String (only `scope` is, of the keys that matter) these words become values.
    let v = typeof value === "string" ? value.trim() : value;
    if (key !== "scope" && typeof v === "string" && Object.hasOwn(words, v)) v = words[v];
    opts[key] = v;
  }
  if ("registry" in opts) {
    // nopt's `url` type keeps `url.parse(value).href` and drops a value without a host.
    const value = opts.registry;
    opts.registry = UNKNOWN;
    if (typeof value === "string") {
      try {
        const u = legacy.parse(value);
        if (u.host) opts.registry = u.href;
      } catch {}
    }
  }
  if ("scope" in opts) {
    // The `scope` definition's flatten.
    const scope = opts.scope;
    opts.scope = typeof scope !== "string" ? UNKNOWN : scope && !/^@/.test(scope) ? `@${scope}` : scope;
  }
  return opts;
};
const picked = (name, opts) => {
  if (!opts) return UNKNOWN;
  if (opts.scope !== UNKNOWN) return pickRegistry(name, opts);
  // A registry for the package's own scope is picked before `scope` is looked at.
  return (name.startsWith("@") && opts[`${name.split("/")[0]}:registry`]) || UNKNOWN;
};
// The URL the request for a package goes to, up to the package's own path:
// pacote takes the slashes off the end of the registry, adds `/<name>`, and
// `new URL` reads the result. null when there is no such URL, or the plugin
// could not ask it as it stands.
const asked = (registry) => {
  if (typeof registry !== "string" || registry.includes("${")) return null;
  let u;
  try {
    u = new URL(`${registry.replace(/\/+$/, "")}/-/x`);
  } catch {
    return null;
  }
  if (!/^https?:$/.test(u.protocol) || u.search || u.hash || !u.pathname.endsWith("/-/x")) return null;
  return `${u.protocol}//${u.host}${u.pathname.slice(0, -3)}`;
};

let threw = 0;
const cases = [...texts].map((text) => {
  let parsed;
  try {
    parsed = ini.parse(text);
  } catch {
    threw++;
    return { text, top: null, pick: null };
  }
  return {
    text,
    // [key, value]: the value when it is a string, null when it is anything else.
    top: Object.keys(parsed).map((k) => [k, shape(parsed[k])]),
    pick: names.map((name) => asked(picked(name, options(parsed)))),
  };
});
const versions = `ini ${require(`${root}/ini/package.json`).version}, npm-registry-fetch ${require(`${root}/npm-registry-fetch/package.json`).version}`;
require("fs").writeFileSync(out, JSON.stringify({ versions, names, cases }));
console.log(`${versions}: ${cases.length} files, ${threw} that ini refuses`);
