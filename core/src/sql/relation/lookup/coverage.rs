//! Boolean regions of rows on which a guard selects. These diagrams prove
//! coverage only. SQL retains the original order of fallible tests.
use super::*;

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Debug)]
pub(in crate::sql::relation) struct Region(usize);

impl Region {
    pub(in crate::sql::relation) const EMPTY: Self = Self(0);
    pub(in crate::sql::relation) const ALL: Self = Self(1);
}

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum Combine {
    Both,
    Either,
    Except,
}

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub(super) struct Node {
    pub(super) atom: usize,
    pub(super) no: Region,
    pub(super) yes: Region,
}

#[derive(Clone, PartialEq, Eq, Hash)]
enum Outcome {
    Null,
    Literal(Literal),
}

const TRUE: Outcome = Outcome::Literal(Literal::Boolean(true));
const FALSE: Outcome = Outcome::Literal(Literal::Boolean(false));
const ALL: Region = Region::ALL;
const EMPTY: Region = Region::EMPTY;

struct Atom {
    value: Sql,
    test: Sql,
}

#[derive(Default)]
pub(super) struct Coverage {
    nodes: Vec<Node>,
    unique: HashMap<Node, Region>,
    combined: HashMap<(Combine, Region, Region), Region>,
    outcomes: HashMap<(Sql, Outcome), Region>,
    seen_literals: HashMap<Sql, Region>,
    atoms: Vec<Atom>,
    literal_regions: HashMap<Region, Sql>,
    total: HashMap<Region, bool>,
    independent: HashMap<Region, Sql>,
    next_guard: usize,
}

impl Coverage {
    pub(super) fn next_guard(&mut self) -> usize {
        let id = self.next_guard;
        self.next_guard += 1;
        id
    }
    fn branch(&mut self, atom: usize, no: Region, yes: Region) -> Region {
        if no == yes {
            return no;
        }
        debug_assert!([self.node(no), self.node(yes)]
            .into_iter()
            .flatten()
            .all(|child| child.atom > atom));
        let node = Node { atom, no, yes };
        *self.unique.entry(node).or_insert_with(|| {
            let id = Region(self.nodes.len() + 2);
            self.nodes.push(node);
            id
        })
    }

    pub(super) fn node(&self, id: Region) -> Option<Node> {
        id.0.checked_sub(2).map(|i| self.nodes[i])
    }

    fn combine(&mut self, op: Combine, mut a: Region, mut b: Region) -> Result<Region> {
        crate::interrupt::count_work(crate::interrupt::WorkKind::SqlRegionSteps);
        use Combine::*;
        if op != Except && a > b {
            std::mem::swap(&mut a, &mut b);
        }
        let trivial = match (op, a, b) {
            (Both | Except, EMPTY, _) | (Except, _, ALL) => Some(EMPTY),
            (Both, ALL, _) | (Either, EMPTY, _) => Some(b),
            (Either, ALL, _) => Some(ALL),
            (Except, _, EMPTY) => Some(a),
            (Except, _, _) if a == b => Some(EMPTY),
            (_, _, _) if a == b => Some(a),
            _ => None,
        };
        if let Some(result) = trivial {
            return Ok(result);
        }
        let key = (op, a, b);
        if let Some(&known) = self.combined.get(&key) {
            return Ok(known);
        }
        crate::interrupt::planning_charge(1)?;
        let atom = [self.node(a), self.node(b)]
            .into_iter()
            .flatten()
            .map(|node| node.atom)
            .min()
            .expect("nonterminal combination");
        let parts = |id| {
            self.node(id)
                .filter(|node| node.atom == atom)
                .map_or((id, id), |node| (node.no, node.yes))
        };
        let (an, ay) = parts(a);
        let (bn, by) = parts(b);
        let no = self.combine(op, an, bn)?;
        let yes = self.combine(op, ay, by)?;
        let result = self.branch(atom, no, yes);
        self.combined.insert(key, result);
        Ok(result)
    }

    pub(super) fn decision(&mut self, atom: usize, no: Region, yes: Region) -> Result<Region> {
        let test = self.branch(atom, EMPTY, ALL);
        let selected = self.and(test, yes)?;
        let other = self.except(no, test)?;
        self.or(selected, other)
    }

