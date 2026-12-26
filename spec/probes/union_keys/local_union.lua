local s = tq.use("union_keys")
local Order = s.Order
local O = tq.file_namespace("output")
-- The same union built in the report shows the metrics visible on it.
return tq.one_of{s.Stock, s.Part}
