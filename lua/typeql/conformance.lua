local native = require('typeql.native')
local M = {}
function M.primitive_type(value)
  return native.request{operation='conformance',method='primitive_type',value=tostring(value or 'STRING')}
end
function M.compare(expected_schema, observed_catalog, options)
  assert(type(expected_schema)=='table','expected physical schema must be a table')
  return native.request{operation='conformance',method='compare',expected=expected_schema,observed=observed_catalog or {},options=options or {}}
end
function M.assert_matches(expected_schema, observed_catalog, options)
  local issues=M.compare(expected_schema,observed_catalog,options)
  if #issues>0 then
    local messages={};for i,entry in ipairs(issues) do messages[i]=entry.message end
    error('physical schema does not conform:\n'..table.concat(messages,'\n'),2)
  end
  return true
end
return M
