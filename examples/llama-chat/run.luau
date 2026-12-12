-- The chat under Lune: lune run run.luau <model.gguf> "message" ["message"...]
local fs = require("@lune/fs")
local process = require("@lune/process")
local stdio = require("@lune/stdio")
local args = table.clone(process.args)
if args[1] == "--" then
	table.remove(args, 1)
end
local model = table.remove(args, 1) or error("usage: lune run run.luau <model.gguf> [--bench N] message...")
_G.LLAMA_MODEL = buffer.fromstring(fs.readFile(model))
-- (--bench N: N tokens per message, greedy: the same work every run)
if args[1] == "--bench" then
	table.remove(args, 1)
	_G.LLAMA_BENCH = tonumber(table.remove(args, 1))
end
_G.LLAMA_PROMPTS = if #args > 0 then args else { "What is the capital of France?" }
_G.COBALT_WRITE = function(_fd: number, s: string)
	stdio.write(s)
end
local M = require("./out/llama_chat")
M.cli()
-- (a build linked with --profile-generate: its profile to llama.profile)
local dump = (_G :: any).COBALT_PROFILE_DUMP
if dump then
	fs.writeFile("llama.profile", dump())
end
