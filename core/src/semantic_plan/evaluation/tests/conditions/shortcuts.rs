//! Inference leaves out facts a value does not depend on and does not open
//! nested cases that its facts cannot change. Both must be invisible: the
//! same types, plans and diagnostics come out when nothing is left out.
use super::super::super::work::measured;
use super::dependencies::Linked;
use super::work::{references, References};
use super::*;

/// Random formulas over two references, a value of two carriers and the
/// linked fields. A metric of one base, or a comparison with a text, is
/// ill-typed wherever a condition leaves only the other kind of value.
struct Mixed {
    linked: Linked,
    bases: [CellId; 2],
    numbers: [CellId; 2],
    /// Nullable references, to one base or to either.
    references: Vec<CellId>,
    /// `Integer | String | Null`, stored or chosen.
    codes: Vec<CellId>,
    /// Conditions already used, to test the same subject again.
    conditions: Vec<CellId>,
    /// Diagnostics of formulas that were refused as a whole.
    refused: Vec<String>,
}

impl Mixed {
    fn new(exhaustive: bool) -> Self {
        let mut linked = Linked::new(exhaustive);
        let References { bases, fields, numbers } = references(&mut linked.model);
        let (rows, item) = (linked.model.rows, super::super::setup().1);
        let types = &linked.model.types;
        let code = ["String", "Null"].iter().fold(types["Integer"].clone(), |all, name| all.union(&types[*name]).unwrap());
        let code = super::super::application::field(&mut linked.model.cells, &rows, &item, &code, "code", true, true);
        Self {
            linked, bases, numbers, references: fields.to_vec(), codes: vec![code],
            conditions: Vec::new(), refused: Vec::new(),
        }
    }

    /// A formula refused as a whole is replaced by one that is not.
    fn accepted(&mut self, id: CellId, otherwise: CellId) -> CellId {
        let Value::Error(error) = &self.linked.model.cells[&id].1.value else { return id };
        self.refused.push(error.to_string());
        otherwise
    }

    fn pick(random: &mut Random, from: &[CellId]) -> CellId {
        from[random.below(from.len() as u64) as usize]
    }

    fn condition(&mut self, random: &mut Random) -> CellId {
        if !self.conditions.is_empty() && random.below(4) == 0 {
            return Self::pick(random, &self.conditions);
        }
        let (reference, code) = (Self::pick(random, &self.references), Self::pick(random, &self.codes));
        let id = match random.below(9) {
            0 | 1 => {
                let base = self.bases[random.below(2) as usize];
                let method = [Method::Is, Method::Is, Method::IsNot][random.below(3) as usize];
                self.linked.model.call(method, vec![Syntax::Input(1)], &[reference, base])
            }
            2 => self.linked.present(reference),
            3 => self.linked.test(Method::Eq, code, Datum::String("a".into())),
            4 => self.linked.test(Method::Eq, code, 1.into()),
            5 => self.linked.test(Method::Is, code, Datum::Null),
            6 => {
                let (left, right) = (self.condition(random), self.condition(random));
                let method = [Method::And, Method::Or][random.below(2) as usize];
                self.linked.model.call(method, vec![Syntax::Input(1)], &[left, right])
            }
            7 => {
                let inner = self.condition(random);
                self.linked.named(inner)
            }
            _ => self.linked.condition(random).0,
        };
        let flag = self.linked.model.fields[2];
        let id = self.accepted(id, flag);
        self.conditions.push(id);
        id
    }

    fn value(&mut self, random: &mut Random, depth: usize) -> CellId {
        let one = self.linked.model.number(Some(1));
        let id = match random.below(if depth == 0 { 5 } else { 10 }) {
            0 => one,
            // A metric of the target of a reference: another receiver.
            1..=3 => {
                let receiver = Self::pick(random, &self.references);
                let read = CellFormula::application(receiver, self.numbers[random.below(2) as usize]);
                self.linked.model.save(read)
            }
            4 => self.linked.value(random, 0).0,
            5 => {
                let (when, yes) = (self.condition(random), self.case(random, depth - 1));
                let no = self.value(random, depth - 1);
                self.linked.model.call(Method::Choose, vec![Syntax::Input(1), Syntax::Input(2)], &[when, yes, no])
            }
            6 => {
                let inner = self.case(random, depth - 1);
                let sum = self.linked.model.save(add(&inner, &one));
                self.linked.named(sum)
            }
            // The same fact as a member of a subset.
            7 => {
                let (when, yes, no) = (self.condition(random), self.value(random, depth - 1), self.value(random, depth - 1));
                let paid = self.linked.paid;
                let body = self.linked.model.save(super::case(&paid, &[(when, yes)], &no));
                let body = self.accepted(body, one);
                if body == one {
                    return one;
                }
                let published = Linked::formula(&mut self.linked.model, paid, body);
                self.linked.read(published)
            }
            _ => self.case(random, depth - 1),
        };
        self.accepted(id, one)
    }

