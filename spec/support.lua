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
  return assert(_G.typeql_spec_raises, "run the SDK specs through the Rust test runner")(fragment, callback)
end

function M.raises_exact(message, callback)
  return assert(_G.typeql_spec_raises, "run the SDK specs through the Rust test runner")(message, callback, true)
end

function M.transport(expected, callback)
  return assert(_G.typeql_spec_transport, "run the SDK specs through the Rust test runner")(expected, callback)
end


return M
