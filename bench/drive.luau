-- usage: copy next to the modules, then: luau -O2 [--codegen] drive.luau -a <module> <n>
-- (times M.bench(n), best of 5)
local args = { ... }
local M = require("./" .. args[1])
local n = tonumber(args[2])
local best, r = math.huge, 0
for _ = 1, 5 do
	local t = os.clock()
	r = M.bench(n)
	best = math.min(best, os.clock() - t)
end
print(string.format("%s result=%d %.4fs", args[1], r % 4294967296, best))
