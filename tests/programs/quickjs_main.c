/* QuickJS (fetched by fetch.sh) running a JavaScript workload, compiled natively and with Cobalt.
 * Only the engine is used (not quickjs-libc): `print` is defined here. */
#include <stdio.h>
#include <string.h>
#include "quickjs.h"

static JSValue js_print(JSContext *ctx, JSValueConst this_val, int argc, JSValueConst *argv) {
    (void)this_val;
    for (int i = 0; i < argc; i++) {
        const char *s = JS_ToCString(ctx, argv[i]);
        if (i) putchar(' ');
        fputs(s ? s : "?", stdout);
        JS_FreeCString(ctx, s);
    }
    putchar('\n');
    return JS_UNDEFINED;
}

static const char *script =
    "class Vec { constructor(x, y) { this.x = x; this.y = y; }\n"
    "  add(o) { return new Vec(this.x + o.x, this.y + o.y); }\n"
    "  get len() { return Math.hypot(this.x, this.y); }\n"
    "  toString() { return `Vec(${this.x}, ${this.y})`; } }\n"
    "let v = new Vec(3, 4).add(new Vec(1, -1));\n"
    "print('class', String(v), v.len.toFixed(4));\n"
    "const fib = n => n < 2 ? n : fib(n - 1) + fib(n - 2);\n"
    "print('fib', fib(24));\n"
    "function* primes() { const found = []; for (let n = 2; ; n++) if (found.every(p => n % p)) { found.push(n); yield n; } }\n"
    "const ps = []; for (const p of primes()) { if (ps.length >= 15) break; ps.push(p); }\n"
    "print('primes', ps.join(' '));\n"
    "const m = new Map(); for (const w of 'the quick brown fox jumps over the lazy dog the end'.split(' ')) m.set(w, (m.get(w) || 0) + 1);\n"
    "print('map', [...m].filter(([, c]) => c > 1).map(([w, c]) => w + '=' + c).join(','), new Set([3, 1, 3, 2]).size);\n"
    "const obj = { name: 'cobalt', tags: ['c', 'luau'], nested: { n: 1.5, ok: true, none: null } };\n"
    "const json = JSON.stringify(obj); print('json', json, JSON.parse(json).nested.n * 2);\n"
    "print('regex', 'a1b22c333'.replace(/\\d+/g, d => `<${d.length}>`), /(\\w+)@(\\w+)\\.com/.exec('mail bob@example.com')[2]);\n"
    "print('bigint', (2n ** 100n).toString(), (123456789012345678901234567890n % 97n).toString());\n"
    "const ta = new Float64Array(8).map((_, i) => i * 0.5); print('typed', ta.reduce((a, b) => a + b), new Uint8Array([250, 10]).map(x => x + 10).join(','));\n"
    "const arr = Array.from({ length: 2000 }, (_, i) => (i * 7919) % 2003);\n"
    "arr.sort((a, b) => a - b); print('sort', arr[0], arr[1000], arr[1999]);\n"
    "print('numbers', 0.1 + 0.2, (1234.5678).toFixed(2), (255).toString(16), parseInt('0x1f'), Number('3.5e2'), 1 / 3, -0 === 0, Math.max(...arr));\n"
    "print('strings', 'Hello'.padStart(8, '*'), 'abc'.repeat(3), ' trim '.trim() + '|', 'x,y,z'.split(',').reverse().join('-'), 'é'.normalize('NFD').length);\n"
    "let log = []; Promise.resolve(1).then(x => { log.push(x); return x + 1; }).then(x => log.push(x));\n"
    "(async () => { await null; log.push('async'); })();\n"
    "Promise.all([1, Promise.resolve(2)]).then(r => print('promises', log.join(' '), r.join('+')));\n"
    "try { null.x; } catch (e) { print('error', e.constructor.name, e.message); }\n"
    "const sum = (() => { let s = 0; for (let i = 0; i < 300000; i++) s = (s + i * i) % 1000003; return s; })();\n"
    "print('loop', sum);\n";

int main(void) {
    JSRuntime *rt = JS_NewRuntime();
    /* stay well inside Cobalt's 1 MiB shadow stack (QuickJS assumes 1 MB by default) */
    JS_SetMaxStackSize(rt, 256 * 1024);
    JSContext *ctx = JS_NewContext(rt);
    JSValue global = JS_GetGlobalObject(ctx);
    JS_SetPropertyStr(ctx, global, "print", JS_NewCFunction(ctx, js_print, "print", 1));
    JS_FreeValue(ctx, global);
    JSValue r = JS_Eval(ctx, script, strlen(script), "<test>", JS_EVAL_TYPE_GLOBAL);
    if (JS_IsException(r)) {
        JSValue e = JS_GetException(ctx);
        const char *s = JS_ToCString(ctx, e);
        printf("exception: %s\n", s ? s : "?");
        JS_FreeCString(ctx, s);
        JS_FreeValue(ctx, e);
    }
    JS_FreeValue(ctx, r);
    /* run pending promise jobs */
    JSContext *jctx;
    while (JS_ExecutePendingJob(rt, &jctx) > 0) {}
    JS_FreeContext(ctx);
    JS_FreeRuntime(rt);
    return 0;
}
