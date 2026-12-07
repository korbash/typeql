local ns = tq.use("stored_ref_model", {only = {"id"}})
local probes = tq.use("stored_tuple_probes")
local w = probes.references(ns, tq.file_namespace("storage"))
local out = ns.Write:with_namespace(tq.file_namespace("output"))
out.wid = w.wid
out.duo = w.duo
out.aid = w.duo[1].id
out.bid = w.duo[2].id
return out
