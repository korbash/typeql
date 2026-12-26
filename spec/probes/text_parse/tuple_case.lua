local ns = tq.use("text_parse_model")
local probes = tq.use("text_parse_probes")
local E, e, values = probes.build(ns, tq.file_namespace("storage"), false)
local out = E:with_namespace(tq.file_namespace("output"))
out.identifier = e.id.key[1]
local parsed = tq.tuple(values.boolean, values.number, values.day, values.clock, values.instant)
out.k = parsed
out.selected = e.active:choose(parsed, nil)
return out
