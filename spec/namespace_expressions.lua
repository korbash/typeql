local selected = {
  ["publishes logical dimensions and metrics to the catalog and imports"] = true,
  ["publishes compound-domain metrics independently of a row owner"] = true,
  ["shares registration with export and preserves the original binding"] = true,
}

function describe(_, body) body() end
it = setmetatable({skip = function() end}, {__call = function(_, name, body)
  if not selected[name] then return end
  body()
  selected[name] = nil
end})

require("spec.namespaces_spec")
assert(next(selected) == nil, "missing namespace expression fixture")
