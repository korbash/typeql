
tq.namespace("probe_fact").build = function(ns)
  ns.Phantom = tq.dimension{key = tq.Integer}
  local p = ns.Phantom:with_namespace(ns)

  return ns.Phantom
end
