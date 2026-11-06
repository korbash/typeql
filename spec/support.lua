local M = {}


function M.equal(actual, expected, message)
  if actual ~= expected then
    error(
      message
        or ("expected " .. tostring(expected) .. ", got " .. tostring(actual)),
      2
    )
  end
end


function M.one_of(actual, expected, message)
  if type(actual) ~= "table"
    or actual.kind ~= "one_of"
    or type(actual.alternatives) ~= "function"
  then
    error(message or ("expected one_of result type, got " .. tostring(actual)), 2)
  end
  local alternatives = actual:alternatives()
  if #alternatives ~= #expected then
    error(
      message
        or ("expected " .. #expected .. " alternatives, got " .. #alternatives),
      2
    )
  end
  for _, wanted in ipairs(expected) do
    local found = false
    for _, candidate in ipairs(alternatives) do
      if rawequal(candidate, wanted) then
        found = true
        break
      end
    end
    if not found then
      error(
        message or ("missing result alternative " .. tostring(wanted)),
        2
      )
    end
  end
end


function M.truthy(value, message)
  if not value then
    error(message or "expected a truthy value", 2)
  end
end


function M.falsy(value, message)
  if value then
    error(message or "expected a falsy value", 2)
  end
end


function M.contains(text, fragment, message)
  if not tostring(text):find(fragment, 1, true) then
    error(
      message
        or ("expected text to contain " .. string.format("%q", fragment)),
      2
    )
  end
end


function M.raises(fragment, callback)
  local records=package.loaded['typeql.runtime.declarations']
  local close=records and records.error_scope()
  local ok, failure = pcall(callback)
  local references=close and close() or require('typeql.json').array()
  if ok then
    -- Semantic construction errors are node diagnostics. The assertion is an
    -- explicit barrier so the same error contract covers both delivery times.
    ok, failure = pcall(require('typeql.native').request,{operation='module_graph',method='check',references=references})
  end
  if ok then
    error("expected callback to fail", 2)
  end
  if fragment ~= nil and not tostring(failure):find(fragment, 1, true) then
    error(
      "expected error containing "
        .. string.format("%q", fragment)
        .. ", got "
        .. tostring(failure),
      2
    )
  end
end


return M
