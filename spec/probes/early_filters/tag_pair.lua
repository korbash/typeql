-- Defect 2: pairs of events whose sources differ are never built when the
-- filter requires equal sources.
local s = tq.namespace("s")
local dwh = tq.namespace("dwh")
tq.use(s)
tq.set_default_namespace(s)
local probes = tq.use("early_filter_probes")
local O = tq.file_namespace("output")
local Event, e = probes.tagged(s, dwh)
local pairs = tq.product{early = Event, late = Event}
local early = pairs.early:with_namespace(s)
local late = pairs.late:with_namespace(s)
local matching = pairs:filter(early.source:eq(late.source)
  :and_(early.instance:eq(late.instance)):and_(early.at:lt(late.at)))
e.previous_at = matching.early:with_namespace(s).at:max{by = matching.late}:at(Event)
local out = Event:with_namespace(O)
out.source = e.source
out.native_id = e.native_id
out.previous_at = e.previous_at
return out
