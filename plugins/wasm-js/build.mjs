// Builds the TypeScript example into gw_wasm_js.wasm, with its manifest: copy
// that into a plugins folder (docs/plugins.md, "Sandboxed plugins").
//
//   npm install && npm run build
import { execFileSync } from "node:child_process";
import { cpSync, mkdirSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

import { generateGuestTypes } from "@bytecodealliance/jco-transpile";
import { componentize } from "componentize-qjs";

process.chdir(import.meta.dirname);
const out = "gw_wasm_js.wasm";

// The app's contract, next to this example's world, in the version that and
// src/ name: a plugin loads in every app with that version or a later 0.3.
mkdirSync("wit/deps", { recursive: true });
cpSync("../../crates/gw-plugin-wasm/wit-released/0.3.0.wit", "wit/deps/gausswerk.wit");

// The contract's types, for the compiler and the editor.
rmSync("types", { recursive: true, force: true });
const types = await generateGuestTypes("wit", { worldName: "plugin", outDir: "types" });
for (const [path, text] of Object.entries(types)) {
  mkdirSync(dirname(path), { recursive: true });
  writeFileSync(path, text);
}

// TypeScript to JavaScript, which stops here on a type error.
rmSync("build", { recursive: true, force: true });
const typescript = dirname(fileURLToPath(import.meta.resolve("typescript/package.json")));
try {
  execFileSync(process.execPath, [join(typescript, "bin/tsc")], { stdio: "inherit" });
} catch {
  process.exit(1);
}

// The JavaScript, and what it imports, with the QuickJS engine that runs it.
const { component } = await componentize({
  witPath: "wit",
  world: "plugin",
  jsPath: "build/plugin.js",
  jsSource: readFileSync("build/plugin.js", "utf8"),
  moduleRoot: ".",
  // WASI 0.2, which the app stands in for: the default is 0.3.
  sync: true,
});

writeFileSync(out, withManifest(component, "gausswerk.json"));
console.log(`built ${join(process.cwd(), out)}`);

/** `component` with the manifest in `path` as the custom section the app reads
 * before running it, `gausswerk:manifest` (docs/plugins/sharing.md, "Manifest"). */
function withManifest(component, path) {
  const manifest = JSON.stringify(JSON.parse(readFileSync(path, "utf8")));
  // A custom section: id 0, its size, then its name and contents.
  const name = Buffer.from("gausswerk:manifest");
  const body = Buffer.concat([leb128(name.length), name, Buffer.from(manifest)]);
  return Buffer.concat([component, Buffer.from([0]), leb128(body.length), body]);
}

/** `n` as WebAssembly writes sizes: seven bits a byte, the lowest first, the
 * high bit set on all but the last. */
function leb128(n) {
  const bytes = [];
  do {
    const rest = n >>> 7;
    bytes.push((n & 0x7f) | (rest ? 0x80 : 0));
    n = rest;
  } while (n);
  return Buffer.from(bytes);
}
