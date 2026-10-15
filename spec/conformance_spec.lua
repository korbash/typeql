local expect=require("spec.support")
local conformance=require("typeql.conformance")
describe("Storage conformance",function()
  it("checks an observed catalog against the declared storage contract", function()
    local expected_schema = {
      {
        name = "Events",
        table = "DEFAULT.EVENTS",
        fields = {
          { name = "id", column = "ID", type = "number", nullable = false, unique = true },
          { name = "user", column = "USER_ID", type = "string", nullable = true, unique = false },
        },
      },
    }
    local observed_catalog = {
      {
        name = "events",
        grain = { "ID" },
        columns = {
          { name = "ID", data_type = "NUMBER(38, 0)", nullable = false },
          { name = "USER_ID", data_type = "VARCHAR", nullable = true },
        },
      },
    }
    expect.equal(#conformance.compare(expected_schema, observed_catalog), 0)

    observed_catalog[1].columns[1].data_type = "VARCHAR"
    observed_catalog[1].columns[1].nullable = true
    observed_catalog[1].columns[2] = nil
    local issues = conformance.compare(expected_schema, observed_catalog)
    expect.equal(#issues, 3)
    local messages = table.concat({
      issues[1].message,
      issues[2].message,
      issues[3].message,
    }, "\n")
    expect.contains(messages, "type_mismatch")
    expect.contains(messages, "nullable_mismatch")
    expect.contains(messages, "missing_column")
  end)


end)
