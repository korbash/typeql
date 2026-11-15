-- step 5: retained physical/SQL fixture uses removed project/named-local/application syntax;
-- port its complete binding/query behavior through namespaces before re-enabling it.
-- Explicit verification for the executable examples, outside model construction.
local tq=require('typeql')
local M={}
function M.main(User,Bot,queries)
  assert(tq.is_subtype(Bot, User))
  assert(tq.is_subtype(User | User, User))
  assert(tq.is_subtype(tq.True | tq.False, tq.Bool))
  assert(tq.contains(tq.Bool, false))
  assert(tq.contains(tq.Null, tq.null))
  for _, name in ipairs { 'profiles', 'confirmed', 'sales', 'bots', 'inverse', 'membership', 'narrowed' } do
    local sql = tq.compile_sql(queries[name])
    assert(#sql > 0)
    if arg and arg[1] ~= '--check' then print('-- ' .. name .. '\n' .. sql .. '\n') end
  end
end
function M.builtins(Grid,Event,hour,next_hour,finer,next_month,work_twice,key,queries,names)
  local String,Number,Integer,Bool=tq.String,tq.Number,tq.Integer,tq.Bool
  local Time,Minute,Hour,Day,Week,Month,Year=tq.Time,tq.Minute,tq.Hour,tq.Day,tq.Week,tq.Month,tq.Year
  assert(tq.is_subtype(Integer,Number))
  assert(tq.contains(String,''))
  assert(tq.contains(Bool,false))
  assert(tq.contains(Integer,0) and not tq.contains(Integer,0.5))
  assert(tq.is_subtype(Year,Month) and tq.is_subtype(Month,Day))
  assert(tq.is_subtype(Day,Hour) and tq.is_subtype(Hour,Minute) and tq.is_subtype(Minute,Time))
  assert(not tq.is_subtype(Week,Month) and not tq.is_subtype(Month,Week))
  assert(tq.contains(Week & Month,tq.value(Time,'2026-06-01'))) -- Понедельник и начало месяца.
  assert(tq.contains(Grid,{country='DE',channel='email'}))
  assert(not tq.contains(Grid,{country='DE',channel='sms'}))
  assert(tq.type_of(hour)==Hour)
  assert(tq.type_of(hour:to_minute())==Hour) -- Уже выровнен: точность не теряется.
  assert(tq.type_of(next_hour)==Hour and tq.type_of(finer)==Minute)
  assert(tq.type_of(next_month)==Month)
  assert(tq.type_of(work_twice)==tq.Hours)
  assert(tq.is_subtype(tq.type_of(Event.optional_at:to_hour()),Hour | tq.Null))
  assert(tq.is_subtype(tq.type_of(key),Day * (Bool | tq.Null)))
  for _,name in ipairs(names) do
    local sql=tq.compile_sql(queries[name])
    if not arg or arg[1]~='--check' then print('-- '..name..'\n'..sql..'\n') end
  end
end
return M
