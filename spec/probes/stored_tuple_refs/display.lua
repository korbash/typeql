local ns = tq.use("stored_ref_model", {only = {"identifier"}})
local probes = tq.use("stored_tuple_probes")
local w = probes.references(ns, tq.file_namespace("storage"))
local out = ns.Write:with_namespace(tq.file_namespace("output"))
out.wid = w.wid
out.code = w.code
out.aid = w.code[1].identifier
out.n = w.code[2]
out.back = w.code:inverse(w.code):with_namespace(ns).wid
return out
