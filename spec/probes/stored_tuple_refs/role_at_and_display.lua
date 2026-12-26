local ns = tq.use("stored_role_model")
local probes = tq.use("stored_tuple_probes")
local e = probes.events(ns, tq.file_namespace("storage"))
local out = ns.Event:with_namespace(tq.file_namespace("output"))
out.identifier = e.id.key[1]
out.k = e.bt[2]
out.n = ns.Event:count{by = e.bt[2]}:at(e.bt[2])
out.ni = ns.Event:count{by = e.bt[1]}:at(e.bt[1])
return out
