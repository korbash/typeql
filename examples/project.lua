local tq = require("typeql")
local p = tq.project { name = "example" }
local Item = p:dimension("Item", tq.String)
p:metric(Item, "id", tq.String, { inverse = true })
p:metric(Item, "label", tq.String)
local Items = p:table("items", { id = Item.id, label = Item.label })
Item:from(Items)
p:export { example = { Item = Item } }
local function items()
  return tq.result("Items", { { "id", Item.id }, { "label", Item.label } })
end
return function()
  return { project = p, base = { Item = Item }, dimensions = {}, metrics = {}, queries = { items = items }, tables = { Items = Items } }
end
