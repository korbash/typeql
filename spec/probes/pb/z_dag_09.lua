
local T, F = true, false
local m = tq.use("probe_pbx").build({
  {ID = 1, B = T, C = T, E = T, X = 2, Z = 2, G = 2, K = 2, D = "bad", D2 = "2026-01-01"},
  {ID = 2, B = T, C = T, E = F, K = 3, K2 = 1, D = "bad", D2 = "2026-01-05", Y = -2},
  {ID = 3, B = T, C = T, X = 3, Z = 1, G = 1, K = 4, K2 = 3, D = "bad", D2 = "2026-01-02", Y = 5},
  {ID = 4, B = T, C = F, E = T, X = 4, Z = 0, G = 2, K = 9, K2 = 2, D = "bad", Y = 0},
  {ID = 5, B = T, C = F, E = F, X = 0, Z = 2, D = "2026-01-05", D2 = "2026-01-03", Y = 3},
  {ID = 6, B = T, C = F, X = 5, G = 1, K = 1, K2 = 1, D = "bad", D2 = "2026-01-02"},
  {ID = 7, B = T, E = T, Z = 1, G = 3, K = 2, K2 = 3, D = "bad", D2 = "2026-01-01", Y = -2},
  {ID = 8, B = T, E = F, X = 7, Z = 0, K = 3, K2 = 2, D = "bad", D2 = "2026-01-05", Y = 5},
  {ID = 9, B = T, X = 1, Z = 2, G = 1, K = 4, D = "bad", D2 = "2026-01-02", Y = 0},
  {ID = 10, B = F, C = T, E = T, X = 2, G = 2, K = 9, K2 = 1, D = "bad", Y = 3},
  {ID = 11, B = F, C = T, E = F, Z = 1, K2 = 3, D = "2026-01-05", D2 = "2026-01-03"},
  {ID = 12, B = F, C = T, X = 3, Z = 0, G = 1, K = 1, K2 = 2, D = "bad", D2 = "2026-01-02", Y = -2},
  {ID = 13, B = F, C = F, E = T, X = 4, Z = 2, G = 2, K = 2, D = "bad", D2 = "2026-01-01", Y = 5},
  {ID = 14, B = F, C = F, E = F, X = 0, G = 3, K = 3, K2 = 1, D = "bad", D2 = "2026-01-05", Y = 0},
  {ID = 15, B = F, C = F, X = 5, Z = 1, G = 1, K = 4, K2 = 3, D = "bad", D2 = "2026-01-02", Y = 3},
  {ID = 16, B = F, E = T, Z = 0, G = 2, K = 9, K2 = 2, D = "bad"},
  {ID = 17, B = F, E = F, X = 7, Z = 2, D = "2026-01-05", D2 = "2026-01-03", Y = -2},
  {ID = 18, B = F, X = 1, G = 1, K = 1, K2 = 1, D = "bad", D2 = "2026-01-02", Y = 5},
  {ID = 19, C = T, E = T, X = 2, Z = 1, G = 2, K = 2, K2 = 3, D = "bad", D2 = "2026-01-01", Y = 0},
  {ID = 20, C = T, E = F, Z = 0, K = 3, K2 = 2, D = "bad", D2 = "2026-01-05", Y = 3},
  {ID = 21, C = T, X = 3, Z = 2, G = 3, K = 4, D = "bad", D2 = "2026-01-02"},
  {ID = 22, C = F, E = T, X = 4, G = 2, K = 9, K2 = 1, D = "bad", Y = -2},
  {ID = 23, C = F, E = F, X = 0, Z = 1, K2 = 3, D = "2026-01-05", D2 = "2026-01-03", Y = 5},
  {ID = 24, C = F, X = 5, Z = 0, G = 1, K = 1, K2 = 2, D = "bad", D2 = "2026-01-02", Y = 0},
  {ID = 25, E = T, Z = 2, G = 2, K = 2, D = "bad", D2 = "2026-01-01", Y = 3},
  {ID = 26, E = F, X = 7, K = 3, K2 = 1, D = "bad", D2 = "2026-01-05"},
  {ID = 27, X = 1, Z = 1, G = 1, K = 4, K2 = 3, D = "bad", D2 = "2026-01-02", Y = -2}})
local p, P, out, day = m.p, m.P, m.out, m.day
local n = {}
local q, q2 = p.d:to_date(), p.d2:to_date()
local J1, J2, J3, D0 = day("2026-01-01"), day("2026-01-02"), day("2026-01-03"), day("2000-01-01")
n[1] = p.e:and_(p.c)
n[2] = q2:eq(J1)
n[3] = q2:eq(J3)
n[4] = q2:eq(J3)
n[5] = n[2]:choose(n[2], n[2])
n[6] = P:case{{p.c, q2}, {n[5], q2}}
n[7] = p.x:coalesce(p.x, 0)
n[8] = n[5]:or_(n[4])
n[9] = P:case{{n[5], n[8]}, {n[4], n[1]}, default = n[3]}
n[10] = q2:coalesce(q2, D0)
n[11] = P:case{{n[8], n[7]}, default = p.x}
n[12] = n[3]:or_(n[9])
n[13] = n[12]:or_(n[9])
n[14] = P:case{{n[3], n[13]}, {n[12], n[12]}, default = n[12]}
n[15] = p.e:not_()
n[16] = P:case{{n[4], n[11]}, default = n[11]}
n[17] = n[11]:gt(-1)
n[18] = n[17]:eq(n[17])
n[19] = P:case{{n[14], n[11]}, default = n[16]}
n[20] = (p.y - p.y)
n[21] = n[15]:and_(n[14])
n[22] = n[18]:coalesce(n[15])
n[23] = n[18]:choose(n[21], n[21])
n[24] = p.c:choose(n[10], n[6])
n[25] = p.c:coalesce(p.e)
n[26] = q:eq(J3)
n[27] = n[25]:choose(n[16], n[20])
n[28] = n[26]:coalesce(n[26])
n[29] = n[6]:coalesce(n[24], D0)
n[30] = n[29]:coalesce(n[29], D0)
n[31] = n[26]:or_(n[25])
n[32] = n[31]:choose(n[30], n[6])
n[33] = (n[20] * 3)
n[34] = n[28]:eq(n[31])
n[35] = n[16]:gt(0)
n[36] = n[32]:coalesce(n[32], D0)
n[37] = n[30]:eq(J3)
n[38] = n[36]:to_month()
n[39] = n[37]:not_()
n[40] = n[25]:and_(n[34])
n[41] = n[20]:gt(0)
n[42] = n[41]:eq(n[41])
n[43] = n[18]:not_()
n[44] = P:case{{n[43], n[25]}, {n[40], n[39]}, default = n[39]}
n[45] = n[7]:gt(4)
n[46] = n[45]:eq(n[44])
n[47] = (n[33] + n[27])
n[48] = n[38]:to_month()
local o = m.view(P:filter(n[21]))
o.o1 = n[46]
o.o2 = n[47]
o.o3 = n[48]
o.o4 = n[17]
return o
