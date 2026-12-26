
local M = tq.namespace('fixture_saved_support')

-- Store `dimension` in a table (or a catalog of `rows`, keyed by field names)
-- whose columns are the upper-case field names holding the metrics of the
-- same names read through `view`; publish it as saved_tables.TABLE and recover
-- the view from it.
function M.bind(dimension, view, fields, table_name, rows)
  local source
  if rows then
    local records={}
    for i,row in ipairs(rows) do
      local record={}
      for field,value in pairs(row) do record[field:upper()]=value end
      records[i]=record
    end
    source=tq.catalog{schema=dimension,rows=records}
  else
    source=dimension:materialized_as{database='fixture',table=table_name}
  end
  for _,field in ipairs(fields) do
    if field == 'id' or field == 'stored_id' then source[field:upper()] = view.id.key[1]
    else source[field:upper()] = view[field] end
  end
  local tables=tq.namespace('saved_tables')
  tables[table_name]=source
  view:require_storage{from = {tables[table_name]}}
  return tables[table_name]
end


