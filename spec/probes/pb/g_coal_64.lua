
local T, F = true, false
local m = tq.use("probe_pbx").build({
  {ID = 1, B = T, C = T, E = T, X = 2, Z = 2, G = 2, K = 2, D = "2026-01-02", D2 = "2026-01-01"},
  {ID = 2, B = T, C = T, E = F, K = 3, K2 = 1, D = "2026-01-03", D2 = "2026-01-05", Y = -2},
  {ID = 3, B = T, C = T, X = 3, Z = 1, G = 1, K = 4, K2 = 3, D2 = "2026-01-02", Y = 5},
  {ID = 4, B = T, C = F, E = T, X = 4, Z = 0, G = 2, K = 9, K2 = 2, D = "2026-01-02", Y = 0},
  {ID = 5, B = T, C = F, E = F, X = 0, Z = 2, D = "2026-01-05", D2 = "2026-01-03", Y = 3},
  {ID = 6, B = T, C = F, X = 5, G = 1, K = 1, K2 = 1, D = "2026-01-01", D2 = "2026-01-02"},
  {ID = 7, B = T, E = T, Z = 1, G = 3, K = 2, K2 = 3, D = "2026-01-02", D2 = "2026-01-01", Y = -2},
  {ID = 8, B = T, E = F, X = 7, Z = 0, K = 3, K2 = 2, D = "2026-01-03", D2 = "2026-01-05", Y = 5},
  {ID = 9, B = T, X = 1, Z = 2, G = 1, K = 4, D2 = "2026-01-02", Y = 0},
  {ID = 10, B = F, C = T, E = T, X = 2, G = 2, K = 9, K2 = 1, D = "2026-01-02", Y = 3},
  {ID = 11, B = F, C = T, E = F, Z = 1, K2 = 3, D = "2026-01-05", D2 = "2026-01-03"},
  {ID = 12, B = F, C = T, X = 3, Z = 0, G = 1, K = 1, K2 = 2, D = "2026-01-01", D2 = "2026-01-02", Y = -2},
  {ID = 13, B = F, C = F, E = T, X = 4, Z = 2, G = 2, K = 2, D = "2026-01-02", D2 = "2026-01-01", Y = 5},
  {ID = 14, B = F, C = F, E = F, X = 0, G = 3, K = 3, K2 = 1, D = "2026-01-03", D2 = "2026-01-05", Y = 0},
  {ID = 15, B = F, C = F, X = 5, Z = 1, G = 1, K = 4, K2 = 3, D2 = "2026-01-02", Y = 3},
  {ID = 16, B = F, E = T, Z = 0, G = 2, K = 9, K2 = 2, D = "2026-01-02"},
  {ID = 17, B = F, E = F, X = 7, Z = 2, D = "2026-01-05", D2 = "2026-01-03", Y = -2},
  {ID = 18, B = F, X = 1, G = 1, K = 1, K2 = 1, D = "2026-01-01", D2 = "2026-01-02", Y = 5},
  {ID = 19, C = T, E = T, X = 2, Z = 1, G = 2, K = 2, K2 = 3, D = "2026-01-02", D2 = "2026-01-01", Y = 0},
  {ID = 20, C = T, E = F, Z = 0, K = 3, K2 = 2, D = "2026-01-03", D2 = "2026-01-05", Y = 3},
  {ID = 21, C = T, X = 3, Z = 2, G = 3, K = 4, D2 = "2026-01-02"},
  {ID = 22, C = F, E = T, X = 4, G = 2, K = 9, K2 = 1, D = "2026-01-02", Y = -2},
  {ID = 23, C = F, E = F, X = 0, Z = 1, K2 = 3, D = "2026-01-05", D2 = "2026-01-03", Y = 5},
  {ID = 24, C = F, X = 5, Z = 0, G = 1, K = 1, K2 = 2, D = "2026-01-01", D2 = "2026-01-02", Y = 0},
  {ID = 25, E = T, Z = 2, G = 2, K = 2, D = "2026-01-02", D2 = "2026-01-01", Y = 3},
  {ID = 26, E = F, X = 7, K = 3, K2 = 1, D = "2026-01-03", D2 = "2026-01-05"},
  {ID = 27, X = 1, Z = 1, G = 1, K = 4, K2 = 3, D2 = "2026-01-02", Y = -2}})
