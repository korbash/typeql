//! Read back the saved types of applications, including applications inserted
//! implicitly when a formula is published on a filtered receiver.
use super::types;

#[test]
fn conditional_fields_on_whole_filtered_and_nested_populations() {
    types(
        r#"
local shop=tq.namespace('shop')
local out=tq.namespace('observed')
tq.set_default_namespace(shop)
tq.use(shop)
shop.Deal=tq.dimension{key=tq.Integer}
local D=shop.Deal
D:declare('version',tq.Integer)
D:declare('amount',tq.Number)
D:declare('discount',tq.Number,{when=D.version:gte(2)})
D:declare('currency',tq.String,{when=D.version:gte(3)})
D:declare('memo',tq.String|nil,{when=D.version:gte(2)})
D:with_namespace(out).wide=D.discount
shop.Modern=D:filter(D.version:gte(2))
local M=shop.Modern
local modern=M:with_namespace(out)
modern.exact=M.discount
modern.computed=M.amount-M.discount
modern.computed_implicit=D.amount-D.discount
modern.implicit=D.discount
modern.partial=M.currency
modern.optional=M.memo
shop.Recent=M:filter(M.version:gte(3))
local recent=shop.Recent:with_namespace(out)
recent.included=shop.Recent.discount
recent.currency_present=shop.Recent.currency
shop.Old=D:filter(D.version:eq(1))
local old=shop.Old:with_namespace(out)
old.absent=shop.Old.discount
old.optional_absent=shop.Old.memo
shop.Other=D:filter(D.amount:gte(3))
shop.Other:with_namespace(out).unrelated=shop.Other.discount
shop.Known=D:filter(D.version:is(2,3))
shop.Known:with_namespace(out).finite=shop.Known.discount
shop.Before=D:filter(D.version:lt(2))
shop.Before:with_namespace(out).exclusive=shop.Before.discount
shop.Through=D:filter(D.version:lte(2))
shop.Through:with_namespace(out).inclusive=shop.Through.discount
return M
"#,
        &[
            ("wide", "Null|Number"),
            ("exact", "Number"),
            ("computed", "Number"),
            ("computed_implicit", "Number"),
            ("implicit", "Number"),
            ("partial", "Null|String"),
            ("optional", "Null|String"),
            ("included", "Number"),
            ("currency_present", "String"),
            ("absent", "Null"),
            ("optional_absent", "Null"),
            ("unrelated", "Null|Number"),
            ("finite", "Number"),
            ("exclusive", "Null"),
            ("inclusive", "Null|Number"),
        ],
    );
}

#[test]
fn conditional_fields_require_every_conjunct_and_treat_null_as_not_true() {
    types(
        r#"
local ns=tq.namespace('sales')
local out=tq.namespace('observed')
tq.set_default_namespace(ns)
tq.use(ns)
ns.Row=tq.dimension{key=tq.Integer}
local D=ns.Row
D:declare('revision',tq.Integer|nil)
D:declare('country',tq.String|nil)
D:declare('active',tq.Bool|nil)
D:declare('fee',tq.Number,{when=D.revision:gte(2):and_(D.country:is('DE','IT'))})
D:declare('note',tq.String,{when=D.country:is('DE',nil)})
D:declare('code',tq.Integer,{when=D.country:is_not('DE',nil)})
D:declare('tax',tq.Number,{when=D.active})
local all=D:with_namespace(out)
D:declare('name',tq.String)
D:declare('discount',tq.Number,{when=D.revision:gte(2)})
all.rejected_test=D:case{{D.revision:gte(2),D.name},default=D.discount}
all.rejected_conjunction=D:case{{D.revision:gte(2):and_(D.country:is('DE','IT')),D.name},default=D.fee}
ns.Here=D:filter(D.country:eq('DE'))
local here=ns.Here:with_namespace(out)
here.one=ns.Here.fee
here.member=ns.Here.note
here.excluded=ns.Here.code
ns.New=ns.Here:filter(ns.Here.revision:gt(2))
ns.New:with_namespace(out).both=ns.New.fee
ns.Away=D:filter(D.country:is('BR','GB'):and_(D.revision:gte(3)))
local away=ns.Away:with_namespace(out)
away.rejected=ns.Away.fee
away.allowed=ns.Away.code
ns.NoCountry=D:filter(D.country:is(nil))
local missing=ns.NoCountry:with_namespace(out)
missing.null_member=ns.NoCountry.note
missing.null_rejected=ns.NoCountry.fee
ns.Missing=D:filter(D.revision:is(nil))
ns.Missing:with_namespace(out).null_condition=ns.Missing.fee
ns.Mixed=D:filter(D.country:is('DE'):and_(D.revision:is(3,nil)))
ns.Mixed:with_namespace(out).uncertain=ns.Mixed.fee
ns.Active=D:filter(D.active)
ns.Active:with_namespace(out).enabled=ns.Active.tax
ns.Inactive=D:filter(D.active:is(false,nil))
ns.Inactive:with_namespace(out).disabled=ns.Inactive.tax
return D
"#,
        &[
            ("rejected_test", "Null|String"),
            ("rejected_conjunction", "Null|String"),
            ("one", "Null|Number"),
            ("member", "String"),
            ("excluded", "Null"),
            ("both", "Number"),
            ("rejected", "Null"),
            ("allowed", "Integer"),
            ("null_member", "String"),
            ("null_rejected", "Null"),
            ("null_condition", "Null"),
            ("uncertain", "Null|Number"),
            ("enabled", "Number"),
            ("disabled", "Null"),
        ],
    );
}

