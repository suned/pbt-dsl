//! Searching the model for a path to each rule (ADR 0058): before the run, a search of the model alone,
//! without the services, finds a short sequence of actions that applies each rule of the specification;
//! each is then replayed against the services as the start of a test case, by steering the choices it
//! draws, and goes on at random.
//!
//! The search runs the specification's actions on its state only: the rule that holds, one of its
//! alternatives, a fresh value for everything the service or a dependency chooses (an `any` in the
//! response, a `new` handle), or the value its condition says it equals, and the `afterwards` lines.
//! Effects, invariants, readiness of deliveries and what dependencies described by a specification owe
//! are left out: a delivery takes any member of the state it is drawn from. It draws at random and builds
//! on sequences that applied a rule first, as a run does (ADR 0057), then shortens each rule's sequence by
//! deleting steps while its last still applies the rule.

use std::collections::VecDeque;
use std::time::Duration;

use pbt_runtime::Span;
use pbt_runtime::rng::Rng;
use pbt_runtime::stateful::Rebuilt;

use super::*;

/// One step of a path: an action, the choices each of its arguments drew and the values they drew, and
/// which of its rule's alternatives applied. `id` names the fresh values it makes, so that they keep their
/// names when an earlier step is deleted.
#[derive(Debug, Clone)]
pub(crate) struct Step {
    id: usize,
    action: usize,
    args: Vec<Vec<u64>>,
    values: Vec<Value>,
    alternative: usize,
}

/// A path to a rule, by its action and group.
#[derive(Debug, Clone)]
pub(crate) struct Plan {
    rule: (usize, usize),
    steps: Vec<Step>,
}

/// How many sequences the search draws at most, how long it may take, and how many steps a sequence has
/// at most.
const SEQUENCES: usize = 20_000;
const TIME_LIMIT: Duration = Duration::from_secs(10);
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
    /// Whether the search runs all its sequences however long they take, rather than stopping at
    /// `TIME_LIMIT`: for measuring the shrinker over many seeds in parallel, which needs every run to search
    /// the same, however loaded the machine (see the open question on a search that stops at a time limit).
    untimed: bool,
}

/// The model's state during the search.
#[derive(Clone)]
struct Abstract {
    state: BTreeMap<String, Value>,
    members: BTreeMap<String, Vec<Value>>,
    drawn: Vec<Vec<Value>>,
}

/// A value the service or a dependency chooses, unlike any other in the path.
fn fresh(step: usize, k: usize) -> Value {
    Value::Text(format!("~{step}.{k}"))
}

impl Spec {
    /// Makes the search of the model run all its sequences, however long that takes, so that a run is the
    /// same from its seed however fast or loaded the machine is. Every copy of the specification shares it.
    pub fn search_untimed(&self) {
        self.planning
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .untimed = true;
    }

