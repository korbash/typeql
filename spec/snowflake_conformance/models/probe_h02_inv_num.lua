
local seed = tq.use("probe_rows").seed()
local s = tq.namespace('s')
tq.use(s)
tq.set_default_namespace(s)
local dwh = tq.namespace('dwh')
s.Price = tq.dimension(); s.Tag = tq.dimension(); s.Day = tq.dimension(); s.Sale = tq.dimension()
local Price, Tag, DayD, Sale = s.Price, s.Tag, s.Day, s.Sale
Price:declare('value', tq.Number, {inverse=true}); Price:declare('label', tq.String)
Tag:declare('code', tq.String, {inverse=true}); Tag:declare('title', tq.String | nil)
DayD:declare('d', tq.Day, {inverse=true}); DayD:declare('holiday', tq.Bool)
Sale:declare('id', tq.Integer, {inverse=true}); Sale:declare('price', Price | nil); Sale:declare('tag', Tag | nil); Sale:declare('day', DayD | nil); Sale:declare('q', tq.Integer)
local p = tq.catalog{schema = Price, rows = seed.PRICES}; p.V = p.value; p.LABEL = p.label; dwh.PRICES = p
local t = tq.catalog{schema = Tag, rows = seed.TAGS}; t.CODE = t.code; t.TITLE = t.title; dwh.TAGS = t
local d = tq.catalog{schema = DayD, rows = seed.DAYS}; d.D = d.d; d.HOL = d.holiday; dwh.DAYS = d
local x = tq.catalog{schema = Sale, rows = seed.SALES}; x.ID = x.id; x.PRICE = x.price.value; x.TAG = x.tag.code; x.DAY = x.day.d; x.Q = x.q; dwh.SALES = x
Price:require_storage{from = {dwh.PRICES}}; Tag:require_storage{from = {dwh.TAGS}}; DayD:require_storage{from = {dwh.DAYS}}; Sale:require_storage{from = {dwh.SALES}}
local v = Sale:with_namespace(tq.file_namespace('o'))
v.p3 = Price.value:inverse(Sale.q * 0.1).label
v.tg = Tag.code:inverse(Sale.tag.title:lower()).title
return v
