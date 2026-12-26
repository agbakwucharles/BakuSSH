// Writes THIRD_PARTY_LICENSES.txt, which every installer includes. Run it after changing dependencies.
import { execFileSync } from "node:child_process";
import { existsSync, readdirSync, readFileSync, writeFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

const root = join(dirname(fileURLToPath(import.meta.url)), "..");
const cargo = (...args) => execFileSync("cargo", args, { cwd: join(root, "src-tauri"), encoding: "utf8", maxBuffer: 1 << 28 });
const texts = (dir) => readdirSync(dir).filter((f) => /^(licen[sc]e|copying|copyright|notice|unlicense)/i.test(f) && !/\.(rs|js|json)$/i.test(f)).sort()
  .flatMap((f) => { try { return [readFileSync(join(dir, f), "utf8").replaceAll("\r\n", "\n").trim()]; } catch { return []; } });

const packages = [];
const shipped = new Set(cargo("tree", "--locked", "-e", "normal", "--target", "all", "--prefix", "none", "-f", "{p}").split("\n").map((l) => l.split(" ").slice(0, 2).join(" ")));
for (const p of JSON.parse(cargo("metadata", "--locked", "--format-version", "1")).packages) {
  if (p.source && shipped.has(`${p.name} v${p.version}`)) packages.push({ name: p.name, version: p.version, license: p.license ?? "see text", authors: p.authors, texts: texts(dirname(p.manifest_path)) });
}
const seen = new Set();
const visit = (name, from) => {
  let dir = from;
  while (!existsSync(join(dir, "node_modules", name, "package.json"))) {
    if (dir === root) return;
    dir = dirname(dir);
  }
  dir = join(dir, "node_modules", name);
  if (seen.has(dir)) return;
  seen.add(dir);
  const p = JSON.parse(readFileSync(join(dir, "package.json"), "utf8"));
  const author = typeof p.author === "string" ? p.author : p.author?.name;
  if (!name.startsWith("@types/")) packages.push({ name, version: p.version, license: p.license ?? "see text", authors: author ? [author] : [], texts: texts(dir) });
  for (const d of Object.keys(p.dependencies ?? {})) visit(d, dir);
};
for (const d of [...Object.keys(JSON.parse(readFileSync(join(root, "package.json"), "utf8")).dependencies), "tailwindcss"]) visit(d, root);

packages.sort((a, b) => a.name.localeCompare(b.name) || a.version.localeCompare(b.version));
const groups = new Map();
for (const p of packages) for (const t of p.texts) groups.set(t, [...(groups.get(t) ?? []), `${p.name} ${p.version}`]);
const line = "=".repeat(78);
writeFileSync(join(root, "THIRD_PARTY_LICENSES.txt"), [
  "BakuSSH includes the software below. Each package is used under the license it names.", "",
  ...packages.map((p) => `${p.name} ${p.version}: ${p.license}${p.texts.length ? "" : ` (no license file in the package; authors: ${p.authors.join(", ") || "not stated"})`}`), "",
  ...[...groups].flatMap(([t, names]) => [line, names.join(", "), line, "", t, ""]),
].join("\n"));

const allowed = /MIT|Apache-2\.0|BSD|ISC|Zlib|Unicode-3\.0|MPL-2\.0|CC0|Unlicense|0BSD|BSL-1\.0/;
const other = packages.filter((p) => !allowed.test(p.license));
console.log(`${packages.length} packages, ${groups.size} license texts, ${packages.filter((p) => !p.texts.length).length} without a file`);
if (other.length) {
  console.error("Check these licenses:", other.map((p) => `${p.name} (${p.license})`).join(", "));
  process.exit(1);
}
