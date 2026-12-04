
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
n[1] = p.c:eq(p.c)
n[2] = p.x:coalesce(p.y, 0)
n[3] = P:case{{p.c, q2}, {p.e, q2}}
n[4] = P:case{{p.b, q}, {n[1], n[3]}}
n[5] = n[1]:not_()
n[6] = P:case{{p.e, n[5]}, {n[5], n[5]}, default = p.b}
n[7] = p.x:eq(p.x)
n[8] = p.x:gt(2)
n[9] = P:case{{n[8], p.x}, default = n[2]}
n[10] = n[5]:choose(n[6], n[8])
n[11] = (p.x * 2)
n[12] = n[10]:or_(n[1])
n[13] = n[9]:coalesce(n[11], 0)
n[14] = n[12]:choose(q2, q)
n[15] = n[13]:coalesce(n[13], 0)
n[16] = (n[9] - n[2])
n[17] = n[12]:not_()
n[18] = (n[16] - n[2])
n[19] = n[18]:gt(4)
n[20] = (p.x + n[18])
n[21] = q2:coalesce(n[14], D0)
n[22] = n[4]:to_month()
n[23] = n[10]:eq(n[19])
n[24] = n[12]:eq(n[10])
n[25] = (n[20] * 3)
n[26] = n[25]:gt(-2)
n[27] = n[19]:not_()
n[28] = n[26]:choose(n[3], n[22])
n[29] = n[5]:coalesce(n[10])
n[30] = n[27]:choose(n[27], n[27])
n[31] = n[24]:choose(n[28], n[22])
n[32] = (n[13] + n[25])
n[33] = n[18]:gt(3)
n[34] = n[1]:choose(n[29], n[33])
n[35] = n[27]:choose(n[3], n[31])
n[36] = P:case{{n[23], n[21]}, {n[12], n[35]}}
n[37] = n[15]:gt(1)
n[38] = P:case{{n[10], n[21]}, {n[27], n[4]}}
n[39] = P:case{{n[37], n[37]}, {n[37], n[34]}}
n[40] = n[39]:choose(n[31], n[35])
n[41] = n[40]:eq(J1)
n[42] = n[37]:choose(n[38], n[40])
n[43] = (n[25] + n[32])
n[44] = (n[43] * 3)
n[45] = n[13]:eq(n[43])
n[46] = q2:eq(J1)
n[47] = n[7]:choose(n[45], n[46])
n[48] = n[47]:choose(n[38], n[36])
n[49] = n[41]:eq(n[47])
n[50] = P:case{{n[46], n[39]}, {n[46], n[46]}}
n[51] = (n[43] * 2)
n[52] = (n[32] + 1)
n[53] = (n[44] * 2)
n[54] = n[50]:and_(n[5])
n[55] = n[54]:choose(n[54], n[54])
n[56] = n[52]:eq(n[52])
n[57] = (n[51] - n[52])
n[58] = n[56]:not_()
n[59] = n[56]:not_()
n[60] = n[3]:coalesce(n[48], D0)
n[61] = P:case{{n[12], n[57]}, default = n[16]}
n[62] = n[58]:choose(n[40], n[42])
n[63] = n[60]:coalesce(n[60], D0)
n[64] = n[59]:coalesce(n[55])
local o = m.view(P:filter(n[17]))
o.o1 = n[64]
o.o2 = n[61]
o.o3 = n[63]
o.o4 = n[5]
return o
