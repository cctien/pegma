//! Offline DOT views of shelf membership and its shelf and work projections.
use super::{definitions, ids, linked};
use crate::{store::load, text};
use anyhow::Result;
use std::{
    collections::{BTreeMap, BTreeSet},
    path::Path,
};

/// Each pair of members and the groups containing both; only co-occurring pairs are visited.
fn overlaps(
    groups: &BTreeMap<String, BTreeSet<String>>,
) -> BTreeMap<(String, String), Vec<String>> {
    let mut edges: BTreeMap<(String, String), Vec<String>> = BTreeMap::new();
    for (group, members) in groups {
        let members: Vec<_> = members.iter().collect();
        for (index, left) in members.iter().enumerate() {
            for right in &members[index + 1..] {
                edges
                    .entry(((*left).clone(), (*right).clone()))
                    .or_default()
                    .push(group.clone());
            }
        }
    }
    edges
}

/// Offline projections of shelf membership; node prefixes distinguish paper and code IDs.
#[derive(Clone, Copy, clap::ValueEnum)]
pub(crate) enum Graph {
    Memberships,
    Shelves,
    Works,
}
pub(crate) fn graph(store: &Path, selected: Option<&str>, graph: Graph) -> Result<()> {
    let catalogue = load(store)?;
    let mut memberships = BTreeMap::new();
    let mut explicit = BTreeMap::new();
    let mut labels = BTreeMap::new();
    for (id, definition) in definitions::all(store)? {
        let definition = definitions::checked(&definition, &catalogue)?;
        let papers = ids(&definition, "papers")?;
        let repos = ids(&definition, "repositories")?;
        let direct: BTreeSet<_> = papers
            .iter()
            .map(|id| format!("paper:{id}"))
            .chain(repos.iter().map(|id| format!("repository:{id}")))
            .collect();
        let mut works = direct.clone();
        works.extend(
            linked(&catalogue, &papers)?
                .iter()
                .map(|id| format!("repository:{id}")),
        );
        if selected.is_some_and(|selected| {
            !works.contains(&format!("paper:{selected}"))
                && !works.contains(&format!("repository:{selected}"))
        }) {
            continue;
        }
        labels.insert(id.clone(), text(&definition["title"])?.to_owned());
        explicit.insert(id.clone(), direct);
        memberships.insert(id, works);
    }
    let mut out = String::from("graph shelves {\n");
    match graph {
        Graph::Memberships => {
            let mut shown = BTreeSet::new();
            for (id, works) in &memberships {
                out.push_str(&format!(
                    "  {:?} [label={:?}, shape=box];\n",
                    format!("shelf:{id}"),
                    labels[id]
                ));
                for work in works {
                    if shown.insert(work.clone()) {
                        out.push_str(&format!("  {work:?};\n"));
                    }
                    let style = if explicit[id].contains(work) {
                        "solid"
                    } else {
                        "dashed"
                    };
                    out.push_str(&format!(
                        "  {:?} -- {work:?} [style={style}];\n",
                        format!("shelf:{id}")
                    ));
                }
            }
        }
        Graph::Shelves => {
            let mut by_work: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
            for (id, works) in &memberships {
                out.push_str(&format!("  {id:?} [label={:?}];\n", labels[id]));
                for work in works {
                    by_work.entry(work.clone()).or_default().insert(id.clone());
                }
            }
            for ((left, right), shared) in overlaps(&by_work) {
                let union = memberships[&left].len() + memberships[&right].len() - shared.len();
                let label = format!(
                    "{} shared; Jaccard {:.3}\n{}",
                    shared.len(),
                    shared.len() as f64 / union as f64,
                    shared.join(", ")
                );
                out.push_str(&format!(
                    "  {left:?} -- {right:?} [label={label:?}, weight={}];\n",
                    shared.len()
                ));
            }
        }
        Graph::Works => {
            let works: BTreeSet<_> = memberships.values().flatten().collect();
            for work in works {
                out.push_str(&format!("  {work:?};\n"));
            }
            for ((left, right), shared) in overlaps(&memberships) {
                let label = shared.join(", ");
                out.push_str(&format!(
                    "  {left:?} -- {right:?} [label={label:?}, weight={}];\n",
                    shared.len()
                ));
            }
        }
    }
    out.push_str("}\n");
    print!("{out}");
    Ok(())
}
