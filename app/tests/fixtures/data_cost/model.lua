local shop = tq.namespace("shop")
tq.use(shop)
local dwh = tq.namespace("dwh")
tq.set_default_namespace(shop)

shop.User = tq.dimension()
local User = shop.User
User:declare("id", tq.Integer, {inverse = true})
User:declare("country", tq.String | nil)

shop.Deal = tq.dimension()
local Deal = shop.Deal
Deal:declare("id", tq.Integer, {inverse = true})
Deal:declare("kind", tq.String)
Deal:declare("status", tq.String)
Deal:declare("buyer", User | nil)
Deal:declare("amount", tq.Number)
Deal:declare("channel", tq.String | nil)

shop.Paid = Deal:filter(Deal.status:eq("paid"))
shop.Failed = Deal:filter(Deal.status:eq("failed"))

local d = Deal:materialized_as{
    database = "dwh", table = "DEALS", max_lag = tq.minutes(5),
}
local row = d:row{
    ID = tq.Integer,
    STATUS = tq.String,
    HAS_RECEIPT = tq.Bool,
    BUYER_ID = tq.Integer | nil,
    RAW_AMOUNT = tq.Number | nil,
    CHANNEL = tq.String | nil,
}
d.ID = Deal.id
d.STATUS = Deal.status
d.HAS_RECEIPT = Deal.status:eq("paid")
d.BUYER_ID = Deal.buyer.id
d[row.RAW_AMOUNT:coalesce(0)] = Deal.amount
d[row.CHANNEL:lower()] = Deal.channel
dwh.DEALS = d

local u = User:materialized_as{
    database = "dwh", table = "USERS", max_lag = tq.minutes(10),
}
u.ID = User.id
u.COUNTRY = User.country
dwh.USERS = u

local w = Deal:materialized_as{
    database = "dwh", table = "EVENTS_WIDE", max_lag = tq.hours(2),
}
w.ID = Deal.id
w.KIND = Deal.kind
w.STATUS = Deal.status
w.COUNTRY = Deal.buyer.country
w:with_inverse(function(r)
    return r:filter(r.KIND:eq("deal"))
end)
dwh.EVENTS_WIDE = w

Deal:with_namespace(shop:only{"id", "status", "buyer", "amount"})
    :require_storage{from = {dwh.DEALS}, max_lag = tq.minutes(15)}
return true
