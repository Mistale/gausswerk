# Other languages

[← Plugin guide](../plugins.md) · Sandboxed plugins

You can write a plugin in any language whose tools make WebAssembly components (WASI 0.2) from a WIT
file. There are two examples to start from. Both add an Edit → Select Faint Splats, and a panel with a
slider.

## Go

`plugins/wasm-go` needs Go 1.27 or later, and
[componentize-go](https://github.com/bytecodealliance/componentize-go) 0.5:

```sh
go install github.com/bytecodealliance/componentize-go@latest
```

There's no release for Windows, so build it there:

```sh
cargo install --git https://github.com/bytecodealliance/componentize-go --tag v0.5.4
```

Then build the plugin:

```sh
cd plugins/wasm-go
go run ./cmd/build   # gw_wasm_go.wasm, with its manifest
```

## TypeScript or JavaScript

`plugins/wasm-js` needs Node 22 or later. npm installs the rest, with
[componentize-qjs](https://github.com/andreiltd/componentize-qjs):

```sh
cd plugins/wasm-js
npm install
npm run build   # gw_wasm_js.wasm, with its manifest
```

The build makes `types/` from the contract, with its comments, so run it once before you open the folder
in an editor. `list<u32>` and the like are typed arrays, and a `u64` is a `bigint`.

### What to expect

The plugin holds the QuickJS engine, which interprets your code:

- **Loops over every splat are slow**, many times slower than in Rust or Go. Menus, panels and most
  tools don't notice. For the rest, use a GPU filter (`selecting.select-by-filter`).
- **It adds over a megabyte** to each plugin.
- **It's neither a browser nor Node.** There's no `fetch`, `setTimeout` or `TextEncoder`, and no
  `node:` modules. npm packages that need none of those work.

## In any language

### Set up a world

Your WIT world names the app's contract, and exports what the plugin provides:
`plugins/wasm-go/wit/world.wit` is one. The contract's WIT file goes in `wit/deps/` beside it.

**Take the oldest version that has what you use**, from `crates/gw-plugin-wasm/wit-released/`. Your plugin
loads in every app with that version or a later 0.3.

Export only what you use: the app looks for each interface on its own, and requires only `about`.

### Give handles back

The app lends your exports handles: the document, a `ui`, a `painter`, an `event` (any `borrow<..>`).
**Drop them before you return**, along with those you got from them, such as a `widget` or a `layer`.
Otherwise the call fails:

> borrow handles still remain at the end of the call

| Language | How |
|---|---|
| Rust | By itself, when they go out of scope |
| Go | `defer doc.Drop()` at the start of each export, and drop what each call returns |
| TypeScript | By itself. A lent handle kept in a global throws when it's used after the call |

### Return errors

Return the error of a `result`, and the app shows it in a notice. In TypeScript, throw it: a string or
an `Error`.

A trap, such as a Go panic, stops the plugin, and the app switches it off.

### Log

Use the host's `log`, or stderr (`console.error`). Stdout, and so `console.log`, goes nowhere.

### Know what WASI gives you

The app provides WASI's CLI interfaces, clocks, random numbers and a filesystem with no folders in it.
There are no sockets and no HTTP: a component that imports them doesn't load, and the log says which.

### Add the manifest

It's added after the build. Both examples' build scripts do it. See [Manifest](sharing.md#manifest).

## Without any SDK

`plugins/wasm-minimal` is in Rust, but uses only the raw bindings made from the WIT file. It's the
closest to what you'd write in a language that has no example yet.
