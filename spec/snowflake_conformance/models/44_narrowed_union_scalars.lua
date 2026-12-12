
local model = tq.namespace("model")
tq.use(model)
local tables = tq.namespace("tables")
model.Row = tq.dimension()
local row = model.Row:with_namespace(model)
local native = tq.String | tq.Integer
row:declare("ref", tq.product{branch = tq.String, native = native}, {inverse = true})
row:declare("label", tq.String, {inverse = true})
local data = tq.catalog{schema = model.Row, rows = {
  {BRANCH = "text", ID = " Alpha ", LABEL = "first"},
  {BRANCH = "number", ID = 8, LABEL = "second"},
}}
data.BRANCH, data.ID, data.LABEL = row.ref.branch, row.ref.native, row.label
tables.ROWS = data
row:require_storage{from = {tables.ROWS}}

model.Game = tq.dimension()
local game = model.Game:with_namespace(model)
game:declare("id", tq.Integer, {inverse = true})
local games = tq.catalog{schema = model.Game, rows = {{ID = 7}}}
games.ID = game.id
tables.GAMES = games
game:require_storage{from = {tables.GAMES}}

local key = tq.tuple{code = row.label, game = row.ref.native}
model:with_fields_in(model).Observed = key:image()
local observed = model.Observed:with_namespace(model)
local value = observed.game
local text = observed:case{{value:is(tq.String), value:as_type(tq.String)}}
local id = observed:case{{text:strip():lower():eq("alpha"), 7}}
local source = row.label:inverse(observed.code)
local field = source.ref.native
local output = model.Observed:with_namespace(tq.file_namespace("output"))
output.label = observed.code
output.game_id = game.id:inverse(id).id
output.upper = observed:case{{field:is(tq.String), field:strip():upper() .. "!"}}
output.increment = observed:case{{value:is(tq.Integer), value + 1}}
return output
