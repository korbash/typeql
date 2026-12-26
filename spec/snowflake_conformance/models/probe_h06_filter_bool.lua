
local seed = tq.use("probe_rows").seed()
local s = tq.namespace('s')
tq.use(s)
tq.set_default_namespace(s)
local dwh = tq.namespace('dwh')
s.Price = tq.dimension{key = tq.Number}; s.Tag = tq.dimension{key = tq.String}; s.Day = tq.dimension{key = tq.Day}; s.Sale = tq.dimension{key = tq.Integer}
local Price, Tag, DayD, Sale = s.Price, s.Tag, s.Day, s.Sale
Price.value = Price.id.key[1]; Price:declare('label', tq.String)
Tag.code = Tag.id.key[1]; Tag:declare('title', tq.String | nil)
DayD.d = DayD.id.key[1]; DayD:declare('holiday', tq.Bool)
 Sale:declare('price', Price | nil); Sale:declare('tag', Tag | nil); Sale:declare('day', DayD | nil); Sale:declare('q', tq.Integer)
local p = tq.catalog{schema = Price, rows = seed.PRICES}; p.V = p.id.key[1]; p.LABEL = p.label; dwh.PRICES = p
local t = tq.catalog{schema = Tag, rows = seed.TAGS}; t.CODE = t.id.key[1]; t.TITLE = t.title; dwh.TAGS = t
local d = tq.catalog{schema = DayD, rows = seed.DAYS}; d.D = d.id.key[1]; d.HOL = d.holiday; dwh.DAYS = d
local x = tq.catalog{schema = Sale, rows = seed.SALES}; x.ID = x.id.key[1]; x.PRICE = x.price.id.key[1]; x.TAG = x.tag.id.key[1]; x.DAY = x.day.id.key[1]; x.Q = x.q; dwh.SALES = x
Price:require_storage{from = {dwh.PRICES}}; Tag:require_storage{from = {dwh.TAGS}}; DayD:require_storage{from = {dwh.DAYS}}; Sale:require_storage{from = {dwh.SALES}}
s.HolidaySales = Sale:filter(Sale.day.holiday)
local out = s.HolidaySales:with_namespace(tq.file_namespace('o'))
out.identifier = Sale.id.key[1]
out.day = Sale.day.d
out.price = Sale.price.value
out.q = Sale.q
out.tag = Sale.tag.code
return out
