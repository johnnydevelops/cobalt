# Cobalt

Cobalt compiles C and C++ to **native Luau** for Roblox.

> **Status: early development.** The architecture is in place and the compiler is being built
> up milestone by milestone (see [Roadmap](#roadmap)). Not usable yet.

Cobalt doesn't go through WebAssembly. Clang compiles your code and LLVM optimizes it, then
Cobalt's backend lowers the optimized LLVM IR straight to Luau:
- values live in real Luau locals;
- control flow comes out as structured `while`/`for`/`if`/`break`/`continue`;
- functions return multiple values;
- a single `buffer` holds only the memory that actually needs an address.

The output is written for Luau's native code generator (`--!native`).

## How it works

1. `clang -O2` compiles each translation unit to textual LLVM IR, so clang's frontend and
   LLVM's optimizer (SROA, GVN, LICM, inlining, loop opts) do the heavy lifting. Cobalt uses
   the ILP32 `wasm32` ABI and data layout, but never emits WebAssembly.
2. Cobalt parses the IR ([`crates/cobalt_ll`](crates/cobalt_ll)) and links every translation
   unit and archive member into one program.
3. The IR is lowered to **LIR** ([`crates/luau_lir`](crates/luau_lir)), a small IR whose values
   map 1:1 onto Luau values. Each integer keeps a signed or unsigned canonical form chosen from
   its uses; 64-bit integers are pairs of 32-bit halves.
4. Whole-program LIR passes run next: inlining, scalar promotion, store-to-load forwarding,
   range analysis and numeric `for` loops.
5. The control-flow graph is structured into Luau loops and conditionals and emitted as one
   ModuleScript, minified for release builds.

| path | |
| --- | --- |
| `crates/cobalt_ll` | textual LLVM IR parser |
| `crates/cobalt_codegen` | linker and LLVM IR → LIR lowering |
| `crates/luau_lir` | IR, optimization passes, structurer, emitter, minifier, runtime prelude |
| `crates/cobalt` | the `cobalt` CLI and the `cobalt-cc` / `cobalt-c++` compiler drivers |
| `crates/cobalt-tests` | differential test runner (native clang vs Luau under Lune) and benchmarks |

## Roadmap

- [x] Project scaffold
- [x] LLVM IR parser
- [ ] Core lowering: integers, floats, control flow, memory, calls, globals, exports
- [ ] 64/128-bit integers, varargs, intrinsics
- [ ] C library and `cobalt-cc` driver (`make`/CMake compatible); real programs (Lua 5.4 in Luau)
- [ ] C++: classes, virtuals, templates, libc++, exceptions
- [ ] Performance work and benchmarks against handwritten Luau
- [ ] Roblox API bindings for C and C++

## Development

You need Rust, clang (19 or newer) and [Lune](https://github.com/lune-org/lune).

```sh
cargo build
```

## License

Cobalt is licensed under either of [MIT](LICENSE-MIT) or [Apache-2.0](LICENSE-APACHE), at your
option.

**The Luau that Cobalt generates is yours.** Under the [output exception](LICENSE-EXCEPTION),
compiled modules, including the runtime Cobalt embeds in them, can be used in any game,
commercial or not. You don't need attribution, and you don't need to ship license text. The
exception doesn't change the licenses of third-party code you compile in, which keeps its own
terms.