local p, P, out, day = m.p, m.P, m.out, m.day
local n = {}
local q, q2 = p.d:to_date(), p.d2:to_date()
local J1, J2, J3, D0 = day("2026-01-01"), day("2026-01-02"), day("2026-01-03"), day("2000-01-01")
n[1] = P:case{{p.x:gt(0), p.x}}:coalesce((p.x + 1), 0)
n[2] = P:case{{n[1]:gt(0), n[1]}}:coalesce((n[1] + 1), 0)
n[3] = P:case{{n[2]:gt(0), n[2]}}:coalesce((n[2] + 1), 0)
n[4] = P:case{{n[3]:gt(0), n[3]}}:coalesce((n[3] + 1), 0)
n[5] = P:case{{n[4]:gt(0), n[4]}}:coalesce((n[4] + 1), 0)
n[6] = P:case{{n[5]:gt(0), n[5]}}:coalesce((n[5] + 1), 0)
n[7] = P:case{{n[6]:gt(0), n[6]}}:coalesce((n[6] + 1), 0)
n[8] = P:case{{n[7]:gt(0), n[7]}}:coalesce((n[7] + 1), 0)
n[9] = P:case{{n[8]:gt(0), n[8]}}:coalesce((n[8] + 1), 0)
n[10] = P:case{{n[9]:gt(0), n[9]}}:coalesce((n[9] + 1), 0)
n[11] = P:case{{n[10]:gt(0), n[10]}}:coalesce((n[10] + 1), 0)
n[12] = P:case{{n[11]:gt(0), n[11]}}:coalesce((n[11] + 1), 0)
n[13] = P:case{{n[12]:gt(0), n[12]}}:coalesce((n[12] + 1), 0)
n[14] = P:case{{n[13]:gt(0), n[13]}}:coalesce((n[13] + 1), 0)
n[15] = P:case{{n[14]:gt(0), n[14]}}:coalesce((n[14] + 1), 0)
n[16] = P:case{{n[15]:gt(0), n[15]}}:coalesce((n[15] + 1), 0)
n[17] = P:case{{n[16]:gt(0), n[16]}}:coalesce((n[16] + 1), 0)
n[18] = P:case{{n[17]:gt(0), n[17]}}:coalesce((n[17] + 1), 0)
n[19] = P:case{{n[18]:gt(0), n[18]}}:coalesce((n[18] + 1), 0)
n[20] = P:case{{n[19]:gt(0), n[19]}}:coalesce((n[19] + 1), 0)
n[21] = P:case{{n[20]:gt(0), n[20]}}:coalesce((n[20] + 1), 0)
n[22] = P:case{{n[21]:gt(0), n[21]}}:coalesce((n[21] + 1), 0)
n[23] = P:case{{n[22]:gt(0), n[22]}}:coalesce((n[22] + 1), 0)
n[24] = P:case{{n[23]:gt(0), n[23]}}:coalesce((n[23] + 1), 0)
n[25] = P:case{{n[24]:gt(0), n[24]}}:coalesce((n[24] + 1), 0)
n[26] = P:case{{n[25]:gt(0), n[25]}}:coalesce((n[25] + 1), 0)
n[27] = P:case{{n[26]:gt(0), n[26]}}:coalesce((n[26] + 1), 0)
n[28] = P:case{{n[27]:gt(0), n[27]}}:coalesce((n[27] + 1), 0)
n[29] = P:case{{n[28]:gt(0), n[28]}}:coalesce((n[28] + 1), 0)
n[30] = P:case{{n[29]:gt(0), n[29]}}:coalesce((n[29] + 1), 0)
n[31] = P:case{{n[30]:gt(0), n[30]}}:coalesce((n[30] + 1), 0)
n[32] = P:case{{n[31]:gt(0), n[31]}}:coalesce((n[31] + 1), 0)
n[33] = P:case{{n[32]:gt(0), n[32]}}:coalesce((n[32] + 1), 0)
n[34] = P:case{{n[33]:gt(0), n[33]}}:coalesce((n[33] + 1), 0)
n[35] = P:case{{n[34]:gt(0), n[34]}}:coalesce((n[34] + 1), 0)
n[36] = P:case{{n[35]:gt(0), n[35]}}:coalesce((n[35] + 1), 0)
n[37] = P:case{{n[36]:gt(0), n[36]}}:coalesce((n[36] + 1), 0)
n[38] = P:case{{n[37]:gt(0), n[37]}}:coalesce((n[37] + 1), 0)
n[39] = P:case{{n[38]:gt(0), n[38]}}:coalesce((n[38] + 1), 0)
n[40] = P:case{{n[39]:gt(0), n[39]}}:coalesce((n[39] + 1), 0)
n[41] = P:case{{n[40]:gt(0), n[40]}}:coalesce((n[40] + 1), 0)
n[42] = P:case{{n[41]:gt(0), n[41]}}:coalesce((n[41] + 1), 0)
n[43] = P:case{{n[42]:gt(0), n[42]}}:coalesce((n[42] + 1), 0)
n[44] = P:case{{n[43]:gt(0), n[43]}}:coalesce((n[43] + 1), 0)
n[45] = P:case{{n[44]:gt(0), n[44]}}:coalesce((n[44] + 1), 0)
n[46] = P:case{{n[45]:gt(0), n[45]}}:coalesce((n[45] + 1), 0)
n[47] = P:case{{n[46]:gt(0), n[46]}}:coalesce((n[46] + 1), 0)
n[48] = P:case{{n[47]:gt(0), n[47]}}:coalesce((n[47] + 1), 0)
n[49] = P:case{{n[48]:gt(0), n[48]}}:coalesce((n[48] + 1), 0)
n[50] = P:case{{n[49]:gt(0), n[49]}}:coalesce((n[49] + 1), 0)
n[51] = P:case{{n[50]:gt(0), n[50]}}:coalesce((n[50] + 1), 0)
n[52] = P:case{{n[51]:gt(0), n[51]}}:coalesce((n[51] + 1), 0)
n[53] = P:case{{n[52]:gt(0), n[52]}}:coalesce((n[52] + 1), 0)
n[54] = P:case{{n[53]:gt(0), n[53]}}:coalesce((n[53] + 1), 0)
n[55] = P:case{{n[54]:gt(0), n[54]}}:coalesce((n[54] + 1), 0)
n[56] = P:case{{n[55]:gt(0), n[55]}}:coalesce((n[55] + 1), 0)
n[57] = P:case{{n[56]:gt(0), n[56]}}:coalesce((n[56] + 1), 0)
n[58] = P:case{{n[57]:gt(0), n[57]}}:coalesce((n[57] + 1), 0)
n[59] = P:case{{n[58]:gt(0), n[58]}}:coalesce((n[58] + 1), 0)
n[60] = P:case{{n[59]:gt(0), n[59]}}:coalesce((n[59] + 1), 0)
n[61] = P:case{{n[60]:gt(0), n[60]}}:coalesce((n[60] + 1), 0)
n[62] = P:case{{n[61]:gt(0), n[61]}}:coalesce((n[61] + 1), 0)
n[63] = P:case{{n[62]:gt(0), n[62]}}:coalesce((n[62] + 1), 0)
n[64] = P:case{{n[63]:gt(0), n[63]}}:coalesce((n[63] + 1), 0)
out.v = n[64]
return out
