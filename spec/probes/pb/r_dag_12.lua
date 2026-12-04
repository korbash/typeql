
local T, F = true, false
local m = tq.use("probe_pbx").build({
  {ID = 1, B = T, C = T, E = T, X = 2, Z = 2, G = 2, K = 2, D = "2026-01-02", D2 = "bad"},
  {ID = 2, B = T, C = T, E = F, K = 3, K2 = 1, D = "2026-01-03", D2 = "bad", Y = -2},
  {ID = 3, B = T, C = T, X = 3, Z = 1, G = 1, K = 4, K2 = 3, D2 = "bad", Y = 5},
  {ID = 4, B = T, C = F, E = T, X = 4, Z = 0, G = 2, K = 9, K2 = 2, D = "2026-01-02", D2 = "bad", Y = 0},
  {ID = 5, B = T, C = F, E = F, X = 0, Z = 2, D = "2026-01-05", D2 = "bad", Y = 3},
  {ID = 6, B = T, C = F, X = 5, G = 1, K = 1, K2 = 1, D = "2026-01-01", D2 = "bad"},
  {ID = 7, B = T, E = T, Z = 1, G = 3, K = 2, K2 = 3, D = "bad", D2 = "bad", Y = -2},
  {ID = 8, B = T, E = F, X = 7, Z = 0, K = 3, K2 = 2, D = "bad", D2 = "bad", Y = 5},
  {ID = 9, B = T, X = 1, Z = 2, G = 1, K = 4, D = "bad", D2 = "bad", Y = 0},
  {ID = 10, B = F, C = T, E = T, X = 2, G = 2, K = 9, K2 = 1, D = "2026-01-02", D2 = "bad", Y = 3},
  {ID = 11, B = F, C = T, E = F, Z = 1, K2 = 3, D = "2026-01-05", D2 = "bad"},
  {ID = 12, B = F, C = T, X = 3, Z = 0, G = 1, K = 1, K2 = 2, D = "2026-01-01", D2 = "bad", Y = -2},
  {ID = 13, B = F, C = F, E = T, X = 4, Z = 2, G = 2, K = 2, D = "2026-01-02", D2 = "bad", Y = 5},
  {ID = 14, B = F, C = F, E = F, X = 0, G = 3, K = 3, K2 = 1, D = "2026-01-03", D2 = "bad", Y = 0},
  {ID = 15, B = F, C = F, X = 5, Z = 1, G = 1, K = 4, K2 = 3, D2 = "bad", Y = 3},
  {ID = 16, B = F, E = T, Z = 0, G = 2, K = 9, K2 = 2, D = "bad", D2 = "bad"},
  {ID = 17, B = F, E = F, X = 7, Z = 2, D = "bad", D2 = "bad", Y = -2},
  {ID = 18, B = F, X = 1, G = 1, K = 1, K2 = 1, D = "bad", D2 = "bad", Y = 5},
  {ID = 19, C = T, E = T, X = 2, Z = 1, G = 2, K = 2, K2 = 3, D = "bad", D2 = "bad", Y = 0},
  {ID = 20, C = T, E = F, Z = 0, K = 3, K2 = 2, D = "2026-01-03", D2 = "bad", Y = 3},
  {ID = 21, C = T, X = 3, Z = 2, G = 3, K = 4, D = "bad", D2 = "bad"},
  {ID = 22, C = F, E = T, X = 4, G = 2, K = 9, K2 = 1, D = "bad", D2 = "bad", Y = -2},
  {ID = 23, C = F, E = F, X = 0, Z = 1, K2 = 3, D = "2026-01-05", D2 = "bad", Y = 5},
  {ID = 24, C = F, X = 5, Z = 0, G = 1, K = 1, K2 = 2, D = "bad", D2 = "bad", Y = 0},
  {ID = 25, E = T, Z = 2, G = 2, K = 2, D = "bad", D2 = "bad", Y = 3},
  {ID = 26, E = F, X = 7, K = 3, K2 = 1, D = "bad", D2 = "bad"},
  {ID = 27, X = 1, Z = 1, G = 1, K = 4, K2 = 3, D = "bad", D2 = "bad", Y = -2}})
