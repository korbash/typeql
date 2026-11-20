-- Access-file and diagnostic metadata only. Lua locals/upvalues never take part
-- in DSL visibility; ordinary editor binding analysis remains in app/syntax.rs.
local M={}
local paths=require('typeql.paths')
local call_origin
function M.begin_request() call_origin=nil end
function M.end_request() call_origin=nil end
local function external(info)
  if not info or info.what=='C' then return false end
  local source=paths.source(info.source)
  return not source:find('/lua/typeql/',1,true) and not source:match('^lua/typeql/') and not source:match('/share/lua/[^/]+/typeql/')
end
function M.location()
  for level=2,40 do
    local info=debug.getinfo(level,'Slf')
    if not info then break end
    if call_origin and info.func==M.with_origin then break end
    if external(info) then
      return {path=paths.absolute(info.source),line=info.currentline}
    end
  end
  if call_origin then return {path=call_origin.path,line=call_origin.line} end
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
function M.with_origin(path,line,fn,...)
  local previous=call_origin;call_origin={path=path,line=line}
  local result=table.pack(pcall(fn,...));call_origin=previous
  if not result[1] then error(result[2],0) end;return table.unpack(result,2,result.n)
end
return M
