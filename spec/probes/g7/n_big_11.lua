
local T, F = true, false
local m = tq.use("probe_pbx").build({
  {ID = 1, B = T, C = T, E = T, X = 2, Z = 2, G = 2, K = 2, D = "bad", D2 = "2026-01-01"},
  {ID = 2, B = T, C = T, E = F, K = 3, K2 = 1, D = "bad", D2 = "2026-01-05", Y = -2},
  {ID = 3, B = T, C = T, X = 3, Z = 1, G = 1, K = 4, K2 = 3, D = "bad", D2 = "bad", Y = 5},
  {ID = 4, B = T, C = F, E = T, X = 4, Z = 0, G = 2, K = 9, K2 = 2, D = "bad", Y = 0},
  {ID = 5, B = T, C = F, E = F, X = 0, Z = 2, D = "2026-01-05", D2 = "2026-01-03", Y = 3},
  {ID = 6, B = T, C = F, X = 5, G = 1, K = 1, K2 = 1, D = "bad", D2 = "bad"},
  {ID = 7, B = T, E = T, Z = 1, G = 3, K = 2, K2 = 3, D = "bad", D2 = "2026-01-01", Y = -2},
  {ID = 8, B = T, E = F, X = 7, Z = 0, K = 3, K2 = 2, D = "bad", D2 = "2026-01-05", Y = 5},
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
n[1] = (p.x * 3)
n[2] = q:coalesce(q2, D0)
n[3] = (n[1] - 1)
n[4] = n[2]:to_month()
n[5] = n[4]:coalesce(q2, D0)
n[6] = P:case{{p.b, n[3]}, default = n[1]}
n[7] = (n[1] + 1)
n[8] = p.e:choose(p.b, p.b)
n[9] = q2:coalesce(q2, D0)
n[10] = P:case{{n[8], n[9]}, {n[8], n[2]}}
n[11] = P:case{{n[8], n[9]}, {p.e, n[9]}}
n[12] = n[8]:coalesce(p.b)
n[13] = n[8]:choose(n[4], n[11])
n[14] = n[12]:or_(p.b)
n[15] = n[14]:eq(n[14])
n[16] = n[8]:eq(n[14])
n[17] = n[8]:choose(p.e, n[14])
n[18] = n[5]:to_month()
n[19] = P:case{{n[12], n[13]}, {n[14], n[18]}}
n[20] = n[12]:choose(n[18], n[11])
n[21] = p.x:eq(n[7])
n[22] = n[14]:not_()
n[23] = (p.x + 3)
n[24] = (n[7] * 3)
n[25] = n[11]:eq(J2)
n[26] = n[1]:eq(n[24])
n[27] = n[26]:not_()
n[28] = (n[1] + 2)
n[29] = n[20]:to_month()
n[30] = n[26]:or_(n[17])
n[31] = n[22]:and_(p.b)
n[32] = (n[24] - 1)
n[33] = P:case{{n[31], n[29]}, {n[8], n[29]}}
n[34] = n[31]:choose(n[18], n[33])
n[35] = n[34]:to_month()
n[36] = n[33]:to_month()
n[37] = n[10]:eq(J3)
n[38] = n[37]:or_(n[31])
n[39] = P:case{{n[30], n[28]}, default = n[23]}
n[40] = n[20]:eq(J2)
n[41] = (n[39] * 2)
n[42] = n[36]:coalesce(n[29], D0)
n[43] = n[29]:to_month()
n[44] = n[40]:and_(n[40])
n[45] = n[3]:coalesce(n[41], 0)
n[46] = n[37]:choose(n[44], n[37])
n[47] = n[31]:not_()
n[48] = n[26]:and_(n[47])
n[49] = n[46]:coalesce(n[48])
n[50] = P:case{{n[46], n[49]}, {n[48], n[48]}, default = n[49]}
n[51] = P:case{{n[12], n[43]}, {n[46], n[42]}}
n[52] = n[47]:choose(n[45], n[45])
n[53] = n[51]:coalesce(n[2], D0)
n[54] = n[8]:eq(n[49])
n[55] = n[21]:choose(n[50], n[15])
n[56] = n[45]:gt(1)
n[57] = n[49]:not_()
n[58] = n[48]:not_()
n[59] = P:case{{n[58], n[58]}, {n[54], n[50]}}
n[60] = (n[28] * 2)
n[61] = n[59]:or_(n[59])
n[62] = n[56]:choose(n[57], n[59])
n[63] = P:case{{n[59], n[39]}, default = n[41]}
n[64] = n[22]:coalesce(n[62])
local o = m.view(P:filter(n[50]))
o.o1 = n[64]
o.o2 = n[63]
o.o3 = n[53]
o.o4 = n[21]
return o
