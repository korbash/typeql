-- Local physical tables (reverse-sources.md «Таблица»). A table records its
-- stored dimension and the forward formula of every column; Rust infers the
-- row key and recovery. Lua sends the table once, when a namespace publishes it.
local M={}
local tables=setmetatable({}, {__mode='k'})
local rows=setmetatable({}, {__mode='k'})
local function declarations() return require('typeql.runtime.declarations') end
local function D() return require('typeql.dimensions.core') end
-- Methods called as t:name(...). `with_inverse` is added by its own module.
M.methods={}
-- The marker of a column that exists physically but is never read.
M.unused=setmetatable({}, {__metatable=false,__tostring=function() return 'tq.unused' end,
  __newindex=function() error('tq.unused is immutable',2) end})
function M.state(value) return type(value)=='table' and tables[value] or nil end
function M.published_name(state)
  return state.published and (state.published.namespace..'.'..state.published.name)
end
-- The expression of a column, or a diagnostic for a column nobody reads.
function M.column(table_value,name)
  local column=tables[table_value].by_name[name]
  if column.unused then
    return declarations().invalid('колонка '..name..' помечена tq.unused и не читается')
  end
  return column.value
end
local function identifier(name)
  return type(name)=='string' and name:match('^[%a_][%w_]*$')~=nil
end
-- t:row{ COL = type, ... } (semantics §5.3): the physical types of columns of
-- this table and the object of its current physical row; row.COL is the value
-- of column COL of that row. Names and types belong to the table; Rust checks
-- the types. Lua only records the declaration.
local physical_row
function M.methods.row(table_value,columns,...)
  local state=tables[table_value]
  if state.failed then return state.failed end
  -- Declaration-shape rules of t:row live here (Rust never sees an
  -- unpublished table): a catalog has no physical rows.
  if state.catalog~=nil then
    return declarations().invalid('t:row недопустим на каталоге: у tq.catalog нет физических строк')
  end
  if state.published then
    return declarations().invalid('таблица '..M.published_name(state)..' уже опубликована; t:row задаётся до публикации')
  end
  if state.row then
    return declarations().invalid('t:row задаётся для таблицы один раз')
  end
  if select('#',...)>0 or not require('typeql.util').is_plain(columns) then
    return declarations().invalid('t:row ожидает таблицу { COL = тип, ... }')
  end
  local row={}
  for name,dtype in pairs(columns) do
    if not identifier(name) then
      return declarations().invalid('t:row: имя колонки должно быть идентификатором Lua')
    end
    row[name]=dtype
  end
  state.row=row
  return M.row_view({},state,physical_row)
end
-- Cross-file invocations share neither the mutable table nor its row cache.
-- Keep state accessible to the SDK without inspecting SDK closure upvalues.
function M.row_view(value,state,bind)
  rows[value]={state=state,bind=bind}
  return bind(value,state)
end
physical_row=function(value,state)
  local reads={}
  return setmetatable(value,{
    -- Rust decides whether the column is declared (an undeclared one has
    -- no type).
    __index=function(_,name)
      if type(name)~='string' then
        return declarations().invalid('row.'..tostring(name)..': имя колонки должно быть строкой')
      end
      -- An optional table: Rust widens the column types by nil.
      local optional=require('typeql.util').is_plain(state.storage) and state.storage.optional==true
      reads[name]=reads[name] or declarations().row_column(state.domain,name,state.row[name],optional)
      return reads[name]
    end,
    __newindex=function() error('row is read-only',2) end,
    __metatable=false,
  })
end
function M.methods.declare()
  return declarations().invalid('declare на таблице недопустим: базовые свойства объявляются в схеме, колонка задаётся формулой t.NAME = ...')
end
local mt
function M.capture_state(value)
  return tables[value] or rows[value] and rows[value].state
end
function M.detached(value,result,clone)
  local row=rows[value]
  if row then return M.row_view(result,clone(row.state),row.bind) end
  tables[result]=clone(tables[value])
  return setmetatable(result,mt)
end
local function new(state)
  local value=setmetatable({},mt)
  state.columns={};state.by_name={}
  tables[value]=state
  return value
end
mt=require('typeql.dimensions.set').install_operators({
  __index=function(self,name)
    local state=tables[self]
    local method=M.methods[name]
    if method then return function(receiver,...) return method(receiver,...) end end
    if state.failed then return state.failed end
    -- t.name always reads a metric of the stored dimension in the calling
    -- file scope (semantics §5.3); Rust resolves the name. A column is
    -- never read through t, even under the name of a metric.
    return D().member(state.domain,name)
  end,
  __newindex=function(self,name,value)
    local state=tables[self]
    if state.published then
      declarations().invalid('таблица '..M.published_name(state)..' уже опубликована; колонку '..tostring(name)..' добавить нельзя')
      return
    end
    local where=require('typeql.dimensions.scope').location()
    -- t[expression over row] = formula: the full form of a binding; a typed
    -- literal (tq.value) binds a constant property.
    if D().is_expr(name) or D().is_value(name) then
      name=D().expression(name)
      if rawequal(value,M.unused) then
        declarations().invalid('tq.unused помечает колонку по имени; t[выражение] требует формулу')
        return
      end
      state.columns[#state.columns+1]={expression=name,value=D().expression(value),
        location={path=where.path,line=where.line}}
      return
    end
    if not identifier(name) then
      declarations().invalid('имя колонки должно быть идентификатором Lua, а t[...] — выражением над row')
      return
    end
    if state.by_name[name] then
      declarations().invalid('колонка '..name..' уже задана на этой таблице')
      return
    end
    local column={name=name,location={path=where.path,line=where.line}}
    if rawequal(value,M.unused) then column.unused=true
    else column.value=D().expression(value) end
    state.columns[#state.columns+1]=column
    state.by_name[name]=column
  end,
  __metatable=false,
},'table')
function M.materialized(domain,storage,site)
  return new{domain=domain,storage=storage,location=site.location}
end
function M.catalog(options,where)
  local plain=require('typeql.util').is_plain(options)
  local schema=plain and options.schema or nil
  local state={domain=schema,catalog=options,location=where}
  -- One diagnostic at the call; reads and publication forward it.
  if not D().is(schema) then state.failed=declarations().invalid('catalog requires a dimension schema') end
  return new(state)
end
-- T2: t:with_inverse (lua/typeql/table_inverse.lua).
require('typeql.table_inverse').install(M)
return M
