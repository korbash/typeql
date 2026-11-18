-- A file returns a dimension. Each query is an exact population with its own
-- ordinary namespace of output metrics; no report/model object is constructed.
local tq=require('typeql')
local schema=require('examples.dimensions.schema')
require('examples.dimensions.storage')
tq.use('core');tq.use('bots')
local core,bots=tq.namespace('core'),tq.namespace('bots')
local User,Bot,Deal=schema.User,schema.Bot,schema.Deal
local user,deal=User.with_namespace(core),Deal.with_namespace(core)
local exports=tq.namespace('dimension_queries')
local function query(name,dimension)
  exports[name]=dimension
  return dimension.with_namespace(tq.namespace('dimension_query.'..name))
end
local profiles=query('profiles',User)
profiles.id=user.id;profiles.email=user.email;profiles.registered=user.registration_date
local WithConfirmation=tq.defined(user.confirmed)
local confirmed=query('confirmed',WithConfirmation)
confirmed.id=user.id;confirmed.confirmed=user.confirmed
local revenue=deal.amount:sum{by=deal.buyer.email}
local Sales=tq.defined(revenue)
local sales=query('sales',Sales)
sales.email=Sales:fact();sales.revenue=revenue;sales.deals=Deal:count{by=deal.buyer.email}
local bot_rows=query('bots',Bot)
bot_rows.name=Bot.with_namespace(bots).name
local related=query('inverse',Deal)
related.deal=deal.id;related.email=deal.buyer.email
local membership=query('membership',User)
membership.id=user.id;membership.present=User:fact():is(WithConfirmation);membership.email_is_null=user.email:is()
local OnlyBots=User:filter(User:fact():is(Bot))
local narrowed=query('narrowed',OnlyBots)
narrowed.id=user.id;narrowed.name=Bot.with_namespace(bots).name;narrowed.upper_name=Bot.with_namespace(bots).upper_name
return profiles
