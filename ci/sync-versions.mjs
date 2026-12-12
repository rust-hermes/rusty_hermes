// Copies the crate versions from the package.json files that changesets
// versions into Cargo: each crate's own version and the version requirements
// on it in the root Cargo.toml. Run after `changeset version`; with --check,
// only fails if the two disagree. See RELEASING.md.
import { readFileSync, writeFileSync } from "node:fs";

// Crate name -> directory holding its Cargo.toml and package.json.
const crates = {
  "libhermes-sys": "libhermes-sys",
  rusty_hermes_macros: "rusty_hermes_macros",
  rusty_hermes: ".",
};
const check = process.argv.includes("--check");
const rootManifest = "Cargo.toml";
const edits = new Map();
const read = (file) => edits.get(file) ?? readFileSync(file, "utf8");
let mismatches = 0;

for (const [name, dir] of Object.entries(crates)) {
  const { version } = JSON.parse(readFileSync(`${dir}/package.json`, "utf8"));
  const manifest = dir === "." ? rootManifest : `${dir}/Cargo.toml`;

  // The `version` of the [package] table: its first `version =` line.
  let text = read(manifest);
  const pkg = text.indexOf("[package]");
  const own = /^version = "([^"]*)"/m;
  const match = own.exec(text.slice(pkg));
  if (pkg < 0 || !match) throw new Error(`no [package] version in ${manifest}`);
  if (match[1] !== version) {
    mismatches++;
    console.log(`${manifest}: ${name} ${match[1]} -> ${version}`);
    text = text.slice(0, pkg) + text.slice(pkg).replace(own, `version = "${version}"`);
    edits.set(manifest, text);
  }

  // The requirement on it in the root manifest, e.g.
  // libhermes-sys = { path = "libhermes-sys", version = "0.5.0" }
  if (dir !== ".") {
    const root = read(rootManifest);
    const dep = new RegExp(`^(${name} = \\{[^}\\n]*version = ")([^"]*)(")`, "m");
    const found = dep.exec(root);
    if (!found) throw new Error(`no version requirement on ${name} in ${rootManifest}`);
    if (found[2] !== version) {
      mismatches++;
      console.log(`${rootManifest}: requirement on ${name} ${found[2]} -> ${version}`);
      edits.set(rootManifest, root.replace(dep, `$1${version}$3`));
    }
  }
}

if (check) {
  if (mismatches > 0) {
    console.error("Cargo versions differ from package.json; run `pnpm run version-packages`.");
    process.exit(1);
  }
} else {
  for (const [file, text] of edits) writeFileSync(file, text);
}
