
local T, F = true, false
local m = tq.use("probe_pbx").build({
  {ID = 1, B = T, C = T, E = T, X = 2, Z = 2, G = 2, K = 2, D = "2026-01-02", D2 = "bad"},
  {ID = 2, B = T, C = T, E = F, K = 3, K2 = 1, D = "2026-01-03", D2 = "bad", Y = -2},
  {ID = 3, B = T, C = T, X = 3, Z = 1, G = 1, K = 4, K2 = 3, D2 = "bad", Y = 5},
  {ID = 4, B = T, C = F, E = T, X = 4, Z = 0, G = 2, K = 9, K2 = 2, D = "2026-01-02", D2 = "bad", Y = 0},
  {ID = 5, B = T, C = F, E = F, X = 0, Z = 2, D = "2026-01-05", D2 = "bad", Y = 3},
  {ID = 6, B = T, C = F, X = 5, G = 1, K = 1, K2 = 1, D = "2026-01-01", D2 = "bad"},
  {ID = 7, B = T, E = T, Z = 1, G = 3, K = 2, K2 = 3, D = "2026-01-02", D2 = "bad", Y = -2},
  {ID = 8, B = T, E = F, X = 7, Z = 0, K = 3, K2 = 2, D = "2026-01-03", D2 = "bad", Y = 5},
  {ID = 9, B = T, X = 1, Z = 2, G = 1, K = 4, D2 = "bad", Y = 0},
  {ID = 10, B = F, C = T, E = T, X = 2, G = 2, K = 9, K2 = 1, D = "2026-01-02", D2 = "bad", Y = 3},
  {ID = 11, B = F, C = T, E = F, Z = 1, K2 = 3, D = "2026-01-05", D2 = "bad"},
  {ID = 12, B = F, C = T, X = 3, Z = 0, G = 1, K = 1, K2 = 2, D = "2026-01-01", D2 = "bad", Y = -2},
  {ID = 13, B = F, C = F, E = T, X = 4, Z = 2, G = 2, K = 2, D = "2026-01-02", D2 = "bad", Y = 5},
  {ID = 14, B = F, C = F, E = F, X = 0, G = 3, K = 3, K2 = 1, D = "2026-01-03", D2 = "bad", Y = 0},
  {ID = 15, B = F, C = F, X = 5, Z = 1, G = 1, K = 4, K2 = 3, D2 = "bad", Y = 3},
  {ID = 16, B = F, E = T, Z = 0, G = 2, K = 9, K2 = 2, D = "2026-01-02", D2 = "bad"},
  {ID = 17, B = F, E = F, X = 7, Z = 2, D = "2026-01-05", D2 = "bad", Y = -2},
  {ID = 18, B = F, X = 1, G = 1, K = 1, K2 = 1, D = "2026-01-01", D2 = "bad", Y = 5},
  {ID = 19, C = T, E = T, X = 2, Z = 1, G = 2, K = 2, K2 = 3, D = "2026-01-02", D2 = "bad", Y = 0},
  {ID = 20, C = T, E = F, Z = 0, K = 3, K2 = 2, D = "2026-01-03", D2 = "bad", Y = 3},
  {ID = 21, C = T, X = 3, Z = 2, G = 3, K = 4, D2 = "bad"},
  {ID = 22, C = F, E = T, X = 4, G = 2, K = 9, K2 = 1, D = "2026-01-02", D2 = "bad", Y = -2},
  {ID = 23, C = F, E = F, X = 0, Z = 1, K2 = 3, D = "2026-01-05", D2 = "bad", Y = 5},
  {ID = 24, C = F, X = 5, Z = 0, G = 1, K = 1, K2 = 2, D = "2026-01-01", D2 = "bad", Y = 0},
  {ID = 25, E = T, Z = 2, G = 2, K = 2, D = "2026-01-02", D2 = "bad", Y = 3},
  {ID = 26, E = F, X = 7, K = 3, K2 = 1, D = "2026-01-03", D2 = "bad"},
  {ID = 27, X = 1, Z = 1, G = 1, K = 4, K2 = 3, D2 = "bad", Y = -2}})
