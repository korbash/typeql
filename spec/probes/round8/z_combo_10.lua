
local s = tq.namespace("s")
local dwh = tq.namespace("dwh")
tq.use(s)
tq.set_default_namespace(s)
local W = tq.use("probe_w3").build(s, dwh)
local G, g = W.G, W.g
local O = tq.file_namespace("output")
local Cal, cal = W.Cal, W.cal
s.V0 = G:filter(g.ok)
local v0 = s.V0:with_namespace(s)
s.V1 = s.V0:filter(v0.ds:to_date():gt(tq.value(tq.Day, "1990-01-02")):and_(v0.id.key[1]:lag{order_by = (v0.big * 2)}:is_not():or_(v0.k:ne(101))))
local v1 = s.V1:with_namespace(s)
s.V2 = s.V1:filter(v1.ds:to_date():gt(tq.value(tq.Day, "1990-01-03")):and_(v1.id.key[1]:lag{order_by = (v1.big * 2)}:is_not():or_(v1.k:ne(102))))
local v2 = s.V2:with_namespace(s)
s.V3 = s.V2:filter(v2.ds:to_date():gt(tq.value(tq.Day, "1990-01-04")):and_(v2.id.key[1]:lag{order_by = (v2.big * 2)}:is_not():or_(v2.k:ne(103))))
local v3 = s.V3:with_namespace(s)
s.V4 = s.V3:filter(v3.ds:to_date():gt(tq.value(tq.Day, "1990-01-05")):and_(v3.id.key[1]:lag{order_by = (v3.big * 2)}:is_not():or_(v3.k:ne(104))))
local v4 = s.V4:with_namespace(s)
s.V5 = s.V4:filter(v4.ds:to_date():gt(tq.value(tq.Day, "1990-01-06")):and_(v4.id.key[1]:lag{order_by = (v4.big * 2)}:is_not():or_(v4.k:ne(105))))
local v5 = s.V5:with_namespace(s)
s.V6 = s.V5:filter(v5.ds:to_date():gt(tq.value(tq.Day, "1990-01-07")):and_(v5.id.key[1]:lag{order_by = (v5.big * 2)}:is_not():or_(v5.k:ne(106))))
local v6 = s.V6:with_namespace(s)
s.V7 = s.V6:filter(v6.ds:to_date():gt(tq.value(tq.Day, "1990-01-08")):and_(v6.id.key[1]:lag{order_by = (v6.big * 2)}:is_not():or_(v6.k:ne(107))))
local v7 = s.V7:with_namespace(s)
s.V8 = s.V7:filter(v7.ds:to_date():gt(tq.value(tq.Day, "1990-01-09")):and_(v7.id.key[1]:lag{order_by = (v7.big * 2)}:is_not():or_(v7.k:ne(108))))
local v8 = s.V8:with_namespace(s)
s.V9 = s.V8:filter(v8.ds:to_date():gt(tq.value(tq.Day, "1990-01-10")):and_(v8.id.key[1]:lag{order_by = (v8.big * 2)}:is_not():or_(v8.k:ne(109))))
local v9 = s.V9:with_namespace(s)
s.V = s.V9:filter(v9.ds:to_date():gt(tq.value(tq.Day, "1990-01-11")):and_(v9.id.key[1]:lag{order_by = (v9.big * 2)}:is_not():or_(v9.k:ne(110))))
local v = s.V:with_namespace(s)
local out = s.V:with_namespace(O)
out.identifier = v.id.key[1]
out.l = v.ds:to_date():lag{order_by = v.id.key[1]}
out.n = s.V:count{by = v.k}:at(v.k)
out.c = cal.id.key[1]:inverse(v.at:to_timezone(v.zone):to_day()):with_namespace(s).name
return out
