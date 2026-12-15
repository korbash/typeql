-- t:with_inverse(function(rows) return rows:filter(...) end) (reverse-sources.md
-- «Части и посторонние строки»): a trusted condition on the rows of a physical
-- table whose rows include ones outside its stored set. `rows.NAME` reads the
-- formula of a column; `tq.unused` columns are inaccessible. Lua only records
-- the conditions of the returned chain; the table sends them with its other
-- columns and Rust rewrites them over the stored columns. No logical set is
-- built from them (architecture §3.10).
local M={}
local function declarations() return require('typeql.runtime.declarations') end
function M.install(Table)
  local chains=setmetatable({}, {__mode='k'})
  local bind_rows
  local function rows_of(table_value,conditions)
    return Table.row_view({},{owner=table_value,conditions=conditions},bind_rows)
  end
  bind_rows=function(rows,view)
    local table_value,conditions=view.owner,view.conditions
    setmetatable(rows,{
      __index=function(_,name)
        if name=='filter' then
          return function(_,condition,...)
            if select('#',...)>0 then
              return declarations().invalid('rows:filter ожидает одно условие')
            end
            local next={}
            for i,known in ipairs(conditions) do next[i]=known end
            next[#next+1]=condition
            return rows_of(table_value,next)
          end
        end
        if type(name)=='string' and Table.state(table_value).by_name[name] then return Table.column(table_value,name) end
        return declarations().invalid('rows.'..tostring(name)..': у таблицы нет колонки '..tostring(name))
      end,
      __newindex=function() error('rows are read-only',2) end,
      __metatable=false,
    })
    chains[rows]=conditions
    return rows
  end
  Table.methods.with_inverse=function(table_value,inverse,...)
    local state=Table.state(table_value)
    if state.published then
      return declarations().invalid('таблица '..Table.published_name(state)..' уже опубликована; with_inverse задаётся до публикации')
    end
    if type(inverse)~='function' or select('#',...)>0 then
      return declarations().invalid('t:with_inverse ожидает одну функцию function(rows) return rows:filter(...) end')
    end
    if state.row_inverse~=nil then
      return declarations().invalid('t:with_inverse задаётся для таблицы один раз; несколько условий записываются цепочкой rows:filter(a):filter(b)')
    end
    local result=inverse(rows_of(table_value,{}))
    local conditions=chains[result]
    if conditions==nil then
      state.row_inverse=declarations().invalid('t:with_inverse должна вернуть rows:filter(...)')
    elseif #conditions==0 then
      state.row_inverse=declarations().invalid('t:with_inverse вернула rows без условия: без посторонних строк обратная для таблицы не нужна, иначе верните rows:filter(...)')
    else
      state.row_inverse=conditions
    end
    return table_value
  end
end
return M
