local tq = require("typeql")
local s = tq.namespace("s")
local dwh = tq.namespace("dwh")
tq.use(s)
tq.set_default_namespace(s)
local W = require("w3")(s, dwh)
local G, g = W.G, W.g
local O = tq.file_namespace("output")
local out = G:with_namespace(O)
out.id = g.id
out.v = g.ok:is(true):and_((g.big * 2):gt(-10)):and_(g.ds:to_date():gt(tq.value(tq.Day, "1990-01-02"))):and_((g.big * 2):gt(-12)):and_(g.ds:to_date():gt(tq.value(tq.Day, "1990-01-04"))):and_((g.big * 2):gt(-14)):and_(g.ds:to_date():gt(tq.value(tq.Day, "1990-01-06"))):and_((g.big * 2):gt(-16)):and_(g.ds:to_date():gt(tq.value(tq.Day, "1990-01-08"))):and_((g.big * 2):gt(-18)):and_(g.ds:to_date():gt(tq.value(tq.Day, "1990-01-10"))):and_((g.big * 2):gt(-20)):and_(g.ds:to_date():gt(tq.value(tq.Day, "1990-01-12"))):and_((g.big * 2):gt(-22)):and_(g.ds:to_date():gt(tq.value(tq.Day, "1990-01-14"))):and_((g.big * 2):gt(-24)):and_(g.ds:to_date():gt(tq.value(tq.Day, "1990-01-16"))):and_((g.big * 2):gt(-26)):and_(g.ds:to_date():gt(tq.value(tq.Day, "1990-01-18"))):and_((g.big * 2):gt(-28)):and_(g.ds:to_date():gt(tq.value(tq.Day, "1990-01-20"))):and_((g.big * 2):gt(-30)):and_(g.ds:to_date():gt(tq.value(tq.Day, "1990-01-22"))):and_((g.big * 2):gt(-32)):and_(g.ds:to_date():gt(tq.value(tq.Day, "1990-01-24"))):and_((g.big * 2):gt(-34)):and_(g.ds:to_date():gt(tq.value(tq.Day, "1990-01-26"))):and_((g.big * 2):gt(-36)):and_(g.ds:to_date():gt(tq.value(tq.Day, "1990-01-28"))):and_((g.big * 2):gt(-38)):and_(g.ds:to_date():gt(tq.value(tq.Day, "1990-01-30"))):and_((g.big * 2):gt(-40)):and_(g.ds:to_date():gt(tq.value(tq.Day, "1990-02-01"))):and_((g.big * 2):gt(-42)):and_(g.ds:to_date():gt(tq.value(tq.Day, "1990-02-03"))):and_((g.big * 2):gt(-44)):and_(g.ds:to_date():gt(tq.value(tq.Day, "1990-02-05"))):and_((g.big * 2):gt(-46)):and_(g.ds:to_date():gt(tq.value(tq.Day, "1990-02-07"))):and_((g.big * 2):gt(-48)):and_(g.ds:to_date():gt(tq.value(tq.Day, "1990-02-09")))
return out
