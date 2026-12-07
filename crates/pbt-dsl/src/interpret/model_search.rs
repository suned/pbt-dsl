//! Searching the model for a path to each rule (ADR 0058): before the run, a search of the model alone,
//! without the services, finds a short sequence of actions that applies each rule of the specification;
//! each is then replayed against the services as the start of a test case, by steering the choices it
//! draws, and goes on at random.
//!
//! The search runs the specification's actions on the model a run keeps, with its imitations of the
//! dependencies, as a service that does what the specification says would: the rule that holds, one of its
//! alternatives, a fresh value for everything the service chooses (an `any` in the response), or the value
//! its condition says it equals, and the `afterwards` lines. What the rule's lines say the service does to
//! an imitated dependency is applied to the imitation, and what an imitation delivers is delivered as in a
//! run, routed between imitations first, and what a line says the service sends a dependency described by
//! a specification is sent to its imitation, whose answer the rules read (ADR 0078). What such a dependency
//! owes is left out. It draws at random and builds on sequences that applied a rule first, as a
//! run does (ADR 0057), then shortens each rule's sequence by deleting steps while its last still applies
//! the rule.
//!
//! The search for paths draws up to 20,000 sequences, however long they take, so that a run is the same
//! from its seed on any machine, and stops once every rule has a path.
//!
//! The same search, run for its own sake rather than before a run, simulates the model and checks the
//! invariants after every step: one that the model breaks, with no service running, is a mistake in the
//! specification.
//! Its sequence is shortened by deleting steps while it still breaks the invariant. An invariant the model
//! cannot evaluate, such as one comparing a value the service chose with a number, is not judged.

use std::collections::VecDeque;
use std::time::Duration;

use pbt_runtime::Span;
use pbt_runtime::rng::Rng;
use pbt_runtime::stateful::Rebuilt;

use super::*;

/// One step of a path: an action, the choices each of its arguments drew and the values they drew, which
/// of its rule's alternatives applied, and the seed of what the imitations choose during it, with what a
/// delivery delivered. `id` names the fresh values it makes, so that they keep their names when an earlier
/// step is deleted.
#[derive(Debug, Clone)]
pub(crate) struct Step {
    id: usize,
    action: usize,
    args: Vec<Vec<u64>>,
    values: Vec<Value>,
    alternative: usize,
    seed: u64,
    delivered: Option<Value>,
    /// Whether the step's own operation was refused, such as a message SQS cannot carry: a run draws
    /// other values then, so the search draws another step rather than stopping.
    refused: std::cell::Cell<bool>,
}

/// A path to a rule, by its action and group.
#[derive(Debug, Clone)]
pub(crate) struct Plan {
    rule: (usize, usize),
    steps: Vec<Step>,
}

/// An invariant the model breaks: a sequence of actions after which the specification contradicts
/// itself, found before any service runs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModelBreak {
    /// The invariant, the condition it broke, and the state that condition read.
    pub invariant: String,
    pub expected: String,
    pub observed: String,
    /// The steps, each as its action and the values its arguments drew.
    pub steps: Vec<String>,
}

impl std::fmt::Display for ModelBreak {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        writeln!(
            f,
            "in `{}`: the model breaks it, with no service running, after",
            self.invariant
        )?;
        for (i, step) in self.steps.iter().enumerate() {
            writeln!(f, "  {}. {step}", i + 1)?;
        }
        writeln!(f, "  expected: {}", self.expected)?;
        write!(f, "  observed: {}", self.observed)
    }
}

/// How many sequences the search for paths draws at most, and how many steps a sequence has at most. The
/// search that checks the invariants is given its number of sequences.
const SEQUENCES: usize = 20_000;
const SEQUENCE_STEPS: usize = 30;

/// What the search found, the paths still to replay, the one being replayed, and how the replays went.
#[derive(Debug, Default)]
pub(crate) struct Planning {
    /// Whether the search has run, and how long it took.
    pub searched: Option<Duration>,
    /// The rules it found a path to, by action and group.
    pub found: BTreeSet<(usize, usize)>,
    /// The actions the model could not follow, such as one that reads what only the run holds, by index:
    /// a rule after them may have no path in the model and still be reached by the run.
    pub unfollowed: BTreeSet<usize>,
    /// The rules whose path was replayed, and those whose replayed path did not apply them.
    pub replayed: BTreeSet<(usize, usize)>,
    pub missed: BTreeSet<(usize, usize)>,
    queue: VecDeque<Plan>,
    /// The plan being replayed, and the next of its steps.
    active: Option<(Plan, usize)>,
    /// The plan of the test case running, for checking whether it applied its rule.
    current: Option<Plan>,
    /// The commands the next test case that starts afresh is to run as the same commands, and those the
    /// test case running is, with the next of them: the shrinker rebuilding a case without some commands.
    rebuild: Option<Vec<Rebuilt<Call>>>,
    rebuilding: Option<(Vec<Rebuilt<Call>>, usize)>,
}

/// What a search of the model found: the first path to each rule, the actions it could not follow, and
/// a path after which an invariant, by its index, does not hold, when it checked them.
struct Searched {
    found: BTreeMap<(usize, usize), Vec<Step>>,
    unfollowed: BTreeSet<usize>,
    broken: Option<(Vec<Step>, usize)>,
}

/// What a search of the model is for: paths to the rules, until every rule has one, or broken invariants,
/// checked after every step of up to its number of sequences.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Purpose {
    Paths,
    Invariants(usize),
}

/// An action a step applies, with its arguments, and for a delivery, what it takes, as its dependency
/// names it.
type Taken = (usize, Vec<(String, Value)>, Option<Val>);

/// The choices of a step after what the dependencies hold for one another was routed, where they are, at
/// its start.
type Routed = Choices;

/// The model's state during the search: the model a run keeps.
type Abstract = Model;

/// A value the service or a dependency chooses, unlike any other in the path.
fn fresh(step: usize, k: usize) -> Value {
    Value::Text(format!("~{step}.{k}"))
}

impl Spec {
    /// Simulates the model alone, with no service running, for a sequence of actions after which an
    /// invariant does not hold: a mistake in the specification. It draws up to `sequences` sequences, and
    /// stops at the first that breaks one.
    pub fn simulate(&self, seed: u64, sequences: usize) -> Option<ModelBreak> {
        let initial = self.init_model();
        let searched = self.search(&initial, seed, Purpose::Invariants(sequences));
        searched
            .broken
            .map(|(path, inv)| self.model_break(&initial, &path, inv))
    }

    /// Searches the model for a path to each rule, with the run's seed, and queues the paths for replay,
    /// the deepest first.
    pub(super) fn plan(&self, seed: u64) {
        let start = Instant::now();
        let initial = self.init_model();
        let Searched {
            found, unfollowed, ..
        } = self.search(&initial, seed, Purpose::Paths);
        let mut plans: Vec<Plan> = found
            .iter()
            .map(|(rule, path)| Plan {
                rule: *rule,
                steps: self.shorten(&initial, path, *rule),
            })
            .collect();
        // The deepest first, so that the rules hardest to reach by chance are replayed first.
        plans.sort_by_key(|p| std::cmp::Reverse(p.steps.len()));
        let mut planning = self.planning.lock().unwrap_or_else(|e| e.into_inner());
        planning.found = found.into_keys().collect();
        planning.unfollowed = unfollowed;
        planning.queue = plans.into();
        planning.searched = Some(start.elapsed());
    }

