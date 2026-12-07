local ns = tq.use("stored_role_model")
local probes = tq.use("stored_tuple_probes")
local e = probes.events(ns, tq.file_namespace("storage"))
local key = e.bt[2]
local image = key:image{"k"}
image.n = ns.Event:count{by = key}
return image
