local ns = tq.use("stored_ref_model", {only = {"identifier"}})
local probes = tq.use("stored_tuple_probes")
local w = probes.references(ns, tq.file_namespace("storage"))
local key = w.code[1]
local image = key:image{"k"}
image.n = ns.Write:count{by = key}
return image
