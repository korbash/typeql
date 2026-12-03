local tq = require("typeql")
local s = tq.namespace("s")
local dwh = tq.namespace("dwh")
tq.use(s)
tq.set_default_namespace(s)
local W = require("world")(s, dwh)
local User, user, Bot, bot, Svc, svc, Deal, deal, ref = W.User, W.user, W.Bot, W.bot, W.Svc, W.svc, W.Deal, W.deal, W.ref
local O = tq.file_namespace("output")

local key = tq.tuple{who = ref, tag = deal.tag, d = deal.day}
local I = key:image()
I.m0 = deal.amt:sum{by = key} * 1
I.n0 = Deal:count{by = key} + 0
I.m1 = deal.amt:sum{by = key} * 2
I.n1 = Deal:count{by = key} + 1
I.m2 = deal.amt:sum{by = key} * 3
I.n2 = Deal:count{by = key} + 2
I.m3 = deal.amt:sum{by = key} * 4
I.n3 = Deal:count{by = key} + 3
I.m4 = deal.amt:sum{by = key} * 5
I.n4 = Deal:count{by = key} + 4
I.m5 = deal.amt:sum{by = key} * 6
I.n5 = Deal:count{by = key} + 5
I.m6 = deal.amt:sum{by = key} * 7
I.n6 = Deal:count{by = key} + 6
I.m7 = deal.amt:sum{by = key} * 8
I.n7 = Deal:count{by = key} + 7
I.m8 = deal.amt:sum{by = key} * 9
I.n8 = Deal:count{by = key} + 8
I.m9 = deal.amt:sum{by = key} * 10
I.n9 = Deal:count{by = key} + 9
I.m10 = deal.amt:sum{by = key} * 11
I.n10 = Deal:count{by = key} + 10
I.m11 = deal.amt:sum{by = key} * 12
I.n11 = Deal:count{by = key} + 11
I.m12 = deal.amt:sum{by = key} * 13
I.n12 = Deal:count{by = key} + 12
I.m13 = deal.amt:sum{by = key} * 14
I.n13 = Deal:count{by = key} + 13
I.m14 = deal.amt:sum{by = key} * 15
I.n14 = Deal:count{by = key} + 14
I.m15 = deal.amt:sum{by = key} * 16
I.n15 = Deal:count{by = key} + 15
I.m16 = deal.amt:sum{by = key} * 17
I.n16 = Deal:count{by = key} + 16
I.m17 = deal.amt:sum{by = key} * 18
I.n17 = Deal:count{by = key} + 17
I.m18 = deal.amt:sum{by = key} * 19
I.n18 = Deal:count{by = key} + 18
I.m19 = deal.amt:sum{by = key} * 20
I.n19 = Deal:count{by = key} + 19
I.m20 = deal.amt:sum{by = key} * 21
I.n20 = Deal:count{by = key} + 20
I.m21 = deal.amt:sum{by = key} * 22
I.n21 = Deal:count{by = key} + 21
I.m22 = deal.amt:sum{by = key} * 23
I.n22 = Deal:count{by = key} + 22
I.m23 = deal.amt:sum{by = key} * 24
I.n23 = Deal:count{by = key} + 23
I.m24 = deal.amt:sum{by = key} * 25
I.n24 = Deal:count{by = key} + 24
I.m25 = deal.amt:sum{by = key} * 26
I.n25 = Deal:count{by = key} + 25
I.m26 = deal.amt:sum{by = key} * 27
I.n26 = Deal:count{by = key} + 26
I.m27 = deal.amt:sum{by = key} * 28
I.n27 = Deal:count{by = key} + 27
I.m28 = deal.amt:sum{by = key} * 29
I.n28 = Deal:count{by = key} + 28
I.m29 = deal.amt:sum{by = key} * 30
I.n29 = Deal:count{by = key} + 29
I.m30 = deal.amt:sum{by = key} * 31
I.n30 = Deal:count{by = key} + 30
I.m31 = deal.amt:sum{by = key} * 32
I.n31 = Deal:count{by = key} + 31
I.m32 = deal.amt:sum{by = key} * 33
I.n32 = Deal:count{by = key} + 32
I.m33 = deal.amt:sum{by = key} * 34
I.n33 = Deal:count{by = key} + 33
I.m34 = deal.amt:sum{by = key} * 35
I.n34 = Deal:count{by = key} + 34
I.m35 = deal.amt:sum{by = key} * 36
I.n35 = Deal:count{by = key} + 35
I.m36 = deal.amt:sum{by = key} * 37
I.n36 = Deal:count{by = key} + 36
I.m37 = deal.amt:sum{by = key} * 38
I.n37 = Deal:count{by = key} + 37
I.m38 = deal.amt:sum{by = key} * 39
I.n38 = Deal:count{by = key} + 38
I.m39 = deal.amt:sum{by = key} * 40
I.n39 = Deal:count{by = key} + 39
return I
