-- Two independent histories with the same composite key and orders that
-- name an object of either. Equal keys of the two families are different
-- facts: (Stock, ("east", 1)) is not (Part, ("east", 1)).
local s = tq.namespace("union_keys")
local dwh = tq.namespace("union_keys_storage")
tq.use(s)
tq.set_default_namespace(s)

local function family(name, rows)
  local State = tq.history{id = tq.product{shop = tq.String, sku = tq.Integer}, revision = tq.Integer}
  local Live = State(1)
  Live:declare("price", tq.Integer)
  s[name .. "States"] = tq.one_of{Live, State("deleted")}
  local H = s[name .. "States"]
  local t = tq.catalog{schema = H, rows = rows}
  t.SHOP = H.key.id.key.shop
  t.SKU = H.key.id.key.sku
  t.REVISION = H.revision
  t.VERSION = H.version
  t.PRICE = H.price
  dwh[name:upper() .. "_STATES"] = t
  s[name .. "Key"] = H:known()
  s[name] = H:current()
end
family("Stock", {
  {SHOP = "east", SKU = 1, REVISION = 1, VERSION = 1, PRICE = 10},
  {SHOP = "east", SKU = 2, REVISION = 1, VERSION = 1, PRICE = 20},
  {SHOP = "east", SKU = 2, REVISION = 2},
  {SHOP = "west", SKU = 1, REVISION = 1, VERSION = 1, PRICE = 30},
  {SHOP = "west", SKU = 1, REVISION = 2, VERSION = 1, PRICE = 35}})
family("Part", {
  {SHOP = "east", SKU = 1, REVISION = 1, VERSION = 1, PRICE = 100},
  {SHOP = "east", SKU = 2, REVISION = 1, VERSION = 1, PRICE = 200},
  {SHOP = "north", SKU = 7, REVISION = 1, VERSION = 1, PRICE = 700}})

-- An order names an object of one family or of the other, or nothing.
s.Order = tq.dimension{key = tq.Integer}
local Order = s.Order
Order:declare("stock", s.StockKey | nil)
Order:declare("part", s.PartKey | nil)
Order:declare("qty", tq.Integer)
local t = tq.catalog{schema = Order, rows = {
  {ID = 1, STOCK_SHOP = "east", STOCK_SKU = 1, QTY = 1},
  {ID = 2, PART_SHOP = "east", PART_SKU = 1, QTY = 2},
  {ID = 3, STOCK_SHOP = "east", STOCK_SKU = 1, QTY = 3},
  {ID = 4, PART_SHOP = "east", PART_SKU = 2, QTY = 4},
  {ID = 5, STOCK_SHOP = "east", STOCK_SKU = 2, QTY = 5},
  {ID = 6, QTY = 6},
  {ID = 7, STOCK_SHOP = "west", STOCK_SKU = 1, QTY = 7},
  {ID = 8, PART_SHOP = "east", PART_SKU = 1, QTY = 8}}}
t.ID = Order.id.key[1]
t.STOCK_SHOP = Order.stock.id.key.shop
t.STOCK_SKU = Order.stock.id.key.sku
t.PART_SHOP = Order.part.id.key.shop
t.PART_SKU = Order.part.id.key.sku
t.QTY = Order.qty
dwh.ORDERS = t
Order.item = Order.stock:is_not():choose(Order.stock, Order.part)
s.Shelf = tq.one_of{s.Stock, s.Part}

-- An audit names one state of either history: its key has three components.
s.Audit = tq.dimension{key = tq.Integer}
local Audit = s.Audit
Audit:declare("stock", s.StockStates | nil)
Audit:declare("part", s.PartStates | nil)
local a = tq.catalog{schema = Audit, rows = {
  {ID = 1, STOCK_SHOP = "west", STOCK_SKU = 1, STOCK_REV = 1},
  {ID = 2, STOCK_SHOP = "west", STOCK_SKU = 1, STOCK_REV = 2},
  {ID = 3, PART_SHOP = "east", PART_SKU = 2, PART_REV = 1},
  {ID = 4, PART_SHOP = "east", PART_SKU = 1, PART_REV = 1},
  {ID = 5, STOCK_SHOP = "east", STOCK_SKU = 1, STOCK_REV = 1},
  {ID = 6, STOCK_SHOP = "east", STOCK_SKU = 2, STOCK_REV = 2},
  {ID = 7},
  {ID = 8, STOCK_SHOP = "east", STOCK_SKU = 1, STOCK_REV = 1}}}
a.ID = Audit.id.key[1]
a.STOCK_SHOP = Audit.stock.key.id.key.shop
a.STOCK_SKU = Audit.stock.key.id.key.sku
a.STOCK_REV = Audit.stock.revision
a.PART_SHOP = Audit.part.key.id.key.shop
a.PART_SKU = Audit.part.key.id.key.sku
a.PART_REV = Audit.part.revision
dwh.AUDITS = a
Audit.seen = Audit.stock:is_not():choose(Audit.stock, Audit.part)

-- Moves are a history themselves: a current move names an object of either
-- family. Move 1 changed the family and move 4 is deleted.
local MoveState = tq.history{id = tq.Integer, revision = tq.Integer}
local Moved = MoveState(1)
Moved:declare("from_stock", s.StockKey | nil)
Moved:declare("from_part", s.PartKey | nil)
Moved:declare("count", tq.Integer)
s.Moves = tq.one_of{Moved, MoveState("deleted")}
local M = s.Moves
local m = tq.catalog{schema = M, rows = {
  {ID = 1, REVISION = 1, VERSION = 1, STOCK_SHOP = "east", STOCK_SKU = 1, COUNT = 1},
  {ID = 1, REVISION = 2, VERSION = 1, PART_SHOP = "east", PART_SKU = 1, COUNT = 2},
  {ID = 2, REVISION = 1, VERSION = 1, STOCK_SHOP = "east", STOCK_SKU = 1, COUNT = 3},
  {ID = 3, REVISION = 1, VERSION = 1, PART_SHOP = "east", PART_SKU = 1, COUNT = 4},
  {ID = 4, REVISION = 1, VERSION = 1, STOCK_SHOP = "west", STOCK_SKU = 1, COUNT = 5},
  {ID = 4, REVISION = 2},
  {ID = 5, REVISION = 1, VERSION = 1, COUNT = 6}}}
m.ID = M.key.id.key[1]
m.REVISION = M.revision
m.VERSION = M.version
m.STOCK_SHOP = M.from_stock.id.key.shop
m.STOCK_SKU = M.from_stock.id.key.sku
m.PART_SHOP = M.from_part.id.key.shop
m.PART_SKU = M.from_part.id.key.sku
m.COUNT = M.count
dwh.MOVES = m
s.Move = M:current()
s.Move.from = s.Move.from_stock:is_not():choose(s.Move.from_stock, s.Move.from_part)
