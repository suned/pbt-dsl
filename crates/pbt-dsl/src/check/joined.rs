//! The infrastructure of a dependency imitated from its specification, which joins the run's (ADR 0061):
//! its queues and buses are the run's of the same name in AWS, its other resources are added, and its
//! consumers take what reaches their queues at step boundaries.

use super::*;
use pbt_imitation::Val;

/// A delivery action of a dependency imitated from its specification, on a resource of the run's
/// dependencies that its infrastructure joined (ADR 0061).
#[derive(Debug, Clone)]
pub struct ImitatedConsumer {
    /// The dependency imitated from the specification, by name.
    pub spec: String,
    /// The action, by its index among the specification's actions.
    pub action: usize,
    /// The run's dependency and resource it consumes from.
    pub dependency: String,
    pub resource: String,
}

/// The settings of a resource of kind `kind`, with the defaults for those not given, but its name.
pub(crate) fn settings_of(
    kind: &pbt_imitation::ResourceKind,
    r: &pbt_imitation::Resource,
) -> Vec<(String, Val)> {
    kind.settings
        .iter()
        .filter(|s| s.name != "name")
        .filter_map(|s| {
            let v = r
                .settings
                .iter()
                .find(|(n, _)| n == s.name)
                .map(|(_, v)| v.clone())
                .or_else(|| s.default.clone())?;
            Some((s.name.to_string(), v))
        })
        .collect()
}

/// A resource's name in AWS: its `name` setting, or, for a kind that has one, its own name. `None` for a
/// kind without a name in AWS, such as an EventBridge target.
pub(crate) fn aws_name(
    kind: &pbt_imitation::ResourceKind,
    r: &pbt_imitation::Resource,
) -> Option<String> {
    kind.settings.iter().any(|s| s.name == "name").then(|| {
        r.settings
            .iter()
            .find_map(|(n, v)| match v {
                Val::Text(t) if n == "name" => Some(t.clone()),
                _ => None,
            })
            .unwrap_or_else(|| r.name.clone())
    })
}

