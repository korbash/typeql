
local T, F = true, false
local m = tq.use("probe_pbx").build({
  {ID = 1, B = T, C = T, E = T, X = 2, Z = 2, G = 2, K = 2, D = "bad", D2 = "bad"},
  {ID = 2, B = T, C = T, E = F, K = 3, K2 = 1, D = "bad", D2 = "bad", Y = -2},
  {ID = 3, B = T, C = T, X = 3, Z = 1, G = 1, K = 4, K2 = 3, D = "bad", D2 = "bad", Y = 5},
  {ID = 4, B = T, C = F, E = T, X = 4, Z = 0, G = 2, K = 9, K2 = 2, D = "bad", D2 = "bad", Y = 0},
  {ID = 5, B = T, C = F, E = F, X = 0, Z = 2, D = "bad", D2 = "bad", Y = 3},
  {ID = 6, B = T, C = F, X = 5, G = 1, K = 1, K2 = 1, D = "bad", D2 = "bad"},
  {ID = 7, B = T, E = T, Z = 1, G = 3, K = 2, K2 = 3, D = "bad", D2 = "bad", Y = -2},
  {ID = 8, B = T, E = F, X = 7, Z = 0, K = 3, K2 = 2, D = "bad", D2 = "bad", Y = 5},
  {ID = 9, B = T, X = 1, Z = 2, G = 1, K = 4, D = "bad", D2 = "bad", Y = 0},
  {ID = 10, B = F, C = T, E = T, X = 2, G = 2, K = 9, K2 = 1, D = "bad", D2 = "bad", Y = 3},
  {ID = 11, B = F, C = T, E = F, Z = 1, K2 = 3, D = "bad", D2 = "bad"},
  {ID = 12, B = F, C = T, X = 3, Z = 0, G = 1, K = 1, K2 = 2, D = "bad", D2 = "bad", Y = -2},
  {ID = 13, B = F, C = F, E = T, X = 4, Z = 2, G = 2, K = 2, D = "bad", D2 = "bad", Y = 5},
  {ID = 14, B = F, C = F, E = F, X = 0, G = 3, K = 3, K2 = 1, D = "bad", D2 = "bad", Y = 0},
  {ID = 15, B = F, C = F, X = 5, Z = 1, G = 1, K = 4, K2 = 3, D = "bad", D2 = "bad", Y = 3},
  {ID = 16, B = F, E = T, Z = 0, G = 2, K = 9, K2 = 2, D = "bad", D2 = "bad"},
  {ID = 17, B = F, E = F, X = 7, Z = 2, D = "bad", D2 = "bad", Y = -2},
  {ID = 18, B = F, X = 1, G = 1, K = 1, K2 = 1, D = "bad", D2 = "bad", Y = 5},
  {ID = 19, C = T, E = T, X = 2, Z = 1, G = 2, K = 2, K2 = 3, D = "bad", D2 = "bad", Y = 0},
  {ID = 20, C = T, E = F, Z = 0, K = 3, K2 = 2, D = "bad", D2 = "bad", Y = 3},
  {ID = 21, C = T, X = 3, Z = 2, G = 3, K = 4, D = "bad", D2 = "bad"},
  {ID = 22, C = F, E = T, X = 4, G = 2, K = 9, K2 = 1, D = "bad", D2 = "bad", Y = -2},
  {ID = 23, C = F, E = F, X = 0, Z = 1, K2 = 3, D = "bad", D2 = "bad", Y = 5},
  {ID = 24, C = F, X = 5, Z = 0, G = 1, K = 1, K2 = 2, D = "bad", D2 = "bad", Y = 0},
  {ID = 25, E = T, Z = 2, G = 2, K = 2, D = "bad", D2 = "bad", Y = 3},
  {ID = 26, E = F, X = 7, K = 3, K2 = 1, D = "bad", D2 = "bad"},
  {ID = 27, X = 1, Z = 1, G = 1, K = 4, K2 = 3, D = "bad", D2 = "bad", Y = -2}})
local p, P, out, day = m.p, m.P, m.out, m.day
local n = {}
local q, q2 = p.d:to_date(), p.d2:to_date()
local J1, J2, J3, D0 = day("2026-01-01"), day("2026-01-02"), day("2026-01-03"), day("2000-01-01")
n[1] = p.c:or_(p.e)
n[2] = p.y:eq(p.x)
n[3] = p.x:lag{partition_by = p.g, order_by = p.id.key[1]}
n[4] = p.y:lag{partition_by = p.g, order_by = p.id.key[1]}
n[5] = p.y:gt(-1)
n[6] = P:case{{p.e, n[4]}, default = p.x}
n[7] = P:case{{n[2], n[1]}, {p.c, n[5]}}
n[8] = (p.y * 2)
n[9] = n[7]:choose(n[7], p.e)
n[10] = p.e:choose(q2, q)
n[11] = n[3]:eq(n[6])
n[12] = n[1]:coalesce(n[11])
n[13] = P:case{{n[2], n[10]}, {n[12], n[10]}}
n[14] = n[10]:eq(J2)
n[15] = n[9]:eq(n[7])
n[16] = n[11]:coalesce(n[15])
n[17] = n[12]:not_()
n[18] = P:case{{n[11], n[17]}, {n[16], n[16]}}
n[19] = n[2]:coalesce(n[16])
n[20] = n[14]:choose(n[8], n[4])
n[21] = n[19]:or_(n[19])
n[22] = n[21]:or_(n[18])
n[23] = n[15]:not_()
n[24] = q2:eq(J3)
n[25] = n[10]:coalesce(q, D0)
n[26] = n[6]:coalesce(n[3], 0)
n[27] = n[24]:not_()
n[28] = n[11]:choose(q, n[25])
n[29] = n[26]:gt(2)
n[30] = n[26]:gt(2)
n[31] = n[15]:choose(n[29], n[30])
n[32] = P:case{{n[23], n[8]}, default = n[4]}
n[33] = n[13]:to_month()
n[34] = n[32]:gt(2)
n[35] = n[32]:coalesce(n[26], 0)
n[36] = n[31]:not_()
n[37] = (n[8] - 2)
n[38] = n[13]:eq(J2)
n[39] = n[38]:choose(n[33], q2)
n[40] = n[36]:not_()
n[41] = n[26]:coalesce(n[26], 0)
n[42] = n[39]:coalesce(n[33], D0)
n[43] = n[32]:lag{order_by = p.id.key[1]}
n[44] = n[15]:coalesce(n[40])
local o = m.view(P:filter(n[31]))
o.o1 = n[44]
o.o2 = n[43]
o.o3 = n[42]
o.o4 = n[9]
return o
