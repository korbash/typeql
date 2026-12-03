local tq = require("typeql")
return function(ns)
  ns.Phantom = tq.dimension()
  local p = ns.Phantom:with_namespace(ns)
  p:declare("id", tq.Integer, {inverse = true})
  return ns.Phantom
end
