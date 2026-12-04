
local T, F = true, false
local m = tq.use("probe_pbx").build({
  {ID = 1, B = T, C = T, E = T, X = 2, Z = 2, G = 2, K = 2, D = "2026-01-02", D2 = "bad"},
  {ID = 2, B = T, C = T, E = F, K = 3, K2 = 1, D = "2026-01-03", D2 = "bad", Y = -2},
  {ID = 3, B = T, C = T, X = 3, Z = 1, G = 1, K = 4, K2 = 3, D2 = "bad", Y = 5},
  {ID = 4, B = T, C = F, E = T, X = 4, Z = 0, G = 2, K = 9, K2 = 2, D = "2026-01-02", Y = 0},
  {ID = 5, B = T, C = F, E = F, X = 0, Z = 2, D = "2026-01-05", D2 = "2026-01-03", Y = 3},
  {ID = 6, B = T, C = F, X = 5, G = 1, K = 1, K2 = 1, D = "2026-01-01", D2 = "2026-01-02"},
  {ID = 7, B = T, E = T, Z = 1, G = 3, K = 2, K2 = 3, D = "2026-01-02", D2 = "2026-01-01", Y = -2},
  {ID = 8, B = T, E = F, X = 7, Z = 0, K = 3, K2 = 2, D = "2026-01-03", D2 = "2026-01-05", Y = 5},
  {ID = 9, B = T, X = 1, Z = 2, G = 1, K = 4, D2 = "bad", Y = 0},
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
n[1] = P:case{{p.b, q}}
n[2] = P:case{{n[1]:eq(J1), q2}, {p.c, n[1]}}:coalesce(P:case{{p.b, q:to_month()}})
n[3] = P:case{{n[2]:eq(J1), q2}, {p.c, n[2]}}:coalesce(P:case{{p.b, q:to_month()}})
n[4] = P:case{{n[3]:eq(J1), q2}, {p.c, n[3]}}:coalesce(P:case{{p.b, q:to_month()}})
n[5] = P:case{{n[4]:eq(J1), q2}, {p.c, n[4]}}:coalesce(P:case{{p.b, q:to_month()}})
n[6] = P:case{{n[5]:eq(J1), q2}, {p.c, n[5]}}:coalesce(P:case{{p.b, q:to_month()}})
n[7] = P:case{{n[6]:eq(J1), q2}, {p.c, n[6]}}:coalesce(P:case{{p.b, q:to_month()}})
n[8] = P:case{{n[7]:eq(J1), q2}, {p.c, n[7]}}:coalesce(P:case{{p.b, q:to_month()}})
n[9] = P:case{{n[8]:eq(J1), q2}, {p.c, n[8]}}:coalesce(P:case{{p.b, q:to_month()}})
n[10] = P:case{{n[9]:eq(J1), q2}, {p.c, n[9]}}:coalesce(P:case{{p.b, q:to_month()}})
n[11] = P:case{{n[10]:eq(J1), q2}, {p.c, n[10]}}:coalesce(P:case{{p.b, q:to_month()}})
n[12] = P:case{{n[11]:eq(J1), q2}, {p.c, n[11]}}:coalesce(P:case{{p.b, q:to_month()}})
n[13] = P:case{{n[12]:eq(J1), q2}, {p.c, n[12]}}:coalesce(P:case{{p.b, q:to_month()}})
n[14] = P:case{{n[13]:eq(J1), q2}, {p.c, n[13]}}:coalesce(P:case{{p.b, q:to_month()}})
n[15] = P:case{{n[14]:eq(J1), q2}, {p.c, n[14]}}:coalesce(P:case{{p.b, q:to_month()}})
n[16] = P:case{{n[15]:eq(J1), q2}, {p.c, n[15]}}:coalesce(P:case{{p.b, q:to_month()}})
n[17] = P:case{{n[16]:eq(J1), q2}, {p.c, n[16]}}:coalesce(P:case{{p.b, q:to_month()}})
n[18] = P:case{{n[17]:eq(J1), q2}, {p.c, n[17]}}:coalesce(P:case{{p.b, q:to_month()}})
n[19] = P:case{{n[18]:eq(J1), q2}, {p.c, n[18]}}:coalesce(P:case{{p.b, q:to_month()}})
n[20] = P:case{{n[19]:eq(J1), q2}, {p.c, n[19]}}:coalesce(P:case{{p.b, q:to_month()}})
n[21] = P:case{{n[20]:eq(J1), q2}, {p.c, n[20]}}:coalesce(P:case{{p.b, q:to_month()}})
n[22] = P:case{{n[21]:eq(J1), q2}, {p.c, n[21]}}:coalesce(P:case{{p.b, q:to_month()}})
n[23] = P:case{{n[22]:eq(J1), q2}, {p.c, n[22]}}:coalesce(P:case{{p.b, q:to_month()}})
n[24] = P:case{{n[23]:eq(J1), q2}, {p.c, n[23]}}:coalesce(P:case{{p.b, q:to_month()}})
n[25] = P:case{{n[24]:eq(J1), q2}, {p.c, n[24]}}:coalesce(P:case{{p.b, q:to_month()}})
n[26] = P:case{{n[25]:eq(J1), q2}, {p.c, n[25]}}:coalesce(P:case{{p.b, q:to_month()}})
n[27] = P:case{{n[26]:eq(J1), q2}, {p.c, n[26]}}:coalesce(P:case{{p.b, q:to_month()}})
n[28] = P:case{{n[27]:eq(J1), q2}, {p.c, n[27]}}:coalesce(P:case{{p.b, q:to_month()}})
n[29] = P:case{{n[28]:eq(J1), q2}, {p.c, n[28]}}:coalesce(P:case{{p.b, q:to_month()}})
n[30] = P:case{{n[29]:eq(J1), q2}, {p.c, n[29]}}:coalesce(P:case{{p.b, q:to_month()}})
n[31] = P:case{{n[30]:eq(J1), q2}, {p.c, n[30]}}:coalesce(P:case{{p.b, q:to_month()}})
n[32] = P:case{{n[31]:eq(J1), q2}, {p.c, n[31]}}:coalesce(P:case{{p.b, q:to_month()}})
n[33] = P:case{{n[32]:eq(J1), q2}, {p.c, n[32]}}:coalesce(P:case{{p.b, q:to_month()}})
n[34] = P:case{{n[33]:eq(J1), q2}, {p.c, n[33]}}:coalesce(P:case{{p.b, q:to_month()}})
n[35] = P:case{{n[34]:eq(J1), q2}, {p.c, n[34]}}:coalesce(P:case{{p.b, q:to_month()}})
n[36] = P:case{{n[35]:eq(J1), q2}, {p.c, n[35]}}:coalesce(P:case{{p.b, q:to_month()}})
n[37] = P:case{{n[36]:eq(J1), q2}, {p.c, n[36]}}:coalesce(P:case{{p.b, q:to_month()}})
n[38] = P:case{{n[37]:eq(J1), q2}, {p.c, n[37]}}:coalesce(P:case{{p.b, q:to_month()}})
n[39] = P:case{{n[38]:eq(J1), q2}, {p.c, n[38]}}:coalesce(P:case{{p.b, q:to_month()}})
n[40] = P:case{{n[39]:eq(J1), q2}, {p.c, n[39]}}:coalesce(P:case{{p.b, q:to_month()}})
n[41] = P:case{{n[40]:eq(J1), q2}, {p.c, n[40]}}:coalesce(P:case{{p.b, q:to_month()}})
n[42] = P:case{{n[41]:eq(J1), q2}, {p.c, n[41]}}:coalesce(P:case{{p.b, q:to_month()}})
n[43] = P:case{{n[42]:eq(J1), q2}, {p.c, n[42]}}:coalesce(P:case{{p.b, q:to_month()}})
n[44] = P:case{{n[43]:eq(J1), q2}, {p.c, n[43]}}:coalesce(P:case{{p.b, q:to_month()}})
n[45] = P:case{{n[44]:eq(J1), q2}, {p.c, n[44]}}:coalesce(P:case{{p.b, q:to_month()}})
n[46] = P:case{{n[45]:eq(J1), q2}, {p.c, n[45]}}:coalesce(P:case{{p.b, q:to_month()}})
n[47] = P:case{{n[46]:eq(J1), q2}, {p.c, n[46]}}:coalesce(P:case{{p.b, q:to_month()}})
n[48] = P:case{{n[47]:eq(J1), q2}, {p.c, n[47]}}:coalesce(P:case{{p.b, q:to_month()}})
n[49] = P:case{{n[48]:eq(J1), q2}, {p.c, n[48]}}:coalesce(P:case{{p.b, q:to_month()}})
n[50] = P:case{{n[49]:eq(J1), q2}, {p.c, n[49]}}:coalesce(P:case{{p.b, q:to_month()}})
n[51] = P:case{{n[50]:eq(J1), q2}, {p.c, n[50]}}:coalesce(P:case{{p.b, q:to_month()}})
n[52] = P:case{{n[51]:eq(J1), q2}, {p.c, n[51]}}:coalesce(P:case{{p.b, q:to_month()}})
n[53] = P:case{{n[52]:eq(J1), q2}, {p.c, n[52]}}:coalesce(P:case{{p.b, q:to_month()}})
n[54] = P:case{{n[53]:eq(J1), q2}, {p.c, n[53]}}:coalesce(P:case{{p.b, q:to_month()}})
n[55] = P:case{{n[54]:eq(J1), q2}, {p.c, n[54]}}:coalesce(P:case{{p.b, q:to_month()}})
n[56] = P:case{{n[55]:eq(J1), q2}, {p.c, n[55]}}:coalesce(P:case{{p.b, q:to_month()}})
n[57] = P:case{{n[56]:eq(J1), q2}, {p.c, n[56]}}:coalesce(P:case{{p.b, q:to_month()}})
n[58] = P:case{{n[57]:eq(J1), q2}, {p.c, n[57]}}:coalesce(P:case{{p.b, q:to_month()}})
n[59] = P:case{{n[58]:eq(J1), q2}, {p.c, n[58]}}:coalesce(P:case{{p.b, q:to_month()}})
n[60] = P:case{{n[59]:eq(J1), q2}, {p.c, n[59]}}:coalesce(P:case{{p.b, q:to_month()}})
n[61] = P:case{{n[60]:eq(J1), q2}, {p.c, n[60]}}:coalesce(P:case{{p.b, q:to_month()}})
n[62] = P:case{{n[61]:eq(J1), q2}, {p.c, n[61]}}:coalesce(P:case{{p.b, q:to_month()}})
n[63] = P:case{{n[62]:eq(J1), q2}, {p.c, n[62]}}:coalesce(P:case{{p.b, q:to_month()}})
n[64] = P:case{{n[63]:eq(J1), q2}, {p.c, n[63]}}:coalesce(P:case{{p.b, q:to_month()}})
n[65] = P:case{{n[64]:eq(J1), q2}, {p.c, n[64]}}:coalesce(P:case{{p.b, q:to_month()}})
out.v = n[65]
return out
