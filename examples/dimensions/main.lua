-- step 5: retained physical/SQL fixture uses removed project/named-local/application syntax;
-- port its complete binding/query behavior through namespaces before re-enabling it.
package.path = './lua/?.lua;./lua/?/init.lua;./?.lua;' .. package.path
local tq = require('typeql')
local schema = require('examples.dimensions.schema')
local storage = require('examples.dimensions.storage')
local User, Bot, Deal = schema.User, schema.Bot, schema.Deal


-- Values retain null; a metric used as a dimension excludes only null.
local WithConfirmation = tq.defined(User.confirmed)
local profiles = tq.result('Profiles', {
  { 'id', User.id },
  { 'email', User.email },
  { 'registered', User.registration_date },
})
local confirmed_profiles = tq.result('Confirmation is present, including false', {
  { 'id', WithConfirmation.id },
  { 'confirmed', WithConfirmation.confirmed },
})
local revenue = Deal.amount:sum { by = Deal.buyer.email }
local by_email = tq.result('Sales by buyer email', {
  { 'email', revenue._1 },
  { 'revenue', revenue },
  { 'deals', Deal:count { by = Deal.buyer.email } },
})
local bots = tq.result('Bot specialization', { { 'name', Bot.name } })
local inverse = tq.result('Explicit inverse, including absent keys', {
  {'deal', storage.Deals.deal_id},
  {'email', schema.user_id:inverse(storage.Deals.buyer_id).email},
})
local membership = tq.result('Membership in a filtered dimension', {
  {'id', User.id}, {'present', tq.contains(WithConfirmation, User.id:as_type(User))},
  {'email_is_null', tq.contains(tq.type_of(nil), User.email)},
})
local OnlyBots = User:filter(User:in_(Bot))
local narrowed = tq.result('Narrowed domain and frozen computed metric', {
  {'id', OnlyBots.id}, {'name', OnlyBots.name}, {'upper_name', OnlyBots.upper_name},
})
local queries = { narrowed=narrowed, inverse=inverse, membership=membership, profiles = profiles, confirmed = confirmed_profiles, sales = by_email, bots = bots }
if ...==nil then require('examples.dimensions.verify').main(User,Bot,queries) end
return { schema = schema, storage = storage, queries = queries }