    pub(super) fn and(&mut self, a: Region, b: Region) -> Result<Region> {
        self.combine(Combine::Both, a, b)
    }

    pub(super) fn or(&mut self, a: Region, b: Region) -> Result<Region> {
        self.combine(Combine::Either, a, b)
    }

    pub(super) fn except(&mut self, a: Region, b: Region) -> Result<Region> {
        self.combine(Combine::Except, a, b)
    }

    pub(super) fn true_rows(&mut self, value: &Sql) -> Result<Region> {
        let region = self.outcome(value, &TRUE)?;
        if value.as_column().is_some() && value.physical() == PhysicalType::Bool {
            self.independent
                .entry(region)
                .or_insert_with(|| value.clone());
        }
        Ok(region)
    }

    pub(super) fn independent(&self, region: Region) -> Option<Sql> {
        match region {
            ALL => Some(Sql::bool(true)),
            EMPTY => Some(Sql::bool(false)),
            _ => self.independent.get(&region).cloned(),
        }
    }

    pub(super) fn test(&self, atom: usize) -> &Sql {
        &self.atoms[atom].test
    }

    pub(super) fn is_total(&mut self, region: Region) -> Result<bool> {
        let Some(node) = self.node(region) else {
            return Ok(true);
        };
        if let Some(&known) = self.total.get(&region) {
            return Ok(known);
        }
        crate::interrupt::planning_charge(1)?;
        let test = self.test(node.atom);
        let total = !test.local_failure()
            && self.is_total(node.yes)?
            && self.is_total(node.no)?;
        self.total.insert(region, total);
        Ok(total)
    }

    /// The no arm can contain a test for a different value of the same
    /// scalar. When it cannot succeed without that test, the earlier
    /// negative tests on that scalar are implied.
    fn redundant_negative(&self, node: Node) -> bool {
        if node.yes != EMPTY {
            return false;
        }
        let value = &self.atoms[node.atom].value;
        let mut next = node.no;
        while let Some(arm) = self.node(next) {
            let other = &self.atoms[arm.atom].value;
            if other.physical() != value.physical() || other != value {
                return false;
            }
            if arm.no == EMPTY {
                return true;
            }
            if arm.yes != EMPTY {
                return false;
            }
            next = arm.no;
        }
        false
    }

    /// The tests here are safe in either order; CASE selects with SQL's
    /// usual treatment of a NULL test. Shared decisions keep a single value.
    pub(super) fn render(&self, region: Region) -> Result<Sql> {
        fn render(
            coverage: &Coverage,
            region: Region,
            seen: &mut HashMap<Region, Sql>,
        ) -> Result<Sql> {
            if let Some(value) = coverage.independent(region) {
                return Ok(value);
            }
            if let Some(value) = coverage.literal_regions.get(&region) {
                return Ok(value.clone());
            }
            if let Some(value) = seen.get(&region) {
                return Ok(value.clone());
            }
            crate::interrupt::planning_charge(1)?;
            let node = coverage
                .node(region)
                .expect("a nonconstant region has a decision");
            let test = coverage.test(node.atom).clone();
            let sql = if coverage.redundant_negative(node) {
                render(coverage, node.no, seen)?
            } else {
                match (node.yes, node.no) {
                    (ALL, EMPTY) => test,
                    (_, EMPTY) => {
                        let then = render(coverage, node.yes, seen)?;
                        Sql::predicates(true, true, [test, then])
                    }
                    (_, _) => {
                        let then = render(coverage, node.yes, seen)?;
                        let otherwise = render(coverage, node.no, seen)?;
                        Sql::case([(test, then)], otherwise)
                    }
                }
            };
            seen.insert(region, sql.clone());
            Ok(sql)
        }
        render(self, region, &mut HashMap::new())
    }

    pub(super) fn null_rows(&mut self, value: &Sql) -> Result<Region> {
        self.outcome(value, &Outcome::Null)
    }

