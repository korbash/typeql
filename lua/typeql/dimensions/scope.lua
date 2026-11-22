-- Access-file and diagnostic metadata only. Lua locals/upvalues never take part
-- in DSL visibility; ordinary editor binding analysis remains in app/syntax.rs.
local M={}
local file_location=require('typeql.native').file_location
local call_origin
function M.begin_request() call_origin=nil end
function M.end_request() call_origin=nil end
function M.location()
  local path,line=file_location(call_origin and M.with_origin)
  if path then return {path=path,line=line} end
  if call_origin then return {path=call_origin.path,line=call_origin.line} end
  return {path='<runtime>',line=1}
end
function M.capture()
  -- DSL access always uses the executing Lua source. Retained callable codec
  -- contexts/captures and diagnostic origin mapping never supply a file fallback.
  local path,line=file_location()
  return {path=path or '<runtime>',line=line or 1}
end
function M.with_origin(path,line,fn,...)
  local previous=call_origin;call_origin={path=path,line=line}
  local result=table.pack(pcall(fn,...));call_origin=previous
  if not result[1] then error(result[2],0) end;return table.unpack(result,2,result.n)
end
return M
