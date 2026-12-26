local ns = tq.use("stored_ref_model", {only = {"identifier"}})
local probes = tq.use("stored_tuple_probes")
local w, v, a = probes.references(ns, tq.file_namespace("storage"))
local out = ns.Visit:with_namespace(tq.file_namespace("output"))
out.seq = v.seq
out.wid = w.code:inverse(tq.tuple(v.a, v.seq)):with_namespace(ns).wid
out.lit = w.code:inverse(tq.tuple(a.key:inverse(1), 4)):with_namespace(ns).wid
return out
