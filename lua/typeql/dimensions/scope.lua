-- Runtime and LSP share declaration objects and this lexical resolver.
local M = {}
local paths = require('typeql.paths')
-- The selected helper is covered by the native engine fingerprint. This is
-- only an existence probe, not a read of the model's input data.
local adapter_directory=assert(paths.source(debug.getinfo(1,'S').source):match('^(.*)/dimensions/[^/]+$'))..'/'
local declarations = setmetatable({}, {__mode='k'})
local modules, modules_by_name = {}, {}
function M.begin_request() modules={};modules_by_name={} end
local exports=setmetatable({}, {__mode='k'})
local exported_names=setmetatable({}, {__mode='k'})
local stored_exports=setmetatable({}, {__mode='k'})
local contexts=setmetatable({}, {__mode='k'})
local bound_environments=setmetatable({}, {__mode='k'})
function M.bind_environment(environment) bound_environments[environment]=true end
function M.remember(value) contexts[value]=M.capture() end
function M.recorded(value) return contexts[value] end
function M.export(value, catalog,lookup)
  exports[value]=catalog
  stored_exports[value]=lookup
  if lookup then return value end
  local names={}
  for _,decl in ipairs(catalog) do
    local entry=declarations[decl]
    if entry and entry.name then
      names[entry.name]=names[entry.name] or {}
      names[entry.name][#names[entry.name]+1]=decl
    end
  end
  exported_names[value]=names
  return value
end
local override
local indexes={}
local sources={}
function M.end_request() modules={};modules_by_name={};indexes={};sources={} end
function M.set_index(path, scopes) indexes[paths.source(path)]=scopes end
function M.set_source(path,source)
  path=paths.source(path)
  if sources[path]~=source then sources[path]=source;indexes[path]=nil end
end
local function helper()
  local root=paths.source(debug.getinfo(1,'S').source):match('^(.-)/lua/typeql/') or '.'
  local installed=adapter_directory:match('^(.-)/share/lua/[^/]+/typeql/$')
  local name='typeql'..paths.executable_suffix
  local legacy='typeql-lsp'..paths.executable_suffix
  local binary=os.getenv('TYPEQL_LSP_BIN') or (installed and installed..'/bin/'..name) or (root..'/bin/'..name)
  return binary
end
function M.binding_index(path)
  return require('typeql.native').scope_index(helper(),path,true,sources[paths.source(path)])
end
local function index(path)
  if indexes[path]~=nil then return indexes[path] end
  if sources[path] then
    indexes[path]=require('typeql.native').scope_index(helper(),path,false,sources[path])
    return indexes[path]
  end
  local ok,result=pcall(require('typeql.native').scope_index,helper(),path)
  indexes[path]=ok and result or false
  return indexes[path]
end
local function lexical(path,line)
  local best
  for _,s in ipairs(index(path) or {}) do
    if s.start_line<=line and s.end_line>=line then
      if not best or s.end_byte-s.start_byte<best.end_byte-best.start_byte then best=s end
    end
  end
  return best
end
function M.scopes(path) return index(path) end
local function ancestor(path,outer,inner)
  if not outer or not inner then return true end
  local scopes=index(path)
  while inner do
    if inner.id==outer.id then return true end
    inner=type(inner.parent)=='number' and scopes[inner.parent+1] or nil
  end
  return false
end
function M.distance(context,definition)
  if not context.path or not definition or context.path~=definition.path then return nil end
  local current=context.scope
  local scopes=index(context.path)
  local distance=0
  while current do
    if definition.scope and current.id==definition.scope.id then return distance end
    current=type(current.parent)=='number' and scopes[current.parent+1] or nil
    distance=distance+1
  end
end
function M.with(values, callback)
  local previous=override; override=values
  local result=table.pack(pcall(callback)); override=previous
  if not result[1] then error(result[2],0) end
  return table.unpack(result,2,result.n)
end
function M.with_bound(callback,...)
  local previous=override;override=nil
  local result=table.pack(pcall(callback,...));override=previous
  if not result[1] then error(result[2],0) end
  return table.unpack(result,2,result.n)
end
local call_origin
function M.with_origin(path,line,callback,...)
  local previous=call_origin;call_origin={path=path,line=line,fn=callback}
  local result=table.pack(pcall(callback,...));call_origin=previous
  if not result[1] then error(result[2],0) end
  return table.unpack(result,2,result.n)
end
function M.note_location(path,line)
  if call_origin and call_origin.path==path and line and line>0 then call_origin.line=line end
end
local function external(info)
  if not info or info.what=='C' then return false end
  local source=paths.source(info.source)
  -- Restored SDK functions can retain another workspace's source address.
  return source:sub(1,#adapter_directory)~=adapter_directory
    and not source:find('/lua/typeql/',1,true) and not source:match('^lua/typeql/')
    and not source:match('/share/lua/[^/]+/typeql/')
end
function M.location(skip_source)
  for level=2,30 do
    local info=debug.getinfo(level,'Slf')
    if not info then break end
    if call_origin and info.func==M.with_origin then break end
    if external(info) and paths.source(info.source)~=skip_source then
      local path=paths.source(info.source)
      return {path=path,line=info.currentline,scope=lexical(path,info.currentline),
        first=info.linedefined,last=info.lastlinedefined,fn=info.func,main=info.what=='main'}
    end
  end
  if call_origin then return {path=call_origin.path,line=call_origin.line,fn=call_origin.fn,scope=lexical(call_origin.path,call_origin.line)} end
  return {path='<runtime>',line=1}
end
function M.restore(value,entry,restore_scope)
  entry.definition=entry.definition or M.location()
  if restore_scope~=false then
    entry.restored=true
    entry.definition.scope=entry.definition.scope or lexical(entry.definition.path,entry.definition.line)
  end
  declarations[value]=entry
  local p=entry.definition.path
  modules[p]=modules[p] or setmetatable({}, {__mode='k'})
  modules[p][value]=entry
  modules_by_name[p]=modules_by_name[p] or {}
  local name=entry.name or ''
  modules_by_name[p][name]=modules_by_name[p][name] or setmetatable({}, {__mode='k'})
  modules_by_name[p][name][value]=entry
end
function M.register(value,entry)
  M.restore(value,entry,false)
  M.remember(value)
end
function M.entry(value) return declarations[value] end
function M.capture()
  if override then return override end
  for level=2,40 do
    local info=debug.getinfo(level,'Slf')
    if not info then break end
    if external(info) then
      local values,locals,seen={},{},{}
      local i=1
      while true do
        local name,value=debug.getlocal(level,i); if not name then break end
        if not name:match('^%(') then values[name]=value; locals[name]=true; seen[name]=true end
        i=i+1
      end
      i=1
      while true do
        local name,value=debug.getupvalue(info.func,i); if not name then break end
        if name=='_ENV' and bound_environments[value] then
          for key,child in pairs(value) do
            if key~='__typeql_locals' and not seen[key] then values[key]=child;seen[key]=true end
          end
        end
        if name~='_ENV' and not seen[name] then values[name]=value end
        i=i+1
      end
      local path=paths.source(info.source)
      return {values=values,locals=locals,path=path,line=info.currentline,fn=info.func,
        scope=lexical(path,info.currentline),
        first=info.linedefined,last=info.lastlinedefined}
    end
  end
  return {values={}}
end
function M.candidates(context,wanted,types)
  context=context or M.capture()
  local definitions=package.loaded['typeql.runtime.definitions']
  if context.path and wanted and definitions and definitions.restore_names then definitions.restore_names(context.path,wanted) end
  local out,visited,indexed={},{},{}
  local function add(value,origin)
    local entry=declarations[value]
    if not entry or (wanted and entry.name~=wanted) or (types and entry.kind~='dimension') then return end
    local depth=0
    local current=entry.definition.scope
    while current and type(current.parent)=='number' do
      depth=depth+1
      local scopes=index(entry.definition.path)
      current=scopes and scopes[current.parent+1]
    end
    out[#out+1]={value=value,entry=entry,origin=origin,scope_depth=depth}
  end
  local function walk(value,origin,depth)
    if exports[value] then
      if types then add(value,'import');return end
      local catalog=stored_exports[value] and stored_exports[value](wanted)
        or (wanted and (exported_names[value][wanted] or {}) or exports[value])
      for _,decl in ipairs(catalog) do add(decl,'import') end
      return
    end
    if declarations[value] then add(value,origin); return end
    if not require('typeql.util').is_plain(value) or visited[value] or depth>3 then return end
    local rows=definitions and definitions.visible(value,wanted,types)
    if rows then
      indexed[value]=true
      for _,row in ipairs(rows) do add(definitions.get(row.id),'import') end
      return
    end
    visited[value]=true
    for _,child in pairs(value) do walk(child,origin,depth+1) end
  end
  for name,value in pairs(context.values or {}) do
    walk(value,context.locals and context.locals[name] and 'local' or 'outer',
      0)
  end
  -- Find imported modules by declaration identity, without scanning every
  -- declaration once for every member of every visible registry.
  local imported_paths={}
  local function imported(value)
    local entry=declarations[value]
    if entry then imported_paths[entry.definition.path]=true end
  end
  for _,value in pairs(context.values or {}) do
    if not exports[value] then
      imported(value)
      if not indexed[value] and require('typeql.util').is_plain(value) then
        for _,child in pairs(value) do imported(child) end
      end
    end
  end
  local function declarations_for(path)
    return wanted and (modules_by_name[path] or {})[wanted] or (not wanted and modules[path]) or {}
  end
  for path in pairs(imported_paths) do
    -- A restored dimension does not eagerly load its project's declarations.
    -- Resolve legacy module-scope metrics by the requested name as well.
    if wanted and definitions and definitions.restore_names then definitions.restore_names(path,wanted) end
    for declared,entry in pairs(declarations_for(path)) do
      if entry.definition.main and (not entry.definition.scope or entry.definition.scope.id==0) then
        add(declared,'import')
      end
    end
  end
  -- Closures may refer to a dimension without explicitly capturing each metric.
  -- Lexical intervals are refined by the syntax index when available.
  for value,entry in pairs(declarations_for(context.path)) do
    local d=entry.definition
    local same_frame=entry.restored and type(d.first)=='number' and type(d.last)=='number' and d.first==context.first and d.last==context.last
    if (not d.fn or d.fn~=context.fn) and not same_frame and d.line<=(context.line or 0)
      and (d.main==true or (type(d.first)=='number' and type(d.last)=='number' and d.first<=(context.first or 0) and d.last>=(context.last or 0)))
      and ancestor(context.path,d.scope,context.scope) then
      add(value,'outer')
    end
  end
  local N=require('typeql.namespaces')
  local index=N.import_index(context,wanted)
  if index then
    local imported={}
    for _,item in ipairs(wanted and index.by_name[wanted] or (not wanted and index.entries) or {}) do
      local entry=declarations[item.value]
      if entry then
        if item.declaration_entry~=entry then
          local copy={};for k,v in pairs(entry) do copy[k]=v end
          copy.name=item.name;item.declaration_entry=entry
          item.candidate={value=item.value,entry=copy,origin='import',selected_import=true,
            namespace=item.namespace,namespace_rank=item.priority,export_path=item.path}
        end
        imported[#imported+1]=item.candidate
      end
    end
    for _,item in ipairs(imported) do out[#out+1]=item end
  end
  local rows=require('typeql.json').array()
  local identities,next_identity={},0
  for id,candidate in ipairs(out) do
    local identity=candidate.value
    if not identities[identity] then next_identity=next_identity+1;identities[identity]=next_identity end
    rows[id]={id=id,identity=identities[identity],origin=candidate.origin,scope_depth=candidate.scope_depth or 0,
      declaration_path=candidate.entry.definition.path,selected_import=candidate.selected_import==true}
  end
  local ranked=require('typeql.native').request{operation='operations',method='scope_candidates',path=context.path,candidates=rows,selected_namespaces=index~=nil}
  local selected={}
  for _,row in ipairs(ranked) do local candidate=out[row.id];candidate.rank=row.rank;candidate.origin=row.origin;selected[#selected+1]=candidate end
  out=selected
  return out
end
return M