#[test]
fn conditional_fields_keep_the_selected_property_and_receiver() {
    types(
        r#"
local ns=tq.namespace('people')
local ext=tq.namespace('other')
local out=tq.namespace('observed')
tq.set_default_namespace(ns)
tq.use(ns)
ns.Person=tq.dimension{key=tq.Integer}
local P=ns.Person
local other=P:with_namespace(ext)
P:declare('level',tq.Integer)
other:declare('level',tq.Integer)
P:declare('manager',P)
P:declare('bonus',tq.Number,{when=P.level:gte(2)})
ns.Team=P:filter(P.manager.level:gte(3))
ns.Team:with_namespace(out).different_fact=ns.Team.bonus
ns.External=P:filter(other.level:gte(3))
ns.External:with_namespace(out).different_field=ns.External.bonus
ns.Internal=P:filter(P.level:gte(3))
local internal=ns.Internal:with_namespace(out)
internal.mine=ns.Internal.bonus
internal.theirs=ns.Internal.manager.bonus
ns.Child=tq.dimension(P)
ns.Selected=ns.Child:filter(ns.Child.level:gte(3))
local selected=ns.Selected:with_namespace(out)
selected.inherited=ns.Selected.bonus
selected.inherited_implicit=ns.Child.bonus
return P
"#,
        &[
            ("different_fact", "Null|Number"),
            ("different_field", "Null|Number"),
            ("mine", "Number"),
            ("theirs", "Null|Number"),
            ("inherited", "Number"),
            ("inherited_implicit", "Number"),
        ],
    );
}

#[test]
fn conditional_fields_use_branch_evidence_and_closed_literal_types() {
    types(
        r#"
local ns=tq.namespace('v')
tq.set_default_namespace(ns)
tq.use(ns)
ns.Row=tq.dimension{key=tq.Integer}
local D=ns.Row
local out=tq.namespace('observed')
local all=D:with_namespace(out)
local function v(i) return tq.value(tq.Integer,i) end
D:declare('version',v(1)|v(2)|v(3))
D:declare('threshold',tq.Integer|nil)
D:declare('country',tq.String)
D:declare('discount',tq.Number,{when=D.version:gte(2)})
D:declare('currency',tq.String,{when=D.version:gte(3):and_(D.country:is('DE'))})
D:declare('marker',tq.Number,{when=D.version:gte(D.threshold)})
all.by_case=D:case{{D.version:gte(2),D.discount},default=0}
all.by_choose=D.version:gte(2):choose(D.discount,0)
ns.Recent=D:filter(D.version:gte(3))
local recent=ns.Recent:with_namespace(out)
recent.by_both=ns.Recent:case{{ns.Recent.country:eq('DE'),D.currency},default='?'}
ns.Matched=D:filter(D.version:gte(D.threshold))
ns.Matched:with_namespace(out).matched=ns.Matched.marker
ns.Qualified=D:filter(D:with_namespace(ns).version:gte(D.threshold))
ns.Qualified:with_namespace(out).qualified=ns.Qualified.marker
ns.NoLimit=D:filter(D.threshold:is(nil))
ns.NoLimit:with_namespace(out).missing_limit=ns.NoLimit.marker
ns.Known=D:filter(D.version:eq(3):and_(D.threshold:eq(3)))
ns.Known:with_namespace(out).known_comparison=ns.Known.marker
ns.Below=D:filter(D.version:eq(2):and_(D.threshold:eq(3)))
ns.Below:with_namespace(out).below=ns.Below.marker
recent.unproved=ns.Recent.marker
return D
"#,
        &[
            ("by_case", "Number"),
            ("by_choose", "Number"),
            ("by_both", "String"),
            ("matched", "Number"),
            ("qualified", "Number"),
            ("missing_limit", "Null"),
            ("known_comparison", "Number"),
            ("below", "Null"),
            ("unproved", "Null|Number"),
        ],
    );
}

