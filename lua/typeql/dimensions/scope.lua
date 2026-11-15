-- Access-file and diagnostic metadata only. Lua locals/upvalues never take part
-- in DSL visibility; ordinary editor binding analysis remains in app/syntax.rs.
local M={}
local paths=require('typeql.paths')
local declarations=setmetatable({}, {__mode='k'})
local contexts=setmetatable({}, {__mode='k'})
local sources,indexes={},{}
local override,call_origin
function M.begin_request() sources={};indexes={};override=nil;call_origin=nil end
function M.end_request() sources={};indexes={};override=nil;call_origin=nil end
function M.bind_environment() end
function M.set_source(path,source) sources[paths.source(path)]=source;indexes[paths.source(path)]=nil end
function M.set_index(path,index) indexes[paths.source(path)]=index end
function M.binding_index(path) return require('typeql.native').scope_index(nil,path,true,sources[paths.source(path)]) end
local function external(info)
  if not info or info.what=='C' then return false end
  local source=paths.source(info.source)
  return not source:find('/lua/typeql/',1,true) and not source:match('^lua/typeql/') and not source:match('/share/lua/[^/]+/typeql/')
end
function M.location(skip)
  for level=2,40 do
    local info=debug.getinfo(level,'Slft')
    if not info then break end
    if call_origin and info.func==M.with_origin then break end
    if external(info) and paths.source(info.source)~=skip then
      return {path=paths.absolute(info.source),line=info.currentline,fn=info.func,main=info.what=='main',tail=info.istailcall}
    end
  end
  if call_origin then return {path=call_origin.path,line=call_origin.line,fn=call_origin.fn} end
  return {path='<runtime>',line=1}
end
function M.capture()
  -- DSL access always uses the executing Lua source. Retained callable codec
  -- contexts/captures and diagnostic origin mapping never supply a file fallback.
  for level=2,40 do
    local info=debug.getinfo(level,'Slft');if not info then break end
    if external(info) then return {path=paths.absolute(info.source),line=info.currentline} end
  end
  return {path='<runtime>',line=1}
end
function M.remember(value) contexts[value]=M.capture() end
function M.recorded(value) return contexts[value] end
function M.register(value,entry) entry.definition=entry.definition or M.location();declarations[value]=entry;M.remember(value) end
function M.restore(value,entry) entry.definition=entry.definition or M.location();declarations[value]=entry end
function M.entry(value) return declarations[value] end
function M.export(value) return value end
function M.distance() return nil end
function M.candidates(context,wanted,types)
  context=context or M.capture()
  local rows=require('typeql.native').request{operation='module_graph',method='file_entries',scope={path=context.path},name=wanted,types=types~=nil}
  local result={}
  for _,row in ipairs(rows) do
    local value=require('typeql.runtime.definitions').get_reference(row.reference)
    result[#result+1]={value=value,entry={kind=row.kind,name=row.name,definition=row.definition}}
  end
  return result
end
function M.with(context,fn,...)
  local previous=override;override=context
  local result=table.pack(pcall(fn,...));override=previous
  if not result[1] then error(result[2],0) end;return table.unpack(result,2,result.n)
end
function M.with_bound(fn,...) return M.with(nil,fn,...) end
function M.with_origin(path,line,fn,...)
  local previous=call_origin;call_origin={path=path,line=line,fn=fn}
  local result=table.pack(pcall(fn,...));call_origin=previous
  if not result[1] then error(result[2],0) end;return table.unpack(result,2,result.n)
end
function M.note_location(path,line) if call_origin and call_origin.path==path and line and line>0 then call_origin.line=line end end
return M
