-- Local physical tables (reverse-sources.md «Таблица»). A table records its
-- stored dimension and the forward formula of every column; Rust infers the
-- row key and recovery. Lua sends the table once, when a namespace publishes it.
local M={}
local tables=setmetatable({}, {__mode='k'})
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
function M.methods.declare()
  return declarations().invalid('declare на таблице недопустим: базовые свойства объявляются в схеме, колонка задаётся формулой t.NAME = ...')
end
local function identifier(name)
  return type(name)=='string' and name:match('^[%a_][%w_]*$')~=nil
end
local mt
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
    if not identifier(name) then
      declarations().invalid('имя колонки должно быть идентификатором Lua')
      return
    end
    if state.by_name[name] then
      declarations().invalid('колонка '..name..' уже задана на этой таблице')
      return
    end
    local where=require('typeql.dimensions.scope').location()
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