#[test]
fn conditional_fields_are_independent_across_many_predicates() {
    types(
        r#"
local ns=tq.namespace('input')
tq.set_default_namespace(ns)
tq.use(ns)
ns.Row=tq.dimension{key=tq.Integer}
local D=ns.Row
for i=1,40 do
    D:declare('v'..i,tq.Integer)
    D:declare('f'..i,tq.Number,{when=D['v'..i]:gte(i)})
end
ns.Selected=D:filter(D.v1:eq(0):and_(D.v40:gte(41)))
local s=ns.Selected
local out=s:with_namespace(tq.namespace('observed'))
out.first=s.f1
out.middle=s.f20
out.last=s.f40
return s
"#,
        &[
            ("first", "Null"),
            ("middle", "Null|Number"),
            ("last", "Number"),
        ],
    );
}

#[test]
fn conditional_fields_prove_discrete_intervals_only_for_integer_subjects() {
    types(
        r#"
local ns=tq.namespace('limits')
tq.set_default_namespace(ns)
tq.use(ns)
local out=tq.namespace('observed')
ns.Row=tq.dimension{key=tq.Integer}
local D=ns.Row
D:declare('v',tq.Integer|nil)
D:declare('n',tq.Number)
D:declare('a',tq.Number,{when=D.v:gte(2)})
D:declare('b',tq.Number,{when=D.v:gt(2)})
D:declare('c',tq.Number,{when=D.n:gte(2)})
D:declare('d',tq.Number,{when=D.n:gt(2)})
D:declare('e',tq.Number,{when=D.n:eq(2)})
D:declare('big',tq.Number,{when=D.v:gte(9007199254740993)})
ns.High=D:filter(D.v:gt(1):and_(D.n:gt(1)))
local high=ns.High:with_namespace(out)
high.whole=ns.High.a
high.fraction=ns.High.c
ns.Low=D:filter(D.v:lt(3):and_(D.n:lt(3)))
local low=ns.Low:with_namespace(out)
low.disjoint=ns.Low.b
low.overlap=ns.Low.d
ns.Point=D:filter(D.n:gte(2):and_(D.n:lte(2)))
ns.Point:with_namespace(out).point=ns.Point.e
ns.Above=D:filter(D.n:gte(2):and_(D.n:ne(2)))
ns.Above:with_namespace(out).above=ns.Above.d
ns.Large=D:filter(D.v:gt(9007199254740992))
ns.Large:with_namespace(out).adjacent=ns.Large.big
ns.Previous=D:filter(D.v:eq(9007199254740992))
ns.Previous:with_namespace(out).before=ns.Previous.big
return D
"#,
        &[
            ("whole", "Number"),
            ("fraction", "Null|Number"),
            ("disjoint", "Null"),
            ("overlap", "Null|Number"),
            ("point", "Number"),
            ("above", "Number"),
            ("adjacent", "Number"),
            ("before", "Null"),
        ],
    );
}

