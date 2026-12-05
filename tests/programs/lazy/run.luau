_G.task = require("@lune/task")
local loads = {}
_G.COBALT_LOAD_GROUP = function(name, i, n)
	if i > n then loads[name] = (loads[name] or 0) + 1 end
end
local M = require("./app")
-- a POSIX program ends with exit(): an error carrying cobalt_exit
local ok, err = pcall(M.main)
if not ok and not (type(err) == "table" and err.cobalt_exit == 0) then error(err, 0) end
for name, n in loads do print(`loads: {name} {n}`) end