local p, P, out, day = m.p, m.P, m.out, m.day
local n = {}
local q, q2 = p.d:to_date(), p.d2:to_date()
local J1, J2, J3, D0 = day("2026-01-01"), day("2026-01-02"), day("2026-01-03"), day("2000-01-01")
n[1] = P:case{{p.e, p.b}, {p.c, p.b}}
n[2] = P:case{{n[1], q}, {p.e, q}}
n[3] = n[1]:choose(p.x, p.y)
n[4] = p.e:and_(p.b)
n[5] = n[3]:coalesce(p.y, 0)
n[6] = n[2]:coalesce(q2, D0)
n[7] = p.x:gt(3)
n[8] = n[2]:eq(J1)
n[9] = P:case{{n[8], p.y}, default = n[5]}
n[10] = (n[3] + 1)
n[11] = n[3]:gt(-1)
n[12] = n[1]:coalesce(n[1])
n[13] = P:case{{n[12], n[7]}, {n[4], n[11]}, default = n[7]}
n[14] = p.e:not_()
n[15] = p.x:eq(n[3])
n[16] = (n[3] - n[5])
n[17] = q:coalesce(n[6], D0)
n[18] = n[2]:to_month()
n[19] = n[12]:coalesce(n[15])
n[20] = n[19]:not_()
n[21] = n[14]:choose(n[20], n[19])
n[22] = n[8]:eq(n[21])
n[23] = p.c:choose(n[16], n[16])
n[24] = (n[3] + n[23])
n[25] = n[24]:gt(-1)
n[26] = n[24]:gt(1)
n[27] = n[25]:choose(n[10], n[23])
n[28] = (n[16] * 3)
n[29] = n[22]:eq(n[7])
n[30] = q:coalesce(n[18], D0)
n[31] = n[25]:choose(q, n[18])
n[32] = P:case{{n[29], n[29]}, {n[21], n[25]}, default = n[21]}
n[33] = n[32]:not_()
n[34] = n[30]:to_month()
n[35] = n[28]:eq(n[28])
n[36] = n[33]:or_(p.b)
n[37] = n[28]:eq(p.y)
n[38] = n[1]:choose(n[36], n[36])
n[39] = (n[9] - 3)
n[40] = n[36]:choose(n[17], n[18])
n[41] = (p.y + 2)
n[42] = P:case{{n[38], n[38]}, {n[36], n[13]}}
n[43] = n[34]:to_month()
n[44] = n[24]:coalesce(n[41], 0)
n[45] = P:case{{n[35], n[42]}, {n[42], n[37]}}
n[46] = n[12]:or_(n[19])
n[47] = n[12]:not_()
n[48] = (p.x * 2)
n[49] = (n[39] * 3)
n[50] = n[42]:choose(n[43], n[34])
n[51] = p.e:eq(n[46])
n[52] = (n[49] * 3)
n[53] = P:case{{n[51], n[30]}, {n[45], n[34]}}
n[54] = (n[52] + n[52])
n[55] = (n[48] + 3)
n[56] = (n[55] - p.x)
n[57] = n[51]:choose(n[16], n[56])
n[58] = n[51]:choose(n[47], n[42])
n[59] = n[42]:and_(n[58])
n[60] = n[52]:coalesce(n[52], 0)
n[61] = P:case{{n[45], n[58]}, {n[59], n[59]}, default = n[59]}
n[62] = n[47]:choose(n[52], n[60])
n[63] = n[43]:coalesce(n[43], D0)
n[64] = n[46]:eq(n[22])
out.o1 = n[64]
out.o2 = n[62]
out.o3 = n[63]
out.o4 = n[47]
return out