    /// Draws sequences of steps from `initial`, half of them from the end of a sequence that found a rule
    /// first, keeping the first path to each rule, and, for `Purpose::Invariants`, the first path after
    /// which an invariant does not hold.
    fn search(&self, initial: &Abstract, seed: u64, purpose: Purpose) -> Searched {
        let mut found: BTreeMap<(usize, usize), Vec<Step>> = BTreeMap::new();
        // Each sequence that found a rule, with the model where it ended, to go on from.
        let mut kept: Vec<(Vec<Step>, Abstract)> = Vec::new();
        let mut unfollowed = BTreeSet::new();
        let mut ids = 0;
        let mut rng = Rng::new(seed ^ 0x006d_6f64_656c);
        let sequences = match purpose {
            Purpose::Paths => SEQUENCES,
            Purpose::Invariants(n) => n,
        };
        // The first path to a rule is the one kept, so once every rule has one, more sequences change
        // nothing.
        let rules: usize = self.program.actions.iter().map(groups_len).sum();
        for _ in 0..sequences {
            if purpose == Purpose::Paths && found.len() == rules {
                break;
            }
            let (mut path, mut at) = if !kept.is_empty() && rng.up_to(1) == 1 {
                kept[rng.up_to(kept.len() as u64 - 1) as usize].clone()
            } else {
                (Vec::new(), initial.clone())
            };
            let mut new = false;
            let mut failed = false;
            for _ in 0..SEQUENCE_STEPS {
                let Some((mut step, routed)) = self.random_step(&mut at, &mut rng, ids) else {
                    break;
                };
                ids += 1;
                step.values = self.arg_values(&at, &step);
                let Some(key) = self.model_step(&mut at, &mut step, routed) else {
                    if step.refused.get() {
                        continue;
                    }
                    unfollowed.insert(step.action);
                    failed = true;
                    break;
                };
                path.push(step);
                if matches!(purpose, Purpose::Invariants(_))
                    && let Some(inv) = self.broken_invariant(&at)
                {
                    return Searched {
                        found,
                        unfollowed,
                        broken: Some((path, inv)),
                    };
                }
                if let std::collections::btree_map::Entry::Vacant(e) = found.entry(key) {
                    e.insert(path.clone());
                    new = true;
                }
            }
            if !new {
                continue;
            }
            // A step that fails leaves the model part way through it: the steps before it are run again.
            if failed {
                at = initial.clone();
                let mut again = path.clone();
                if !again
                    .iter_mut()
                    .all(|s| self.model_step(&mut at, s, None).is_some())
                {
                    continue;
                }
            }
            kept.push((path, at));
        }
        Searched {
            found,
            unfollowed,
            broken: None,
        }
    }

    /// The first invariant, by its index, that does not hold at `at`. A condition the model cannot
    /// evaluate is not judged.
    fn broken_invariant(&self, at: &Abstract) -> Option<usize> {
        let env = Env {
            args: &[],
            bindings: &[],
            state: &at.state,
            defs: &self.program.randoms,
            members: Some(&at.members),
        };
        self.program.invariants.iter().position(|inv| {
            inv.conditions
                .iter()
                .any(|c| matches!(truth(c, &env), Ok(false)))
        })
    }

    /// `path`, which breaks invariant `inv`, shortened to the fewest steps that still break it, and shown.
    fn model_break(&self, initial: &Abstract, path: &[Step], inv: usize) -> ModelBreak {
        // The sequence breaks `inv` once it has run, or at an earlier step.
        let breaks = |steps: &mut [Step]| {
            let mut at = initial.clone();
            for s in steps.iter_mut() {
                self.repair(&at, s);
                if self.model_step(&mut at, s, None).is_none() {
                    return false;
                }
                if self.broken_invariant(&at) == Some(inv) {
                    return true;
                }
            }
            false
        };
        let mut best = path.to_vec();
        loop {
            let mut shorter = false;
            for i in (0..best.len()).rev() {
                let mut candidate = best.clone();
                candidate.remove(i);
                if breaks(&mut candidate) {
                    best = candidate;
                    shorter = true;
                }
            }
            if !shorter {
                break;
            }
        }
        let mut at = initial.clone();
        let mut steps = Vec::new();
        let mut last = 0;
        for s in &mut best {
            last = s.action;
            self.repair(&at, s);
            let values = self.arg_values(&at, s);
            self.model_step(&mut at, s, None);
            let action = &self.program.actions[s.action].name;
            let mut shown = action.clone();
            for v in values {
                shown.push_str(&format!(" {v}"));
            }
            steps.push(shown);
            if self.broken_invariant(&at) == Some(inv) {
                break;
            }
        }
        let def = &self.program.invariants[inv];
        let env = Env {
            args: &[],
            bindings: &[],
            state: &at.state,
            defs: &self.program.randoms,
            members: Some(&at.members),
        };
        let cond = def
            .conditions
            .iter()
            .find(|c| matches!(truth(c, &env), Ok(false)))
            .expect("the invariant is broken");
        ModelBreak {
            invariant: def.name.clone(),
            expected: crate::format::expr(cond),
            observed: format!(
                "after `{}`, {}",
                self.program.actions[last].name,
                read(cond, &at.state)
            ),
            steps,
        }
    }

