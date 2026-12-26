local ns = tq.use("stored_ref_model", {only = {"identifier"}})
local probes = tq.use("stored_tuple_probes")
local w, v = probes.references(ns, tq.file_namespace("storage"))
local out = ns.Visit:with_namespace(tq.file_namespace("output"))
out.seq = v.seq
out.wid = w.code:inverse(v.seq:lt(3):choose(tq.tuple(v.a, v.seq), tq.tuple(v.b, v.seq))):with_namespace(ns).wid
return out
