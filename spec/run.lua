package.path = table.concat({
  "./lua/?.lua",
  "./lua/?/init.lua",
  "./?.lua",
  package.path,
}, ";")

local tests = {}
local current_suite = nil


function _G.describe(name, callback)
  local previous = current_suite
  current_suite = name
  callback()
  current_suite = previous
end


local function register(name, callback, reason)
  assert(type(name)=='string' and type(callback)=='function', 'test needs a name and body')
  tests[#tests + 1] = {
    name = (current_suite and current_suite .. " / " or "") .. name,
    callback = callback,
    skip_reason = reason,
  }
end
_G.it = setmetatable({skip=function(name, reason, callback)
  assert(type(reason)=='string' and reason:match('^step [1-7]: %S.+$'), 'skip needs a numbered migration step and reason')
  register(name, callback, reason)
end}, {__call=function(_, name, callback) register(name, callback) end})


require("spec.core_spec")
require("spec.rust_core_spec")
require("spec.dimensions_spec")
require("spec.unit_cube_spec")
require("spec.set_union_spec")
require("spec.builtin_dimensions_spec")
require("spec.logical_checks_spec")
require("spec.reverse_spec")
require("spec.reverse_sources_spec")
require("spec.money_spec")
require("spec.inference_spec")
require("spec.nil_spec")
require("spec.named_product_spec")
require("spec.constants_spec")
require("spec.warmup_spec")
require("spec.import_spec")
require("spec.namespaces_spec")
require("spec.domain_selection_spec")
require("spec.golden_spec")
require("spec.compiler_spec")

require("spec.packaging_spec")
require("spec.paths_spec")
require("spec.lsp_sandbox_spec")

require("spec.conformance_spec")

local failures = 0
local executed = 0
local matched = 0
local skipped = 0
local filter = os.getenv("SPEC_FILTER")
for _, test in ipairs(tests) do
  if filter == nil or test.name:find(filter, 1, true) ~= nil then
    matched = matched + 1
    if test.skip_reason then
      skipped = skipped + 1
      io.write("[SKIP ] ", test.name, ": ", test.skip_reason, "\n")
    else
    executed = executed + 1
    io.write("[ RUN ] ", test.name, "\n")
    local traceback
    local ok, failure = xpcall(function()
      test.callback()
      local declarations=package.loaded["typeql.runtime.declarations"]
      if declarations then declarations.flush() end
    end, function(value)
      traceback=debug.traceback(tostring(value),2)
      return value
    end)
    if ok then
      io.write("[  OK ] ", test.name, "\n")
    else
      failures = failures + 1
      io.stderr:write("[FAIL ] ", test.name, "\n", traceback, "\n")
      -- A typed engine failure invalidates the command: do not continue with
      -- poisoned state and turn its fallout into unrelated test failures.
      local native=package.loaded["typeql.native"]
      local code=native and native.error_code(failure)
      if code=="internal" or code=="storage" or code=="resource-limit" then error(failure,0) end
    end
    end
  end
end

if matched == 0 then
  io.stderr:write("no tests matched SPEC_FILTER\n")
  os.exit(2)
end
io.write(string.format("\n%d tests, %d failures, %d skipped\n", executed, failures, skipped))
if failures > 0 then
  os.exit(1)
end