    fn case(&mut self, random: &mut Random, depth: usize) -> CellId {
        let pairs = (0..1 + random.below(2))
            .map(|_| (self.condition(random), self.value(random, depth)))
            .collect::<Vec<_>>();
        let default = self.value(random, depth);
        let id = self.linked.model.case(&pairs, default);
        let n = self.linked.model.fields[3];
        self.accepted(id, n)
    }

    /// A reference and a code chosen by a condition.
    fn link(&mut self, random: &mut Random) {
        let when = self.condition(random);
        let [person, thing] = [self.references[0], self.references[1]];
        let chosen = self.linked.model.case(&[(when, person)], thing);
        self.references.push(chosen);
        let when = self.condition(random);
        let (code, one) = (self.codes[0], self.linked.model.number(Some(1)));
        let chosen = self.linked.model.case(&[(when, code)], one);
        let code = self.accepted(chosen, code);
        self.codes.push(code);
    }
}

#[test]
fn a_short_diagnostic_walk_keeps_the_inputs_of_nested_preimages() {
    for exhaustive in [false, true] {
        let mut mixed = Mixed::new(exhaustive);
        let [person, thing] = [mixed.references[0], mixed.references[1]];
        let code = mixed.codes[0];
        let missing = mixed.linked.test(Method::Is, code, Datum::Null);
        let first = mixed.linked.model.case(&[(missing, person)], thing);
        let other = mixed.linked.model.call(
            Method::IsNot, vec![Syntax::Input(1)], &[first, mixed.bases[0]],
        );
        let second = mixed.linked.model.case(&[(other, person)], thing);
        let size = mixed.linked.model.save(CellFormula::application(second, mixed.numbers[1]));
        let equal = mixed.linked.test(Method::Eq, code, Datum::String("a".into()));
        let one = mixed.linked.model.number(Some(1));
        let formula = super::case(&mixed.linked.paid, &[(equal, one)], &size);
        let id = mixed.linked.model.save(formula);
        assert!(matches!(&mixed.linked.model.cells[&id].1.value,
            Value::Error(error) if error.message.contains("not applicable")));
    }
}

#[test]
fn shortcuts_change_no_type_plan_or_diagnostic() {
    const MODELS: u64 = 300;
    let (mut contexts, mut refused, mut undecided) = ([0, 0], BTreeMap::new(), 0);
    for seed in 1..=MODELS {
        let [normal, exhaustive] = [false, true].map(|exhaustive| {
            let (mixed, work) = measured(|| {
                let mut mixed = Mixed::new(exhaustive);
                let mut random = Random(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15));
                mixed.link(&mut random);
                mixed.link(&mut random);
                mixed.case(&mut random, 3);
                mixed
            });
            contexts[usize::from(exhaustive)] += mixed.linked.model.contexts;
            undecided += work.undecided.len();
            mixed
        });
        assert_eq!(normal.refused, exhaustive.refused, "seed {seed}");
        let (cells, expected) = (&normal.linked.model.cells, &exhaustive.linked.model.cells);
        assert!(cells.keys().eq(expected.keys()), "seed {seed}: other formulas");
        for (id, (formula, value)) in cells {
            let expected = &expected[id].1;
            assert_eq!(
                (value.type_id(), crate::canonical::key(value).unwrap()),
                (expected.type_id(), crate::canonical::key(expected).unwrap()),
                "seed {seed}: {formula:?}\nnormal {value:?}\nexhaustive {expected:?}",
            );
        }
        for error in normal.refused {
            *refused.entry(error).or_insert(0) += 1;
        }
    }
    eprintln!("contexts {contexts:?}, undecided {undecided}, refused {refused:#?}");
    assert!(contexts[0] < contexts[1]);
    // Both kinds of ill-typed branch occur.
    assert!(undecided > 0 && refused.values().sum::<usize>() > MODELS as usize / 10);
}
