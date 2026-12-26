local ns = tq.use("stored_role_model")
local probes = tq.use("stored_tuple_probes")
local e = probes.events(ns, tq.file_namespace("storage"))
ns.Filtered = ns.Event:filter(e.id.key[1]:gt(1):and_(e.bt[2]:eq(true)))
local out = ns.Filtered:with_namespace(tq.file_namespace("output"))
out.identifier = e.id.key[1]
out.k = e.bt[1]
return out
