local json = require("typeql.json")
local evaluator = require("typeql.lsp.evaluator")
local presentation = require("typeql.presentation")
local dimensions = require("typeql.dimensions.core")
local namespaces = require('typeql.namespaces')

local M = {}


local function matches_prefix(name, prefix)
  return prefix == "" or name:sub(1, #prefix) == prefix
end


local function function_item(entry, group)
  local item_kind = entry.kind == "operator" and 24 or 2
  return {
    label = entry.name,
    kind = item_kind,
    detail = group .. " · " .. presentation.capability_name(entry.capability),
    sortText = (group == "TypeQL function" and "2_" or "3_") .. entry.name,
  }
end


function M.evaluate(request)
  if type(request) ~= "table"
    or type(request.source) ~= "string"
    or type(request.syntax) ~= "table"
    or type(request.syntax.receiver) ~= "string"
  then
    error("completion request requires Tree-sitter syntax context", 2)
  end
  local values, failure = evaluator.evaluate(request, { request.syntax.receiver })
  if values == nil then
    error(failure or "cannot evaluate completion receiver in its lexical scope", 0)
  end
  local value=values[1]
  local items=json.array()
  if dimensions.is(value) then
    local doc=require('typeql.inspection').describe(value,{scope=request._dimension_context,detail='completion'})
    for _,entry in ipairs(doc.metrics) do
      if not request.syntax.method_access and matches_prefix(entry.name,request.syntax.prefix) then
        local detail=entry.error or (entry.typeLabel..' · '..(entry.applicability or 'full')..' · '..(entry.groupKey and 'ключ группировки' or entry.origin or 'declared'))
        if entry.projection and #entry.projection>0 then detail=detail..' · .'..table.concat(entry.projection,'.') end
        local aliases=''
        for _,alias in ipairs(entry.nameAliases or {}) do aliases=aliases..'\n\nТакже: `'..alias.namespace..'.'..alias.name..'`' end
        items[#items+1]={label=entry.name,kind=5,detail=detail,sortText=(entry.applicability=='full' and '1_' or entry.error and '3_' or '2_')..entry.name,
          documentation={kind='markdown',value=(entry.description or '')..aliases..(entry.definition and ('\n\n'..presentation.reference_markdown('Declared at',entry.definition)) or '')}}
      end
    end
    for _,group in ipairs{{'functions','TypeQL function'},{'commonFunctions','Common function'}} do
      for _,entry in ipairs(doc[group[1]]) do if matches_prefix(entry.name,request.syntax.prefix) then items[#items+1]=function_item(entry,group[2]) end end
    end
  elseif namespaces.is(value) or require('typeql.util').is_plain(value) then
    local members=namespaces.members(value) or value
    local context=request._dimension_context or dimensions.scope.capture()
    local roots={}
    for name,child in pairs(members) do
      if type(name)=='string' and matches_prefix(name,request.syntax.prefix) and (dimensions.is(child) or dimensions.is_value(child)) then
        roots[#roots+1]=dimensions.type_of(child)
      end
    end
    if #roots>0 then dimensions.prepare_display_forms(context,roots) end
    for name,child in pairs(members) do
      if type(name)=='string' and matches_prefix(name,request.syntax.prefix) and (dimensions.is(child) or type(child)=='function' or type(child)=='table') then
        items[#items+1]={label=name,kind=dimensions.sets.is(child) and 7 or type(child)=='function' and 3 or 9,
          detail=(dimensions.is(child) or dimensions.is_value(child)) and dimensions.display_type(dimensions.type_of(child),context) or type(child),sortText='1_'..name}
      end
    end
  end
  table.sort(items,function(a,b)return a.sortText<b.sortText end)
  return {isIncomplete=false,items=items}
end
return M
