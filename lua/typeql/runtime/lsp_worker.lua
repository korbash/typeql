#!/usr/bin/env lua5.4

local script_source = debug.getinfo(1, "S").source:gsub("^@", ""):gsub('\\', '/')
local library_root = os.getenv("TYPEQL_LIBRARY_ROOT") or script_source:match("^(.*)/lua/typeql/runtime/[^/]+$") or "."
local project_root = os.getenv("TYPEQL_ROOT") or os.getenv("PWD") or "."
package.path = table.concat({
  library_root .. "/lua/?.lua", library_root .. "/lua/?/init.lua",
  project_root .. "/lua/?.lua", project_root .. "/lua/?/init.lua",
  project_root .. "/?.lua", project_root .. "/?/init.lua", package.path,
}, ";")

local json=require('typeql.json')
local protocol=require('typeql.lsp.protocol')
local native=require('typeql.native')
local function evaluate(message)
  return native.isolated_request(message,package.path,package.cpath)
end

if arg[1] == "--stdio" then
  require('typeql.native').binary_stdio()
  local input, output = io.stdin, io.stdout
  -- Trusted project code can print while being evaluated. Keep those messages
  -- off the worker protocol, including ordinary io.write/io.stdout writes.
  io.stdout = io.stderr
  io.output(io.stderr)
  print = function(...)
    local values = {}
    for i = 1, select("#", ...) do values[i] = tostring(select(i, ...)) end
    io.stderr:write(table.concat(values, "\t"), "\n")
  end
  for message in function() return protocol.read(input) end do
    local response=evaluate(message)
    protocol.write(output, response)
    -- The request VM is gone; only the native store and redb's page cache remain.
  end
else
  local input_path, output_path, operation = arg[1], arg[2], arg[3] or "completion"
  if not input_path or not output_path then
    io.stderr:write("usage: lsp_worker.lua --stdio | INPUT OUTPUT [completion|hover]\n")
    os.exit(2)
  end
  local input = assert(io.open(input_path, "rb"))
  local request = json.decode(input:read("*a")); input:close()
  local response = evaluate{request=request,operation=operation,overlays={}}
  local output = assert(io.open(output_path, "wb"))
  output:write(json.encode(response)); output:close()
end
