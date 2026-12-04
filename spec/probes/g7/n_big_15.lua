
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
  {ID = 9, B = T, X = 1, Z = 2, G = 1, K = 4, D2 = "2026-01-02", Y = 0},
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
  {ID = 27, X = 1, Z = 1, G = 1, K = 4, K2 = 3, D2 = "2026-01-02", Y = -2}})
local p, P, out, day = m.p, m.P, m.out, m.day
local n = {}
local q, q2 = p.d:to_date(), p.d2:to_date()
local J1, J2, J3, D0 = day("2026-01-01"), day("2026-01-02"), day("2026-01-03"), day("2000-01-01")
n[1] = (p.x + p.y)
n[2] = p.b:or_(p.e)
n[3] = p.x:gt(1)
n[4] = q:coalesce(q2, D0)
n[5] = n[3]:choose(q, n[4])
n[6] = n[3]:choose(n[2], n[3])
n[7] = p.c:choose(n[2], n[3])
n[8] = n[1]:gt(2)
n[9] = p.b:not_()
n[10] = P:case{{n[3], q2}, {n[3], q2}}
n[11] = q:eq(J1)
n[12] = n[8]:coalesce(n[7])
n[13] = P:case{{n[6], q}, {n[12], n[4]}}
n[14] = n[9]:and_(n[11])
n[15] = (p.y - p.x)
n[16] = p.x:eq(n[15])
n[17] = P:case{{n[7], n[6]}, {n[14], n[2]}}
n[18] = (p.y + 2)
n[19] = n[5]:eq(J3)
n[20] = n[13]:eq(J2)
n[21] = P:case{{n[19], n[15]}, default = n[18]}
n[22] = (n[21] + 3)
n[23] = q2:coalesce(n[13], D0)
n[24] = P:case{{n[20], n[15]}, default = n[21]}
n[25] = n[12]:eq(n[14])
n[26] = n[5]:to_month()
n[27] = n[14]:choose(q2, n[23])
n[28] = n[5]:to_month()
n[29] = n[16]:or_(n[17])
n[30] = (n[18] * 2)
n[31] = P:case{{n[25], n[28]}, {n[25], n[28]}}
n[32] = (n[21] + 2)
n[33] = n[12]:eq(n[25])
n[34] = n[19]:not_()
n[35] = (n[18] + n[18])
n[36] = n[34]:and_(n[33])
n[37] = n[29]:coalesce(n[36])
n[38] = n[37]:choose(n[35], n[35])
n[39] = n[29]:choose(n[37], n[37])
n[40] = n[26]:coalesce(n[28], D0)
n[41] = n[30]:gt(-1)
n[42] = n[28]:to_month()
n[43] = P:case{{n[33], n[42]}, {n[36], n[31]}}
n[44] = P:case{{n[41], n[34]}, {n[34], n[39]}}
n[45] = n[44]:choose(n[27], n[43])
n[46] = n[28]:coalesce(n[43], D0)
n[47] = (n[35] * 3)
n[48] = n[36]:or_(n[44])
n[49] = n[38]:gt(0)
n[50] = P:case{{n[49], n[46]}, {n[29], n[46]}}
n[51] = P:case{{p.e, n[50]}, {n[41], n[50]}}
n[52] = n[38]:eq(n[47])
n[53] = n[48]:choose(n[15], n[47])
n[54] = P:case{{n[49], n[48]}, {n[49], n[52]}, default = n[16]}
n[55] = n[54]:and_(n[49])
n[56] = n[54]:or_(n[52])
n[57] = n[12]:eq(n[41])
n[58] = n[57]:not_()
n[59] = n[57]:and_(n[2])
n[60] = n[59]:coalesce(n[54])
n[61] = (n[53] + n[38])
n[62] = n[15]:gt(-2)
n[63] = (n[61] * 3)
n[64] = n[14]:or_(n[62])
out.o1 = n[64]
out.o2 = n[63]
out.o3 = n[51]
out.o4 = n[17]
return out
