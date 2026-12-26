-- A primary history with a declared branch of errors, its stored states and
-- the stored snapshot of its current facts. `family(n)` builds the family
-- with n payload fields; the reason of an error names its first absent field.
-- With `gone` the branch of deleted states has n formulas of its own.
local s = tq.namespace("history_errors")
local f = tq.namespace("history_errors_fields")
local dwh = tq.namespace("history_errors_storage")
s.family = function(n, gone)
  local State = tq.history{id = tq.Integer, revision = tq.Integer}
  local First, Second, Bad = State(1), State(2), State("error")
  local names, missing = {}, {}
  for i = 1, n do
    names[i] = "F" .. i
    First:with_namespace(f):declare(names[i], tq.Integer)
    Second:with_namespace(f):declare(names[i], tq.Integer)
    Bad:with_namespace(f):declare(names[i], tq.Integer | nil)
    missing[i] = {Bad:with_namespace(f)[names[i]]:is(), "missing_f" .. i}
  end
  missing.default = "invalid_document"
  Bad.error_reason = Bad:case(missing)
  local Deleted = State("deleted")
  if gone then
    -- Formulas of the branch of deleted states, one for each field.
    for i = 1, n do Deleted["G" .. i] = i end
  end
  s:with_fields_in(f).Past = tq.one_of{First, Second, Bad, Deleted}
  local H = s.Past:with_namespace(f)
  -- Key 1 is live, key 2 ends in an error without F1, key 3 is deleted,
  -- key 4 had an error and is live again, key 5 is an error with every field.
  local states = {
    {ID = 1, REVISION = 1, VERSION = 1},
    {ID = 2, REVISION = 1, VERSION = 1},
    {ID = 2, REVISION = 2, VERSION = -2},
    {ID = 3, REVISION = 1, VERSION = 1},
    {ID = 3, REVISION = 2},
    {ID = 4, REVISION = 1, VERSION = -2},
    {ID = 4, REVISION = 2, VERSION = 2},
    {ID = 5, REVISION = 1, VERSION = -2}}
  for row, state in ipairs(states) do
    state.GENERATION, state.BATCH = "g", row
    if state.VERSION then
      for i, name in ipairs(names) do state[name] = row * 10 + i end
    end
  end
  states[3].F1 = nil
  states[6].F2 = nil
  local t = tq.catalog{schema = s.Past, rows = states}
  t.ID = H.key.id.key[1]
  t.REVISION = H.revision
  t.VERSION = H.version
  t.GENERATION = H.batch:with_namespace(f).generation
  t.BATCH = H.batch:with_namespace(f).batch_id
  for _, name in ipairs(names) do t[name] = H[name] end
  dwh.STATES = t
  s:with_fields_in(f).Errors = s.Past:filter(s.Past:is(Bad))
  if gone then s:with_fields_in(f).Gone = s.Past:filter(s.Past:is(Deleted)) end
  -- The keys whose latest state is an error. They are not current facts.
  local known = s.Past:known()
  local failed = known:filter(known.latest:is(Bad))
  failed.error_reason = known.latest:with_namespace(f).error_reason
  s:with_fields_in(f).Failed = failed
  s:with_fields_in(f).Now = s.Past:current()
  local live = s.Now:with_namespace(f)
  local current = {}
  for _, row in ipairs{1, 7} do
    current[#current + 1] = {ID = states[row].ID, VERSION = states[row].VERSION}
    for _, name in ipairs(names) do current[#current][name] = states[row][name] end
  end
  local c = tq.catalog{schema = s.Now, rows = current}
  c.ID = live.id.key[1]
  c.VERSION = live.version
  for _, name in ipairs(names) do c[name] = live[name] end
  dwh.CURRENT = c
end