    fn atom(&mut self, value: &Sql, outcome: &Outcome) -> Region {
        let test = match outcome {
            Outcome::Null => value.clone().is_null(false),
            Outcome::Literal(Literal::Boolean(true)) if value.physical() == PhysicalType::Bool => {
                value.clone()
            }
            Outcome::Literal(literal) => Sql::value(
                ValueOp::Equal(false),
                [value.clone(), Sql::literal(literal.clone())],
            ),
        };
        let id = self.atoms.len();
        self.atoms.push(Atom {
            value: value.clone(),
            test,
        });
        self.branch(id, EMPTY, ALL)
    }

    fn opaque(&mut self, value: &Sql, outcome: &Outcome) -> Result<Region> {
        // Distinct literals of a single physical carrier are exclusive.
        // Leave unproven conversions (including numeric coercion) opaque.
        let prior = self
            .seen_literals
            .get(value)
            .copied()
            .unwrap_or(Region::EMPTY);
        let result = if value.physical() == PhysicalType::Bool && *outcome == FALSE {
            let true_rows = self.outcome(value, &TRUE)?;
            let null_rows = self.outcome(value, &Outcome::Null)?;
            let known = self.or(true_rows, null_rows)?;
            self.except(Region::ALL, known)?
        } else {
            let atom = self.atom(value, outcome);
            let area = self.except(atom, prior)?;
            if area != EMPTY {
                self.literal_regions
                    .insert(area, self.atoms.last().unwrap().test.clone());
            }
            area
        };
        let seen = self.or(prior, result)?;
        self.seen_literals.insert(value.clone(), seen);
        Ok(result)
    }

    fn outcome(&mut self, value: &Sql, outcome: &Outcome) -> Result<Region> {
        // These wrappers carry placement and typing, without changing the
        // Boolean expression or the presence of a scalar.
        let value = match value.0.as_ref() {
            Expression::Alias { value, .. } => {
                return self.outcome(value, outcome)
            }
            Expression::Value(ValueOp::LookupDemand, parts)
            | Expression::Native(NativeOp::Parenthesized, parts) => {
                return self.outcome(&parts[0], outcome)
            }
            Expression::Value(ValueOp::Scalar { carrier, .. }, parts)
                if *outcome == Outcome::Null
                    || *carrier == parts[0].physical()
                    || (*carrier == PhysicalType::Bool && matches!(outcome, &TRUE | &FALSE)) =>
            {
                return self.outcome(&parts[0], outcome)
            }
            _ => value,
        };
        let key = (value.clone(), outcome.clone());
        if let Some(&result) = self.outcomes.get(&key) {
            return Ok(result);
        }
        crate::interrupt::planning_charge(1)?;
        let constant = |matches| if matches { ALL } else { EMPTY };
        let result = if value.is_literal_null() {
            constant(*outcome == Outcome::Null)
        } else if let Some(literal) = value.constant() {
            constant(*outcome == Outcome::Literal(literal.clone()))
        } else {
            match value.0.as_ref() {
                Expression::Value(ValueOp::Case, parts) => {
                    let (fallback, arms) = parts.split_last().expect("CASE has a default");
                    self.case(arms, Some(fallback), outcome)?
                }
                Expression::Native(
                    NativeOp::Case {
                        simple: false,
                        fallback,
                    },
                    parts,
                ) => {
                    let end = parts.len() - usize::from(*fallback);
                    self.case(&parts[..end], parts.get(end), outcome)?
                }
                Expression::Value(ValueOp::Coalesce, parts)
                | Expression::Native(NativeOp::Coalesce, parts) => self.coalesce(parts, outcome)?,
                Expression::Value(ValueOp::IsNull(negated), parts)
                | Expression::Native(NativeOp::IsNull { negated, .. }, parts) => {
                    if *outcome == Outcome::Null {
                        EMPTY
                    } else {
                        let null = self.null_rows(&parts[0])?;
                        if (*outcome == TRUE) != *negated {
                            null
                        } else {
                            self.except(ALL, null)?
                        }
                    }
                }
                Expression::Native(NativeOp::Unary { op: Unary::Not, .. }, parts) => self.outcome(
                    &parts[0],
                    match outcome {
                        &TRUE => &FALSE,
                        &FALSE => &TRUE,
                        _ => outcome,
                    },
                )?,
                Expression::Value(ValueOp::Boolean { and }, parts)
                | Expression::Native(NativeOp::Predicates { and, .. }, parts) => {
                    self.predicates(*and, parts, outcome)?
                }
                Expression::Value(ValueOp::Equal(negated), parts)
                    if Self::literal_comparison(parts).is_some() =>
                {
                    self.compare_literal(parts, *negated, outcome)?
                }
                Expression::Native(
                    NativeOp::Binary {
                        op: Binary::Operator(Operator::Equal | Operator::NotEqual),
                        ..
                    },
                    parts,
                ) if Self::literal_comparison(parts).is_some() => {
                    let negated = matches!(
                        value.0.as_ref(),
                        Expression::Native(
                            NativeOp::Binary {
                                op: Binary::Operator(Operator::NotEqual),
                                ..
                            },
                            _
                        )
                    );
                    self.compare_literal(parts, negated, outcome)?
                }
                _ if *outcome == Outcome::Null && !value.nullable() => EMPTY,
                _ => self.opaque(value, outcome)?,
            }
        };
        self.outcomes.insert(key, result);
        Ok(result)
    }

