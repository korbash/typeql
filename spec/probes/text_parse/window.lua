local ns = tq.use("text_parse_model")
local probes = tq.use("text_parse_probes")
local E, e, values = probes.build(ns, tq.file_namespace("storage"), false)
local out = E:with_namespace(tq.file_namespace("output"))
out.identifier = e.id.key[1]
for name, value in pairs(values) do
  out[name] = value:lag{order_by = e.id.key[1]}
end
return out