    /// A step drawn at random among the actions that are ready in the model: an action that a dependency
    /// delivers to, when the dependency has something to deliver once what it holds for others is routed.
    /// What the dependencies hold for one another is routed in `at`, as at the start of any step.
    fn random_step(
        &self,
        at: &mut Abstract,
        rng: &mut Rng,
        id: usize,
    ) -> Option<(Step, Option<Routed>)> {
        let defs = &self.program.randoms;
        let sources = random::Sources {
            earlier: &at.drawn,
            members: &at.members,
            defs,
        };
        // Not drawn from `rng`, so that what the search draws is as it was before the imitations were in
        // the model, for a specification without dependencies.
        let seed = step_seed(id);
        let Value::Time(now) = at.state[NOW] else {
            unreachable!("checked: `now` is a time")
        };
        let routed = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let mut c = Choices::random(seed);
            self.route(&mut at.infra, &mut at.routing, &mut c, now);
            c
        }))
        .ok();
        let at = &*at;
        let ready: Vec<usize> = (0..self.program.actions.len())
            .filter(|&i| {
                let action = &self.program.actions[i];
                if let Some(op) = action.operation.as_ref().filter(|op| op.delivers.is_some()) {
                    if routed.is_none() {
                        return false;
                    }
                    return match self.function_target(op) {
                        Some(f) => at.routing.queues[f].ready(now),
                        None => at.infra[self.dependency_index(&op.dependency)]
                            .ready(&op.operation, &op.resource),
                    };
                }
                action
                    .params
                    .iter()
                    .all(|(_, r)| random::ready(&defs[*r].alts, &sources))
            })
            .collect();
        if ready.is_empty() {
            return None;
        }
        let action = ready[rng.up_to(ready.len() as u64 - 1) as usize];
        // What a delivery takes is what its dependency delivers, not drawn.
        let delivers = self.program.actions[action]
            .operation
            .as_ref()
            .is_some_and(|op| op.delivers.is_some());
        let args = self.program.actions[action]
            .params
            .iter()
            .filter(|_| !delivers)
            .map(|(_, r)| {
                let mut c = Choices::random(rng.next_u64());
                random::draw(&defs[*r].alts, &sources, &mut c);
                c.into_record().drawn
            })
            .collect();
        Some((
            Step {
                id,
                action,
                args,
                values: Vec::new(),
                alternative: rng.up_to(63) as usize,
                seed,
                delivered: None,
                refused: std::cell::Cell::new(false),
            },
            routed,
        ))
    }

    /// Runs `step` on the model, and notes what it delivered. Returns the rule it applied, or `None` when it
    /// cannot run there, or the model cannot follow it: then the path stops there.
    ///
    /// The step changes the model where it is: when it fails, the model is left part way through, and the
    /// caller drops it, unless the step's own operation was refused: then the model is as it was once what
    /// the dependencies hold for one another was routed at the start of the step.
    /// `routed` is the step's choices once what the dependencies hold was routed in `at`, when the step was
    /// drawn on this model.
    fn model_step(
        &self,
        at: &mut Abstract,
        step: &mut Step,
        routed: Option<Routed>,
    ) -> Option<(usize, usize)> {
        let (applied, delivered) = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            self.try_model_step(at, &*step, step.id, routed)
        }))
        .ok()
        .flatten()?;
        step.delivered = delivered;
        Some(applied)
    }

    fn try_model_step(
        &self,
        at: &mut Abstract,
        step: &Step,
        position: usize,
        routed: Option<Routed>,
    ) -> Option<((usize, usize), Option<Value>)> {
        let defs = &self.program.randoms;
        let action = &self.program.actions[step.action];
        let Value::Time(now) = at.state[NOW] else {
            unreachable!("checked: `now` is a time")
        };
        // What the dependencies hold for others reaches it first, as at the start of a step in a run
        // (ADR 0047).
        let mut c = routed.unwrap_or_else(|| {
            let mut c = Choices::random(step.seed);
            self.route(&mut at.infra, &mut at.routing, &mut c, now);
            c
        });
        let mut infra = std::mem::take(&mut at.infra);
        let mut routing = std::mem::take(&mut at.routing);
        // A step whose own operation is refused leaves the model as it was before the `eventually` lines
        // below happened.
        let own = action.operation.as_ref().filter(|op| op.delivers.is_none());
        let before = (own.is_some() && !at.deferred.is_empty()).then(|| infra.clone());
        // What earlier `eventually` lines said the service does, it may do by now (ADR 0052). The model
        // itself changes only once the step's own operation is done.
        let mut later = Vec::new();
        for (d, observation, resource, values) in at.deferred.clone() {
            if c.draw(1) == 1 {
                later.push((d, observation, resource, values));
                continue;
            }
            let mut chooser = Recording {
                c: &mut c,
                drawn: Vec::new(),
                departures: Vec::new(),
            };
            infra[d].apply_observed(now, &observation, &resource, &values, &mut chooser)?;
        }
        // The actions the step applies, with their arguments, and for a delivery, what each takes, as its
        // dependency names it.
        let mut taken: Vec<Taken> = Vec::new();
        // For a request the specification sends a dependency described by a specification, the fields of
        // its imitation's answer.
        let mut answer = None;
        let mut delivered = None;
        let mut function_event = None;
        let mut put = Vec::new();
        let delivering = action.operation.as_ref().filter(|op| op.delivers.is_some());
        if let Some(op) = delivering {
            let d = self.dependency_index(&op.dependency);
            let function = self.function_target(op);
            let ready = match function {
                Some(f) => routing.queues[f].ready(now),
                None => infra[d].ready(&op.operation, &op.resource),
            };
            if !ready {
                return None;
            }
            // What is delivered, and to which actions, as a run draws it (ADR 0038, 0062).
            let call = self.delivery(at, &infra, &routing, step.action, &mut c, now);
            let delivery = call.delivery.clone()?;
            let mut replay = Replay {
                choices: &delivery.choices,
                at: 0,
            };
            let locals: Vec<Val> = match function {
                Some(f) => {
                    let (i, _) = routing.queues.get_mut(f)?.deliver(now, &mut replay);
                    function_event = Some((f.to_string(), i));
                    vec![Val::Null]
                }
                None => {
                    infra[d]
                        .perform(now, &op.operation, &op.resource, &[], &mut replay)
                        .ok()?
                        .delivered
                }
            };
            let calls: Vec<&Call> = std::iter::once(&call).chain(&delivery.more).collect();
            if calls.iter().any(|c| c.untaken) || calls.len() != locals.len() {
                return None;
            }
            delivered = call.delivered.clone();
            for (call, local) in calls.into_iter().zip(locals) {
                taken.push((call.index, call.args.clone(), Some(local)));
            }
        } else {
            let mut args = Vec::new();
            let sources = random::Sources {
                earlier: &at.drawn,
                members: &at.members,
                defs,
            };
            for ((name, r), choices) in action.params.iter().zip(&step.args) {
                if !random::ready(&defs[*r].alts, &sources) {
                    return None;
                }
                let mut c = Choices::replay(choices);
                args.push((name.clone(), random::draw(&defs[*r].alts, &sources, &mut c)));
            }
            // The specification's own `do` line on a dependency (ADR 0038).
            if let Some(op) = &action.operation {
                let no_state = self.outputs_state();
                let env = Env {
                    args: &args,
                    bindings: &[],
                    state: &no_state,
                    defs,
                    members: None,
                };
                let values = op
                    .args
                    .iter()
                    .map(|(n, e)| eval(e, &env).ok().map(|v| (n.clone(), to_val(&v))))
                    .collect::<Option<Vec<_>>>()?;
                let d = self.dependency_index(&op.dependency);
                let mut chooser = Recording {
                    c: &mut c,
                    drawn: Vec::new(),
                    departures: Vec::new(),
                };
                let performed =
                    match infra[d].perform(now, &op.operation, &op.resource, &values, &mut chooser)
                    {
                        Ok(p) => p,
                        Err(Refusal::Refused(_)) => {
                            step.refused.set(true);
                            at.infra = before.unwrap_or(infra);
                            at.routing = routing;
                            return None;
                        }
                        Err(Refusal::Mistake(_)) => return None,
                    };
                for (n, v) in op.binds.iter().zip(&performed.binds) {
                    let v = self.val_of(&routing, d, v);
                    put.push((n.clone(), v.clone()));
                    args.push((n.clone(), v));
                }
                // What it answers at once, such as a sign-in's tokens, is the step's response (ADR 0049).
                if !performed.results.is_empty() {
                    let handle = self.handle_word(d);
                    answer = Some(
                        performed
                            .results
                            .iter()
                            .map(|(n, v)| (n.clone(), from_val(v, handle)))
                            .collect(),
                    );
                }
            }
            if let Some(req) = &action.request {
                answer = self.model_request(at, &mut infra, req, &args, now, &mut c)?;
            }
            taken.push((step.action, args, None));
        }
        at.deferred = later;
        let mut k = 0;
        let mut first = None;
        let mut handled = Vec::new();
        for (index, args, local) in taken {
            let (group, results) = self.apply_taken(
                at,
                &mut infra,
                &routing,
                index,
                args,
                answer.as_deref(),
                step,
                position,
                &mut k,
                &mut c,
            )?;
            first.get_or_insert((index, group));
            handled.push((local, results));
        }
        // What the service was done with, as the rules say it was (ADR 0078).
        if let Some(op) = delivering {
            let d = self.dependency_index(&op.dependency);
            for (local, results) in handled {
                let results: Vec<(String, Val)> = results
                    .iter()
                    .map(|(n, v)| (n.clone(), to_val(v)))
                    .collect();
                match &function_event {
                    Some((f, i)) => {
                        let ok = !results
                            .iter()
                            .any(|(n, v)| n == "succeeded" && *v == Val::Bool(false));
                        routing.queues.get_mut(f)?.complete(*i, ok, "", now);
                    }
                    None => {
                        infra[d].apply_handled(now, &op.operation, local.as_ref()?, &results)?
                    }
                }
            }
        }
        at.infra = infra;
        at.routing = routing;
        // What the service was done with changed the dependencies after the rule read them.
        if delivering.is_some() {
            let mut state = std::mem::take(&mut at.state);
            self.read_infra(&at.infra, &mut state);
            at.state = state;
        }
        self.record_puts(at, &action.name, &put);
        at.step += 1;
        Some((first?, delivered))
    }

    /// Applies action `index` with `args` to the model: the rule that holds, one of its alternatives, what
    /// its lines say the service does to the imitated dependencies, applied to them, and its `afterwards`
    /// lines. Returns the rule's group and the fields of its response.
    #[allow(clippy::too_many_arguments)]
    fn apply_taken(
        &self,
        at: &mut Abstract,
        infra: &mut [Box<dyn Instance>],
        routing: &infra::Routing,
        index: usize,
        args: Vec<(String, Value)>,
        answer: Option<&[(String, Value)]>,
        step: &Step,
        position: usize,
        k: &mut usize,
        c: &mut Choices,
    ) -> Option<(usize, Vec<(String, Value)>)> {
        let defs = &self.program.randoms;
        let action = &self.program.actions[index];
        let Value::Time(now) = at.state[NOW] else {
            unreachable!("checked: `now` is a time")
        };
        // The action's calls to dependencies described by a specification are sent to their imitations, and
        // what they answer is what the rules read (ADR 0031).
        let mut answered: Vec<(String, Value)> = Vec::new();
        for def in action.effects.iter().filter(|d| is_call(d)) {
            self.model_call(at, infra, def, &args, &mut answered, position, k, now, c)?;
        }
        let answers_known = action
            .call_bindings
            .iter()
            .all(|n| answered.iter().any(|(m, _)| m == n));
        let mut alternative = step.alternative;
        let first = if answers_known {
            // What the calls changed is read; without calls, the model holds what the dependencies do.
            let read;
            let state = if answered.is_empty() {
                &at.state
            } else {
                let mut state = at.state.clone();
                self.read_infra(infra, &mut state);
                read = state;
                &read
            };
            let env = Env {
                args: &args,
                bindings: &answered,
                state,
                defs,
                members: Some(&at.members),
            };
            rule(action, &env).ok()?
        } else {
            // What a dependency answered during the step that no line here sends, any rule may read, as it
            // may answer either way.
            let mut groups: Vec<&check::Rule> = Vec::new();
            for r in &action.rules {
                if groups.last().is_none_or(|g| g.group != r.group) {
                    groups.push(r);
                }
            }
            let r = groups[alternative % groups.len()];
            alternative /= groups.len();
            r
        };
        let group: Vec<&check::Rule> = action
            .rules
            .iter()
            .filter(|r| r.group == first.group)
            .collect();
        // The alternative the step drew, or the next whose lines the dependencies' answers meet, as a run
        // tells them apart by what it observed (ADR 0031).
        // Every attempt draws the same choices, so that a dependency answers it as it would the others.
        let seed = c.draw(u64::MAX);
        for attempt in 0..group.len() {
            let r = group[(alternative + attempt) % group.len()];
            let mut c = Choices::random(seed);
            let c = &mut c;
            // The last is tried on the model itself, which the step's caller drops if it fails.
            if attempt + 1 == group.len() {
                let fields = self.apply_rule(
                    at,
                    infra,
                    routing,
                    index,
                    r,
                    &args,
                    &answered,
                    answer,
                    answers_known.then_some(first.group),
                    position,
                    k,
                    c,
                )?;
                return Some((first.group, fields));
            }
            let mut tried = at.clone();
            let mut tried_infra = infra.to_vec();
            let mut tried_k = *k;
            if let Some(fields) = self.apply_rule(
                &mut tried,
                &mut tried_infra,
                routing,
                index,
                r,
                &args,
                &answered,
                answer,
                answers_known.then_some(first.group),
                position,
                &mut tried_k,
                c,
            ) {
                *at = tried;
                infra.clone_from_slice(&tried_infra);
                *k = tried_k;
                return Some((first.group, fields));
            }
        }
        None
    }

    /// Applies alternative `r` of action `index`'s rule: its calls, what its lines say the service does to
    /// the imitated dependencies, and its `afterwards` lines. With `group`, the rule must still hold once
    /// the step's lines have changed what the dependencies hold. Returns the fields of its response.
    #[allow(clippy::too_many_arguments)]
    fn apply_rule(
        &self,
        at: &mut Abstract,
        infra: &mut [Box<dyn Instance>],
        routing: &infra::Routing,
        index: usize,
        r: &check::Rule,
        args: &[(String, Value)],
        answered: &[(String, Value)],
        answer: Option<&[(String, Value)]>,
        group: Option<usize>,
        position: usize,
        k: &mut usize,
        c: &mut Choices,
    ) -> Option<Vec<(String, Value)>> {
        let defs = &self.program.randoms;
        let action = &self.program.actions[index];
        let Value::Time(now) = at.state[NOW] else {
            unreachable!("checked: `now` is a time")
        };
        let args = args.to_vec();
        let mut bindings = answered.to_vec();
        for (i, name) in action.call_bindings.iter().enumerate() {
            if !bindings.iter().any(|(n, _)| n == name) {
                bindings.push((name.clone(), fresh(position, 1000 + i)));
            }
        }
        for def in r.effects.iter().filter(|d| is_call(d)) {
            self.model_call(at, infra, def, &args, &mut bindings, position, k, now, c)?;
        }
        let mut fields = Vec::new();
        for (name, pattern) in &r.fields {
            // What a dependency's imitation answered must meet the pattern, which binds from it.
            if let Some(answer) = answer {
                let actual = answer
                    .iter()
                    .find(|(n, _)| n == name)
                    .map_or(Value::Null, |(_, v)| v.clone());
                let env = Env {
                    args: &args,
                    bindings: &bindings,
                    state: &at.state,
                    defs,
                    members: Some(&at.members),
                };
                let mut bound = Vec::new();
                if !field_matches(pattern, &actual, &env, &r.bindings, &mut bound).ok()? {
                    return None;
                }
                bindings.extend(bound);
                fields.push((name.clone(), actual));
                continue;
            }
            let v = self.model_value(pattern, at, &args, &mut bindings, None, position, k);
            fields.push((name.clone(), v.unwrap_or(Value::Null)));
        }
        // What the service does to the imitated dependencies, as the rule's lines and the action's say, done
        // to the imitations (ADR 0078).
        let defs_of: Vec<&EffectDef> = r
            .effects
            .iter()
            .chain(&action.effects)
            .filter(|d| matches!(d.kind, EffectDefKind::Dependency { .. }))
            .collect();
        let lines = {
            let env = Env {
                args: &args,
                bindings: &bindings,
                state: &at.state,
                defs,
                members: Some(&at.members),
            };
            expand(&defs_of, &env).ok()?
        };
        for line in &lines {
            let EffectDefKind::Dependency {
                dependency,
                observation,
                resource,
                fields: line_fields,
                binds,
            } = &line.def.kind
            else {
                unreachable!("a line about a dependency")
            };
            let mut seen = bindings.clone();
            seen.extend(line.each.iter().cloned());
            let mut values = Vec::new();
            for (n, e) in line_fields {
                let v = self.model_value(
                    e,
                    at,
                    &args,
                    &mut seen,
                    line.def.where_.as_ref(),
                    position,
                    k,
                )?;
                values.push((n.clone(), to_val(&v)));
            }
            let d = self.dependency_index(dependency);
            // A value of a field that is text on the wire, such as a message group, is its text.
            if let Some(o) = crate::imitation::imitation(&self.program.dependencies[d].imitation)
                .and_then(|i| {
                    i.declaration()
                        .observations
                        .iter()
                        .find(|o| o.name == observation)
                })
            {
                for (n, v) in &mut values {
                    let text = o
                        .fields
                        .iter()
                        .any(|f| f.name == n && f.ty == pbt_imitation::Type::Text);
                    if let (true, Val::Int(i)) = (text, &*v) {
                        *v = Val::Text(i.to_string());
                    }
                }
            }
            // An `eventually` line may be met at a later step (ADR 0052), unless the rule reads what it makes.
            if line.def.eventually && binds.is_empty() {
                at.deferred
                    .push((d, observation.clone(), resource.clone()?, values));
                continue;
            }
            let mut chooser = Recording {
                c: &mut *c,
                drawn: Vec::new(),
                departures: Vec::new(),
            };
            let performed = infra[d].apply_observed(
                now,
                observation,
                resource.as_ref()?,
                &values,
                &mut chooser,
            )?;
            for ((_, name), v) in binds.iter().zip(&performed.binds) {
                seen.push((name.clone(), self.val_of(routing, d, v)));
            }
            bindings = seen
                .into_iter()
                .filter(|(n, _)| !line.each.iter().any(|(m, _)| m == n))
                .collect();
        }
        for (name, _) in &r.bindings {
            if !bindings.iter().any(|(n, _)| n == name) {
                bindings.push((name.clone(), fresh(position, *k)));
                *k += 1;
            }
        }
        for p in &r.picks {
            bindings.push((p.name.clone(), fresh(position, *k)));
            *k += 1;
        }
        // The rules read what the dependencies hold once the service is done with the step (ADR 0038), so
        // the rule must still hold then: one whose condition its own lines change is not followed.
        let mut state = std::mem::take(&mut at.state);
        self.read_infra(infra, &mut state);
        at.state = state;
        // And so does what the response says, such as a message deleted once its sends are in a queue.
        if answer.is_none() {
            let env = Env {
                args: &args,
                bindings: &bindings,
                state: &at.state,
                defs,
                members: Some(&at.members),
            };
            for ((_, pattern), (_, value)) in r.fields.iter().zip(&mut fields) {
                if !binds_any_in(pattern)
                    && let Ok(v) = eval(pattern, &env)
                {
                    *value = v;
                }
            }
        }
        if let Some(group) = group {
            let env = Env {
                args: &args,
                bindings: answered,
                state: &at.state,
                defs,
                members: Some(&at.members),
            };
            if rule(action, &env).ok()?.group != group {
                return None;
            }
        }
        let env = Env {
            args: &args,
            bindings: &bindings,
            state: &at.state,
            defs,
            members: Some(&at.members),
        };
        let mut changes = Vec::new();
        for u in r.updates.iter().chain(&action.updates) {
            change(&at.state, u, &env, &mut changes).ok()?;
        }
        for ch in changes {
            ch.apply(&mut at.state, &mut at.members);
        }
        for ((_, value), (_, r)) in args.iter().zip(&action.params) {
            if !at.drawn[*r].contains(value) {
                at.drawn[*r].push(value.clone());
            }
        }
        Some(fields)
    }

    /// Sends the request a call line says the service sends, as a service that meets the line sends it, to
    /// the imitation of the dependency described by a specification, with the step's choices lent to it as
    /// in a run, and binds what the line's `answered with` patterns read of the answer. `None` when the model
    /// cannot: the imitation does not answer, or the answer does not meet the patterns.
    #[allow(clippy::too_many_arguments)]
    fn model_call(
        &self,
        at: &Abstract,
        infra: &mut [Box<dyn Instance>],
        def: &EffectDef,
        args: &[(String, Value)],
        bindings: &mut Vec<(String, Value)>,
        position: usize,
        k: &mut usize,
        now: i64,
        c: &mut Choices,
    ) -> Option<()> {
        let EffectDefKind::Call {
            dependency,
            entry,
            method,
            path,
            headers,
            body,
            answered,
        } = &def.kind
        else {
            return None;
        };
        if def.each.is_some() {
            return None;
        }
        let line = def.where_.as_ref();
        let before = bindings.len();
        let mut parts = Vec::new();
        for part in &path.parts {
            parts.push(match part {
                StrPart::Lit(t) => Value::Text(t.clone()),
                StrPart::Interp(e) => self.model_value(e, at, args, bindings, line, position, k)?,
            });
        }
        let mut headers = match headers {
            Some(h) => Some(self.model_value(h, at, args, bindings, line, position, k)?),
            None => None,
        };
        let mut body = match body {
            Some(b) => Some(self.model_value(b, at, args, bindings, line, position, k)?),
            None => None,
        };
        let d = self.dependency_index(dependency);
        let request = |parts: &[Value], headers: &Option<Value>, body: &Option<Value>| {
            Some(pbt_imitation::Request {
                method: method.clone(),
                path: parts.iter().map(Value::to_text).collect(),
                headers: match headers {
                    Some(Value::Object(o)) => {
                        o.iter().map(|(n, v)| (n.clone(), v.to_text())).collect()
                    }
                    Some(_) => return None,
                    None => Vec::new(),
                },
                body: match body {
                    Some(Value::Text(t)) => t.clone().into_bytes(),
                    Some(v) => serde_json::to_vec(&v.to_json()).ok()?,
                    None => Vec::new(),
                },
                secure: false,
                entry: Some(entry.clone()),
                client: pbt_imitation::Client::Service,
            })
        };
        // A value the service chooses that the dependency reads back as an argument is one the dependency's
        // specification holds, as a service that meets both sends; and it still meets the line's
        // conditions.
        let conditions = any_conditions(def);
        let fresh_here: Vec<(String, Value)> = bindings[before..]
            .iter()
            .filter(|(_, v)| matches!(v, Value::Text(t) if t.starts_with('~')))
            .cloned()
            .collect();
        for (name, placeholder) in fresh_here {
            let Some(imitation) = spec_imitation(&*infra[d]) else {
                break;
            };
            let built = request(&parts, &headers, &body)?;
            let condition = conditions
                .iter()
                .find(|(n, _)| *n == name)
                .and_then(|(_, c)| *c);
            for _ in 0..PICK_ATTEMPTS {
                let Some(v) = imitation.draw_for(&built, &placeholder, c) else {
                    break;
                };
                let mut with = bindings.clone();
                for b in &mut with {
                    b.1 = substitute(&b.1, &placeholder, &v);
                }
                let holds = condition.is_none_or(|cond| {
                    let env = Env {
                        args,
                        bindings: &with,
                        state: &at.state,
                        defs: &self.program.randoms,
                        members: Some(&at.members),
                    };
                    matches!(truth(cond, &env), Ok(true))
                });
                if holds {
                    *bindings = with;
                    for p in &mut parts {
                        *p = substitute(p, &placeholder, &v);
                    }
                    headers = headers.map(|h| substitute(&h, &placeholder, &v));
                    body = body.map(|b| substitute(&b, &placeholder, &v));
                    break;
                }
            }
        }
        let request = request(&parts, &headers, &body)?;
        let answer = self.send_imitated(infra, d, &request, now, c)?;
        let env = Env {
            args,
            bindings,
            state: &at.state,
            defs: &self.program.randoms,
            members: Some(&at.members),
        };
        let mut bound = Vec::new();
        for (name, pattern) in answered {
            let actual = answer
                .iter()
                .find(|(n, _)| n == name)
                .map(|(_, v)| v.clone())?;
            if !field_matches(pattern, &actual, &env, &[], &mut bound).ok()? {
                return None;
            }
        }
        bindings.extend(bound);
        Some(())
    }

    /// Sends `request` to dependency `d`, described by a specification, with the step's choices lent to its
    /// imitation as in a run: the answer's `status`, `headers` and `body`, or `None` when it does not answer.
    fn send_imitated(
        &self,
        infra: &mut [Box<dyn Instance>],
        d: usize,
        request: &pbt_imitation::Request,
        now: i64,
        c: &mut Choices,
    ) -> Option<Vec<(String, Value)>> {
        let live = std::sync::Arc::clone(&self.program.dependencies[d].spec.as_ref()?.live);
        *live.lock().expect("choices") = Some(std::mem::replace(c, Choices::replay(&[])));
        let handled = infra[d].handle(now, 0, "", request, &mut pbt_imitation::WellBehaved);
        if let Some(back) = live.lock().expect("choices").take() {
            *c = back;
        }
        // What it noted of the request is the run's to check; the model needs only its state.
        infra[d].observations();
        let pbt_imitation::Handled::Answer { answer, .. } = handled else {
            return None;
        };
        let body = String::from_utf8_lossy(&answer.body).into_owned();
        let body = serde_json::from_str::<Json>(&body)
            .map(|j| from_json(&j))
            .unwrap_or(Value::Text(body));
        Some(vec![
            ("status".to_string(), Value::Num(i64::from(answer.status))),
            ("headers".to_string(), header_values(&answer.headers)),
            ("body".to_string(), body),
        ])
    }

    /// For a request line to a dependency described by a specification, sends the request to its
    /// imitation, as a run does (ADR 0031): `Some` of the answer's fields, `Some(None)` for a request to a
    /// service, and `None` when the model cannot send it.
    #[allow(clippy::option_option)]
    fn model_request(
        &self,
        at: &Abstract,
        infra: &mut [Box<dyn Instance>],
        req: &check::RequestDef,
        args: &[(String, Value)],
        now: i64,
        c: &mut Choices,
    ) -> Option<Option<Vec<(String, Value)>>> {
        let Some(d) = self
            .program
            .dependencies
            .iter()
            .position(|d| d.spec.is_some() && d.name == service_of(&req.port))
        else {
            return Some(None);
        };
        if req.protocol != "http" {
            return None;
        }
        let env = Env {
            args,
            bindings: &[],
            state: &at.state,
            defs: &self.program.randoms,
            members: Some(&at.members),
        };
        let mut request = pbt_imitation::Request {
            method: "GET".to_string(),
            path: "/".to_string(),
            headers: Vec::new(),
            body: Vec::new(),
            secure: false,
            entry: req.port.split_once('.').map(|(_, p)| p.to_string()),
            client: pbt_imitation::Client::Specification,
        };
        for (name, arg) in request_args(req, &env).ok()? {
            match (name.as_str(), arg) {
                ("METHOD", protocol::Arg::Word(m)) => request.method = m,
                ("path", protocol::Arg::Text(p)) => request.path = p,
                ("headers", protocol::Arg::Headers(h)) => request.headers.extend(h),
                ("body", protocol::Arg::Text(t)) => request.body = t.into_bytes(),
                ("body", protocol::Arg::Json(j)) => {
                    request.body = j.to_string().into_bytes();
                    request
                        .headers
                        .push(("Content-Type".into(), "application/json".into()));
                }
                _ => return None,
            }
        }
        Some(Some(self.send_imitated(infra, d, &request, now, c)?))
    }

    /// The value of a pattern, as a service that meets it gives it: each `any` the value its condition says
    /// it equals, or a fresh value, which `bindings` then names. `line` is the condition of the line the
    /// pattern stands in. `None` when the model cannot evaluate it.
    #[allow(clippy::too_many_arguments)]
    fn model_value(
        &self,
        e: &Expr,
        at: &Abstract,
        args: &[(String, Value)],
        bindings: &mut Vec<(String, Value)>,
        line: Option<&Expr>,
        position: usize,
        k: &mut usize,
    ) -> Option<Value> {
        let env = |bindings: &[(String, Value)]| -> Option<Value> {
            let env = Env {
                args,
                bindings,
                state: &at.state,
                defs: &self.program.randoms,
                members: Some(&at.members),
            };
            eval(e, &env).ok()
        };
        match &e.kind {
            ExprKind::Any(id, condition) => {
                let condition = condition.as_deref().or(line);
                let v = condition
                    .and_then(|c| equal_to(&id.name, c))
                    .and_then(|x| {
                        let env = Env {
                            args,
                            bindings,
                            state: &at.state,
                            defs: &self.program.randoms,
                            members: Some(&at.members),
                        };
                        eval(x, &env).ok()
                    })
                    .unwrap_or_else(|| {
                        *k += 1;
                        fresh(position, *k - 1)
                    });
                bindings.push((id.name.clone(), v.clone()));
                Some(v)
            }
            // A handle the service opens, such as a subscription (ADR 0034).
            ExprKind::New(id) => {
                *k += 1;
                let v = fresh(position, *k - 1);
                bindings.push((id.name.clone(), v.clone()));
                Some(v)
            }
            ExprKind::Object { spread, fields, .. } => {
                let mut out = match spread {
                    Some(s) => match self.model_value(s, at, args, bindings, line, position, k)? {
                        Value::Object(o) => o,
                        _ => return None,
                    },
                    None => BTreeMap::new(),
                };
                for f in fields {
                    let v = self.model_value(&f.value, at, args, bindings, line, position, k)?;
                    out.insert(f.key.clone(), v);
                }
                Some(Value::Object(out))
            }
            ExprKind::List { items, .. } => Some(Value::List(
                items
                    .iter()
                    .map(|i| self.model_value(i, at, args, bindings, line, position, k))
                    .collect::<Option<_>>()?,
            )),
            _ => env(bindings),
        }
    }

    /// The values `step`'s arguments draw in the model at `at`, with its choices.
    fn arg_values(&self, at: &Abstract, step: &Step) -> Vec<Value> {
        let defs = &self.program.randoms;
        let sources = random::Sources {
            earlier: &at.drawn,
            members: &at.members,
            defs,
        };
        self.program.actions[step.action]
            .params
            .iter()
            .zip(&step.args)
            .map(|((_, r), ch)| {
                let alts = &defs[*r].alts;
                if random::ready(alts, &sources) {
                    random::draw(alts, &sources, &mut Choices::replay(ch))
                } else {
                    Value::Null
                }
            })
            .collect()
    }

    /// Gives each of `step`'s arguments whose choices no longer draw the value they drew when the step was
    /// made, after an earlier step was deleted, choices that draw it again, if a few small ones do: an
    /// argument drawn as an earlier value may be drawn from its definition's other alternatives instead.
    fn repair(&self, at: &Abstract, step: &mut Step) {
        let defs = &self.program.randoms;
        let sources = random::Sources {
            earlier: &at.drawn,
            members: &at.members,
            defs,
        };
        let params = &self.program.actions[step.action].params;
        for (k, (_, r)) in params.iter().enumerate() {
            let alts = &defs[*r].alts;
            let Some(target) = step.values.get(k) else {
                continue;
            };
            let draws = |ch: &[u64]| {
                random::ready(alts, &sources)
                    && random::draw(alts, &sources, &mut Choices::replay(ch)) == *target
            };
            if draws(&step.args[k]) {
                continue;
            }
            if let Some(found) = small_choices().into_iter().find(|ch| draws(ch)) {
                step.args[k] = found;
            }
        }
    }

    /// `path`, without every step it does not need to apply `rule` with its last. A step after a deleted
    /// one keeps the values its arguments drew where other choices draw them.
    fn shorten(&self, initial: &Abstract, path: &[Step], rule: (usize, usize)) -> Vec<Step> {
        let applies = |steps: &mut [Step]| {
            let mut at = initial.clone();
            let mut last = None;
            for s in steps.iter_mut() {
                self.repair(&at, s);
                last = self.model_step(&mut at, s, None);
                if last.is_none() {
                    return false;
                }
            }
            last == Some(rule)
        };
        let mut best = path.to_vec();
        loop {
            let mut shorter = false;
            for i in (0..best.len().saturating_sub(1)).rev() {
                let mut candidate = best.clone();
                candidate.remove(i);
                if applies(&mut candidate) {
                    best = candidate;
                    shorter = true;
                }
            }
            if !shorter {
                break;
            }
        }
        best
    }

    /// Makes the next test case that starts afresh run `steps` as the same commands (the shrinker's
    /// rebuilding of a case without some of them).
    pub(super) fn rebuild_from(&self, steps: Vec<Rebuilt<Call>>) {
        let mut planning = self.planning.lock().unwrap_or_else(|e| e.into_inner());
        planning.rebuild = Some(steps);
    }

    /// Starts replaying the next plan, when the test case starts afresh.
    pub(super) fn begin_plan(&self, c: &mut Choices) {
        let mut planning = self.planning.lock().unwrap_or_else(|e| e.into_inner());
        planning.active = None;
        planning.current = None;
        planning.rebuilding = None;
        if !c.generating() || !c.drawn().is_empty() {
            planning.rebuild = None;
            return;
        }
        if let Some(steps) = planning.rebuild.take() {
            planning.rebuilding = Some((steps, 0));
            c.steer_rest_zero(true);
            c.steer(&[1]);
            return;
        }
        let Some(plan) = planning.queue.pop_front() else {
            return;
        };
        planning.replayed.insert(plan.rule);
        planning.current = Some(plan.clone());
        planning.active = Some((plan, 0));
        // The first step's "one more command?" is drawn before the command.
        c.steer_rest_zero(true);
        c.steer(&[1]);
    }

    /// Steers what the next step of a plan, or of a case being rebuilt, draws, once the choices before its
    /// action are drawn. Returns whether the test case goes on: a rebuilt case ends with its last command.
    pub(super) fn steer_step(
        &self,
        model: &Model,
        routed: &[Box<dyn Instance>],
        routing: &infra::Routing,
        ready: &dyn Fn(usize) -> bool,
        c: &mut Choices,
        now: i64,
    ) -> bool {
        let rebuilding = {
            let planning = self.planning.lock().unwrap_or_else(|e| e.into_inner());
            planning.rebuilding.is_some()
        };
        if rebuilding {
            return self.steer_rebuilt(model, routed, routing, ready, c, now);
        }
        self.steer_planned_step(model, routed, routing, ready, c, now);
        true
    }

    /// Steers the next command of a case being rebuilt: the next of its commands that can be made now,
    /// skipping those that cannot, such as a delivery of what a deleted command sent. Ends the case when
    /// none is left.
    fn steer_rebuilt(
        &self,
        model: &Model,
        routed: &[Box<dyn Instance>],
        routing: &infra::Routing,
        ready: &dyn Fn(usize) -> bool,
        c: &mut Choices,
        now: i64,
    ) -> bool {
        let mut planning = self.planning.lock().unwrap_or_else(|e| e.into_inner());
        let (steps, next) = planning.rebuilding.as_mut().expect("a case being rebuilt");
        while *next < steps.len() {
            let target = &steps[*next];
            if let Some(values) = self.choices_for(model, routed, routing, ready, target, now) {
                c.steer(&values);
                return true;
            }
            *next += 1;
        }
        planning.rebuilding = None;
        c.steer_rest_zero(false);
        false
    }

    /// The choices that make `target`'s command now, from the action's index on: for a delivery, choices
    /// that deliver the same thing the same way; for an action, choices that draw each argument's value,
    /// the ones it drew before where they still do, then what the command drew after its arguments.
    fn choices_for(
        &self,
        model: &Model,
        routed: &[Box<dyn Instance>],
        routing: &infra::Routing,
        ready: &dyn Fn(usize) -> bool,
        target: &Rebuilt<Call>,
        now: i64,
    ) -> Option<Vec<u64>> {
        let cmd = &target.command;
        if cmd.owed.is_some() || cmd.imitated.is_some() || !ready(cmd.index) {
            return None;
        }
        let action = &self.program.actions[cmd.index];
        let mut values = vec![cmd.index as u64];
        // Whether `now` is the thing `then` was when the command was drawn: a handle of a thing with the
        // same fields, whatever its number now, or else the same value.
        let same_thing =
            |now: &Value, then: &Value| match cmd.contents.iter().find(|(v, _)| v == then) {
                Some((_, fields)) => self.put_fields(routed, routing, now).as_ref() == Some(fields),
                None => now == then,
            };
        let same_delivered = |now: &Option<Value>, then: &Option<Value>| match (now, then) {
            (Some(now), Some(then)) => same_thing(now, then),
            (None, None) => true,
            _ => false,
        };
        if action
            .operation
            .as_ref()
            .is_some_and(|op| op.delivers.is_some())
        {
            // What is delivered must still be held somewhere, else no choices deliver it: a delivery of
            // what a deleted command put is skipped without simulating every candidate.
            if let Some(then) = &cmd.delivered
                && let Some((_, fields)) = cmd.contents.iter().find(|(v, _)| v == then)
                && !(0..routed.len())
                    .any(|d| (0..).map_while(|n| routed[d].put(n)).any(|f| &f == fields))
            {
                return None;
            }
            let same = |call: &Call| {
                call.index == cmd.index
                    && call.untaken == cmd.untaken
                    && same_delivered(&call.delivered, &cmd.delivered)
                    && match (&call.delivery, &cmd.delivery) {
                        (Some(now), Some(then)) => {
                            now.departures == then.departures
                                && now.new_environment.is_some() == then.new_environment.is_some()
                                && now.more.len() == then.more.len()
                                && now
                                    .more
                                    .iter()
                                    .zip(&then.more)
                                    .all(|(a, b)| same_delivered(&a.delivered, &b.delivered))
                        }
                        (None, None) => true,
                        _ => false,
                    }
            };
            let found = small_choices().into_iter().find_map(|candidate| {
                let mut sim = Choices::replay(&candidate);
                let call = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    self.delivery(model, routed, routing, cmd.index, &mut sim, now)
                }));
                matches!(&call, Ok(call) if same(call)).then(|| sim.into_record().drawn)
            })?;
            values.extend(found);
            return Some(values);
        }
        let sources = random::Sources {
            earlier: &model.drawn,
            members: &model.members,
            defs: &self.program.randoms,
        };
        // The arguments' spans: those inside the command's that no other contains, in order.
        let mut args: Vec<Span> = target
            .spans
            .iter()
            .filter(|s| {
                !target
                    .spans
                    .iter()
                    .any(|t| t.start <= s.start && s.end <= t.end && t.len() > s.len())
            })
            .copied()
            .collect();
        args.sort_by_key(|s| s.start);
        args.dedup();
        for (k, ((_, r), (_, value))) in action.params.iter().zip(&cmd.args).enumerate() {
            let alts = &self.program.randoms[*r].alts;
            if !random::ready(alts, &sources) {
                return None;
            }
            let before = args.get(k).map(|s| target.drawn[s.start..s.end].to_vec());
            let found = before
                .into_iter()
                .chain(small_choices())
                .find_map(|candidate| {
                    let mut sim = Choices::replay(&candidate);
                    same_thing(&random::draw(alts, &sources, &mut sim), value)
                        .then(|| sim.into_record().drawn)
                })?;
            values.extend(found);
        }
        if let Some(last) = args.last() {
            values.extend(&target.drawn[last.end..]);
        }
        Some(values)
    }

    /// Steers the action and its arguments the plan's next step draws, once the choices before them are
    /// drawn: the action's index, then each argument's choices, or for a delivery, the choices that make the
    /// dependency deliver what the step takes. Stops the plan when the step's action is not ready.
    fn steer_planned_step(
        &self,
        model: &Model,
        routed: &[Box<dyn Instance>],
        routing: &infra::Routing,
        ready: &dyn Fn(usize) -> bool,
        c: &mut Choices,
        now: i64,
    ) {
        let mut planning = self.planning.lock().unwrap_or_else(|e| e.into_inner());
        let Some((plan, next)) = &planning.active else {
            return;
        };
        let step = plan.steps[*next].clone();
        let stop = |planning: &mut Planning, c: &mut Choices| {
            planning.active = None;
            c.steer_rest_zero(false);
        };
        if !ready(step.action) {
            return stop(&mut planning, c);
        }
        let action = &self.program.actions[step.action];
        if action
            .operation
            .as_ref()
            .is_some_and(|op| op.delivers.is_some())
        {
            // What the step takes, as the services' run holds it.
            let sources = random::Sources {
                earlier: &model.drawn,
                members: &model.members,
                defs: &self.program.randoms,
            };
            let target = step.delivered.clone().or_else(|| {
                action
                    .params
                    .iter()
                    .zip(&step.args)
                    .find_map(|((_, r), ch)| {
                        let alts = &self.program.randoms[*r].alts;
                        random::ready(alts, &sources)
                            .then(|| random::draw(alts, &sources, &mut Choices::replay(ch)))
                    })
            });
            let found = small_choices().into_iter().find(|candidate| {
                let mut sim = Choices::replay(candidate);
                let call = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    self.delivery(model, routed, routing, step.action, &mut sim, now)
                }));
                matches!(call, Ok(call) if call.index == step.action && !call.untaken
                    && target.as_ref().is_none_or(|t| call.args.iter().any(|(_, v)| v == t)))
            });
            let Some(found) = found else {
                return stop(&mut planning, c);
            };
            c.steer(&[step.action as u64]);
            c.steer(&found);
            return;
        }
        c.steer(&[step.action as u64]);
        for ch in &step.args {
            c.steer(ch);
        }
    }

    /// Lets what the step draws while it runs, such as a dependency's answers, be drawn at random: only
    /// the choices that pick the step are steered.
    pub(super) fn step_runs(&self, c: &mut Choices) {
        let planning = self.planning.lock().unwrap_or_else(|e| e.into_inner());
        if planning.active.is_some() || planning.rebuilding.is_some() {
            c.steer_rest_zero(false);
        }
    }

    /// Moves the plan past the step that just ran: the next step's "one more command?" draws 1, and what
    /// is drawn before its action takes 0, or, after the last step, the test case goes on at random.
    pub(super) fn step_ran(&self, c: &mut Choices) {
        let mut planning = self.planning.lock().unwrap_or_else(|e| e.into_inner());
        if let Some((steps, next)) = &mut planning.rebuilding {
            *next += 1;
            if *next < steps.len() {
                c.steer_rest_zero(true);
                c.steer(&[1]);
            } else {
                // The case ends with its last command: the next "one more command?" draws 0.
                planning.rebuilding = None;
                c.steer_rest_zero(false);
                c.steer(&[0]);
            }
            return;
        }
        let Some((plan, next)) = &mut planning.active else {
            return;
        };
        *next += 1;
        if *next < plan.steps.len() {
            c.steer_rest_zero(true);
            c.steer(&[1]);
        } else {
            planning.active = None;
            c.steer_rest_zero(false);
        }
    }

    /// Notes whether the test case that replayed a plan applied the plan's rule, once it has passed: a
    /// replayed path that does not apply its rule is reported (ADR 0058).
    pub(super) fn plan_finished(&self, model: &Model) {
        let mut planning = self.planning.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(plan) = planning.current.take()
            && !model.applied.contains(&plan.rule)
        {
            planning.missed.insert(plan.rule);
        }
    }
}

