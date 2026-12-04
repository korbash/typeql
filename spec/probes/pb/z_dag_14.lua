
local T, F = true, false
local m = tq.use("probe_pbx").build({
  {ID = 1, B = T, C = T, E = T, X = 2, Z = 2, G = 2, K = 2, D = "bad", D2 = "2026-01-01"},
  {ID = 2, B = T, C = T, E = F, K = 3, K2 = 1, D = "bad", D2 = "2026-01-05", Y = -2},
  {ID = 3, B = T, C = T, X = 3, Z = 1, G = 1, K = 4, K2 = 3, D2 = "2026-01-02", Y = 5},
  {ID = 4, B = T, C = F, E = T, X = 4, Z = 0, G = 2, K = 9, K2 = 2, D = "bad", Y = 0},
  {ID = 5, B = T, C = F, E = F, X = 0, Z = 2, D = "2026-01-05", D2 = "2026-01-03", Y = 3},
  {ID = 6, B = T, C = F, X = 5, G = 1, K = 1, K2 = 1, D = "bad", D2 = "2026-01-02"},
  {ID = 7, B = T, E = T, Z = 1, G = 3, K = 2, K2 = 3, D = "bad", D2 = "2026-01-01", Y = -2},
  {ID = 8, B = T, E = F, X = 7, Z = 0, K = 3, K2 = 2, D = "2026-01-03", D2 = "2026-01-05", Y = 5},
  {ID = 9, B = T, X = 1, Z = 2, G = 1, K = 4, D = "bad", D2 = "2026-01-02", Y = 0},
  {ID = 10, B = F, C = T, E = T, X = 2, G = 2, K = 9, K2 = 1, D = "bad", Y = 3},
  {ID = 11, B = F, C = T, E = F, Z = 1, K2 = 3, D = "bad", D2 = "2026-01-03"},
  {ID = 12, B = F, C = T, X = 3, Z = 0, G = 1, K = 1, K2 = 2, D = "bad", D2 = "2026-01-02", Y = -2},
  {ID = 13, B = F, C = F, E = T, X = 4, Z = 2, G = 2, K = 2, D = "bad", D2 = "2026-01-01", Y = 5},
  {ID = 14, B = F, C = F, E = F, X = 0, G = 3, K = 3, K2 = 1, D = "bad", D2 = "2026-01-05", Y = 0},
  {ID = 15, B = F, C = F, X = 5, Z = 1, G = 1, K = 4, K2 = 3, D2 = "2026-01-02", Y = 3},
  {ID = 16, B = F, E = T, Z = 0, G = 2, K = 9, K2 = 2, D = "bad"},
  {ID = 17, B = F, E = F, X = 7, Z = 2, D = "bad", D2 = "2026-01-03", Y = -2},
  {ID = 18, B = F, X = 1, G = 1, K = 1, K2 = 1, D = "2026-01-01", D2 = "2026-01-02", Y = 5},
  {ID = 19, C = T, E = T, X = 2, Z = 1, G = 2, K = 2, K2 = 3, D = "bad", D2 = "2026-01-01", Y = 0},
  {ID = 20, C = T, E = F, Z = 0, K = 3, K2 = 2, D = "2026-01-03", D2 = "2026-01-05", Y = 3},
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
n[1] = P:case{{p.b, q2}, {p.e, q2}}
n[2] = p.b:and_(p.e)
n[3] = p.x:gt(-1)
n[4] = p.x:eq(p.y)
n[5] = P:case{{p.c, p.b}, {p.b, n[4]}, default = n[2]}
n[6] = p.x:eq(p.y)
n[7] = p.e:coalesce(p.e)
n[8] = n[7]:choose(p.x, p.y)
n[9] = n[5]:choose(n[7], n[3])
n[10] = n[7]:and_(p.e)
n[11] = n[10]:or_(n[6])
n[12] = p.y:gt(0)
n[13] = n[6]:choose(n[12], n[9])
n[14] = n[13]:coalesce(n[12])
n[15] = n[9]:or_(n[9])
n[16] = q2:eq(J1)
n[17] = n[11]:or_(n[16])
n[18] = n[16]:coalesce(n[13])
n[19] = (p.y - n[8])
n[20] = n[1]:eq(J2)
n[21] = p.y:coalesce(n[8], 0)
n[22] = (n[21] - 3)
n[23] = q2:to_month()
n[24] = n[6]:coalesce(n[20])
n[25] = (p.y - p.y)
n[26] = n[23]:to_month()
n[27] = q:coalesce(n[23], D0)
n[28] = n[24]:or_(n[17])
n[29] = n[8]:gt(-1)
n[30] = p.e:choose(n[27], n[26])
n[31] = n[25]:coalesce(n[25], 0)
n[32] = (n[25] + n[31])
n[33] = P:case{{n[5], n[1]}, {n[24], n[30]}}
n[34] = n[29]:eq(n[29])
n[35] = P:case{{p.e, n[22]}, default = n[21]}
n[36] = (n[22] * 3)
n[37] = n[28]:and_(n[34])
n[38] = n[35]:gt(0)
n[39] = n[38]:eq(n[11])
n[40] = P:case{{n[38], q2}, {n[37], n[33]}}
n[41] = (n[36] + n[36])
n[42] = n[41]:gt(-1)
n[43] = n[39]:choose(n[25], n[41])
n[44] = n[18]:coalesce(n[42])
n[45] = n[27]:to_month()
n[46] = n[44]:coalesce(n[2])
n[47] = n[42]:eq(n[46])
n[48] = n[46]:or_(n[47])
n[49] = (n[8] - 1)
n[50] = n[48]:choose(n[23], n[45])
n[51] = n[31]:eq(n[32])
n[52] = (n[49] * 3)
n[53] = n[48]:or_(n[4])
n[54] = n[43]:coalesce(n[43], 0)
n[55] = P:case{{n[11], n[47]}, {n[53], n[48]}}
n[56] = P:case{{n[55], n[55]}, {n[9], n[55]}}
out.o1 = n[56]
out.o2 = n[54]
out.o3 = n[50]
out.o4 = n[18]
return out
