// Bundle entry.js into static/vendor/codemirror/codemirror.js (one minified ES module) and gather the licenses.
import { build } from "esbuild";
import { readFileSync, writeFileSync, mkdirSync, readdirSync, existsSync } from "node:fs";
import { join, dirname } from "node:path";
import { fileURLToPath } from "node:url";

const here = dirname(fileURLToPath(import.meta.url));
const out = join(here, "..", "..", "static", "vendor", "codemirror");
mkdirSync(out, { recursive: true });
await build({ entryPoints: [join(here, "entry.js")], bundle: true, format: "esm", minify: true, target: "es2022",
  outfile: join(out, "codemirror.js"), legalComments: "none" });

// one LICENSE file with every bundled package's license
const parts = [];
const seen = new Set();
function visit(dir) {
  for (const e of readdirSync(dir, { withFileTypes: true })) {
    if (!e.isDirectory()) continue;
    const p = join(dir, e.name);
    if (e.name.startsWith("@")) { visit(p); continue; }
    const pkg = join(p, "package.json");
    if (!existsSync(pkg) || seen.has(p)) continue;
    seen.add(p);
    const meta = JSON.parse(readFileSync(pkg, "utf8"));
    if (!/^(@codemirror|@lezer|style-mod|w3c-keyname|crelt)/.test(meta.name)) continue;
    const lic = readdirSync(p).find((f) => /^licen[cs]e/i.test(f));
    parts.push(`== ${meta.name} ${meta.version} (${meta.license}) ==\n\n${lic ? readFileSync(join(p, lic), "utf8").trim() : `License: ${meta.license}`}\n`);
  }
}
visit(join(here, "node_modules"));
writeFileSync(join(out, "LICENSE"), parts.sort().join("\n"));
console.log(`built ${join(out, "codemirror.js")} with ${parts.length} licensed packages`);