local p, P, out, day = m.p, m.P, m.out, m.day
local n = {}
local q, q2 = p.d:to_date(), p.d2:to_date()
local J1, J2, J3, D0 = day("2026-01-01"), day("2026-01-02"), day("2026-01-03"), day("2000-01-01")
n[1] = p.b:choose(p.x, p.y)
n[2] = p.e:choose(n[1], p.x)
n[3] = p.c:and_(p.c)
n[4] = n[2]:eq(p.y)
n[5] = n[3]:eq(n[3])
n[6] = p.e:not_()
n[7] = p.y:eq(n[2])
n[8] = n[3]:eq(n[3])
n[9] = P:case{{n[8], p.y}, default = n[2]}
n[10] = p.y:eq(n[9])
n[11] = n[1]:gt(2)
n[12] = n[11]:eq(n[11])
n[13] = (n[2] * 2)
n[14] = (n[1] * 3)
n[15] = P:case{{n[12], n[5]}, {n[5], n[11]}}
n[16] = P:case{{n[7], n[7]}, {n[6], n[15]}, default = n[15]}
n[17] = n[12]:eq(n[12])
n[18] = n[12]:eq(n[17])
n[19] = n[13]:coalesce(n[1], 0)
n[20] = n[18]:choose(q2, q)
n[21] = n[5]:choose(q, q)
n[22] = (n[2] + 1)
n[23] = n[15]:coalesce(n[15])
n[24] = P:case{{n[16], n[21]}, {n[6], n[21]}}
n[25] = P:case{{n[18], n[21]}, {n[15], n[24]}}
n[26] = n[22]:eq(n[1])
n[27] = n[19]:gt(-1)
n[28] = (n[13] + n[19])
n[29] = n[17]:choose(n[9], n[28])
n[30] = (n[2] - n[13])
n[31] = n[17]:choose(n[30], p.y)
n[32] = n[27]:not_()
n[33] = n[27]:and_(n[10])
n[34] = n[6]:coalesce(n[33])
n[35] = n[31]:gt(-2)
n[36] = n[27]:eq(n[35])
n[37] = n[36]:and_(n[36])
n[38] = n[33]:choose(n[16], n[36])
n[39] = n[38]:not_()
n[40] = n[35]:or_(n[36])
n[41] = n[25]:to_month()
n[42] = (n[28] - 3)
n[43] = P:case{{n[36], n[25]}, {n[37], n[41]}}
n[44] = n[37]:choose(n[39], n[37])
n[45] = n[37]:choose(n[42], n[31])
n[46] = (n[14] * 3)
n[47] = n[44]:or_(n[44])
n[48] = P:case{{n[47], n[46]}, default = n[46]}
n[49] = n[25]:coalesce(n[25], D0)
n[50] = n[24]:coalesce(n[43], D0)
n[51] = (n[42] - 3)
n[52] = P:case{{n[40], n[46]}, default = n[13]}
n[53] = n[44]:not_()
n[54] = n[50]:coalesce(n[50], D0)
n[55] = n[53]:and_(n[53])
n[56] = n[55]:choose(n[53], n[35])
n[57] = P:case{{n[55], n[35]}, {n[47], n[56]}}
n[58] = (n[42] - 1)
n[59] = n[51]:coalesce(n[46], 0)
n[60] = n[47]:choose(n[24], n[43])
n[61] = P:case{{n[44], n[57]}, {n[47], n[44]}, default = n[57]}
n[62] = n[60]:eq(J2)
n[63] = n[43]:coalesce(n[24], D0)
n[64] = n[63]:to_month()
n[65] = n[61]:coalesce(n[56])
n[66] = (n[28] - n[52])
n[67] = n[64]:eq(J2)
n[68] = n[67]:coalesce(n[65])
out.o1 = n[68]
out.o2 = n[66]
out.o3 = n[64]
out.o4 = n[35]
return out
