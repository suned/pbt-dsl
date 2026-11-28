//! Several specifications run together (ADR 0063). Each is checked on its own first. Then their files are
//! merged into one, which the checker sees as a specification of several services (ADR 0041):
//!
//! - each specification's names stay its own: its services, states and `random` definitions become
//!   `<prefix>__<name>`, and its actions and invariants `<stem>: <name>`, which is how reports show them;
//! - what has one name in production is one thing: the dependencies of one imitation join, their queues and
//!   buses by their names in AWS, and the dependencies run from one image at one address join, with every
//!   specification's setup, in the order named;
//! - a dependency imitated from one of the specifications runs live: it is reached where the live service
//!   is, and what the specification reads of it, its states and its `random` definitions, is the live
//!   specification's own.

use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use crate::check::{self, Program};
use crate::diag;
use crate::syntax::*;

/// One of the specifications a run names.
#[derive(Debug, Clone)]
pub(crate) struct Member {
    /// Its file's name without `.pbt`, which reports put before what belongs to it.
    pub stem: String,
    /// The prefix of its names in the merged file: the stem, with `_` for `-`.
    pub prefix: String,
    /// The file, as the run names it, and its text, for reports that name its lines (ADR 0056).
    pub file: String,
    pub src: String,
}

/// The merged specification, checked.
pub(crate) struct Merged {
    pub program: Program,
    pub members: Vec<Member>,
}

