local session = require("typeql.lsp.session")
local dimension_scope = require("typeql.dimensions.scope")

local M = {}


local function expressions_are_complete(values, expressions)
  if type(values) ~= "table" then
    return false
  end
  for index = 1, #expressions do
    if values[index] == nil then
      return false
    end
  end
  return true
end


local function probe_chunk(expressions, line)
  local probes = {}
  for index, expression in ipairs(expressions) do
    if type(expression) ~= "string" then
      return nil
    end
    probes[index] = "__typeql_lsp_probe(" .. expression .. ")"
  end
  return string.rep("\n", math.max(0, (line or 1) - 1))
    .. "return {"
    .. table.concat(probes, ",")
    .. "}\n"
end


local function evaluate_prefix(request, expressions)
  local line_start = request.syntax.line_start_offset
  local probes = probe_chunk(expressions, 1)
  if type(line_start) ~= "number" or probes == nil then
    return nil
  end
  local executable = request.source:sub(1, line_start - 1) .. probes
  local environment = session.for_request(request).environment({
    __typeql_lsp_probe = function(value)
      request._dimension_context = dimension_scope.capture()
      return value
    end,
  })
  local chunk = load(
    executable,
    "@" .. tostring(request.uri or "typeql-lsp-buffer.lua"),
    "t",
    environment
  )
  if chunk == nil then
    return nil
  end
  local ok, values = pcall(chunk)
  if not ok then
    return nil, values
  end
  return expressions_are_complete(values, expressions) and values or nil
end


local function local_binding(bindings, name, before_offset)
  local found = nil
  for _, binding in ipairs(bindings or {}) do
    if binding.name == name
      and binding.declaration_start_offset < before_offset
      and (found == nil
        or binding.declaration_start_offset > found.declaration_start_offset)
    then
      found = binding
    end
  end
  return found
end


local function evaluate_isolated(request, expressions)
  local before_offset = request.syntax.line_start_offset
  local bindings = request.syntax.bindings or {}
  local cache = {}
  local cached = {}
  local resolving = {}

  local resolve_local
  local function evaluate_expression(expression, cutoff)
    local base_environment=session.for_request(request).environment()
    local environment = setmetatable({}, {
      __index = function(_, name)
        if local_binding(bindings, name, cutoff) ~= nil then
          return resolve_local(name, cutoff)
        end
        if name == "require" then return session.for_request(request).require end
        return base_environment[name]
      end,
    })
    local chunk = load(
      "return " .. expression,
      "@" .. tostring(request.uri or "typeql-lsp-expression.lua"),
      "t",
      environment
    )
    return chunk and chunk() or nil
  end

  resolve_local = function(name, cutoff)
    local key = name .. "@" .. tostring(cutoff)
    if cached[key] then
      return cache[key]
    elseif resolving[key] then
      error("cyclic local binding " .. name, 0)
    end
    local binding = local_binding(bindings, name, cutoff)
    if binding == nil then
      return nil
    end
    resolving[key] = true
    local value = evaluate_expression(
      binding.expression,
      binding.declaration_start_offset
    )
    resolving[key] = nil
    cached[key] = true
    cache[key] = value
    return value
  end

  local values = {}
  for index, expression in ipairs(expressions) do
    values[index] = evaluate_expression(expression, before_offset)
  end
  return expressions_are_complete(values, expressions) and values or nil
end


local function evaluate_runtime(request, expressions)
  local snapshots, path, failure = session.runtime(request)
  if snapshots == nil then
    return nil
  end
  local evaluation_line = tonumber(request.syntax.evaluation_line)
    or request.position.line + 1
  -- The generated probe can execute after its source statement. Lexical
  -- visibility belongs to the requested position, not the probe's line.
  local lookup_line=request.position.line+1
  local executable = probe_chunk(expressions, evaluation_line)
  if executable == nil then
    return nil
  end
  for _, snapshot in ipairs(snapshots) do
    snapshot.__typeql_lsp_probe = function(value)
      request._dimension_context = { values = snapshot, locals=snapshot.__typeql_locals, path = path, line = lookup_line }
      return value
    end
    local chunk = load(executable, "@" .. path, "t", snapshot)
    if chunk ~= nil then
      local context={values=snapshot,locals=snapshot.__typeql_locals,path=path,line=lookup_line}
      local ok,values=pcall(function() return dimension_scope.with(context,chunk) end)
      if not ok then failure=values end
      if ok and expressions_are_complete(values, expressions) then
        return values, nil, true
      end
    end
  end
  return nil, failure, #snapshots>0
end


local function evaluate_static(request, expressions)
  local values, failure = evaluate_prefix(request, expressions)
  if values ~= nil then
    return values
  end
  local ok, isolated = pcall(evaluate_isolated, request, expressions)
  if ok and isolated ~= nil then
    return isolated
  end
  return nil, failure or (not ok and isolated or nil)
end


function M.evaluate(request, expressions, options)
  if request.syntax.lexical_scopes then
    dimension_scope.set_index(request.uri, request.syntax.lexical_scopes)
  end
  options = options or {}
  local runtime_expressions = options.runtime_expressions or expressions
  local values, failure, captured, fallback, fallback_failure
  if options.prefer_runtime ~= false then
    values, failure, captured = evaluate_runtime(request, runtime_expressions)
    if values ~= nil or captured then
      return values, failure
    end
    fallback, fallback_failure = evaluate_static(request, expressions)
  else
    values, failure = evaluate_static(request, expressions)
    if values ~= nil then
      return values
    end
    fallback, fallback_failure = evaluate_runtime(request, runtime_expressions)
  end
  return fallback, fallback_failure or failure
end


return M
