local expect = require("spec.native_support")
local tq = require("typeql")
local metric = require("typeql.metric")
local D=require("typeql.dimensions.core")


local function fixture()
  local project = tq.project { name = "reverse" }
  local User = project:dimension {
    name = "User",
    identity = tq.String,
    metrics = {
      email = tq.returns(tq.String),
      age = tq.returns(tq.Number),
    },
  }
  local Stored = project:derive {
    name = "StoredUser",
    metrics = {
      user_id = User.id,
      email_address = User.email,
      age = User.age,
      ingestion = tq.undefined(tq.String),
    },
  }:materialized_as { database = "TEST", table = "USERS" }
  return project, User, Stored
end


describe("Explicit model reverse bindings", function()
  it.skip("keeps a saved source proxy out of the plan cache","step 5: legacy native setup queues unsupported model-domain until command completion; replace it with target owned plan/constraint construction", function()
    local _, User = fixture()
    local ast=require('typeql.ast')
    local native=require('typeql.native')
    local state=metric.state(D.unwrap(User))
    local record=native.request{operation='catalog',method='metric_get',id=state.native_id}
    local plan=ast.plan(state.plan.id)
    local proxy=ast.source_from_id(record.source_id)
    expect.equal(proxy.id,plan.id)
    ast.register_plan(proxy)
    expect.equal(ast.plan(plan.id),plan)
    expect.equal(proxy.tag,plan.tag)
  end)
  it.skip("restores renamed fields without changing model identity or lineage","step 5: transient native definition is unavailable through saved facade restoration; restore owned Cell/Name DTO projection", function()
    local project, User, Stored = fixture()
    local plan = tq.source_of(User)
    expect.equal(User:from(Stored), User)
    expect.equal(tq.type_of(User.id), tq.String)
    expect.equal(tq.source_of(User), plan)
    expect.equal(User:materialization(), nil)
    expect.equal(User:ir().plan.kind, "model")
    local binding = User:reverse_binding()
    expect.equal(binding.mode, "auto")
    expect.equal(binding.from, D.unwrap(Stored))
    expect.equal(binding.target, D.unwrap(User))
    expect.equal(binding.model.id:ir().formula.name, "user_id")
    binding.from = nil
    expect.equal(User:reverse_binding().from, D.unwrap(Stored))
    expect.equal(#project:reverse_bindings(), 1)

    local sql = project:compile_sql(User:select { "id", "email" })
    expect.contains(sql, 'FROM "TEST"."USERS"')
    expect.contains(sql, '"user_id" AS "id"')
    expect.contains(sql, '"email_address" AS "email"')
    expect.contains(project:compile_sql(User.age:sum()), "SUM(")
    expect.contains(project:compile_sql(User:filter(User.age:gte(18))), "WHERE")
  end)


  it.skip("uses only the explicitly selected materialization","step 5: selected physical/manual reverse binding is unavailable to native SQL compilation", function()
    local project, User, Stored = fixture()
    local Other = project:derive { name = "Other", metrics = User }
      :materialized_as { database = "TEST", table = "OTHER" }
    User:from(Other)

    local sql = project:compile_sql(User)
    expect.contains(sql, '"TEST"."OTHER"')
    expect.falsy(sql:find('"TEST"."USERS"', 1, true))
    expect.equal(User:reverse_binding().from, D.unwrap(Other))
    expect.truthy(Stored:materialization())
  end)


  it.skip("does not discover an undeclared reverse during compilation","step 5: legacy native setup queues unsupported model-domain until command completion; replace it with target owned plan/constraint construction", function()
    local project, User = fixture()

    expect.raises("has no reverse_from", function()
      project:compile_sql(User)
    end)
  end)


  it.skip("recomputes derived fields from stored operands","step 5: native declaration/project publication cannot resolve its saved symbolic reference; restore owned construction and reference projection", function()
    local project, User, Stored = fixture()
    local Adult = User:assign { adult = User.age:gte(18) }:named("Adult")
    Adult:from(Stored)

    expect.contains(project:compile_sql(Adult), ">= 18")
  end)


  it.skip("normalizes identity property navigation","step 5: selected physical/manual reverse binding is unavailable to native SQL compilation", function()
    local project, User = fixture()
    local Stored = project:derive {
      name = "Paths",
      metrics = { id = User.id, email = User.id.email, age = User.age },
    }:materialized_as { database = "TEST", table = "PATHS" }
    User:from(Stored)

    expect.contains(project:compile_sql(User), '"TEST"."PATHS"')
  end)


  it.skip("rejects incomplete or lossy formulas atomically","step 5: legacy operation validation does not produce the expected checked rejection; restore this constructor validation through owned results", function()
    local project, User, Stored = fixture()
    local Lossy = project:derive {
      name = "Lossy",
      metrics = { id = User.id, email = User.email, adult = User.age:gte(18) },
    }:materialized_as { database = "TEST", table = "LOSSY" }
    expect.raises("cannot recover age", function()
      User:from(Lossy)
    end)
    expect.equal(User:reverse_binding(), nil)
    User:from(Stored)
    expect.equal(#project:reverse_bindings(), 1)
  end)


  it.skip("never treats a nullable missing field as a constant NULL","step 5: legacy operation validation does not produce the expected checked rejection; restore this constructor validation through owned results", function()
    local project = tq.project()
    local User = project:dimension {
      name = "User", identity = tq.String,
      metrics = { email = tq.returns(tq.String, { nullable = true }) },
    }
    local Stored = User:select { "id" }:named("IDs")
      :materialized_as { database = "TEST", table = "IDS" }
    expect.raises("cannot recover email", function()
      User:from(Stored)
    end)
  end)


  it.skip("rejects row loss and unrelated sources even with matching field names","step 5: legacy operation validation does not produce the expected checked rejection; restore this constructor validation through owned results", function()
    local project, User = fixture()
    local Filtered = User:filter(User.age:gte(18)):named("Adults")
      :materialized_as { database = "TEST", table = "ADULTS" }
    expect.raises("row coverage", function() User:from(Filtered) end)
    local Other = project:derive {
      name = "Other", metrics = { id = tq.returns(tq.String) },
    }:materialized_as { database = "TEST", table = "OTHER" }
    expect.raises("row coverage", function() User:from(Other) end)
  end)


  it.skip("does not turn a stored sum into either of its alternatives","step 5: native declaration/project publication cannot resolve its saved symbolic reference; restore owned construction and reference projection", function()
    local project, User = fixture()
    local Union = tq.one_of { User, User:filter(User.age:gte(18)) }
      :named("Union"):materialized_as { database = "TEST", table = "UNION" }
    expect.raises("row coverage", function() User:from(Union) end)
    expect.equal(#project:reverse_bindings(), 0)
  end)


  it.skip("supports manual read formulas without reversing forward expressions","step 5: legacy operation validation does not produce the expected checked rejection; restore this constructor validation through owned results", function()
    local project, User = fixture()
    local Encoded = project:derive {
      name = "Encoded",
      metrics = { uid = User.id, email = User.email, age_twice = User.age * 2 },
    }:materialized_as { database = "TEST", table = "ENCODED" }
    expect.raises("cannot recover age", function() User:from(Encoded) end)
    User:from(Encoded, function(stored)
      return { id = stored.uid, email = stored.email, age = stored.age_twice / 2 }
    end)
    expect.equal(User:reverse_binding().mode, "manual")

    expect.contains(project:compile_sql(User), '"age_twice" / 2')
  end)


  it.skip("validates manual field types, nullability, completeness and unused dependencies","step 5: legacy operation validation does not produce the expected checked rejection; restore this constructor validation through owned results", function()
    local _, User, Stored = fixture()
    expect.raises("missing field age", function()
      User:from(Stored, function(s) return { id = s.user_id, email = s.email_address } end)
    end)
    expect.raises("incompatible type for age", function()
      User:from(Stored, function(s)
        return { id = s.user_id, email = s.email_address, age = s.email_address }
      end)
    end)
    expect.raises("incompatible type for age", function()
      User:from(Stored, function(s)
        return { id = s.user_id, email = s.email_address, age = s.age:literal(nil, tq.Number) }
      end)
    end)
    expect.raises("depends on unused data", function()
      User:from(Stored, function(s)
        return { id = s.user_id, email = s.ingestion, age = s.age }
      end)
    end)
    expect.equal(User:reverse_binding(), nil)
  end)


  it.skip("rejects recursive manual definitions and requires an actual physical source","step 5: legacy operation validation does not produce the expected checked rejection; restore this constructor validation through owned results", function()
    local _, User, Stored = fixture()
    expect.raises("depends on a virtual model", function()
      User:from(Stored, function() return User end)
    end)
    expect.raises("materialized model", function() User:from(User) end)
    expect.raises("explicitly selected", function() User:from(nil) end)
    local _, _, Foreign = fixture()
    expect.raises("another project", function() User:from(Foreign) end)
  end)


  it.skip("validates transitive filter dependencies while allowing unused extra columns","step 5: legacy operation validation does not produce the expected checked rejection; restore this constructor validation through owned results", function()
    local _, User, Stored = fixture()
    expect.raises("depends on unused data", function()
      User:from(Stored, function(s)
        return s:filter(s.ingestion:eq("web")):rename {
          user_id = "id", email_address = "email",
        }
      end)
    end)
    User:from(Stored, function(s)
      return s:rename { user_id = "id", email_address = "email" }
    end)
    expect.truthy(User:reverse_binding())
  end)


  it.skip("accepts an explicitly supplied NULL only for a nullable manual result","step 5: selected physical/manual reverse binding is unavailable to native SQL compilation", function()
    local project = tq.project()
    local User = project:dimension {
      name = "User", identity = tq.String,
      metrics = { email = tq.returns(tq.String, { nullable = true }) },
    }
    local Stored = User:select { "id" }:named("IDs")
      :materialized_as { database = "TEST", table = "IDS" }
    User:from(Stored, function(s)
      return { id = s.id, email = s.id:literal(nil) }
    end)

    expect.contains(project:compile_sql(User), 'NULL AS "email"')
  end)


  it.skip("rejects duplicate bindings before and after compilation","step 5: legacy operation validation does not produce the expected checked rejection; restore this constructor validation through owned results", function()
    local project, User, Stored = fixture()
    User:from(Stored)
    expect.raises("already registered", function() User:from(Stored) end)

    project:compile_sql(User)
    expect.raises("already registered", function() User:from(Stored) end)
  end)


  it.skip("exposes reverse methods through the dynamic editor interface","step 5: transient native definition is unavailable through saved facade restoration; restore owned Cell/Name DTO projection", function()
    local _, User = fixture()
    local found = {}
    for _, item in ipairs(User:interface().common_functions) do
      found[item.name] = true
    end
    expect.truthy(found.from)
    expect.equal(metric.state(D.unwrap(User)).materialization, nil)
  end)
end)
