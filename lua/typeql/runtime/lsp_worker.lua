#!/usr/bin/env lua5.4

local script_source = debug.getinfo(1, "S").source:gsub("^@", ""):gsub('\\', '/')
local library_root = os.getenv("TYPEQL_LIBRARY_ROOT") or script_source:match("^(.*)/lua/typeql/runtime/[^/]+$") or "."
local project_root = os.getenv("TYPEQL_ROOT") or os.getenv("PWD") or "."
package.path = table.concat({
  library_root .. "/lua/?.lua", library_root .. "/lua/?/init.lua",
  project_root .. "/lua/?.lua", project_root .. "/lua/?/init.lua",
  project_root .. "/?.lua", project_root .. "/?/init.lua", package.path,
}, ";")

local completion = require("typeql.lsp.completion")
local hover = require("typeql.lsp.hover")
local json = require("typeql.json")
local protocol = require("typeql.lsp.protocol")
local session_module = require("typeql.lsp.session")
local evaluators = { completion = completion.evaluate, hover = hover.evaluate, definition=require("typeql.lsp.definition").evaluate }
-- A background parent may prepare the SDK while the editor opens documents.
-- Use the ordinary command barrier and release its DB lock before becoming idle.
evaluators.prepare = function() return true end

evaluators.explorer = function(request)
  return require("typeql.explorer").run(request._session.project(), request.args or {}, request)
end

local function evaluate(request, operation)
  local ok, result = xpcall(function()
    return require('typeql.native').command(function()
      local result=assert(evaluators[operation], "unknown LSP worker operation")(request)
      session_module.flush(request._session)
      return result
    end)
  end, debug.traceback)
  local rebind=not ok and type(result)=='table' and result.typeql_control=='rebind'
  local restart=not ok and tostring(result):find('semantic owner generation changed',1,true)
  return ok and { ok = true, result = result,release_owner=require('typeql.runtime.definitions').built==true,storage=require('typeql.native').request{operation='storage',method='stats'} } or { ok = false, error = rebind and 'model binding required' or tostring(result),code=rebind and 'rebind' or restart and 'restart' or nil }
end

if arg[1] == "--stdio" then
  require('typeql.native').binary_stdio()
  local input, output = io.stdin, io.stdout
  local session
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
    session = session or session_module.new(message.overlays)
    local request = message.request
    request._session = session
    local path, cpath = package.path, package.cpath
    local response = evaluate(request, message.operation)
    for name in pairs(package.loaded) do
      local dependency = package.searchpath(name, package.path)
      if dependency then session.dependencies[dependency] = true end
    end
    package.path, package.cpath = path, cpath
    session.dependencies[require("typeql.native").library] = true
    response.dependencies = json.array()
    for dependency in pairs(session.dependencies) do
      response.dependencies[#response.dependencies + 1] = dependency
    end
    protocol.write(output, response)
    -- Old expression results are request-local; only the workspace graph and
    -- bounded declaration environments are kept by the session.
  end
else
  local input_path, output_path, operation = arg[1], arg[2], arg[3] or "completion"
  if not input_path or not output_path then
    io.stderr:write("usage: lsp_worker.lua --stdio | INPUT OUTPUT [completion|hover]\n")
    os.exit(2)
  end
  local input = assert(io.open(input_path, "rb"))
  local request = json.decode(input:read("*a")); input:close()
  local response = evaluate(request, operation)
  local output = assert(io.open(output_path, "wb"))
  output:write(json.encode(response)); output:close()
end