/// The seed of what the imitations choose during the step numbered `id`.
fn step_seed(id: usize) -> u64 {
    let mut z = (id as u64).wrapping_add(0x9e37_79b9_7f4a_7c15);
    z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
    z ^ (z >> 31)
}

/// How many values the search draws for a value the service chooses before it gives up on meeting its
/// condition.
const PICK_ATTEMPTS: usize = 20;

/// Whether a pattern binds a name with `any` or `new`.
fn binds_any_in(e: &Expr) -> bool {
    match &e.kind {
        ExprKind::Any(..) | ExprKind::New(_) => true,
        ExprKind::Object { spread, fields, .. } => {
            spread.iter().any(|s| binds_any_in(s)) || fields.iter().any(|f| binds_any_in(&f.value))
        }
        ExprKind::List { items, .. } => items.iter().any(binds_any_in),
        _ => false,
    }
}

/// `v` with every `from` in it, a fresh value, replaced by `to`, and in text, its text.
fn substitute(v: &Value, from: &Value, to: &Value) -> Value {
    match v {
        _ if v == from => to.clone(),
        Value::Text(t) => match from {
            Value::Text(f) if t.contains(f.as_str()) => {
                Value::Text(t.replace(f.as_str(), &to.to_text()))
            }
            _ => v.clone(),
        },
        Value::List(items) => Value::List(items.iter().map(|i| substitute(i, from, to)).collect()),
        Value::Object(o) => Value::Object(
            o.iter()
                .map(|(k, x)| (k.clone(), substitute(x, from, to)))
                .collect(),
        ),
        other => other.clone(),
    }
}

