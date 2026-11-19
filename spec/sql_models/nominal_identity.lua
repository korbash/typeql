local tq = require('typeql')
local fixture = require('support')
local schema = tq.file_namespace('schema')
tq.use(schema, {only={'bot_type','comment'}})
local query = fixture.queries('nominal_identity')

local function catalog(name, id_type, properties, rows)
  return fixture.catalog(schema, 'sql.nominal_identity', name, id_type, properties, rows)
end

local User, user = catalog('User', tq.String, {}, {{id='shared'}})
local Bot, bot = catalog('Bot', tq.String, {bot_type=tq.String, comment=tq.String}, {
  {id='shared',bot_type='interactive',comment='Requests'},
})
local Actor = tq.one_of{User,Bot}
local actor = Actor.with_namespace(schema)
query('actors', Actor, {kind=actor.bot_type})
query('actor_values', Actor, {id=Actor:fact(), kind=actor.bot_type})
query('projected', tq.defined(actor.bot_type), {id=Actor:fact(), kind=actor.bot_type})

local Deal, deal = catalog('Deal', tq.Integer, {actor_id=tq.String | nil, variant=tq.String}, {
  {id=6,actor_id='shared',variant='user'},
  {id=7,actor_id='shared',variant='bot'},
  {id=8,variant='bot'},
})
local reference = Deal:case{
  {deal.variant:eq('user'), user.id:inverse(deal.actor_id)},
  {deal.variant:eq('bot'), bot.id:inverse(deal.actor_id)},
}
query('references', Deal, {
  id=deal.id, actor=reference, kind=reference.bot_type, comment=reference.comment,
  is_bot=reference:is(Bot), has_actor=reference:is_not(),
})
