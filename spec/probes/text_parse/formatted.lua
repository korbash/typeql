local ns = tq.use("text_parse_model")
local probes = tq.use("text_parse_probes")
local E, e, values = probes.build(ns, tq.file_namespace("storage"), false)
local out = E:with_namespace(tq.file_namespace("output"))
out.identifier = e.id.key[1]
out.clock = e.t:to_time{format = "HH24:MI:SS"}
out.day = e.d:to_date{format = "YYYY-MM-DD"}
out.instant = e.s:to_datetime{format = 'YYYY-MM-DD"T"HH24:MI:SSTZH:TZM'}
return out
