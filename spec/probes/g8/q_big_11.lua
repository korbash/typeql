
local T, F = true, false
local m = tq.use("probe_pbx").build({
  {ID = 1, B = T, C = T, E = T, X = 2, Z = 2, G = 2, K = 2, D = "2026-01-02", D2 = "2026-01-01"},
  {ID = 2, B = T, C = T, E = F, K = 3, K2 = 1, D = "bad", D2 = "bad", Y = -2},
  {ID = 3, B = T, C = T, X = 3, Z = 1, G = 1, K = 4, K2 = 3, D = "bad", D2 = "2026-01-02", Y = 5},
  {ID = 4, B = T, C = F, E = T, X = 4, Z = 0, G = 2, K = 9, K2 = 2, D = "2026-01-02", Y = 0},
  {ID = 5, B = T, C = F, E = F, X = 0, Z = 2, D = "bad", D2 = "2026-01-03", Y = 3},
  {ID = 6, B = T, C = F, X = 5, G = 1, K = 1, K2 = 1, D = "bad", D2 = "bad"},
  {ID = 7, B = T, E = T, Z = 1, G = 3, K = 2, K2 = 3, D = "bad", D2 = "2026-01-01", Y = -2},
  {ID = 8, B = T, E = F, X = 7, Z = 0, K = 3, K2 = 2, D = "bad", D2 = "2026-01-05", Y = 5},
  {ID = 9, B = T, X = 1, Z = 2, G = 1, K = 4, D = "bad", D2 = "bad", Y = 0},
  {ID = 10, B = F, C = T, E = T, X = 2, G = 2, K = 9, K2 = 1, D = "2026-01-02", Y = 3},
  {ID = 11, B = F, C = T, E = F, Z = 1, K2 = 3, D = "bad", D2 = "bad"},
  {ID = 12, B = F, C = T, X = 3, Z = 0, G = 1, K = 1, K2 = 2, D = "bad", D2 = "bad", Y = -2},
  {ID = 13, B = F, C = F, E = T, X = 4, Z = 2, G = 2, K = 2, D = "2026-01-02", D2 = "2026-01-01", Y = 5},
  {ID = 14, B = F, C = F, E = F, X = 0, G = 3, K = 3, K2 = 1, D = "bad", D2 = "bad", Y = 0},
  {ID = 15, B = F, C = F, X = 5, Z = 1, G = 1, K = 4, K2 = 3, D = "bad", D2 = "2026-01-02", Y = 3},
  {ID = 16, B = F, E = T, Z = 0, G = 2, K = 9, K2 = 2, D = "bad"},
  {ID = 17, B = F, E = F, X = 7, Z = 2, D = "bad", D2 = "2026-01-03", Y = -2},
  {ID = 18, B = F, X = 1, G = 1, K = 1, K2 = 1, D = "bad", D2 = "2026-01-02", Y = 5},
  {ID = 19, C = T, E = T, X = 2, Z = 1, G = 2, K = 2, K2 = 3, D = "2026-01-02", D2 = "2026-01-01", Y = 0},
  {ID = 20, C = T, E = F, Z = 0, K = 3, K2 = 2, D = "bad", D2 = "bad", Y = 3},
  {ID = 21, C = T, X = 3, Z = 2, G = 3, K = 4, D = "bad", D2 = "bad"},
  {ID = 22, C = F, E = T, X = 4, G = 2, K = 9, K2 = 1, D = "2026-01-02", Y = -2},
  {ID = 23, C = F, E = F, X = 0, Z = 1, K2 = 3, D = "bad", D2 = "2026-01-03", Y = 5},
  {ID = 24, C = F, X = 5, Z = 0, G = 1, K = 1, K2 = 2, D = "bad", D2 = "bad", Y = 0},
  {ID = 25, E = T, Z = 2, G = 2, K = 2, D = "bad", D2 = "2026-01-01", Y = 3},
  {ID = 26, E = F, X = 7, K = 3, K2 = 1, D = "bad", D2 = "bad"},
  {ID = 27, X = 1, Z = 1, G = 1, K = 4, K2 = 3, D = "bad", D2 = "bad", Y = -2}})
local p, P, out, day = m.p, m.P, m.out, m.day
local n = {}
local q, q2 = p.d:to_date(), p.d2:to_date()
local J1, J2, J3, D0 = day("2026-01-01"), day("2026-01-02"), day("2026-01-03"), day("2000-01-01")
n[1] = p.c:choose(p.e, p.e)
n[2] = (p.x + p.x)
n[3] = n[1]:or_(p.e)
n[4] = n[3]:and_(p.c)
n[5] = P:case{{p.c, p.x}, default = p.y}
n[6] = (p.y + n[5])
n[7] = p.y:eq(p.x)
n[8] = n[7]:eq(p.e)
n[9] = n[8]:eq(n[7])
n[10] = q2:to_month()
n[11] = n[6]:gt(1)
n[12] = P:case{{n[11], q2}, {n[8], n[10]}}
n[13] = n[6]:gt(1)
n[14] = (n[6] + 3)
n[15] = n[12]:coalesce(q2, D0)
n[16] = n[12]:coalesce(n[15], D0)
n[17] = n[2]:gt(-1)
n[18] = n[8]:coalesce(n[8])
n[19] = P:case{{n[18], n[5]}, default = n[2]}
n[20] = n[16]:eq(J1)
n[21] = n[20]:or_(n[13])
n[22] = n[1]:choose(q, n[15])
n[23] = P:case{{n[3], n[22]}, {n[3], n[16]}}
n[24] = n[21]:choose(p.y, n[14])
n[25] = n[11]:coalesce(n[13])
n[26] = (n[19] * 2)
n[27] = (p.x + 3)
n[28] = n[25]:not_()
n[29] = n[8]:not_()
n[30] = n[20]:choose(n[20], n[29])
n[31] = n[20]:and_(n[21])
n[32] = n[12]:coalesce(n[23], D0)
n[33] = P:case{{n[30], n[2]}, default = n[19]}
n[34] = n[31]:choose(n[24], n[24])
n[35] = n[28]:not_()
n[36] = n[32]:eq(J2)
n[37] = n[28]:and_(n[30])
n[38] = (n[34] + n[33])
n[39] = n[37]:or_(n[36])
n[40] = n[34]:eq(n[24])
n[41] = n[23]:to_month()
n[42] = n[41]:coalesce(n[15], D0)
n[43] = n[35]:choose(n[31], n[40])
n[44] = n[33]:gt(-1)
n[45] = n[39]:choose(n[24], n[24])
n[46] = n[5]:gt(-1)
n[47] = n[32]:to_month()
n[48] = n[46]:and_(n[39])
n[49] = n[42]:to_month()
n[50] = n[45]:coalesce(n[38], 0)
n[51] = n[48]:choose(n[40], n[48])
n[52] = (n[33] - n[38])
n[53] = P:case{{n[48], n[51]}, {n[51], n[44]}, default = n[4]}
n[54] = n[53]:eq(n[8])
n[55] = n[51]:coalesce(n[1])
n[56] = n[54]:not_()
n[57] = n[32]:eq(J1)
n[58] = n[32]:eq(J3)
n[59] = n[56]:or_(n[4])
n[60] = p.e:choose(n[52], p.x)
n[61] = n[41]:coalesce(n[32], D0)
n[62] = n[58]:coalesce(n[55])
n[63] = P:case{{n[36], n[42]}, {n[58], n[61]}}
n[64] = n[61]:to_month()
out.o1 = n[62]
out.o2 = n[60]
out.o3 = n[64]
out.o4 = n[9]
return out
