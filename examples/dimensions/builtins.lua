-- step 5: retained physical/SQL fixture uses removed project/named-local/application syntax;
-- port its complete binding/query behavior through namespaces before re-enabling it.
-- Полный пример встроенных типов, множеств и точности времени.
package.path='./lua/?.lua;./lua/?/init.lua;./?.lua;'..package.path
local tq=require('typeql')
local p=tq.project{name='builtin_types'}

-- Определения самих типов находятся в typeql/dimensions/builtins.lua.
local String, Number, Integer, Bool = tq.String, tq.Number, tq.Integer, tq.Bool
local Time, Minute, Hour, Day, Week, Month, Year = tq.Time, tq.Minute, tq.Hour, tq.Day, tq.Week, tq.Month, tq.Year

-- Значения множества уникальны; null автоматически исключается.
local Europe=p:values('Europe',String,{'DE','FR','DE',tq.null})
local Asia=p:values('Asia',String,{'JP','SG'})
local Countries=Europe | Asia
local Shared=Countries & Europe
local OutsideEurope=Countries & ~Europe
local Channels=p:values('Channels',String,{'email','bot'})
local Grid=tq.product{country=Countries,channel=Channels} -- В SQL это настоящий CROSS JOIN.
local CountryPairs=tq.product{origin=Europe,destination=Europe}
local Nested=tq.product{market=tq.product{country=Europe,channel=Channels},asia=Asia}

-- Виртуальная схема не зависит от хранения и не содержит аннотаций LuaLS.
local Event=p:dimension('Event',Integer)
local id=p:metric(Event,'id',Integer,{inverse=true})
local label=p:metric(Event,'label',String)
local amount=p:metric(Event,'amount',Number)
local active=p:metric(Event,'active',Bool | tq.Null)
local at=p:metric(Event,'at',Time)
local work=p:metric(Event,'work',tq.Hours)
local optional_at=p:metric(Event,'optional_at',Time | tq.Null)
Event:from(p:table('Events',{
  id=Event.id,label=Event.label,amount=Event.amount,active=Event.active,
  happened_at=Event.at,work_seconds=Event.work,optional_at=Event.optional_at,
}))

local second=Event.at:to_second()
local quarter=Event.at:to_quarter()
local minute=Event.at:to_minute()
local hour=Event.at:to_hour()
local day=Event.at:to_day()
local week=Event.at:to_week()
local month=Event.at:to_month()
local year=Event.at:to_year()
local next_hour=hour+tq.hours(1)
local finer=hour+tq.minutes(1)
local next_month=month+tq.months(1)
local work_twice=Event.work+Event.work
local elapsed=(next_hour-hour):in_seconds()

-- Произведение типов также описывает многокомпонентный ключ группировки.
local key=tq.pair(day,Event.active)
local daily_amount=Event.amount:sum{by=key}
local queries={
  countries=tq.result('Объединение без дублей',{country=Countries.value}),
  shared=tq.result('Пересечение',{country=Shared.value}),
  outside=tq.result('Разность',{country=OutsideEurope.value}),
  grid=tq.result('Страна × канал',{country=Grid.country,channel=Grid.channel}),
  self_product=tq.result('Множество × само себя',{a=CountryPairs.origin,b=CountryPairs.destination}),
  nested=tq.result('Вложенное произведение',{country=Nested.market.country,channel=Nested.market.channel,asia=Nested.asia}),
  values=tq.result('Строки, числа и bool',{
    id=Event.id,upper=Event.label:strip():upper(),rounded=Event.amount:floor(),
    next_id=Event.id+1,active=Event.active,
  }),
  temporal=tq.result('UTC, округления и арифметика времени',{
    id=Event.id,second=second,minute=minute,hour=hour,day=day,week=week,month=month,quarter=quarter,year=year,
    next_hour=next_hour,finer=finer,next_month=next_month,
    work_seconds=work_twice:in_seconds(),elapsed_seconds=elapsed,
    optional_hour=Event.optional_at:to_hour(),aligned_hour=Event.at:in_(Hour),
  }),
  daily=tq.result('Сумма по дню и флагу: false включён, null исключён',{
    day=daily_amount._1,active=daily_amount._2,total=daily_amount,count=Event:count{by=key},
  }),
}
local names={};for name in pairs(queries) do names[#names+1]=name end;table.sort(names)
if ...==nil then require('examples.dimensions.verify').builtins(Grid,Event,hour,next_hour,finer,next_month,work_twice,key,queries,names) end
return {project=p,Event=Event,queries=queries,names=names}
