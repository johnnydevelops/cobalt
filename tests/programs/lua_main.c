/* Runs a Lua script with Lua 5.4 compiled to Luau by Cobalt. */
#include <stdio.h>
#include "lua.h"
#include "lauxlib.h"
#include "lualib.h"

static const char *script =
    "local t = {}\n"
    "for i = 1, 10 do t[i] = i * i end\n"
    "print('squares', table.concat(t, ','))\n"
    "local function fib(n) if n < 2 then return n end return fib(n-1) + fib(n-2) end\n"
    "print('fib(25)', fib(25))\n"
    "print(string.format('%5.2f %d %s %q', math.pi, 2^31, 'str', 'q\\n'))\n"
    "local words = {}\n"
    "for w in ('the quick brown fox jumps'):gmatch('%a+') do words[#words+1] = w:upper() end\n"
    "table.sort(words)\n"
    "print(table.concat(words, ' '))\n"
    "local ok, err = pcall(function() error('boom', 0) end)\n"
    "print('pcall', ok, err)\n"
    "print(select('#', 1, 2, 3), math.maxinteger, 7 // 2, 7 % -3, 1e15, 2^53 + 1)\n"
    "local co = coroutine.wrap(function(a) local b = coroutine.yield(a + 1) return b * 2 end)\n"
    "print('co', co(1), co(10))\n"
    "local mt = setmetatable({}, {__index = function(_, k) return k .. '!' end})\n"
    "print(mt.hello, #'abc', ('x'):rep(3, '-'))\n"
    "print(utf8.char(72, 228, 8364), utf8.len('h\\u{e4}\\u{20ac}'))\n"
    "local s = 0 for i = 1, 100000 do s = s + i % 7 end print('sum', s)\n";

int main(void) {
    lua_State *L = luaL_newstate();
    luaL_openlibs(L);
    if (luaL_dostring(L, script) != LUA_OK) {
        printf("error: %s\n", lua_tostring(L, -1));
        return 1;
    }
    lua_close(L);
    return 0;
}
