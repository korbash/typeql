
tq.namespace("probe_rows").seed = function() return {
  BOTS = {
    {["ID"] = "1", ["NAME"] = "b1", ["POWER"] = 2},
    {["ID"] = "z", ["NAME"] = "bz", ["POWER"] = 5},
  },
  DAYS = {
    {["D"] = tq.value(tq.Day, "2026-01-01"), ["HOL"] = true},
    {["D"] = tq.value(tq.Day, "2026-01-02"), ["HOL"] = false},
  },
  DEALS_BY_USER = {
    {["ID"] = 1, ["BUYER_ID"] = 1, ["AMOUNT"] = 10},
    {["ID"] = 2, ["BUYER_ID"] = 1, ["AMOUNT"] = 5},
    {["ID"] = 3, ["BUYER_ID"] = 9007199254740993, ["AMOUNT"] = 1},
    {["ID"] = 4, ["BUYER_ID"] = 2, ["AMOUNT"] = 2},
  },
  DEALS_BY_ACTOR = {
    {["ID"] = 1, ["KIND"] = "u", ["AMOUNT"] = 10, ["AT"] = tq.value(tq.Time, "2026-01-01T10:00:00Z"), ["BUYER_ID"] = 1},
    {["ID"] = 2, ["KIND"] = "b", ["AMOUNT"] = 3, ["AT"] = tq.value(tq.Time, "2026-01-01T11:00:00Z"), ["BUYER_ID"] = "1"},
    {["ID"] = 3, ["KIND"] = "u", ["AMOUNT"] = 7, ["AT"] = tq.value(tq.Time, "2026-01-02T10:00:00Z"), ["BUYER_ID"] = 9007199254740993},
    {["ID"] = 4, ["KIND"] = "b", ["AMOUNT"] = 1, ["AT"] = tq.value(tq.Time, "2026-01-02T12:00:00Z"), ["BUYER_ID"] = "z"},
    {["ID"] = 5, ["KIND"] = "u", ["AMOUNT"] = 2, ["AT"] = tq.value(tq.Time, "2026-01-03T12:00:00Z"), ["BUYER_ID"] = 1},
  },
  DEALS_WITH_DANGLING_BUYER = {
    {["DEAL_ID"] = 1, ["AMOUNT"] = 10, ["BUYER_ID"] = 1},
    {["DEAL_ID"] = 2, ["AMOUNT"] = 5, ["BUYER_ID"] = 9},
    {["DEAL_ID"] = 3, ["AMOUNT"] = 5},
  },
  EMAILS = {
    {["USER_ID"] = 1, ["EMAIL"] = "A@x"},
    {["USER_ID"] = 9007199254740993, ["EMAIL"] = "b@y"},
  },
  NODES = {
    {["ID"] = 1, ["NAME"] = "n1"},
    {["ID"] = 2, ["PARENT_ID"] = 1, ["NAME"] = "n2"},
    {["ID"] = 3, ["PARENT_ID"] = 2, ["NAME"] = "n3"},
    {["ID"] = 4, ["PARENT_ID"] = 3, ["NAME"] = "n4"},
    {["ID"] = 5, ["PARENT_ID"] = 4, ["NAME"] = "n5"},
    {["ID"] = 6, ["PARENT_ID"] = 5, ["NAME"] = "n6"},
    {["ID"] = 7, ["PARENT_ID"] = 6, ["NAME"] = "n7"},
  },
  NUMERIC_ENTRIES = {
    {["ID"] = 9007199254740993, ["VAL"] = 1.5, ["LABEL"] = "n-big"},
    {["ID"] = 7, ["LABEL"] = "n7"},
  },
  ORDERS = {
    {["ID"] = 1, ["BUYER_ID"] = 9007199254740993, ["AMOUNT"] = 10.5, ["QTY"] = 2, ["AT"] = tq.value(tq.Time, "2026-01-01T10:00:00Z"), ["STATUS"] = "paid"},
    {["ID"] = 2, ["BUYER_ID"] = 9007199254740992, ["QTY"] = 1, ["AT"] = tq.value(tq.Time, "2026-01-01T23:00:00Z")},
    {["ID"] = 3, ["BUYER_ID"] = 3, ["AMOUNT"] = 4, ["QTY"] = 0, ["AT"] = tq.value(tq.Time, "2026-01-02T01:00:00Z"), ["STATUS"] = "paid"},
    {["ID"] = 4, ["AMOUNT"] = 1, ["QTY"] = 5, ["AT"] = tq.value(tq.Time, "2026-01-03T01:00:00Z"), ["STATUS"] = "new"},
    {["ID"] = 9007199254740995, ["BUYER_ID"] = 3, ["AMOUNT"] = 2, ["QTY"] = 3, ["AT"] = tq.value(tq.Time, "2026-01-03T05:00:00Z"), ["STATUS"] = "new"},
  },
  ORGANIZATIONS = {
    {["ID"] = 10, ["REGION_ID"] = 1, ["TITLE"] = "acme"},
    {["ID"] = 11, ["TITLE"] = "orphan"},
  },
  PRICES = {
    {["V"] = 0.1, ["LABEL"] = "dime"},
    {["V"] = 0.30000000000000004, ["LABEL"] = "odd"},
    {["V"] = 0.3, ["LABEL"] = "three"},
  },
  PROFILES = {
    {["USER_ID"] = 1, ["SCORE"] = 0.5},
    {["USER_ID"] = 2},
    {["USER_ID"] = 9007199254740993, ["SCORE"] = 3},
  },
  REGIONS = {
    {["ID"] = 1, ["NAME"] = "EU"},
    {["ID"] = 2, ["NAME"] = "AS"},
  },
  SALES = {
    {["ID"] = 1, ["PRICE"] = 0.3, ["TAG"] = "a", ["DAY"] = tq.value(tq.Day, "2026-01-01"), ["Q"] = 1},
    {["ID"] = 2, ["PRICE"] = 0.1, ["TAG"] = "", ["DAY"] = tq.value(tq.Day, "2026-01-02"), ["Q"] = 2},
    {["ID"] = 3, ["TAG"] = "A", ["Q"] = 3},
    {["ID"] = 4, ["PRICE"] = 0.30000000000000004, ["DAY"] = tq.value(tq.Day, "2026-01-01"), ["Q"] = 4},
  },
  TEXT_ENTRIES = {
    {["ID"] = "7", ["VAL"] = 2, ["LABEL"] = "s7"},
    {["ID"] = "x", ["VAL"] = 3, ["LABEL"] = "sx"},
  },
  TAGS = {
    {["CODE"] = "a", ["TITLE"] = "Alpha"},
    {["CODE"] = "A"},
    {["CODE"] = "", ["TITLE"] = "empty"},
  },
  USERS_AND_BOTS = {
    {["ID"] = 1, ["NAME"] = "u1", ["COUNTRY"] = "DE"},
    {["ID"] = 9007199254740993, ["NAME"] = "ubig"},
  },
  USERS_FOR_DEALS = {
    {["USER_ID"] = 1, ["COUNTRY"] = "DE"},
    {["USER_ID"] = 2},
    {["USER_ID"] = 9007199254740993, ["COUNTRY"] = "RU"},
  },
  USERS_BY_ORGANIZATION = {
    {["ID"] = 9007199254740993, ["ORG_ID"] = 10, ["COUNTRY"] = "DE", ["NAME"] = "big"},
    {["ID"] = 9007199254740992, ["ORG_ID"] = 11, ["NAME"] = "big0"},
    {["ID"] = 3, ["COUNTRY"] = "RU", ["NAME"] = "small"},
  },
  USERS_WITH_PROFILES = {
    {["USER_ID"] = 1, ["COUNTRY"] = "DE"},
    {["USER_ID"] = 2},
  },
} end