#[test]
fn conditional_fields_respect_boolean_literals_and_strict_null_comparisons() {
    types(
        r#"
local ns=tq.namespace('constants')
tq.set_default_namespace(ns)
tq.use(ns)
local out=tq.namespace('observed')
ns.Row=tq.dimension{key=tq.Integer}
local D=ns.Row
D:declare('v',tq.Integer)
D:declare('flag',tq.Bool|nil)
D:declare('fallback',tq.String)
local absent=D.v:literal(nil)
local typed_absent=D.v:literal(nil,tq.Integer)
D:declare('yes',tq.Integer,{when=true})
D:declare('no',tq.Integer,{when=false})
D:declare('yes_flag',tq.Integer,{when=D.flag:and_(true)})
D:declare('no_flag',tq.Integer,{when=D.flag:and_(false)})
D:declare('x',tq.Number,{when=D.v:ne(absent)})
D:declare('y',tq.Number,{when=D.v:ne(typed_absent)})
D:declare('z',tq.Number,{when=typed_absent:ne(D.v)})
D:declare('w',tq.Number,{when=typed_absent:lt(3)})
local all=D:with_namespace(out)
all.always=D.yes
all.never=D.no
all.right=D.x
all.right_typed=D.y
all.left_typed=D.z
all.ordered=D.w
all.strict=D.v:ne(typed_absent)
all.not_selected=D:case{{D.v:ne(typed_absent),D.v},default=D.fallback}
ns.Active=D:filter(D.flag)
local active=ns.Active:with_namespace(out)
active.accepted=ns.Active.yes_flag
active.rejected=ns.Active.no_flag
return D
"#,
        &[
            ("always", "Integer"),
            ("never", "Null"),
            ("right", "Null"),
            ("right_typed", "Null"),
            ("left_typed", "Null"),
            ("ordered", "Null"),
            ("strict", "Null"),
            ("not_selected", "String"),
            ("accepted", "Integer"),
            ("rejected", "Null"),
        ],
    );
}

#[test]
fn conditional_fields_presence_implies_applicability_even_for_nullable_properties() {
    types(
        r#"
local ns=tq.namespace('support')
tq.set_default_namespace(ns)
tq.use(ns)
local out=tq.namespace('observed')
ns.Row=tq.dimension{key=tq.Integer}
local D=ns.Row
D:declare('v',tq.Integer)
D:declare('a',tq.Number,{when=D.v:gte(2)})
D:declare('b',tq.String|nil,{when=D.v:gte(3)})
D:declare('related',D)
local all=D:with_namespace(out)
all.by_case=D:case{{D.b:is_not(nil),D.a},default=0}
all.by_choose=D.b:is_not(nil):choose(D.a,0)
all.by_other=D:case{{D.related.b:is_not(nil),D.a},default=0}
ns.Present=D.b:defined()
ns.Present:with_namespace(out).implicit=ns.Present.a
ns.Explicit=D:filter(D.b:is_not(nil))
ns.Explicit:with_namespace(out).explicit=ns.Explicit.a
ns.Absent=D:filter(D.b:is(nil))
ns.Absent:with_namespace(out).missing=ns.Absent.a
return D
"#,
        &[
            ("implicit", "Number"),
            ("explicit", "Number"),
            ("missing", "Null|Number"),
            ("by_case", "Number"),
            ("by_choose", "Number"),
            ("by_other", "Null|Number"),
        ],
    );
}

/// The version of a history decides which fields its state has, although no
/// formula of such a field reads the version.
#[test]
fn a_condition_on_a_history_version_narrows_the_fields_of_its_branch() {
    types(
        r#"
local shop=tq.namespace('shop')
local out=tq.namespace('observed')
tq.set_default_namespace(shop)
tq.use(shop)
local S=tq.history{id=tq.Integer,revision=tq.Integer}
S(1):declare('amount',tq.Number)
S(2):declare('amount',tq.Number)
S(2):declare('discount',tq.Number)
shop.States=tq.one_of{S(1),S(2),S("deleted")}
local H=shop.States
local seen=H:with_namespace(out)
seen.wide=H.discount
seen.chosen=H:case{{H.version:eq(2),H.discount},default=0}
seen.computed=H:case{{H.version:eq(2),H.amount-H.discount},default=0}
seen.other=H:case{{H.version:eq(1),H.discount},default=0}
return H
"#,
        &[
            ("wide", "Null|Number"),
            ("chosen", "Number"),
            ("computed", "Number"),
            ("other", "Null|Number<0>"),
        ],
    );
}
