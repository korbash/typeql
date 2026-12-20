local ns = tq.use("stored_ref_model", {only = {"identifier"}})
local probes = tq.use("stored_tuple_probes")
local w = probes.references(ns, tq.file_namespace("storage"))
local key = w.code
local image = key:image{"buyer", "serial"}
image.n = ns.Write:count{by = key}
return image