    /// Searches the model for a path to each rule, with the run's seed, and queues the paths for replay,
    /// the deepest first.
    pub(super) fn plan(&self, seed: u64) {
        let start = Instant::now();
        let untimed = self
            .planning
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .untimed;
        let model = self.init_model();
        let initial = Abstract {
            state: model.state.clone(),
            members: model.members.clone(),
            drawn: vec![Vec::new(); self.program.randoms.len()],
        };
        let mut found: BTreeMap<(usize, usize), Vec<Step>> = BTreeMap::new();
        let mut kept: Vec<Vec<Step>> = Vec::new();
        let mut unfollowed = BTreeSet::new();
        let mut ids = 0;
        let mut rng = Rng::new(seed ^ 0x006d_6f64_656c);
        for _ in 0..SEQUENCES {
            if !untimed && start.elapsed() > TIME_LIMIT {
                break;
            }
            let mut at = initial.clone();
            let mut path: Vec<Step> = Vec::new();
            if !kept.is_empty() && rng.up_to(1) == 1 {
                let prefix = &kept[rng.up_to(kept.len() as u64 - 1) as usize];
                for s in prefix {
                    if self.model_step(&mut at, s).is_none() {
                        break;
                    }
                    path.push(s.clone());
                }
            }
            let mut new = false;
            for _ in 0..SEQUENCE_STEPS {
                let Some(mut step) = self.random_step(&at, &mut rng, ids) else {
                    break;
                };
                ids += 1;
                step.values = self.arg_values(&at, &step);
                let Some(key) = self.model_step(&mut at, &step) else {
                    unfollowed.insert(step.action);
                    break;
                };
                path.push(step);
                if let std::collections::btree_map::Entry::Vacant(e) = found.entry(key) {
                    e.insert(path.clone());
                    new = true;
                }
            }
            if new {
                kept.push(path);
            }
        }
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

    /// A step drawn at random among the actions that are ready in the model.
    fn random_step(&self, at: &Abstract, rng: &mut Rng, id: usize) -> Option<Step> {
        let defs = &self.program.randoms;
        let sources = random::Sources {
            earlier: &at.drawn,
            members: &at.members,
            defs,
        };
        let ready: Vec<usize> = (0..self.program.actions.len())
            .filter(|&i| {
                self.program.actions[i]
                    .params
                    .iter()
                    .all(|(_, r)| random::ready(&defs[*r].alts, &sources))
            })
            .collect();
        if ready.is_empty() {
            return None;
        }
        let action = ready[rng.up_to(ready.len() as u64 - 1) as usize];
        let args = self.program.actions[action]
            .params
            .iter()
            .map(|(_, r)| {
                let mut c = Choices::random(rng.next_u64());
                random::draw(&defs[*r].alts, &sources, &mut c);
                c.into_record().drawn
            })
            .collect();
        Some(Step {
            id,
            action,
            args,
            values: Vec::new(),
            alternative: rng.up_to(63) as usize,
        })
    }

    /// Runs `step` on the model. Returns the rule it applied, or
    /// `None` when it cannot run there, or the model cannot follow it: then the path stops there.
    fn model_step(&self, at: &mut Abstract, step: &Step) -> Option<(usize, usize)> {
        let mut next = at.clone();
        let applied = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            self.try_model_step(&mut next, step, step.id)
        }))
        .ok()
        .flatten()?;
        *at = next;
        Some(applied)
    }

    fn try_model_step(
        &self,
        at: &mut Abstract,
        step: &Step,
        position: usize,
    ) -> Option<(usize, usize)> {
        let defs = &self.program.randoms;
        let action = &self.program.actions[step.action];
        let mut args = Vec::new();
        {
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
        }
        let mut k = 0;
        let mut chosen = |name: &str, args: &mut Vec<(String, Value)>| {
            args.push((name.to_string(), fresh(position, k)));
            k += 1;
        };
        if let Some(op) = &action.operation {
            for b in &op.binds {
                chosen(b, &mut args);
            }
            if let Some(d) = &op.delivers {
                for b in d.handle.iter().chain(&d.binds) {
                    if !args.iter().any(|(n, _)| n == b) {
                        chosen(b, &mut args);
                    }
                }
            }
        }
        // What a dependency answered the service during the step, which the rules may read, only the run
        // knows (ADR 0031): any of the rules may hold, as the dependency may answer either way.
        let mut alternative = step.alternative;
        let first = if action.call_bindings.is_empty() {
            let env = Env {
                args: &args,
                bindings: &[],
                state: &at.state,
                defs,
                members: Some(&at.members),
            };
            rule(action, &env).ok()?
        } else {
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
        let r = group[alternative % group.len()];
        let mut bindings: Vec<(String, Value)> = action
            .call_bindings
            .iter()
            .enumerate()
            .map(|(i, name)| (name.clone(), fresh(position, 1000 + i)))
            .collect();
        for (_, pattern) in &r.fields {
            self.model_pattern(pattern, at, &args, &mut bindings, position, &mut k);
        }
        for (name, _) in &r.bindings {
            if !bindings.iter().any(|(n, _)| n == name) {
                bindings.push((name.clone(), fresh(position, k)));
                k += 1;
            }
        }
        for p in &r.picks {
            bindings.push((p.name.clone(), fresh(position, k)));
            k += 1;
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
        Some((step.action, first.group))
    }

    /// Binds the names of a response pattern's `any`s: to what its condition says it equals, or to a fresh
    /// value.
    fn model_pattern(
        &self,
        e: &Expr,
        at: &Abstract,
        args: &[(String, Value)],
        bindings: &mut Vec<(String, Value)>,
        position: usize,
        k: &mut usize,
    ) {
        match &e.kind {
            ExprKind::Any(id, condition) => {
                let equal = condition.as_deref().and_then(|c| match &c.kind {
                    ExprKind::Binary(BinOp::Eq, l, r) => match (&l.kind, &r.kind) {
                        (ExprKind::Name(n), _) if *n == id.name => Some(r),
                        (_, ExprKind::Name(n)) if *n == id.name => Some(l),
                        _ => None,
                    },
                    _ => None,
                });
                let v = equal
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
                bindings.push((id.name.clone(), v));
            }
            ExprKind::Object { fields, .. } => {
                for f in fields {
                    self.model_pattern(&f.value, at, args, bindings, position, k);
                }
            }
            ExprKind::List { items, .. } => {
                for i in items {
                    self.model_pattern(i, at, args, bindings, position, k);
                }
            }
            _ => {}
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
                last = self.model_step(&mut at, s);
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
            let target = action
                .params
                .iter()
                .zip(&step.args)
                .find_map(|((_, r), ch)| {
                    let alts = &self.program.randoms[*r].alts;
                    random::ready(alts, &sources)
                        .then(|| random::draw(alts, &sources, &mut Choices::replay(ch)))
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
