-- Run a Cobalt module that uses <roblox.hpp> under Lune, with Roblox globals from @lune/roblox.
-- usage (from the repo root): lune run tests/roblox/runner.luau <module.luau> [export]
local luau = require("@lune/luau")
local fs = require("@lune/fs")
local process = require("@lune/process")
local roblox = require("@lune/roblox")
local task = require("@lune/task")

local game = roblox.Instance.new("DataModel")

-- a minimal signal (Lune has no engine events)
local function newSignal()
	local s = { handlers = {} }
	function s:Connect(f)
		local c = { Connected = true }
		self.handlers[c] = f
		function c.Disconnect()
			c.Connected = false
			self.handlers[c] = nil
		end
		return c
	end
	function s:Fire(...)
		for _, f in self.handlers do
			f(...)
		end
	end
	return s
end
local env = {
	Instance = roblox.Instance,
	Vector3 = roblox.Vector3,
	Vector2 = roblox.Vector2,
	CFrame = roblox.CFrame,
	Color3 = roblox.Color3,
	UDim = roblox.UDim,
	UDim2 = roblox.UDim2,
	Rect = roblox.Rect,
	NumberRange = roblox.NumberRange,
	BrickColor = roblox.BrickColor,
	Enum = roblox.Enum,
	game = game,
	workspace = game:GetService("Workspace"),
	task = task,
}
-- user globals are reached through _G
_G.TestSignal = newSignal()
local M = luau.load(fs.readFile(process.args[1]), { debugName = "module", environment = env, codegenEnabled = true })()
M[process.args[2] or "run"]()
task.wait(0.05)
