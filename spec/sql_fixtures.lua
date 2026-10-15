local tq = require("typeql")
local json = require("typeql.json")

-- Shared by the dependency-free compiler tests and the optional SQL-engine
-- execution checks. Duplicate sale rows are intentional (SQL bag semantics).
return function()
  local project = tq.project { name = "sql-fixtures" }
  local Country = project:dimension {
    name = "Country", identity = tq.String,
    metrics = { zone = tq.returns(tq.String) },
  }
  local User = project:dimension {
    name = "User", identity = tq.String,
    metrics = {
      country = tq.returns(Country, { nullable = true }),
      email = tq.returns(tq.String, { nullable = true }),
    },
  }
  local Sale = project:derive {
    name = "Sale",
    metrics = {
      id = tq.returns(tq.Number),
      user = tq.returns(User, { nullable = true }),
      amount = tq.returns(tq.Number),
      at = tq.returns(tq.Time),
    },
  }
  local tables = {
    countries = project:derive {
      name = "StoredCountries", metrics = { code = Country.id, zone = Country.zone },
    }:materialized_as { database = "fixture", table = "countries" },
    users = project:derive {
      name = "StoredUsers",
      metrics = {
        uid = User.id, country = User.country, email = User.email,
        ingestion = tq.undefined(tq.String),
      },
    }:materialized_as { database = "fixture", table = "users" },
    sales = project:derive {
      name = "StoredSales",
      metrics = { id = Sale.id, user = Sale.user, amount = Sale.amount, at = Sale.at },
    }:materialized_as { database = "fixture", table = "sales" },
  }
  Country:from(tables.countries)
  User:from(tables.users)
  Sale:from(tables.sales)
  local gmv=project:metric(User,'gmv',tq.Number,function(user)
    return Sale.amount:sum{by=Sale.user}:at(user)
  end)
  local avg_bill=project:metric(User,'avg_bill',tq.Number|tq.Null,function(user)
    return Sale.amount:avg{by=Sale.user}:at(user)
  end)
  local Empty=project:catalog{name='Empty',metrics={id=tq.returns(tq.String)},rows={}}
  local Flags=project:catalog{name='Flags',metrics={enabled=tq.returns(tq.Bool|tq.Null)},rows={{enabled=false},{enabled=true},{}}}


  local queries = {}
  queries.join = tq.result("Nested semantic joins", tq.fields {
    { "id", Sale.id }, { "user", Sale.user },
    { "email", Sale.user.email }, { "zone", Sale.user.country.zone },
    { "amount", Sale.amount },
  })
  queries.same_table = tq.result("Local identity navigation", tq.fields {
    { "id", User.id }, { "email", User.id.email },
  })
  queries.pullback = tq.result("Aggregate pullback", tq.fields {
    { "id", Sale.id }, { "user", Sale.user },
    { "gmv", Sale.user.gmv },
    { "relative_bill", Sale.amount / Sale.user.avg_bill },
  })
  local shared = Sale:filter(Sale.amount:gte(10)):select { "id" }
  queries.shared_union = tq.one_of { shared, shared }:count()
  queries.count = Sale:count()
  queries.empty = Empty:count()
  queries.flags = Flags
  queries.union = tq.one_of {
    Sale:select { "user", "amount" }, Sale:select { "user" },
  }
  local country = Sale.user.country:cube()
  local country_amount=Sale.amount:sum{by=country}
  queries.cube = tq.result("Country subtotals", tq.fields {
    { "country", country_amount._1 }, { "amount", country_amount },
  })
  local per_user = Sale:count { by = tq.pair(country, Sale.user) }
  local users=per_user:count{by=per_user._1}
  local repeats=per_user:gte(2):sum{by=per_user._1}
  queries.nested_cube = tq.result("Users at each subtotal", tq.fields {
    { "country", users._1 }, { "users", users },
    { "repeat_users", repeats },
  })
  local day = Sale.at:to_day()
  local amount = Sale.amount:sum { by = day }
  queries.window = tq.result("Daily shift", tq.fields {
    { "day", amount._1 }, { "amount", amount },
    { "previous", amount:lag { order_by = amount._1 } },
  })
  local by_country = Sale.amount:sum { by = tq.pair(day, country) }
  queries.window_cube = tq.result("Shift at each cube level", tq.fields {
    { "day", by_country._1 }, { "country", by_country._2 }, { "amount", by_country },
    { "previous", by_country:lag { partition_by = by_country._2, order_by = by_country._1 } },
  })
  local ranked = Sale:assign {
    previous = Sale.at:lag { partition_by = Sale.user, order_by = Sale.at },
  }
  queries.window_filter = ranked:filter(ranked.previous:is_not_null()):count()
  local numbered = Sale:assign {
    position = Sale.id:row_number { partition_by = Sale.user, order_by = { Sale.at, Sale.id } },
  }
  queries.row_number = numbered:select { "id", "position" }
  queries.row_number_filtered = numbered:filter(numbered.id:eq(2)):select { "position" }
  local minimum = Sale.amount:parameter("minimum", "Minimum sale amount")
  queries.parameter = Sale:filter(Sale.amount:gte(minimum)):count()
  local users = Sale.user:parameter("users", "Selected users")
  queries.set_parameter = Sale:filter(Sale.user:isin(users)):count()
  local top = Sale.user:top { by = Sale.amount, limit = 1, other = "Other" }
  local top_amount=Sale.amount:sum{by=top}
  queries.top = tq.result("Top user", tq.fields {
    { "user", top_amount._1 }, { "amount", top_amount },
  })
  local top_cube = top:cube()
  local top_total=Sale.amount:sum{by=top_cube}
  queries.top_cube = tq.result("Top user with grand total", tq.fields {
    { "user", top_total._1 }, { "amount", top_total },
  })
  local null = json.null
  return {
    project = project, tables = tables, queries = queries,
    User = User, Sale = Sale,
    rows = {
      countries = {
        { code = "US", zone = "NA" }, { code = "RU", zone = "EU" },
      },
      users = {
        { uid = "u1", country = "US", email = "one@example.test" },
        { uid = "u2", country = "RU", email = "two@example.test" },
        { uid = "u3" },
      },
      sales = {
        { id = 1, user = "u1", amount = 10, at = "2026-01-01T12:00:00Z" },
        { id = 1, user = "u1", amount = 10, at = "2026-01-01T12:00:00Z" },
        { id = 2, user = "u1", amount = 20, at = "2026-01-02T12:00:00Z" },
        { id = 3, user = "u2", amount = 7, at = "2026-01-01T12:00:00Z" },
        { id = 4, user = "u3", amount = 3, at = "2026-01-01T12:00:00Z" },
        { id = 5, amount = 5, at = "2026-01-01T12:00:00Z" },
      },
    },
    expected = {
      count = { { 6 } }, shared_union = { { 6 } }, empty = { { 0 } },
      flags = { { false }, { true }, { null } },
      parameter = { { 3 } }, window_filter = { { 2 } },
      row_number = {{1,1},{1,2},{2,3},{3,1},{4,1},{5,1}},
      row_number_filtered = {{3}},
      set_parameter = { { 4 } },
      same_table = { { "u1", "one@example.test" }, { "u2", "two@example.test" }, { "u3", null } },
      join = {
        { 1, "u1", "one@example.test", "NA", 10 },
        { 1, "u1", "one@example.test", "NA", 10 },
        { 2, "u1", "one@example.test", "NA", 20 },
        { 3, "u2", "two@example.test", "EU", 7 },
        { 4, "u3", null, null, 3 }, { 5, null, null, null, 5 },
      },
      pullback = {
        { 1, "u1", 40, 0.75 }, { 1, "u1", 40, 0.75 }, { 2, "u1", 40, 1.5 },
        { 3, "u2", 7, 1 }, { 4, "u3", 3, 1 }, { 5, null, null, null },
      },
      cube = { { "US", 40, 0 }, { "RU", 7, 0 }, { null, 47, 1 } },
      nested_cube = { { "US", 1, 1, 0 }, { "RU", 1, 0, 0 }, { null, 2, 1, 1 } },
      top = { { "u1", 40 }, { "Other", 15 } },
      top_cube = { { "u1", 40, 0 }, { "Other", 15, 0 }, { null, 55, 1 } },
      window = { { "2026-01-01", 35, null }, { "2026-01-02", 20, 35 } },
      window_cube = {
        { "2026-01-01", "US", 20, null, 0 }, { "2026-01-02", "US", 20, 20, 0 },
        { "2026-01-01", "RU", 7, null, 0 },
        { "2026-01-01", null, 27, null, 1 }, { "2026-01-02", null, 20, 27, 1 },
      },
    },
  }
end
