# Cobalt

Cobalt compiles C and C++ to **native Luau** for Roblox.

```sh
cobalt game.c > game.luau
```

It doesn't go through WebAssembly. Clang compiles your code and LLVM optimizes it, then
Cobalt lowers the optimized LLVM IR straight to Luau:
- values live in real Luau locals;
- control flow comes out as structured `while`/`for`/`if`/`break`/`continue`;
- functions return multiple values;
- a single `buffer` holds only the memory that actually needs an address.

The output is written for Luau's native code generator (`--!native`).

C and C++ both work, including the C++ standard library (libc++: containers, algorithms,
strings, smart pointers, iostreams, regex) and C++ exceptions. Programs that run through
it, with output identical to native builds, include **Lua 5.4**, **SQLite** and the
**QuickJS** JavaScript engine.

## Quick start

You need [Rust](https://rustup.rs) to install Cobalt, and clang 19 or newer to use it.
[Lune](https://github.com/lune-org/lune) is only needed for `cobalt run`.

```sh
cargo install --git https://github.com/johnnydevelops/cobalt cobalt
```

Then:

```sh
cobalt hello.c > hello.luau             # Luau to stdout
cobalt hello.c -o hello.luau            # or to a file
cobalt src/ -o game.luau                # a whole folder
cobalt main.c lib/ -o app.luau          # any mix of files and folders
cobalt run hello.c                      # compile, then run main() under Lune
```

When you give Cobalt a folder, it compiles every C/C++ source inside it, recursively. Folders
that contain headers are added to the include path, and `build`/`.git`-style folders are
skipped. Use `--exclude <name>` to leave out files or folders, for example a second `main`:

```sh
cobalt lua-5.4.7/src --exclude lua.c --exclude luac.c -o lua.luau
```

### Build systems

`cargo install` also installs `cobalt-cc` and `cobalt-cxx`, clang-compatible compiler drivers
for existing build systems. `-c` writes Cobalt objects (they hold LLVM IR), `ar` archives
work, and linking writes a Luau module:

```sh
make CC=cobalt-cc CXX=cobalt-cxx
cmake -S . -B build -DCMAKE_C_COMPILER=cobalt-cc -DCMAKE_CXX_COMPILER=cobalt-cxx
cmake --build build
```

Set the executable's suffix to `.luau` (`set_target_properties(app PROPERTIES SUFFIX ".luau")`)
or name the output yourself (`-o app.luau`). Dependency files (`-MD`, `-MMD`) work, so
incremental rebuilds do too. The same drivers are available as `cobalt cc` and `cobalt c++`.

Builds that go further than compile-and-link also work. `cobalt ld -r` combines objects and
archives into one (a partial link), keeping any linker script (`-T`) for the final link.
`cobalt objcopy -G sym` keeps only the named symbols visible outside an object, and
`cobalt objcopy -j section -O binary` extracts a section's bytes. `cobalt nm` lists symbols.
Linker scripts lay out data sections in order, with the symbols they assign at section
boundaries. Without a script, a section named like a C identifier gets `__start_`/`__stop_`
symbols, as with GNU ld. Kernels and plugin systems use these to gather tables of
initializers and parameters. `#pragma clang section` works too. Symbol definitions in top-level `asm` (`.set`, `.weak`) become
aliases. Link the tools as `cobalt-ld`, `cobalt-objcopy` and `cobalt-nm` for build systems
that expect those names.

### C++

C++ needs libc++. The first C++ build fetches it automatically (a sparse checkout of the
matching LLVM release into `~/.cache/cobalt`); `cobalt setup` does the same ahead of time.

| option | |
| --- | --- |
| `-o`, `--out <file>` | output file (default: stdout) |
| `-O0` … `-O3`, `-Os`, `-Oz` | optimization level (default `-O2`) |
| `-I`, `-D`, `-U`, `-std=`, `-f…`, `-W…`, `-w` | passed to clang |
| `--exclude <name>` | leave out files or folders with this name when reading folders |
| `--no-minify` | readable output (optimized builds are minified by default) |
| `--stack-size <n>` | shadow stack size in bytes (default 1 MiB); running out stops the program with `stack overflow` |
| `--nostdlib` | don't link Cobalt's C library |

### Exports

The output is a ModuleScript. `main` and every function marked with `COBALT_EXPORT` become
fields of the table it returns:

```c
#include <cobalt.h>

COBALT_EXPORT(fib) double fib(unsigned n) {
    unsigned long long a = 0, b = 1;
    for (unsigned i = 0; i < n; i++) { unsigned long long t = a + b; a = b; b = t; }
    return (double)a;
}
```

```lua
local C = require(game.ReplicatedStorage.Fib)
print(C.fib(70)) --> 190392490709135
```

Exported functions take and return numbers, booleans and pointers. Integers are passed as
signed numbers, and 64-bit integers are converted to and from Luau numbers. Larger data
goes through the module's memory, which `memory()` returns as a `buffer` (call it again
after allocating: memory grows by replacing the buffer).

### Calling Luau from C

`LUAU_IMPORT` declares a function implemented by a Luau expression. Each call to it calls
that function directly:

```c
#include <cobalt.h>

double noise(double x, double y, double z) LUAU_IMPORT("math.noise");
void say(const char *msg) LUAU_IMPORT("function(p) print(buffer.readstring(MEM, p, rt_strlen(p))) end");
```

Pointers arrive as numbers: addresses into `MEM`, the module's buffer.

## The Roblox API

`<roblox.hpp>` binds the whole scriptable Roblox API for C++. It's generated from Roblox's
API dump ([`tools/gen_roblox.py`](tools/gen_roblox.py)): every class, property, method,
event and enum, with C++ value types and C++ lambdas as event handlers.

```cpp
#include <roblox.hpp>
#include <cstdio>
using namespace rbx;

extern "C" COBALT_EXPORT(main) void start() {
    Part part = Part::New();
    part.Name("Brick");                          // properties: Name() reads, Name(x) writes
    part.Size(Vector3(4, 1, 2));
    part.Color(Color3::fromRGB(255, 80, 0));
    part.Material(Enum::Material::Neon);
    part.CFrame(CFrame(0, 10, 0) * CFrame::Angles(0, 0.5, 0));
    part.Parent(workspace());
    part.Touched().Connect([](BasePart other) {
        printf("touched by %s\n", other.Name().c_str());
    });
    task::delay(5, [part] { part.Destroy(); });
}
```

- Classes follow the Roblox hierarchy (`Part` is a `BasePart` is an `Instance`), with
  `X::New()` for creatable classes, `X::Get()` for services, and `IsA<T>()` / `Cast<T>()`.
- `Vector3`, `Vector2`, `CFrame`, `Color3`, `UDim`, `UDim2`, `Rect` and `NumberRange` are C++
  value types with their math done in C++; instances and everything else are handles.
- Yielding methods (`WaitForChild`, `task::wait`, `Signal::Wait`) yield the calling thread.
- `Value` holds any Luau value: `Get`/`Set`, `Call`/`Invoke`, `Value::Global("game")`.

Only the bindings a program uses end up in its output.

## C on Roblox

To your program, the target looks like a 32-bit hosted C environment (`ILP32`: `int`, `long`
and pointers are 32 bits). Cobalt brings its own C library:

| C | Luau |
| --- | --- |
| `malloc`, `free`, `realloc`, `new`, `delete` | size-class heap in the module's `buffer` (grows on demand) |
| `printf`, `puts`, `std::cout` | `print` (line buffered); `stderr` and `std::cerr` go to `warn` |
| floating-point formatting and parsing | Luau's `string.format` and `tonumber` |
| `sin`, `pow`, `floor`, … | Luau's `math` library |
| `fopen` and friends | an in-memory file system (files last as long as the module) |
| `time`, `clock`, `gmtime`, `strftime` | `os.time`, `os.clock` (UTC) |
| `setjmp`/`longjmp`, C++ exceptions | Luau errors, caught by protected calls |
| `exit`, `abort`, `assert` | Luau errors (`exit` runs `atexit` handlers first) |
| `rand` | the same sequence as glibc |

Use `__COBALT__` to detect the target.

Output to stdout and stderr is line buffered into `print` and `warn`. A host that wants the
bytes as they are written (a terminal, a prompt without a newline) can set
`_G.COBALT_WRITE(fd, s)` before loading the module.

### POSIX mode

For programs that expect a Linux-like system, `--posix` (and `cobalt-cc --posix`) links
[musl](https://musl.libc.org) instead of Cobalt's small C library. musl's system calls go to a
kernel written in C and compiled by Cobalt:

- an in-memory file system with directories, pipes, `eventfd`, `poll` and `epoll`, plus `mmap`
  (including private file mappings)
- `pthread`s as Luau coroutines (cooperative), with mutexes, condition variables,
  `thread_local` variables, sleeping and POSIX timers (`timer_create` with `SIGEV_THREAD`)
- fibers (`<cobalt/fiber.h>`) for programs with their own coroutines
- C++, with libc++ built for musl

The host passes the command line in `_G.COBALT_ARGS` and can provide files in
`_G.COBALT_FILES` (path → contents). `cobalt run file.c --posix -- args` sets the arguments.
Console input comes from `_G.COBALT_READ(fd, max)` when the host defines it: it returns the
next bytes, `nil` when nothing has arrived yet (reads and `poll` wait), or `""` at the end of
the input. A program can intercept its own system calls by defining
`__cobalt_syscall_hook`, for instance to pass some to another kernel. That is enough to build GLib and its dependencies through meson with `cobalt-cc` as a cross
compiler, and to run large POSIX programs under Lune, such as an emulator, or the Linux
kernel itself as a library ([LKL](https://github.com/lkl/linux), built with `cobalt ld` and
`cobalt objcopy`). See
[`sysroot/posix`](sysroot/posix/README.md).

### fork

A Luau coroutine cannot be copied, so `fork` takes the call stack apart instead, as
[Asyncify](https://github.com/WebAssembly/binaryen/blob/main/src/passes/Asyncify.cpp) does for
WebAssembly. `__cobalt_unwind(tag)` (in `<cobalt.h>`) unwinds the stack: every function on the
way saves its live variables and returns, up to the nearest `__cobalt_unwind_call`, which
keeps them as a state. Calling `__cobalt_unwind_call` with that state rewinds it: the same
functions are re-entered with the same variables, and `__cobalt_unwind` returns the value the
rewind gives. A state can be rewound more than once, on other threads too, so a parent and its
child are two rewinds of one state, each with a value of its own (the child's pid, or 0).

Only functions that may be on the stack at an unwind are changed, so a program that never
calls `__cobalt_unwind` is unaffected. `--unwind=<input>` limits the code that takes part to
some inputs, so that the code around them (a kernel the program hosts, say) stays as it is.

Memory is the host's part: the frames' stack and whatever they point to must hold, in each
process, what they did at the fork. For the heap, `__cobalt_heap_new` makes a heap of its own
whose blocks lie in chunks taken from the program's heap, so that a process's memory is a set
of ranges (`__cobalt_heap_chunks`) to copy and swap; `__cobalt_heap_clone` gives the child the
same blocks at the same addresses. The heap in use is per thread (`__cobalt_heap_use`).

## Examples

| example | what it is |
| --- | --- |
| [`examples/llama-chat`](examples/llama-chat) | **llama.cpp** chatting in Roblox with SmolLM2-135M-Instruct: the model on the server, replies streamed to a chat UI; all of it C++ (`<roblox.hpp>`), about 3.4 tokens/s under Lune |

## Performance

Benchmarks against idiomatic handwritten Luau, both under Lune with native codegen (lower is
better):

| benchmark | Cobalt vs handwritten Luau |
| --- | --- |
| nbody (`double`) | **0.20×** |
| xorshift64 (`uint64_t`) | **0.47×** |
| sha_mix (`uint32_t` bit mixing) | **0.63×** |
| sieve | **0.90×** |
| `qsort` | **0.95×** (the baseline uses `table.sort`, which is written in C) |
| `std::sort` | 1.01× (same baseline) |

Whole programs, against the same C compiled natively (`--bench` times these too, after
`tests/programs/fetch.sh`):

| program | Cobalt in Luau vs native C |
| --- | --- |
| Lua 5.4 interpreter running a script | 13× |
| SQLite running an in-memory SQL workload | 11× |
| QuickJS running a JavaScript workload | 14× |

### Large programs

Luau's native code generator compiles a module only if all of it fits its budget. A program
larger than that is written as a folder instead of a single file: `game.luau` becomes
`game/init.luau` plus `game/chunk1.luau`, `game/chunk2.luau`, ..., each a module of its own
(and so native-compiled on its own budget). Under Rojo the folder is a ModuleScript with
child modules, so `require` works the same way. When the output goes to stdout, a large
program stays one module and marks a selection of functions `@native` instead.

A host has a budget for native code in total, too (Roblox's runs out at around two million
lines), and loading every chunk up front takes time. Parts a program only sometimes needs
can be linked as *load groups*: `cobalt-cc main.o --lazy=editor.o --lazy=libfoo.a` gives each
`--lazy=` input chunks of its own, loaded the first time something calls into it (from a
POSIX thread too: the thread waits while a host task loads it). The program's other chunks
come first, so they get native code first. A host can show loading: `_G.COBALT_LOAD_PROGRESS(i,
n)` before chunk `i` of the `n` loaded at start, and `_G.COBALT_LOAD_GROUP(name, i, n)` for a
group's chunks (with `i = n + 1` once loaded).

A program much larger than the host's native code budget gets native code for whatever
loads first. A profile spends it on the code that runs most instead:

```sh
cobalt-cc ... --profile-generate -o app.luau     # counts calls and loop iterations
# run a typical workload, then save _G.COBALT_PROFILE_DUMP() (or the module's profile_dump())
cobalt-cc ... --native-profile=profile.txt --native-budget=32 -o app.luau
```

With `--native-profile`, only the profile's functions are `@native`; the rest run in the
interpreter (the runtime's small helpers stay native everywhere). `--native-budget=<MB>` caps
the profile's native code (x64, estimated from the functions' size), taking the functions that
did the most work for their size first; `--native-coverage=<pct>` keeps only
the heaviest functions doing that share of the work. A profile is a text file, a line per
function: its work (statements run, estimated), its calls, and its name with its source file
(`name@dir/file.c`, after the load group's name in a group: `vim:alloc.c`), so it survives
relinks and tells apart static functions of the same name. Profiles of several runs can be
concatenated; a line with a name only makes that function native in any case.
`_G.COBALT_PROFILE_RESET()` starts the counts over (to leave out loading, say).

`cargo run -p cobalt-tests -- --bench` reproduces these numbers. Some of what makes it fast:
- clang's `-O2` pipeline runs first (inlining, SROA, GVN, loop optimizations);
- every integer keeps a signed or unsigned canonical form chosen from its uses, so most
  arithmetic needs no wrapping; `nsw`/`nuw` flags and range analysis remove the rest;
- whole-program inlining, scalar promotion of stack memory, store-to-load forwarding;
- numeric `for` loops for counted loops;
- 64-bit integers as pairs of 32-bit halves with inline arithmetic;
- callbacks passed as constants are specialized into direct (and inlinable) calls;
- loops keep one native block per iteration: loop-carried copies are hoisted above exit
  tests, wraps of induction variables move to the exit path, and stepped pointers share a
  local with the pointer they step from;
- the module's memory buffer is cached in a local while no call can replace it;
- large `switch`es (interpreter dispatch) become binary decision trees.

### Output size

Only code reachable from the exports is emitted, and release builds are minified.

| program | readable | minified (default) |
| --- | --- | --- |
| hello world (`printf`) | 57 KB | 23 KB |
| `std::vector<std::string>` + `std::sort` | 69 KB | 33 KB |
| hello world (`std::cout`) | 749 KB | 330 KB |
| Lua 5.4 interpreter | 1.9 MB | 871 KB |

iostreams pull in libc++'s locale machinery; prefer `printf` when size matters.

## Limitations

- **Vectors are per lane**: GCC vector extensions and vector IR work, one Luau value per
  lane. clang's auto-vectorizers stay off because they only make code slower here.
- **Cooperative threads** (POSIX mode): a thread runs until it blocks or yields, and atomics
  are plain loads and stores. Without `--posix` there are no threads.
- **`long double` is `double`**.
- **No real file system or processes**: `fopen` works on in-memory files, `system` fails.
  `fork` needs a host that keeps each process's memory apart (see [fork](#fork)).
- **32-bit pointers**, and 64-bit integers are emulated (correct, but slower than 32-bit ones).
- **The Roblox API is C++ only**; from C, use `LUAU_IMPORT`.

## How it works

1. `clang -O2` compiles each translation unit to textual LLVM IR, using the ILP32 data layout
   and calling convention of `wasm32` (no WebAssembly is ever produced).
2. Cobalt parses the IR ([`crates/cobalt_ll`](crates/cobalt_ll)) and links all modules, its C
   library and C++ runtime, and libc++ when the program is C++. Like a linker with archives,
   it only takes what is reachable from the exports.
3. Functions are lowered to **LIR** ([`crates/luau_lir`](crates/luau_lir)), an IR whose
   values map 1:1 onto Luau values ([`crates/cobalt_codegen`](crates/cobalt_codegen)).
   Memory whose address is taken lives in one `buffer` with a shadow stack; everything else
   is a local.
4. Whole-program LIR passes optimize the result, multi-entry loops get a dispatcher, and
   the control-flow graph is structured into Luau loops and conditionals.

| path | |
| --- | --- |
| `crates/cobalt` | the `cobalt` command and the `cobalt-cc` / `cobalt-cxx` compiler drivers |
| `crates/cobalt_ll` | textual LLVM IR parser |
| `crates/cobalt_codegen` | linker and LLVM IR → LIR lowering |
| `crates/luau_lir` | IR, optimization passes, structurer, emitter, minifier, runtime prelude |
| `crates/cobalt-tests` | differential test runner (native clang vs Luau under Lune) and benchmarks |
| `sysroot/` | C library headers and sources, C++ ABI runtime, libc++ configuration |
| `tests/` | C, C++, whole-program, build-system and Roblox tests |
| `tools/gen_roblox.py` | generates `<roblox/api.hpp>` from Roblox's API dump |

## Roadmap

- [x] LLVM IR parser, lowering of the whole instruction set clang emits (except vectors)
- [x] C library, `setjmp`/`longjmp`
- [x] C++: classes, templates, exceptions, RTTI, libc++
- [x] Compiling folders; `cobalt-cc` / `cobalt-cxx` drivers for `make` and CMake
- [x] Benchmarks against handwritten Luau
- [x] Roblox API bindings for C++
- [ ] Roblox API bindings for C
- [x] Computed `goto` (labels as values)

## Development

```sh
git clone https://github.com/johnnydevelops/cobalt && cd cobalt
cargo build
tests/programs/fetch.sh                  # optional: Lua 5.4 for the program tests
cargo run -p cobalt-tests                # every test, run natively and in Luau, outputs compared
cargo run -p cobalt-tests -- --opt=-O0 --opt=-O2 lua   # optimization levels, filter by name
cargo run -p cobalt-tests -- --bench     # benchmarks
```

Debugging aids: `--no-minify` and `--keep-ll` keep the output readable;
`LUAU_DUMP_LIR=<fn name>` prints a function's final LIR; `LUAU_DISABLE=range,mem,...` turns
off individual passes; `-v` prints the clang commands. Linking uses every core
(`COBALT_THREADS=<n>` limits it); `COBALT_TIME=1` prints how long each phase takes.

## License

Cobalt is licensed under either of [MIT](LICENSE-MIT) or [Apache-2.0](LICENSE-APACHE), at your
option.

**The Luau that Cobalt generates is yours.** Under the [output exception](LICENSE-EXCEPTION),
compiled modules, including the runtime Cobalt embeds in them, can be used in any game,
commercial or not. You don't need attribution, and you don't need to ship license text. The
exception doesn't change the licenses of third-party code you compile in (libc++ is
Apache-2.0 with LLVM exceptions; Lua is MIT), which keeps its own terms.
