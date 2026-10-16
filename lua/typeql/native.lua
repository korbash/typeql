-- Transport only. Rust receives ordinary, versioned data, never Lua closures.
assert(_VERSION == 'Lua 5.4', 'TypeQL requires Lua 5.4')
local json = require('typeql.json')
local paths = require('typeql.paths')
local path = paths.normalize(assert(package.searchpath('typeql.native', package.path)))
local directory = path:match('^(.*)/[^/]+$')
local adjacent=directory .. '/' .. paths.native_filename
local file=io.open(adjacent,'rb')
if file then file:close() end
local filename = os.getenv('TYPEQL_CORE_LIBRARY') or (file and adjacent)
  or assert(package.searchpath('typeql._native',package.cpath),'cannot find TypeQL Rust core; from the SDK run cargo run --manifest-path app/Cargo.toml --features dev --bin typeql-dev -- native')
local loader, failure = package.loadlib(filename, 'luaopen_typeql_core')
assert(loader, 'cannot load TypeQL Rust core; from the SDK run cargo run --manifest-path app/Cargo.toml --features dev --bin typeql-dev -- native: ' .. tostring(failure))
local native = loader()
local array_template, object_template = json.array(), json.object()
local M = {library=filename}
function M.scope_index(binary, path)
  local output, failure = native.scope_index(binary, path)
  assert(output, failure)
  return json.decode(output)
end
function M.run_process(binary,args,input)
  local output,failure=native.run_process(binary,json.encode(args),input or '')
  assert(output,failure)
  return output
end
function M.binary_stdio() return assert(native.binary_stdio()) end
function M.scalar(value)
  if type(value)=='number' and (value~=value or math.abs(value)==math.huge) then return {nonfinite=true} end
  return value
end
function M.request(request)
  local response, failure = native.request_data(request,json.null,array_template,object_template)
  local sets=package.loaded['typeql.dimensions.set']
  if sets and sets.transport_result then sets.transport_result(request,response~=nil) end
  if response==nil then error(failure, 2) end
  return response
end
return M