/// Merges and checks the specifications at `paths`. Errors come back rendered, ready to print.
pub(crate) fn merge(paths: &[PathBuf]) -> Result<Merged, String> {
    let mut members = Vec::new();
    let mut files = Vec::new();
    let mut programs = Vec::new();
    let mut dirs = Vec::new();
    let mut canonical = Vec::new();
    for path in paths {
        let name = path.display().to_string();
        let src = std::fs::read_to_string(path).map_err(|e| format!("{name}: {e}"))?;
        let dir = path.parent().unwrap_or(Path::new(".")).to_path_buf();
        // Each is checked on its own first, so that its mistakes are shown in its own lines.
        let spec = crate::Spec::parse_in(&name, &src, &dir)?;
        programs.push(spec.program().clone());
        let file = crate::parser::parse(&src).map_err(|d| diag::render(&name, &src, &[d]))?;
        let (file, _) = crate::names::expand(&file);
        files.push(file);
        let stem = path
            .file_stem()
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_default();
        let prefix = stem.replace('-', "_");
        if prefix.is_empty()
            || !prefix.starts_with(|c: char| c.is_ascii_alphabetic())
            || !prefix
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '_')
        {
            return Err(format!(
                "{name}: a specification run with others is named after its file, which needs a name of letters, digits, `-` and `_`, starting with a letter (ADR 0063)"
            ));
        }
        if let Some(other) = members.iter().find(|m: &&Member| m.prefix == prefix) {
            return Err(format!(
                "{name} and {} would both be named `{stem}` in reports; a run's specifications have files of different names (ADR 0063)",
                other.file
            ));
        }
        canonical.push(std::fs::canonicalize(path).unwrap_or_else(|_| path.clone()));
        dirs.push(absolute(&dir));
        members.push(Member {
            stem,
            prefix,
            file: name,
            src,
        });
    }

    let mut ctxs: Vec<Ctx> = members
        .iter()
        .zip(&dirs)
        .map(|(m, dir)| Ctx {
            prefix: m.prefix.clone(),
            dir: dir.clone(),
            ..Ctx::default()
        })
        .collect();
    // Every specification's own names.
    for ((ctx, file), member) in ctxs.iter_mut().zip(&files).zip(&members) {
        for item in &file.items {
            match &item.kind {
                ItemKind::Service { name, .. }
                | ItemKind::State { name, .. }
                | ItemKind::Random { name, .. } => {
                    ctx.top
                        .insert(name.name.clone(), format!("{}__{}", ctx.prefix, name.name));
                }
                ItemKind::Action { name, .. } | ItemKind::Invariant { name, .. } => {
                    ctx.labels
                        .insert(name.name.clone(), format!("{}: {}", member.stem, name.name));
                }
                _ => {}
            }
        }
    }
    let states: Vec<BTreeSet<String>> = programs
        .iter()
        .map(|p| p.states.iter().map(|(n, _)| n.clone()).collect())
        .collect();
    let randoms: Vec<BTreeSet<String>> = programs
        .iter()
        .map(|p| {
            p.randoms
                .iter()
                .map(|r| r.name.clone())
                .filter(|n| !n.contains('.'))
                .collect()
        })
        .collect();

    let mut errors = Vec::new();
    let mut merged_items: Vec<ItemKind> = Vec::new();
    let mut live: BTreeMap<String, String> = BTreeMap::new();

    // The dependencies imitated from a specification: live when the run names it.
    for (m, file) in files.iter().enumerate() {
        for item in &file.items {
            let ItemKind::Dependency(d) = &item.kind else {
                continue;
            };
            let Plays::Spec { file: path, .. } = &d.plays else {
                continue;
            };
            let merged = format!("{}__{}", ctxs[m].prefix, d.name.name);
            ctxs[m].deps.insert(d.name.name.clone(), merged.clone());
            let Some(path) = literal(path) else { continue };
            let full = ctxs[m].dir.join(&path);
            let full = std::fs::canonicalize(&full).unwrap_or(full);
            if let Some(o) = canonical.iter().position(|c| *c == full) {
                live.insert(merged, members[o].prefix.clone());
                ctxs[m].live.insert(
                    d.name.name.clone(),
                    (
                        members[o].prefix.clone(),
                        states[o].clone(),
                        randoms[o].clone(),
                    ),
                );
            }
        }
    }

    // The dependencies of one imitation join, at one address.
    let mut imitations: Vec<(String, Vec<(usize, &Dependency)>)> = Vec::new();
    // The dependencies run from an image join by address.
    let mut runs: Vec<(String, Vec<(usize, &Dependency)>)> = Vec::new();
    for (m, file) in files.iter().enumerate() {
        for item in &file.items {
            let ItemKind::Dependency(d) = &item.kind else {
                continue;
            };
            let (groups, key) = match &d.plays {
                Plays::Imitate { imitation, .. } => (&mut imitations, imitation.name.clone()),
                Plays::Run { .. } => (
                    &mut runs,
                    d.at.as_ref().map(crate::format::expr).unwrap_or_default(),
                ),
                Plays::Spec { .. } => continue,
            };
            match groups.iter_mut().find(|(k, _)| *k == key) {
                Some((_, g)) => g.push((m, d)),
                None => groups.push((key, vec![(m, d)])),
            }
        }
    }
    let joined_name = |g: &[(usize, &Dependency)], ctxs: &[Ctx]| -> String {
        let first = &g[0].1.name.name;
        if g.iter().all(|(_, d)| d.name.name == *first) {
            first.clone()
        } else {
            format!("{}__{first}", ctxs[g[0].0].prefix)
        }
    };
    // Each imitation's resources, by their names in AWS, and those of a kind without one, each its own.
    let mut kept: Vec<Vec<(usize, String, String)>> = Vec::new();
    // Each resource declared again, with the declaration it joined: its member, dependency and resource.
    type Declared = (usize, String, pbt_imitation::Resource);
    let mut same: Vec<(pbt_imitation::ResourceKind, Declared, Declared)> = Vec::new();
    for (kind, g) in &imitations {
        let name = joined_name(g, &ctxs);
        let at = |d: &Dependency| d.at.as_ref().map(crate::format::expr).unwrap_or_default();
        let settings = |d: &Dependency| -> Vec<String> {
            let Plays::Imitate { entries, .. } = &d.plays else {
                return Vec::new();
            };
            let mut out: Vec<String> = entries
                .iter()
                .filter_map(|e| match e {
                    BlockEntry::Setting(s) => Some(format!(
                        "{} = {}",
                        s.name.name,
                        crate::format::expr(&s.value)
                    )),
                    BlockEntry::Resource(_) => None,
                })
                .collect();
            out.sort();
            out
        };
        let (m0, d0) = g[0];
        for &(m, d) in &g[1..] {
            if at(d) != at(d0) || settings(d) != settings(d0) {
                errors.push(format!(
                    "{} declares `{}` at {} with {}, and {} at {} with {}; the run has one {kind} imitation, and each specification declares it the same (ADR 0063)",
                    members[m0].file,
                    d0.name.name,
                    at(d0),
                    show_list(&settings(d0)),
                    members[m].file,
                    at(d),
                    show_list(&settings(d)),
                ));
            }
        }
        let decl = crate::imitation::imitation(kind).map(|i| i.declaration());
        // The resources kept, with their names in AWS and in the merged file.
        let mut assigned: Vec<(Declared, Option<String>, String)> = Vec::new();
        let mut keep = Vec::new();
        for &(m, d) in g {
            ctxs[m].deps.insert(d.name.name.clone(), name.clone());
            let Some(def) = programs[m]
                .dependencies
                .iter()
                .find(|x| x.name == d.name.name)
            else {
                continue;
            };
            // Only what the file declares: its checked dependency has the infrastructure of the
            // specifications it imitates joined to it too (ADR 0061).
            let declared: BTreeSet<&str> = match &d.plays {
                Plays::Imitate { entries, .. } => entries
                    .iter()
                    .filter_map(|e| match e {
                        BlockEntry::Resource(r) => Some(r.name.name.as_str()),
                        BlockEntry::Setting(_) => None,
                    })
                    .collect(),
                _ => BTreeSet::new(),
            };
            for r in def
                .resources
                .iter()
                .filter(|r| declared.contains(r.name.as_str()))
            {
                let Some(rkind) = decl.and_then(|decl| decl.resource(&r.kind)) else {
                    continue;
                };
                let aws = check::aws_name(rkind, r);
                let found = aws.as_ref().and_then(|a| {
                    assigned
                        .iter()
                        .find(|((_, _, u), x, _)| u.kind == r.kind && x.as_ref() == Some(a))
                });
                if let Some((first, _, merged)) = found {
                    same.push((
                        rkind.clone(),
                        first.clone(),
                        (m, d.name.name.clone(), r.clone()),
                    ));
                    ctxs[m].resources.insert(
                        (d.name.name.clone(), r.name.clone()),
                        (name.clone(), merged.clone()),
                    );
                    continue;
                }
                let merged = if assigned.iter().any(|(_, _, n)| *n == r.name) {
                    format!("{}_{}", ctxs[m].prefix, r.name)
                } else {
                    r.name.clone()
                };
                ctxs[m].resources.insert(
                    (d.name.name.clone(), r.name.clone()),
                    (name.clone(), merged.clone()),
                );
                assigned.push(((m, d.name.name.clone(), r.clone()), aws, merged));
                keep.push((m, d.name.name.clone(), r.name.clone()));
            }
        }
        kept.push(keep);
    }
    // One queue or bus in AWS is declared the same in every specification, as the run names what it names.
    for (kind, (m1, dep1, a), (m2, dep2, b)) in &same {
        if ctxs[*m1].mapped(kind, a, dep1) != ctxs[*m2].mapped(kind, b, dep2) {
            errors.push(format!(
                "{} declares the {} `{}` as `{dep1}.{}`, and {} as `{dep2}.{}`, with other settings; one {} in AWS is declared the same everywhere (ADR 0063)",
                members[*m1].file,
                a.kind,
                check::aws_name(kind, a).unwrap_or_default(),
                a.name,
                members[*m2].file,
                b.name,
                a.kind,
            ));
        }
    }
    let run_names: Vec<String> = runs.iter().map(|(_, g)| joined_name(g, &ctxs)).collect();
    for ((_, g), name) in runs.iter().zip(run_names) {
        let (m0, d0) = g[0];
        let image = |d: &Dependency| match &d.plays {
            Plays::Run { image, .. } => crate::format::expr(image),
            _ => String::new(),
        };
        for &(m, d) in g {
            ctxs[m].deps.insert(d.name.name.clone(), name.clone());
            if image(d) != image(d0) {
                errors.push(format!(
                    "{} runs `{}` from {} and {} runs `{}` from {}, both at {}; one address is one dependency, run from one image (ADR 0063)",
                    members[m0].file,
                    d0.name.name,
                    image(d0),
                    members[m].file,
                    d.name.name,
                    image(d),
                    d.at.as_ref().map(crate::format::expr).unwrap_or_default(),
                ));
            }
        }
    }
    if !errors.is_empty() {
        return Err(errors
            .into_iter()
            .map(|e| format!("error: {e}\n"))
            .collect());
    }

    // The joined dependencies first, then each specification's own items, in the order named.
    for ((kind, g), keep) in imitations.iter().zip(&kept) {
        let (m0, d0) = g[0];
        let name = ctxs[m0].deps[&d0.name.name].clone();
        let mut entries: Vec<BlockEntry> = match &d0.plays {
            Plays::Imitate { entries, .. } => entries
                .iter()
                .filter(|e| matches!(e, BlockEntry::Setting(_)))
                .cloned()
                .collect(),
            _ => Vec::new(),
        };
        for (m, dep, res) in keep {
            let d = g
                .iter()
                .find(|(x, d)| x == m && d.name.name == *dep)
                .map(|(_, d)| *d)
                .expect("a dependency of the group");
            let Plays::Imitate { entries: own, .. } = &d.plays else {
                continue;
            };
            let Some(block) = own.iter().find_map(|e| match e {
                BlockEntry::Resource(r) if r.name.name == *res => Some(r),
                _ => None,
            }) else {
                continue;
            };
            let mut block = block.clone();
            block.comments.clear();
            block.name.name = ctxs[*m].resources[&(dep.clone(), res.clone())].1.clone();
            ctxs[*m].resource_block(&mut block, dep);
            entries.push(BlockEntry::Resource(block));
        }
        merged_items.push(ItemKind::Dependency(Box::new(Dependency {
            name: Ident {
                name,
                span: d0.name.span.clone(),
            },
            plays: Plays::Imitate {
                imitation: Ident {
                    name: kind.clone(),
                    span: d0.name.span.clone(),
                },
                entries,
            },
            at: d0.at.clone(),
            trailing: Vec::new(),
        })));
    }
    for (_, g) in &runs {
        let (m0, d0) = g[0];
        let Plays::Run { image, entries, .. } = &d0.plays else {
            continue;
        };
        let mut entries = entries.clone();
        ctxs[m0].service_entries(&mut entries);
        let mut setups = Vec::new();
        for &(m, d) in g {
            if let Plays::Run { setups: own, .. } = &d.plays {
                for s in own {
                    let mut s = s.clone();
                    s.comments.clear();
                    ctxs[m].service_entries(&mut s.entries);
                    setups.push(s);
                }
            }
        }
        merged_items.push(ItemKind::Dependency(Box::new(Dependency {
            name: Ident {
                name: ctxs[m0].deps[&d0.name.name].clone(),
                span: d0.name.span.clone(),
            },
            plays: Plays::Run {
                image: image.clone(),
                entries,
                setups,
            },
            at: d0.at.clone(),
            trailing: Vec::new(),
        })));
    }
    let mut protocols: Vec<(String, Vec<String>, usize)> = Vec::new();
    for (m, file) in files.iter().enumerate() {
        let ctx = &ctxs[m];
        for item in &file.items {
            let kind = match &item.kind {
                ItemKind::Service {
                    name,
                    entries,
                    trailing: _,
                } => {
                    let mut entries = entries.clone();
                    ctx.service_entries(&mut entries);
                    ItemKind::Service {
                        name: ctx.renamed(name),
                        entries,
                        trailing: Vec::new(),
                    }
                }
                ItemKind::Protocol { name, settings, .. } => {
                    let shown: Vec<String> = settings
                        .iter()
                        .map(|s| format!("{} = {}", s.name.name, crate::format::expr(&s.value)))
                        .collect();
                    match protocols.iter().find(|(n, _, _)| *n == name.name) {
                        Some((_, other, o)) if *other != shown => {
                            errors.push(format!(
                                "{} and {} set the protocol `{}` differently; the run has one setting of each protocol (ADR 0063)",
                                members[*o].file, members[m].file, name.name
                            ));
                            continue;
                        }
                        Some(_) => continue,
                        None => protocols.push((name.name.clone(), shown, m)),
                    }
                    item.kind.clone()
                }
                ItemKind::Dependency(d) => match &d.plays {
                    Plays::Spec { file, settings } => {
                        let mut file = file.clone();
                        ctx.absolute_path(&mut file);
                        let mut settings = settings.clone();
                        for s in &mut settings {
                            s.comments.clear();
                            ctx.expr(&mut s.value, &BTreeSet::new());
                        }
                        ItemKind::Dependency(Box::new(Dependency {
                            name: Ident {
                                name: ctx.deps[&d.name.name].clone(),
                                span: d.name.span.clone(),
                            },
                            plays: Plays::Spec { file, settings },
                            at: d.at.clone(),
                            trailing: Vec::new(),
                        }))
                    }
                    _ => continue,
                },
                ItemKind::State { name, init } => {
                    let mut init = init.clone();
                    let locals = ctx.locals_of_expr(&init);
                    ctx.expr(&mut init, &locals);
                    ItemKind::State {
                        name: ctx.renamed(name),
                        init,
                    }
                }
                ItemKind::Random { name, sources } => {
                    let mut sources = sources.clone();
                    ctx.sources(&mut sources);
                    ItemKind::Random {
                        name: ctx.renamed(name),
                        sources,
                    }
                }
                ItemKind::Action { name, params, body } => {
                    let mut params = params.clone();
                    for p in &mut params {
                        ctx.sources(&mut p.from);
                    }
                    let mut body = body.clone();
                    let collected =
                        RefCell::new(params.iter().map(|p| p.name.name.clone()).collect());
                    ctx.block(&mut body.clone(), &Mode::Collect(&collected));
                    let locals = collected.into_inner();
                    ctx.block(&mut body, &Mode::Rename(&locals));
                    ItemKind::Action {
                        name: ctx.labelled(name),
                        params,
                        body,
                    }
                }
                ItemKind::Invariant {
                    name, conditions, ..
                } => {
                    let mut conditions = conditions.clone();
                    for c in &mut conditions {
                        c.comments.clear();
                        let locals = ctx.locals_of_expr(&c.expr);
                        ctx.expr(&mut c.expr, &locals);
                    }
                    ItemKind::Invariant {
                        name: ctx.labelled(name),
                        conditions,
                        trailing: Vec::new(),
                    }
                }
                ItemKind::Let { .. } => continue,
            };
            merged_items.push(kind);
        }
    }
    if !errors.is_empty() {
        return Err(errors
            .into_iter()
            .map(|e| format!("error: {e}\n"))
            .collect());
    }
    let file = File {
        items: merged_items
            .into_iter()
            .map(|kind| Item {
                comments: Vec::new(),
                kind,
                span: 0..0,
            })
            .collect(),
        trailing: Vec::new(),
    };
    let files_named = members
        .iter()
        .map(|m| m.file.as_str())
        .collect::<Vec<_>>()
        .join(", ");
    let program = check::check_together(&file, &dirs[0], live).map_err(|ds| {
        ds.iter()
            .map(|d| format!("error: running {files_named} together: {}\n", d.message))
            .collect::<String>()
    })?;
    Ok(Merged { program, members })
}

