local ns = tq.use("stored_ref_model", {only = {"identifier"}})
local probes = tq.use("stored_tuple_probes")
local w, v = probes.references(ns, tq.file_namespace("storage"))
local grouped = ns.Write:count{by = w.code}
local out = ns.Visit:with_namespace(tq.file_namespace("output"))
out.seq = v.seq
out.n = grouped:at(tq.tuple(v.a, v.seq))
return out