impl Checker {
    /// Joins the infrastructure of each dependency imitated from its specification to the run's, once
    /// every dependency is checked, and returns its consumers (ADR 0061). `spans` gives where each
    /// dependency is declared, for messages.
    pub(super) fn join_infrastructure(
        &mut self,
        spans: &BTreeMap<String, Span>,
    ) -> Vec<ImitatedConsumer> {
        // A specification the run runs live has its infrastructure in the run already (ADR 0063).
        let specs: Vec<(String, std::sync::Arc<SpecDef>)> = self
            .dependencies
            .iter()
            .filter(|d| d.live.is_none())
            .filter_map(|d| d.spec.clone().map(|s| (d.name.clone(), s)))
            .collect();
        let mut consumers = Vec::new();
        for (spec_name, spec) in specs {
            let span = spans.get(&spec_name).cloned().unwrap_or_default();
            // Each of its resources, by its dependency and name, as the run's dependency and resource.
            let mut map: BTreeMap<(String, String), (String, String)> = BTreeMap::new();
            // The resources it adds, by the run's dependency, with its settings still as it wrote them.
            let mut added: Vec<(String, pbt_imitation::Resource)> = Vec::new();
            for nd in spec
                .program
                .dependencies
                .iter()
                .filter(|d| d.spec.is_none())
            {
                let Some(imitation) = crate::imitation::imitation(&nd.imitation) else {
                    continue;
                };
                let decl = imitation.declaration();
                // The run's dependency of the same imitation and account, or a new one.
                let run = match self.dependencies.iter().position(|d| {
                    d.spec.is_none() && d.imitation == nd.imitation && d.settings == nd.settings
                }) {
                    Some(i) => i,
                    None => {
                        self.dependencies.push(DependencyDef {
                            name: format!("{spec_name}_{}", nd.name),
                            resources: Vec::new(),
                            spec: None,
                            ..nd.clone()
                        });
                        self.dependencies.len() - 1
                    }
                };
                let run_name = self.dependencies[run].name.clone();
                for r in &nd.resources {
                    let Some(kind) = decl.resource(&r.kind) else {
                        continue;
                    };
                    let same = aws_name(kind, r).and_then(|aws| {
                        self.dependencies[run]
                            .resources
                            .iter()
                            .find(|u| {
                                u.kind == r.kind && aws_name(kind, u).as_deref() == Some(&aws)
                            })
                            .cloned()
                    });
                    if let Some(u) = same {
                        if settings_of(kind, &u) != settings_of(kind, r) {
                            self.error(
                                span.clone(),
                                format!(
                                    "`{}`, which `{}` imitates, declares the {} `{}` unlike this specification's `{}.{}`; one {} in AWS is declared the same everywhere (ADR 0061)",
                                    spec.file, spec_name, r.kind, aws_name(kind, r).unwrap_or_default(), run_name, u.name, r.kind
                                ),
                            );
                        }
                        map.insert(
                            (nd.name.clone(), r.name.clone()),
                            (run_name.clone(), u.name.clone()),
                        );
                        continue;
                    }
                    let taken = |name: &str, c: &Checker| {
                        c.dependencies[run].resources.iter().any(|u| u.name == name)
                            || added.iter().any(|(d, a)| *d == run_name && a.name == name)
                    };
                    let name = if taken(&r.name, self) {
                        format!("{spec_name}_{}", r.name)
                    } else {
                        r.name.clone()
                    };
                    map.insert(
                        (nd.name.clone(), r.name.clone()),
                        (run_name.clone(), name.clone()),
                    );
                    added.push((
                        run_name.clone(),
                        pbt_imitation::Resource { name, ..r.clone() },
                    ));
                }
            }
            // What the added resources name, as the run names it.
            for (run_name, mut r) in added {
                let nested = map
                    .iter()
                    .find(|(_, (d, n))| *d == run_name && *n == r.name)
                    .map(|((d, _), _)| d.clone())
                    .unwrap_or_default();
                let imitation = self
                    .dependencies
                    .iter()
                    .find(|d| d.name == run_name)
                    .map(|d| d.imitation.clone())
                    .unwrap_or_default();
                let kind = crate::imitation::imitation(&imitation)
                    .and_then(|i| i.declaration().resource(&r.kind).cloned());
                let Some(kind) = kind else { continue };
                let mut ok = true;
                for (n, v) in &mut r.settings {
                    let Some(s) = kind.settings.iter().find(|s| s.name == n) else {
                        continue;
                    };
                    let Val::Text(t) = v else { continue };
                    match s.ty {
                        pbt_imitation::Type::Resource(_) => {
                            if let Some((_, u)) = map.get(&(nested.clone(), t.clone())) {
                                *t = u.clone();
                            }
                        }
                        pbt_imitation::Type::Reference { .. } => {
                            let found = t
                                .split_once('.')
                                .and_then(|(d, x)| map.get(&(d.to_string(), x.to_string())));
                            if let Some((d, x)) = found {
                                *t = format!("{d}.{x}");
                            }
                        }
                        pbt_imitation::Type::Function => {
                            self.error(
                                span.clone(),
                                format!(
                                    "`{}`, which `{spec_name}` imitates, has a target that invokes its function `{t}`; an imitated specification's consumers read from queues for now (ADR 0061)",
                                    spec.file
                                ),
                            );
                            ok = false;
                        }
                        _ => {}
                    }
                }
                if ok && let Some(d) = self.dependencies.iter_mut().find(|d| d.name == run_name) {
                    d.resources.push(r);
                }
            }
            // Its consumers, by what they read, as the run names it.
            for (i, a) in spec.program.actions.iter().enumerate() {
                let Some(op) = a.operation.as_ref().filter(|o| o.delivers.is_some()) else {
                    continue;
                };
                if let Some((d, r)) = map.get(&(op.dependency.clone(), op.resource.clone())) {
                    consumers.push(ImitatedConsumer {
                        spec: spec_name.clone(),
                        action: i,
                        dependency: d.clone(),
                        resource: r.clone(),
                    });
                }
            }
        }
        consumers
    }
}