fn show_list(items: &[String]) -> String {
    if items.is_empty() {
        "no settings".to_string()
    } else {
        items.join(", ")
    }
}

/// The text of a literal without `{…}`.
fn literal(e: &Expr) -> Option<String> {
    match &e.kind {
        ExprKind::Str(parts) => parts
            .iter()
            .map(|p| match p {
                StrPart::Lit(s) => Some(s.as_str()),
                StrPart::Interp(_) => None,
            })
            .collect(),
        _ => None,
    }
}

fn absolute(dir: &Path) -> PathBuf {
    if dir.is_absolute() {
        return dir.to_path_buf();
    }
    std::env::current_dir()
        .map(|cwd| cwd.join(dir))
        .unwrap_or_else(|_| dir.to_path_buf())
}

/// What a walk over an action does: gathers the names it binds, or renames what it reads.
enum Mode<'a> {
    Collect(&'a RefCell<BTreeSet<String>>),
    Rename(&'a BTreeSet<String>),
}

/// How one specification's names are renamed in the merged file.
#[derive(Default)]
struct Ctx {
    prefix: String,
    /// Its directory, against which its files are named.
    dir: PathBuf,
    /// Its services, states and `random` definitions, by their names in the merged file.
    top: BTreeMap<String, String>,
    /// Its actions and invariants, as reports show them.
    labels: BTreeMap<String, String>,
    /// Its dependencies, by their names in the merged file.
    deps: BTreeMap<String, String>,
    /// Its dependencies' resources, by the merged dependency and resource.
    resources: BTreeMap<(String, String), (String, String)>,
    /// Each dependency imitated from a specification the run names: that specification's prefix, states
    /// and `random` definitions.
    live: BTreeMap<String, (String, BTreeSet<String>, BTreeSet<String>)>,
}

impl Ctx {
    fn renamed(&self, id: &Ident) -> Ident {
        Ident {
            name: self.top.get(&id.name).cloned().unwrap_or(id.name.clone()),
            span: id.span.clone(),
        }
    }

    fn labelled(&self, id: &Ident) -> Ident {
        Ident {
            name: self
                .labels
                .get(&id.name)
                .cloned()
                .unwrap_or(id.name.clone()),
            span: id.span.clone(),
        }
    }

    /// A service, a dependency or a state, by its name in the merged file.
    fn name(&self, n: &str) -> Option<&String> {
        self.top.get(n).or_else(|| self.deps.get(n))
    }

    /// A resource's settings as the merged file names what they name, for comparing two declarations.
    fn mapped(
        &self,
        kind: &pbt_imitation::ResourceKind,
        r: &pbt_imitation::Resource,
        dep: &str,
    ) -> Vec<(String, pbt_imitation::Val)> {
        use pbt_imitation::{Type, Val};
        check::settings_of(kind, r)
            .into_iter()
            .map(|(n, mut v)| {
                let ty = kind.settings.iter().find(|s| s.name == n).map(|s| &s.ty);
                if let Val::Text(t) = &mut v {
                    match ty {
                        Some(Type::Resource(_)) => {
                            if let Some((_, x)) = self.resources.get(&(dep.to_string(), t.clone()))
                            {
                                *t = x.clone();
                            }
                        }
                        Some(Type::Reference { .. }) => {
                            if let Some((d, x)) = t.split_once('.').and_then(|(d, x)| {
                                self.resources.get(&(d.to_string(), x.to_string()))
                            }) {
                                *t = format!("{d}.{x}");
                            }
                        }
                        _ => {}
                    }
                }
                (n, v)
            })
            .collect()
    }

    /// A file named relative to the specification, named so that it is found from anywhere.
    fn absolute_path(&self, e: &mut Expr) {
        if let ExprKind::Str(parts) = &mut e.kind
            && let [StrPart::Lit(path)] = parts.as_mut_slice()
            && !path.starts_with('/')
        {
            *path = self.dir.join(&*path).display().to_string();
        }
    }

    fn service_entries(&self, entries: &mut [ServiceEntry]) {
        let none = BTreeSet::new();
        for e in entries {
            e.comments.clear();
            match &mut e.kind {
                EntryKind::Layer { dir, at } => {
                    self.absolute_path(dir);
                    self.expr(at, &none);
                }
                EntryKind::Image(x)
                | EntryKind::Workdir(x)
                | EntryKind::Command(x)
                | EntryKind::ReadyTimeout(x)
                | EntryKind::MemoryLimit(x)
                | EntryKind::Env { value: x, .. } => self.expr(x, &none),
                EntryKind::Platform(p) => {
                    p.trailing.clear();
                    for b in &mut p.entries {
                        match b {
                            BlockEntry::Setting(s) => {
                                s.comments.clear();
                                self.expr(&mut s.value, &none);
                            }
                            BlockEntry::Resource(r) => {
                                r.comments.clear();
                                r.trailing.clear();
                                if let Some(v) = &mut r.value {
                                    self.expr(v, &none);
                                }
                                for s in &mut r.settings {
                                    s.comments.clear();
                                    self.expr(&mut s.value, &none);
                                }
                            }
                        }
                    }
                }
                EntryKind::Setting(_) => {}
            }
        }
    }

    /// A resource's block in a joined dependency: what its settings name of the dependency's other
    /// resources and of other dependencies, as the merged file names them.
    fn resource_block(&self, block: &mut ResourceBlock, dep: &str) {
        block.trailing.clear();
        let none = BTreeSet::new();
        let mut values: Vec<&mut Expr> = block.value.iter_mut().collect();
        values.extend(block.settings.iter_mut().map(|s| &mut s.value));
        for v in values {
            if let ExprKind::Name(n) = &mut v.kind
                && let Some((_, r)) = self.resources.get(&(dep.to_string(), n.clone()))
            {
                *n = r.clone();
                continue;
            }
            self.expr(v, &none);
        }
        for s in &mut block.settings {
            s.comments.clear();
        }
    }

    fn sources(&self, sources: &mut [Source]) {
        for s in sources {
            match &mut s.kind {
                SourceKind::Earlier(id) | SourceKind::Invalid(id) | SourceKind::OneOf(id) => {
                    *id = self.renamed(id);
                }
                SourceKind::Ref(id) => match id.name.split_once('.') {
                    Some((d, r)) => {
                        if let Some((prefix, _, randoms)) = self.live.get(d)
                            && randoms.contains(r)
                        {
                            id.name = format!("{prefix}__{r}");
                        } else if let Some(merged) = self.deps.get(d) {
                            id.name = format!("{merged}.{r}");
                        }
                    }
                    None => *id = self.renamed(id),
                },
                SourceKind::Object { spread, fields } => {
                    if let Some(id) = spread {
                        *id = self.renamed(id);
                    }
                    for f in fields {
                        self.sources(&mut f.alts);
                    }
                }
                SourceKind::List { element, .. } => {
                    self.sources(std::slice::from_mut(element.as_mut()));
                }
                SourceKind::Literal(e) => self.expr(e, &BTreeSet::new()),
                SourceKind::Text
                | SourceKind::Matching(..)
                | SourceKind::Integer(..)
                | SourceKind::Duration(..)
                | SourceKind::TextLength(..)
                | SourceKind::Absent => {}
            }
        }
    }

    /// The names an expression binds, for one outside an action.
    fn locals_of_expr(&self, e: &Expr) -> BTreeSet<String> {
        let mut out = BTreeSet::new();
        binders(e, &mut out);
        out
    }

    fn walk(&self, e: &mut Expr, mode: &Mode) {
        match mode {
            Mode::Collect(set) => binders(e, &mut set.borrow_mut()),
            Mode::Rename(locals) => self.expr(e, locals),
        }
    }

    /// Renames what `e` reads of the specification, and not the names bound in it, `locals`.
    fn expr(&self, e: &mut Expr, locals: &BTreeSet<String>) {
        let replacement = match &mut e.kind {
            ExprKind::Name(n) => {
                if !locals.contains(n)
                    && let Some(r) = self.name(n)
                {
                    *n = r.clone();
                }
                None
            }
            ExprKind::Read(a, b) => {
                if locals.contains(&a.name) {
                    None
                } else if let Some((prefix, states, randoms)) = self.live.get(&a.name)
                    && (states.contains(&b.name) || randoms.contains(&b.name))
                {
                    // What a live specification holds is that specification's own (ADR 0063).
                    Some(ExprKind::Name(format!("{prefix}__{}", b.name)))
                } else if let Some((d, r)) = self.resources.get(&(a.name.clone(), b.name.clone())) {
                    a.name = d.clone();
                    b.name = r.clone();
                    None
                } else {
                    if let Some(d) = self.name(&a.name) {
                        a.name = d.clone();
                    }
                    None
                }
            }
            ExprKind::Str(parts) => {
                for p in parts {
                    if let StrPart::Interp(x) = p {
                        self.expr(x, locals);
                    }
                }
                None
            }
            ExprKind::Neg(x)
            | ExprKind::Count(x)
            | ExprKind::Not(x)
            | ExprKind::Convert(x, _)
            | ExprKind::Json(x) => {
                self.expr(x, locals);
                None
            }
            ExprKind::Index(a, b) | ExprKind::Binary(_, a, b) | ExprKind::HmacSha256(a, b) => {
                self.expr(a, locals);
                self.expr(b, locals);
                None
            }
            ExprKind::Object { spread, fields, .. } => {
                if let Some(s) = spread {
                    self.expr(s, locals);
                }
                for f in fields {
                    self.expr(&mut f.value, locals);
                }
                None
            }
            ExprKind::Any(_, condition) => {
                if let Some(c) = condition {
                    self.expr(c, locals);
                }
                None
            }
            ExprKind::List { items, .. } => {
                for i in items {
                    self.expr(i, locals);
                }
                None
            }
            ExprKind::All(b) | ExprKind::Sum(b) | ExprKind::Each(b) => {
                self.expr(&mut b.body, locals);
                self.expr(&mut b.collection, locals);
                if let Some(f) = &mut b.filter {
                    self.expr(f, locals);
                }
                None
            }
            ExprKind::Raw { .. }
            | ExprKind::Num(_)
            | ExprKind::Bool(_)
            | ExprKind::Null
            | ExprKind::EmptyMap
            | ExprKind::EmptySet
            | ExprKind::New(_)
            | ExprKind::Duration(..)
            | ExprKind::Size(..) => None,
        };
        if let Some(kind) = replacement {
            e.kind = kind;
        }
    }

    fn opt(&self, e: &mut Option<Expr>, mode: &Mode) {
        if let Some(e) = e {
            self.walk(e, mode);
        }
    }

    fn fields(&self, fields: &mut [(Ident, Expr)], mode: &Mode) {
        for (_, e) in fields {
            self.walk(e, mode);
        }
    }

    fn each(&self, each: &mut Each, mode: &Mode) {
        if let Mode::Collect(set) = mode {
            set.borrow_mut().insert(each.name.name.clone());
        }
        self.walk(&mut each.collection, mode);
        self.opt(&mut each.filter, mode);
    }

    fn operation(&self, op: &mut Operation, mode: &Mode) {
        if let (Mode::Rename(_), Some(place)) = (mode, &mut op.place) {
            if let Some((d, r)) = self
                .resources
                .get(&(place.dependency.name.clone(), place.resource.name.clone()))
            {
                place.dependency.name = d.clone();
                place.resource.name = r.clone();
            } else if let Some(d) = self.deps.get(&place.dependency.name) {
                place.dependency.name = d.clone();
            }
        }
        for h in &mut op.head {
            self.walk(h, mode);
        }
        self.fields(&mut op.with, mode);
    }

    fn block(&self, b: &mut Block, mode: &Mode) {
        b.trailing.clear();
        for s in &mut b.stmts {
            s.comments.clear();
            self.stmt(&mut s.kind, mode);
        }
    }

    fn outcome(&self, o: &mut Outcome, mode: &Mode) {
        match o {
            Outcome::Line(x) => self.expect(x, mode),
            Outcome::Block(b) => self.block(b, mode),
            Outcome::Alternatives(bs) => bs.iter_mut().for_each(|b| self.block(b, mode)),
        }
    }

    fn expect(&self, x: &mut Expect, mode: &Mode) {
        self.fields(&mut x.fields, mode);
        self.opt(&mut x.within, mode);
        self.opt(&mut x.where_, mode);
    }

    fn stmt(&self, s: &mut StmtKind, mode: &Mode) {
        match s {
            StmtKind::Request(r) => {
                if matches!(mode, Mode::Rename(_))
                    && let Some(n) = self.name(&r.service.name)
                {
                    r.service.name = n.clone();
                }
                for h in &mut r.head {
                    if let HeadArg::Expr(e) = h {
                        self.walk(e, mode);
                    }
                }
                self.fields(&mut r.with, mode);
            }
            StmtKind::Close(_, e, _) | StmtKind::Advance(e) => self.walk(e, mode),
            StmtKind::Operation(op) => self.operation(op, mode),
            StmtKind::Expect(x) => self.expect(x, mode),
            StmtKind::Effect(eff) => {
                match &mut eff.kind {
                    EffectKind::File { path, contents, .. } => {
                        self.walk(path, mode);
                        self.opt(contents, mode);
                    }
                    EffectKind::Http {
                        path,
                        destination,
                        from,
                        fields,
                        answered,
                        ..
                    } => {
                        self.walk(path, mode);
                        self.opt(destination, mode);
                        if matches!(mode, Mode::Rename(_))
                            && let Some(f) = from
                            && let Some(d) = self.deps.get(&f.name)
                        {
                            f.name = d.clone();
                        }
                        self.fields(fields, mode);
                        self.fields(answered, mode);
                    }
                    EffectKind::Connection {
                        destination,
                        contents,
                    } => {
                        self.walk(destination, mode);
                        self.opt(contents, mode);
                    }
                    EffectKind::Event { handle, fields } | EffectKind::End { handle, fields } => {
                        self.walk(handle, mode);
                        self.fields(fields, mode);
                    }
                    EffectKind::Dependency(op) => self.operation(op, mode),
                }
                self.opt(&mut eff.within, mode);
                self.opt(&mut eff.where_, mode);
                if let Some(each) = &mut eff.each {
                    self.each(each, mode);
                }
                if let Some(b) = &mut eff.block {
                    self.block(b, mode);
                }
            }
            StmtKind::When(c, o) => {
                self.walk(c, mode);
                self.outcome(o, mode);
            }
            StmtKind::Otherwise(o) => self.outcome(o, mode),
            StmtKind::Afterwards(p) => match p {
                Post::Becomes(t, v) => {
                    self.walk(t, mode);
                    self.walk(v, mode);
                }
                Post::BecomesEach(t, v, each) => {
                    self.walk(t, mode);
                    self.walk(v, mode);
                    self.each(each, mode);
                }
                Post::Fact(e) => self.walk(e, mode),
            },
            StmtKind::ForEach(each, b) => {
                self.each(each, mode);
                self.block(b, mode);
            }
            StmtKind::Alternatives(bs) => bs.iter_mut().for_each(|b| self.block(b, mode)),
            StmtKind::Let(_, e) => self.walk(e, mode),
        }
    }
}

/// Every name `e` binds: with `any`, `new`, and `for each` inside it.
fn binders(e: &Expr, out: &mut BTreeSet<String>) {
    let mut go = |x: &Expr| binders(x, out);
    match &e.kind {
        ExprKind::Any(id, condition) => {
            out.insert(id.name.clone());
            if let Some(c) = condition {
                binders(c, out);
            }
        }
        ExprKind::New(id) => {
            out.insert(id.name.clone());
        }
        ExprKind::All(b) | ExprKind::Sum(b) | ExprKind::Each(b) => {
            out.insert(b.name.name.clone());
            binders(&b.body, out);
            binders(&b.collection, out);
            if let Some(f) = &b.filter {
                binders(f, out);
            }
        }
        ExprKind::Str(parts) => {
            for p in parts {
                if let StrPart::Interp(x) = p {
                    go(x);
                }
            }
        }
        ExprKind::Neg(x)
        | ExprKind::Count(x)
        | ExprKind::Not(x)
        | ExprKind::Convert(x, _)
        | ExprKind::Json(x) => go(x),
        ExprKind::Index(a, b) | ExprKind::Binary(_, a, b) | ExprKind::HmacSha256(a, b) => {
            go(a);
            go(b);
        }
        ExprKind::Object { spread, fields, .. } => {
            if let Some(s) = spread {
                go(s);
            }
            for f in fields {
                go(&f.value);
            }
        }
        ExprKind::List { items, .. } => items.iter().for_each(go),
        ExprKind::Read(..)
        | ExprKind::Name(_)
        | ExprKind::Raw { .. }
        | ExprKind::Num(_)
        | ExprKind::Bool(_)
        | ExprKind::Null
        | ExprKind::EmptyMap
        | ExprKind::EmptySet
        | ExprKind::Duration(..)
        | ExprKind::Size(..) => {}
    }
}
