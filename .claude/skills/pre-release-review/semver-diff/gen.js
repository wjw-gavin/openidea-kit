// Generates semver cases with the given semver package (the one npm runs), for
// differential.rs. Usage: node gen.js <path to semver> <out.json>
const semver = require(process.argv[2]);
const out = process.argv[3];
const nums = ["0", "1", "2", "10"];
const pres = ["0", "1", "2", "10", "alpha", "alpha.1", "alpha.beta", "beta", "beta.2", "beta.10", "beta.11", "rc.1", "1.alpha", "x-1", "0.0"];
const cores = new Set();
for (const a of nums) {
  cores.add(a);
  for (const b of nums) {
    cores.add(`${a}.${b}`);
    for (const c of nums) cores.add(`${a}.${b}.${c}`);
    for (const w of ["x", "X", "*"]) cores.add(`${a}.${b}.${w}`);
  }
  for (const w of ["x", "X", "*"]) { cores.add(`${a}.${w}`); cores.add(`${a}.${w}.${w}`); }
}
for (const c of ["1.2.3", "0.0.1", "0.2.0", "1.0.0", "2.10.0"]) for (const p of pres) cores.add(`${c}-${p}`);
for (const odd of ["x", "*", "01.2.3", "1.02.3", "1.2.03", "1.2.3-01", "1.2.3-beta.01", "1.2.3-beta..1", "1.2.3-", "1.2.3+build", "1.2.3-beta.2+b.1", "1.x.3", "1.2-beta", "1.2.3.4", "1..3", "1.2.3-be_ta", "-1.2.3", "1.2.3 ", " 1.2.3"]) cores.add(odd);
const prefixes = ["", "=", "^", "~", ">=", "v", "=v", "^v", "~v", ">= ", "^ ", "~ ", ">=v"];
const ranges = [];
for (const p of prefixes) for (const c of cores) ranges.push(p + c);
const versions = [];
for (const a of ["0", "1", "2", "3", "10"]) for (const b of ["0", "1", "2", "3", "10"]) for (const c of ["0", "1", "2", "3", "9", "10"]) {
  versions.push(`${a}.${b}.${c}`);
}
for (const c of ["1.2.3", "0.0.1", "0.2.0", "1.0.0", "2.10.0", "0.0.0", "1.2.4", "1.3.0"]) for (const p of pres) versions.push(`${c}-${p}`);
for (const odd of ["1.2.3+build", "01.2.3", "1.2.3-01", "1.2.3-beta..1", "1.2.3-", "1.2", "1", "1.2.3.4", "1.2.3-be_ta", "99999999999999999999.0.0", "1.2.3-beta.99999999999999999999"]) versions.push(odd);
const valid = versions.map((v) => semver.valid(v) !== null);
const good = versions.filter((_, i) => valid[i]);
const order = good.map((a) => good.map((b) => String(semver.compare(a, b) + 1)).join(""));
const rangeRows = ranges.map((r) => {
  const ok = semver.validRange(r) !== null;
  return {
    r,
    ok,
    min: ok ? (semver.minVersion(r)?.version ?? null) : null,
    sat: ok ? good.map((v) => (semver.satisfies(v, r) ? "1" : "0")).join("") : "",
  };
});
require("fs").writeFileSync(out, JSON.stringify({ semver: require(process.argv[2] + "/package.json").version, versions, valid, good, order, ranges: rangeRows }));
console.log(`semver ${require(process.argv[2] + "/package.json").version}: ${versions.length} versions (${good.length} valid), ${ranges.length} ranges (${rangeRows.filter((x) => x.ok).length} valid), ${good.length * good.length} order pairs, ${rangeRows.filter((x) => x.ok).length * good.length} range checks`);
