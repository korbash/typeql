-- Literal catalogs are physical inputs. The logical schema and every decoder
-- remain explicit; repeated inputs become set members through a grouped key.
local tq=require('typeql')
local objects=require('examples.dimensions.builtin_schema')
local ns=tq.namespace('builtin_schema')
tq.use(ns)
local function catalog(name,values)
  local dimension=objects[name];local schema=dimension:with_namespace(ns)
  local rows={};for _,value in ipairs(values) do rows[#rows+1]={value=value} end
  local source=tq.catalog{schema=schema,rows=rows}
  local decoded=tq.file_namespace(name)
  schema:from(source,function(read)
    local raw=read:with_namespace(source.columns)
    local grouped=raw.value:image{'value'}
    decoded:with_fields_in(decoded).Values=grouped
    return decoded.Values:with_namespace(decoded)
  end,{identity='value'})
  return dimension
end
local Europe=catalog('Europe',{'DE','FR','DE'})
local Asia=catalog('Asia',{'JP','SG'})
local Channels=catalog('Channels',{'email','bot'})
local Countries=tq.one_of{Europe,Asia}
local shared=Countries:filter(Countries:is(Europe))
local outside=Countries:filter(Countries:is(Europe):not_())
local combined=tq.namespace('builtin_countries')
Countries.value=Countries:case{
  {Countries:is(Europe),Europe:with_namespace(ns).value},{Countries:is(Asia),Asia:with_namespace(ns).value},
}
combined:with_fields_in(combined).Countries=Countries
Countries=combined.Countries
tq.use(combined)
local Grid=tq.product{country=Countries,channel=Channels}
local CountryPairs=tq.product{origin=Europe,destination=Europe}
local Nested=tq.product{market=tq.product{country=Europe,channel=Channels},asia=Asia}
local Event=objects.Event;local event=Event:with_namespace(ns)
local physical=tq.namespace('builtin_storage');local stored=Event:with_namespace(physical)
stored.id=event.id;stored.label=event.label;stored.amount=event.amount;stored.active=event.active
stored.happened_at=event.at;stored.work_seconds=event.work;stored.optional_at=event.optional_at
local Events=stored:materialized_as{database='DEFAULT',table='Events'}
local decoded=tq.file_namespace('events')
event:from(Events,function(read)
  local raw=read:with_namespace(Events.columns);local out=read:with_namespace(decoded)
  out.id=raw.id;out.label=raw.label;out.amount=raw.amount;out.active=raw.active
  out.at=raw.happened_at;out.work=raw.work_seconds;out.optional_at=raw.optional_at
  return out
end,{identity='id'})
local exports=tq.namespace('builtin_queries')
exports.countries=Countries
local countries=exports.countries:with_namespace(tq.namespace('builtin_query.countries'));countries.country=Countries:with_namespace(combined).value
exports.shared=shared
local common=exports.shared:with_namespace(tq.namespace('builtin_query.shared'));common.country=Europe:with_namespace(ns).value
exports.outside=outside
local other=exports.outside:with_namespace(tq.namespace('builtin_query.outside'));other.country=Asia:with_namespace(ns).value
exports:with_fields_in(tq.file_namespace('grid_roles')).grid=Grid
local grid=exports.grid:with_namespace(tq.namespace('builtin_query.grid'));grid.country=Grid.country.value;grid.channel=Grid.channel.value
exports:with_fields_in(tq.file_namespace('pair_roles')).self_product=CountryPairs
local pair_projection=exports.self_product:with_namespace(tq.namespace('builtin_query.self_product'));pair_projection.a=CountryPairs.origin.value;pair_projection.b=CountryPairs.destination.value
exports:with_fields_in(tq.file_namespace('nested_roles')).nested=Nested
local nested=exports.nested:with_namespace(tq.namespace('builtin_query.nested'));nested.country=Nested.market.country.value;nested.channel=Nested.market.channel.value;nested.asia=Nested.asia.value
exports.values=Event
local values=exports.values:with_namespace(tq.namespace('builtin_query.values'))
values.id=event.id;values.upper=event.label:strip():upper();values.rounded=event.amount:floor();values.next_id=event.id+1;values.active=event.active
local hour=event.at:to_hour();local day=event.at:to_day()
exports.temporal=Event
local temporal=exports.temporal:with_namespace(tq.namespace('builtin_query.temporal'))
temporal.id=event.id;temporal.second=event.at:to_second();temporal.minute=event.at:to_minute();temporal.hour=hour;temporal.day=day
temporal.week=event.at:to_week();temporal.month=event.at:to_month();temporal.quarter=event.at:to_quarter();temporal.year=event.at:to_year()
temporal.next_hour=hour+tq.hours(1);temporal.finer=hour+tq.minutes(1);temporal.next_month=event.at:to_month()+tq.months(1)
temporal.work_seconds=(event.work+event.work):in_seconds();temporal.elapsed_seconds=((hour+tq.hours(1))-hour):in_seconds()
temporal.optional_hour=event.optional_at:to_hour();temporal.aligned_hour=event.at:is(tq.Hour)
local observed=Event:filter(event.active:is_not()):with_namespace(ns)
local key=tq.tuple{day=observed.at:to_day(),active=observed.active}
local Daily=key:image()
Daily.total=observed.amount:sum{by=key}
Daily.count=observed:count{by=key}
exports:with_fields_in(tq.namespace('builtin_query.daily')).daily=Daily
return values
