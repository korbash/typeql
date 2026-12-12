local probes = tq.namespace("product_filter_probes")

-- The instance of each item, also stored on the events as `own_instance`.
local instances = {[1] = 10, [2] = 10, [3] = 20, [5] = 30}

-- Lots and items: an item's instance is stored on the item and, the same
-- value, on its lot (lot 3 has none, so item 4 has none either).
local function catalogue(ns, storage)
  ns.Lot = tq.dimension()
  local lot = ns.Lot:with_namespace(ns)
  lot:declare("key", tq.Integer, {inverse = true})
  lot:declare("instance", tq.Integer | nil)
  local lots = tq.catalog{schema = ns.Lot, rows = {
    {KEY = 1, INSTANCE = 10}, {KEY = 2, INSTANCE = 20}, {KEY = 3}, {KEY = 4, INSTANCE = 30},
  }}
  lots.KEY = lot.key
  lots.INSTANCE = lot.instance
  storage.Lots = lots
  lot:require_storage{from = {storage.Lots}}

  ns.Item = tq.dimension()
  local item = ns.Item:with_namespace(ns)
  item:declare("key", tq.Integer, {inverse = true})
  item:declare("instance", tq.Integer | nil)
  item:declare("lot", ns.Lot)
  local items = tq.catalog{schema = ns.Item, rows = {
    {KEY = 1, INSTANCE = 10, LOT = 1}, {KEY = 2, INSTANCE = 10, LOT = 1},
    {KEY = 3, INSTANCE = 20, LOT = 2}, {KEY = 4, LOT = 3},
    {KEY = 5, INSTANCE = 30, LOT = 4},
  }}
  items.KEY = item.key
  items.INSTANCE = item.instance
  items.LOT = item.lot:with_namespace(ns).key
  storage.Items = items
  item:require_storage{from = {storage.Items}}
  return item
end

-- Events of one source table: `instance` is found by the item key in the
-- items table, `item` is a stored reference to the same item and
-- `own_instance` is the same value stored on the event.
local function events(ns, storage, name, item, rows)
  ns[name] = tq.dimension()
  local view = ns[name]:with_namespace(ns)
  view:declare("id", tq.Integer, {inverse = true})
  view:declare("source", tq.String)
  view:declare("item_key", tq.Integer)
  view:declare("item", ns.Item)
  view:declare("at", tq.Integer)
  view:declare("own_instance", tq.Integer | nil)
  local stored = {}
  for index, row in ipairs(rows) do
    stored[index] = {
      ID = row[1], SOURCE = row[2], ITEM_KEY = row[3], ITEM = row[3], AT = row[4],
      OWN_INSTANCE = instances[row[3]],
    }
  end
  local table = tq.catalog{schema = ns[name], rows = stored}
  table.ID = view.id
  table.SOURCE = view.source
  table.ITEM_KEY = view.item_key
  table.ITEM = view.item:with_namespace(ns).key
  table.AT = view.at
  table.OWN_INSTANCE = view.own_instance
  storage[name .. "s"] = table
  view:require_storage{from = {storage[name .. "s"]}}
  view.instance = item.key:inverse(view.item_key):with_namespace(ns).instance
  return ns[name]
end

-- Buyouts and resales. Pairs with an equal source and instance and an
-- earlier buyout: (1, 11) and (3, 14). Buyout 4 and resale 15 have no
-- instance; resale 16 matches no buyout.
function probes.build(ns, storage)
  local item = catalogue(ns, storage)
  local Buy = events(ns, storage, "Buy", item, {
    {1, "x", 1, 1}, {2, "x", 3, 2}, {3, "y", 2, 3}, {4, "x", 4, 1},
  })
  local Sale = events(ns, storage, "Sale", item, {
    {11, "x", 2, 5}, {12, "x", 3, 1}, {13, "x", 1, 0},
    {14, "y", 1, 9}, {15, "x", 4, 9}, {16, "x", 5, 9},
  })
  return Buy, Sale
end

-- Events stored as two parts, one table per source; the source is a literal
-- component of the identity.
local function parted(ns, storage, name, item, rows)
  ns[name] = tq.dimension()
  local view = ns[name]:with_namespace(ns)
  view:declare("id",
    tq.product{src = tq.value(tq.String, "x"), k = tq.Integer}
    | tq.product{src = tq.value(tq.String, "y"), k = tq.Integer},
    {inverse = true})
  view:declare("item_key", tq.Integer)
  view:declare("at", tq.Integer)
  local tables = {}
  for _, source in ipairs({"x", "y"}) do
    local stored = {}
    for _, row in ipairs(rows) do
      if row[2] == source then
        stored[#stored + 1] = {K = row[1], ITEM_KEY = row[3], AT = row[4]}
      end
    end
    local table = tq.catalog{schema = ns[name]:filter(view.id.src:eq(source)), rows = stored}
    table.K = view.id.k
    table.ITEM_KEY = view.item_key
    table.AT = view.at
    local stored_name = name .. "_" .. source
    storage[stored_name] = table
    tables[#tables + 1] = storage[stored_name]
  end
  view:require_storage{from = tables}
  view.source = view.id.src
  view.key = view.id.k
  view.instance = item.key:inverse(view.item_key):with_namespace(ns).instance
  return ns[name]
end

-- The same events as `build`, each source in its own part.
function probes.parted(ns, storage)
  local item = catalogue(ns, storage)
  local Buy = parted(ns, storage, "Buy", item, {
    {1, "x", 1, 1}, {2, "x", 3, 2}, {3, "y", 2, 3}, {4, "x", 4, 1},
  })
  local Sale = parted(ns, storage, "Sale", item, {
    {11, "x", 2, 5}, {12, "x", 3, 1}, {13, "x", 1, 0},
    {14, "y", 1, 9}, {15, "x", 4, 9}, {16, "x", 5, 9},
  })
  return Buy, Sale
end