/// The names a line's `any`s bind, each with its condition, or the line's.
fn any_conditions(def: &EffectDef) -> Vec<(String, Option<&Expr>)> {
    fn walk<'e>(e: &'e Expr, line: Option<&'e Expr>, out: &mut Vec<(String, Option<&'e Expr>)>) {
        match &e.kind {
            ExprKind::Any(id, c) => out.push((id.name.clone(), c.as_deref().or(line))),
            ExprKind::Object { spread, fields, .. } => {
                spread.iter().for_each(|s| walk(s, line, out));
                fields.iter().for_each(|f| walk(&f.value, line, out));
            }
            ExprKind::List { items, .. } => items.iter().for_each(|i| walk(i, line, out)),
            ExprKind::Str(parts) => {
                for p in parts {
                    if let StrPart::Interp(x) = p {
                        walk(x, line, out);
                    }
                }
            }
            _ => {}
        }
    }
    let mut out = Vec::new();
    let line = def.where_.as_ref();
    if let EffectDefKind::Call {
        path,
        headers,
        body,
        ..
    } = &def.kind
    {
        for p in &path.parts {
            if let StrPart::Interp(x) = p {
                walk(x, line, &mut out);
            }
        }
        headers
            .iter()
            .chain(body)
            .for_each(|e| walk(e, line, &mut out));
    }
    out
}

/// The expression a condition says `name` equals, as one of the conditions joined with `and`.
fn equal_to<'e>(name: &str, condition: &'e Expr) -> Option<&'e Expr> {
    match &condition.kind {
        ExprKind::Binary(BinOp::And, a, b) => equal_to(name, a).or_else(|| equal_to(name, b)),
        ExprKind::Binary(BinOp::Eq, l, r) => match (&l.kind, &r.kind) {
            (ExprKind::Name(n), _) if n == name => Some(r),
            (_, ExprKind::Name(n)) if n == name => Some(l),
            _ => None,
        },
        _ => None,
    }
}

/// The choices to try for a delivery or an argument, smallest first: every sequence of up to three values
/// below 8.
fn small_choices() -> Vec<Vec<u64>> {
    let mut out = vec![Vec::new()];
    for len in 1..=3u32 {
        for n in 0..8u64.pow(len) {
            out.push((0..len).map(|i| (n / 8u64.pow(i)) % 8).collect());
        }
    }
    out
}
