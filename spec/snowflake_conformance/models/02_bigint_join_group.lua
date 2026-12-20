
local s = tq.namespace("s")
local dwh = tq.namespace("dwh")
tq.use(s)
local base = tq.use("probe_support").build(s, dwh)
local O = tq.file_namespace("output")
local U, u = base("U", tq.Integer, {name = tq.String}, {
  {ID = 9007199254740993, NAME = "higher"},
  {ID = 9007199254740992, NAME = "lower"},
})
local D, d = base("D", tq.Integer, {uid = tq.Integer, amt = tq.Integer}, {
  {ID = 1, UID = 9007199254740993, AMT = 9007199254740993},
  {ID = 2, UID = 9007199254740993, AMT = 1},
  {ID = 3, UID = 9007199254740992, AMT = 9007199254740992},
})
local buyer = u.id.key[1]:inverse(d.uid)
local img = buyer:image{"buyer"}
img.name = img.buyer.name
img.bid = img.buyer.id.key[1]
img.cnt = D:count{by = buyer}
img.total = d.amt:sum{by = buyer}
img.mx = d.amt:max{by = buyer}
img.mn = d.amt:min{by = buyer}
return img
