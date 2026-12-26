-- Use the reports and input rows from data_cost. No table enumerates User.
local shop = tq.namespace("shop")
tq.use(shop)
tq.set_default_namespace(shop)
local dwh = tq.namespace("dwh")

shop.User = tq.dimension{key=tq.Integer}
local User = shop.User
User:declare("country", tq.String | nil)

shop.Deal = tq.dimension{key=tq.Integer}
local Deal = shop.Deal
Deal.identifier = Deal.id.key[1]
Deal:declare("kind", tq.String)
Deal:declare("status", tq.String)
Deal:declare("buyer", User | nil)
shop.Paid = Deal:filter(Deal.status:eq("paid"))

local d = Deal:materialized_as{
    database = "dwh", table = "DEALS", max_lag = tq.minutes(5),
}
d.ID = Deal.id.key[1]
d.STATUS = Deal.status
d.BUYER_ID = Deal.buyer.id.key[1]
dwh.DEALS = d

local w = Deal:materialized_as{
    database = "dwh", table = "EVENTS_WIDE", max_lag = tq.hours(2),
}
w.ID = Deal.id.key[1]
w.KIND = Deal.kind
w.STATUS = Deal.status
w.COUNTRY = Deal.buyer.country
w:with_inverse(function(r)
    return r:filter(r.KIND:eq("deal"))
end)
dwh.EVENTS_WIDE = w

-- The fresh table supplies the ID report without decoding a buyer.
Deal:with_namespace(shop:only{"identifier", "status"})
    :require_storage{from = {dwh.DEALS}, max_lag = tq.minutes(5)}
return true
