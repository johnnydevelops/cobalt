-- usage: lune run bench/program_runner.luau <module.luau>: times main() with native codegen
local luau = require("@lune/luau")
local fs = require("@lune/fs")
local process = require("@lune/process")
local stdio = require("@lune/stdio")

local M = luau.load(fs.readFile(process.args[1]), { debugName = process.args[1], codegenEnabled = true })()
local t = os.clock()
M.main()
stdio.ewrite(string.format("cobalt=%.4fs\n", os.clock() - t))
