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


function _G.it(name, callback)
  tests[#tests + 1] = {
    name = (current_suite and current_suite .. " / " or "") .. name,
    callback = callback,
  }
end


require("spec.core_spec")
require("spec.rust_core_spec")
require("spec.dimensions_spec")
require("spec.unit_cube_spec")
require("spec.set_union_spec")
require("spec.builtin_dimensions_spec")
require("spec.reverse_spec")
require("spec.reverse_sources_spec")
require("spec.money_spec")
require("spec.inference_spec")
require("spec.named_product_spec")
require("spec.constants_spec")
require("spec.warmup_spec")
require("spec.import_spec")
require("spec.namespaces_spec")
require("spec.golden_spec")
require("spec.compiler_spec")

require("spec.packaging_spec")
require("spec.paths_spec")
require("spec.lsp_sandbox_spec")

require("spec.conformance_spec")

local failures = 0
local executed = 0
local filter = os.getenv("SPEC_FILTER")
for _, test in ipairs(tests) do
  if filter == nil or test.name:find(filter, 1, true) ~= nil then
    executed = executed + 1
    io.write("[ RUN ] ", test.name, "\n")
    local ok, failure = xpcall(test.callback, debug.traceback)
    if ok then
      io.write("[  OK ] ", test.name, "\n")
    else
      failures = failures + 1
      io.stderr:write("[FAIL ] ", test.name, "\n", tostring(failure), "\n")
    end
  end
end

if executed == 0 then
  io.stderr:write("no tests matched SPEC_FILTER\n")
  os.exit(2)
end
io.write(string.format("\n%d tests, %d failures\n", executed, failures))
if failures > 0 then
  os.exit(1)
end
