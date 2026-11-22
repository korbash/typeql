local tq=require('typeql')
local M={}

-- Bind a fixture whose columns already have the selected logical names.
function M.bind(row, fields, table_name, rows)
  local source
  if rows then
    source=tq.catalog{schema=row,name=table_name,rows=rows}
  else
    source=row:materialized_as{database='fixture',table=table_name}
  end
  local decoded=tq.file_namespace(table_name..'_decoder')
  row:from(source,function(read)
    local raw=read:with_namespace(source.columns)
    local out=read:with_namespace(decoded)
    for _,field in ipairs(fields) do out[field]=raw[field] end
    return out
  end,{identity='id'})
  return source
end

return M