    fn case(&mut self, arms: &[Sql], otherwise: Option<&Sql>, outcome: &Outcome) -> Result<Region> {
        let mut available = Region::ALL;
        let mut result = Region::EMPTY;
        for arm in arms.chunks_exact(2) {
            let test = self.true_rows(&arm[0])?;
            let selected = self.and(available, test)?;
            let matches = self.outcome(&arm[1], outcome)?;
            let arm_matches = self.and(selected, matches)?;
            result = self.or(result, arm_matches)?;
            available = self.except(available, test)?;
        }
        let rest = match otherwise {
            Some(value) => self.outcome(value, outcome)?,
            None if *outcome == Outcome::Null => Region::ALL,
            None => Region::EMPTY,
        };
        let rest = self.and(available, rest)?;
        self.or(result, rest)
    }

    fn coalesce(&mut self, parts: &[Sql], outcome: &Outcome) -> Result<Region> {
        let mut available = Region::ALL;
        let mut result = Region::EMPTY;
        for value in parts {
            if *outcome != Outcome::Null {
                let matches = self.outcome(value, outcome)?;
                let matches = self.and(available, matches)?;
                result = self.or(result, matches)?;
            }
            let null = self.null_rows(value)?;
            available = self.and(available, null)?;
        }
        Ok(if *outcome == Outcome::Null {
            available
        } else {
            result
        })
    }

    fn predicates(&mut self, and: bool, parts: &[Sql], outcome: &Outcome) -> Result<Region> {
        if *outcome == Outcome::Null {
            let t = self.predicates(and, parts, &TRUE)?;
            let f = self.predicates(and, parts, &FALSE)?;
            let known = self.or(t, f)?;
            return self.except(Region::ALL, known);
        }
        let every = and == (*outcome == TRUE);
        let mut result = if every { Region::ALL } else { Region::EMPTY };
        for part in parts {
            let matches = self.outcome(part, outcome)?;
            result = if every {
                self.and(result, matches)?
            } else {
                self.or(result, matches)?
            };
        }
        Ok(result)
    }

    fn literal_comparison(parts: &[Sql]) -> Option<(&Sql, &Literal)> {
        [(&parts[0], &parts[1]), (&parts[1], &parts[0])]
            .into_iter()
            .find_map(|(value, other)| {
                let literal = other.constant()?;
                (value.physical() == literal.physical()
                    && matches!(
                        literal,
                        Literal::Boolean(_) | Literal::Integer(_) | Literal::Text(_)
                    ))
                .then_some((value, literal))
            })
    }

    fn compare_literal(
        &mut self,
        parts: &[Sql],
        negate: bool,
        outcome: &Outcome,
    ) -> Result<Region> {
        let (value, literal) = Self::literal_comparison(parts).expect("a typed literal comparison");
        let null = self.null_rows(value)?;
        if *outcome == Outcome::Null {
            return Ok(null);
        }
        let equal = self.outcome(value, &Outcome::Literal(literal.clone()))?;
        if (*outcome == TRUE) != negate {
            Ok(equal)
        } else {
            let not_equal = self.except(Region::ALL, equal)?;
            self.except(not_equal, null)
        }
    }
}
