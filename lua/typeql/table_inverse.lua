-- t:with_inverse(function(rows) return rows:filter(...) end) (reverse-sources.md
-- «Части и посторонние строки»): a trusted condition on the rows of a physical
-- table whose rows include ones outside its stored set. `rows.NAME` reads the
-- formula of a column; `tq.unused` columns are inaccessible. Lua only records
-- the symbolic result; Rust checks it and rewrites it over the stored columns.
local M={}
local function declarations() return require('typeql.runtime.declarations') end
function M.install(Table)
  Table.methods.with_inverse=function(table_value,inverse,...)
    local state=Table.state(table_value)
    if state.published then
      return declarations().invalid('таблица '..Table.published_name(state)..' уже опубликована; with_inverse задаётся до публикации')
    end
    if type(inverse)~='function' or select('#',...)>0 then
      return declarations().invalid('t:with_inverse ожидает одну функцию function(rows) return rows:filter(...) end')
    end
    if state.row_inverse~=nil then
      return declarations().invalid('with_inverse уже задан для этой таблицы')
    end
    local rows=setmetatable({},{
      __index=function(_,name)
        if name=='filter' then
          return function(_,condition) return state.domain:filter(condition) end
        end
        if type(name)=='string' and state.by_name[name] then return Table.column(table_value,name) end
        return declarations().invalid('rows.'..tostring(name)..': у таблицы нет колонки '..tostring(name))
      end,
      __newindex=function() error('rows are read-only',2) end,
      __metatable=false,
    })
    local result=inverse(rows)
    state.row_inverse=result==nil and declarations().invalid('t:with_inverse должна вернуть rows:filter(...)') or result
    return table_value
  end
end
return M
