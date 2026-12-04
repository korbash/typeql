
local T, F = true, false
local m = tq.use("probe_pbx").build({
  {ID = 1, B = T, C = T, E = T, X = 2, Z = 2, G = 2, K = 2, D = "2026-01-02", D2 = "bad"},
  {ID = 2, B = T, C = T, E = F, K = 3, K2 = 1, D = "bad", D2 = "2026-01-05", Y = -2},
  {ID = 3, B = T, C = T, X = 3, Z = 1, G = 1, K = 4, K2 = 3, D2 = "2026-01-02", Y = 5},
  {ID = 4, B = T, C = F, E = T, X = 4, Z = 0, G = 2, K = 9, K2 = 2, D = "2026-01-02", D2 = "bad", Y = 0},
  {ID = 5, B = T, C = F, E = F, X = 0, Z = 2, D = "bad", D2 = "2026-01-03", Y = 3},
  {ID = 6, B = T, C = F, X = 5, G = 1, K = 1, K2 = 1, D = "2026-01-01", D2 = "2026-01-02"},
  {ID = 7, B = T, E = T, Z = 1, G = 3, K = 2, K2 = 3, D = "2026-01-02", D2 = "bad", Y = -2},
  {ID = 8, B = T, E = F, X = 7, Z = 0, K = 3, K2 = 2, D = "bad", D2 = "2026-01-05", Y = 5},
  {ID = 9, B = T, X = 1, Z = 2, G = 1, K = 4, D2 = "2026-01-02", Y = 0},
  {ID = 10, B = F, C = T, E = T, X = 2, G = 2, K = 9, K2 = 1, D = "2026-01-02", D2 = "bad", Y = 3},
  {ID = 11, B = F, C = T, E = F, Z = 1, K2 = 3, D = "2026-01-05", D2 = "bad"},
  {ID = 12, B = F, C = T, X = 3, Z = 0, G = 1, K = 1, K2 = 2, D = "2026-01-01", D2 = "2026-01-02", Y = -2},
  {ID = 13, B = F, C = F, E = T, X = 4, Z = 2, G = 2, K = 2, D = "bad", D2 = "2026-01-01", Y = 5},
  {ID = 14, B = F, C = F, E = F, X = 0, G = 3, K = 3, K2 = 1, D = "2026-01-03", D2 = "bad", Y = 0},
  {ID = 15, B = F, C = F, X = 5, Z = 1, G = 1, K = 4, K2 = 3, D2 = "2026-01-02", Y = 3},
  {ID = 16, B = F, E = T, Z = 0, G = 2, K = 9, K2 = 2, D = "bad"},
  {ID = 17, B = F, E = F, X = 7, Z = 2, D = "2026-01-05", D2 = "bad", Y = -2},
  {ID = 18, B = F, X = 1, G = 1, K = 1, K2 = 1, D = "2026-01-01", D2 = "2026-01-02", Y = 5},
  {ID = 19, C = T, E = T, X = 2, Z = 1, G = 2, K = 2, K2 = 3, D = "2026-01-02", D2 = "bad", Y = 0},
  {ID = 20, C = T, E = F, Z = 0, K = 3, K2 = 2, D = "bad", D2 = "2026-01-05", Y = 3},
  {ID = 21, C = T, X = 3, Z = 2, G = 3, K = 4, D2 = "2026-01-02"},
  {ID = 22, C = F, E = T, X = 4, G = 2, K = 9, K2 = 1, D = "bad", Y = -2},
  {ID = 23, C = F, E = F, X = 0, Z = 1, K2 = 3, D = "bad", D2 = "2026-01-03", Y = 5},
  {ID = 24, C = F, X = 5, Z = 0, G = 1, K = 1, K2 = 2, D = "2026-01-01", D2 = "2026-01-02", Y = 0},
  {ID = 25, E = T, Z = 2, G = 2, K = 2, D = "bad", D2 = "2026-01-01", Y = 3},
  {ID = 26, E = F, X = 7, K = 3, K2 = 1, D = "bad", D2 = "2026-01-05"},
  {ID = 27, X = 1, Z = 1, G = 1, K = 4, K2 = 3, D2 = "2026-01-02", Y = -2}})
local p, P, out, day = m.p, m.P, m.out, m.day
local n = {}
local q, q2 = p.d:to_date(), p.d2:to_date()
local J1, J2, J3, D0 = day("2026-01-01"), day("2026-01-02"), day("2026-01-03"), day("2000-01-01")
n[1] = p.b:choose(p.e, p.e)
n[2] = P:case{{p.e, p.c}, {n[1], p.c}, default = n[1]}
n[3] = p.b:eq(n[1])
n[4] = n[3]:or_(p.b)
n[5] = n[2]:or_(n[3])
n[6] = n[5]:coalesce(n[5])
n[7] = p.b:choose(p.y, p.x)
n[8] = q2:eq(J2)
n[9] = (p.x - n[7])
n[10] = n[9]:gt(3)
n[11] = (p.y + n[9])
n[12] = (n[11] * 2)
n[13] = n[11]:coalesce(n[7], 0)
n[14] = n[10]:coalesce(p.c)
n[15] = (n[12] - 1)
n[16] = (n[15] + 3)
n[17] = n[16]:gt(-1)
n[18] = n[15]:coalesce(n[16], 0)
n[19] = n[17]:not_()
n[20] = q:eq(J2)
n[21] = n[19]:choose(n[19], n[20])
n[22] = (n[15] + n[15])
n[23] = n[22]:eq(n[16])
n[24] = q2:eq(J2)
n[25] = n[24]:and_(n[17])
n[26] = p.x:coalesce(n[15], 0)
n[27] = n[22]:eq(n[13])
n[28] = q2:to_month()
n[29] = q:to_month()
n[30] = (p.y - n[26])
n[31] = P:case{{n[6], n[29]}, {n[24], q}}
n[32] = n[21]:choose(n[21], n[21])
n[33] = n[27]:choose(q, n[28])
n[34] = p.c:choose(n[33], n[33])
n[35] = n[15]:eq(n[30])
n[36] = n[34]:coalesce(n[31], D0)
n[37] = (n[22] * 2)
n[38] = n[35]:choose(n[36], n[31])
n[39] = P:case{{n[35], n[23]}, {p.b, n[27]}}
n[40] = n[38]:eq(J1)
n[41] = n[37]:eq(p.x)
n[42] = n[1]:not_()
n[43] = P:case{{n[42], n[38]}, {n[3], n[38]}}
n[44] = n[39]:eq(n[42])
n[45] = n[31]:to_month()
n[46] = n[28]:eq(J2)
n[47] = (n[18] + n[18])
n[48] = n[12]:eq(n[13])
n[49] = n[44]:not_()
n[50] = (n[18] + n[13])
n[51] = n[36]:eq(J1)
n[52] = n[45]:to_month()
n[53] = p.x:eq(n[30])
n[54] = (n[15] + 3)
n[55] = n[53]:choose(n[9], n[54])
n[56] = p.x:gt(3)
out.o1 = n[56]
out.o2 = n[55]
out.o3 = n[52]
out.o4 = n[53]
return out
