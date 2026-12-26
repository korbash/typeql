local ns = tq.use("stored_ref_model", {only = {"identifier"}})
local probes = tq.use("stored_tuple_probes")
local w = probes.references(ns, tq.file_namespace("storage"))
local out = ns.Write:with_namespace(tq.file_namespace("output"))
out.wid = w.wid
out.nested = w.nested
out.aid = w.nested.payload.ref.identifier
return out
