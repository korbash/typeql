local M = {}

-- Source plans refer to their canonical declared dimension. The registry keeps
-- Lua source handles available when Rust formulas return plan references.
local type_by_model = setmetatable({}, { __mode = "k" })
function M.restore(model,value_type)
  type_by_model[model]=value_type
  require('typeql.ast').register_plan(require('typeql.metric').state(model).plan,value_type)
end

function M.resolve(value, types)
  if types.is_type(value) then
    return value
  end
  return type_by_model[value]
end


return M
