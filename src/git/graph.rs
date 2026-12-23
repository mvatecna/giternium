//! La mise en page du graphe : quelle colonne pour chaque commit, et quels
//! traits entre deux lignes.
//!
//! Écrit pour Giternium, à partir de la seule structure des commits. On lit les
//! commits du plus récent au plus ancien en tenant une liste de voies ; chaque
//! voie attend un commit précis. Un commit prend la voie la plus à gauche qui
//! l'attend, les autres le rejoignent, puis ses parents occupent la suite.

use std::collections::HashMap;

/// Un trait du centre d'une ligne au centre de la suivante.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Edge {
    pub from: usize,
    pub to: usize,
    pub color: usize,
    /// Trait vers les modifications en cours, en pointillés.
    pub dashed: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Row {
    pub column: usize,
    pub color: usize,
    /// Les traits qui partent de cette ligne vers la suivante.
    pub edges: Vec<Edge>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Graph {
    pub rows: Vec<Row>,
    pub width: usize,
}

#[derive(Clone, Copy)]
struct Lane {
    /// Le commit attendu, sous forme de numéro.
    target: usize,
    color: usize,
    dashed: bool,
}

/// `commits` : l'identifiant et les parents de chaque commit, enfants d'abord.
/// Un identifiant vide désigne les modifications en cours.
pub fn layout<'a>(commits: impl IntoIterator<Item = (&'a str, &'a [String])>) -> Graph {
    let mut numbers: HashMap<&'a str, usize> = HashMap::new();
    let mut number = |hash: &'a str| {
        let next = numbers.len();
        *numbers.entry(hash).or_insert(next)
    };
    let mut graph = Graph::default();
    let mut lanes: Vec<Option<Lane>> = Vec::new();
    let mut next_color = 0;
    // Les traits partis de la ligne précédente : (origine, voie visée).
    let mut pending: Vec<(usize, usize, Lane)> = Vec::new();

    for (hash, parents) in commits {
        let id = number(hash);
        let waiting = lanes.iter().position(|lane| lane.is_some_and(|lane| lane.target == id));
        let column = waiting.unwrap_or_else(|| free(&mut lanes));
        let color = match waiting {
            Some(column) if !lanes[column].unwrap().dashed => lanes[column].unwrap().color,
            _ => {
                next_color += 1;
                next_color - 1
            }
        };

        // Les traits de la ligne précédente savent maintenant où arriver.
        if let Some(previous) = graph.rows.last_mut() {
            previous.edges = pending
                .drain(..)
                .map(|(from, lane, data)| Edge {
                    from,
                    to: if data.target == id { column } else { lane },
                    color: data.color,
                    dashed: data.dashed,
                })
                .collect();
        }

        for lane in &mut lanes {
            if lane.is_some_and(|lane| lane.target == id) {
                *lane = None;
            }
        }
        // Les voies qui ne concernent pas ce commit continuent tout droit.
        pending.extend(lanes.iter().enumerate().filter_map(|(ix, lane)| lane.map(|lane| (ix, ix, lane))));

        let dashed = hash.is_empty();
        for (ix, parent) in parents.iter().enumerate() {
            let target = number(parent);
            if ix == 0 {
                let lane = Lane { target, color, dashed };
                lanes[column] = Some(lane);
                pending.push((column, column, lane));
                continue;
            }
            // Une fusion rejoint la voie qui attend déjà ce parent, s'il y en a une.
            let existing = lanes
                .iter()
                .enumerate()
                .position(|(ix, lane)| ix != column && lane.is_some_and(|lane| lane.target == target && !lane.dashed));
            let slot = existing.unwrap_or_else(|| {
                let slot = free(&mut lanes);
                lanes[slot] = Some(Lane { target, color: next_color, dashed: false });
                next_color += 1;
                slot
            });
            pending.push((column, slot, lanes[slot].unwrap()));
        }

        graph.width = graph.width.max(lanes.len()).max(column + 1);
        graph.rows.push(Row { column, color, edges: Vec::new() });
        while lanes.last().is_some_and(Option::is_none) {
            lanes.pop();
        }
    }

    // Les parents non chargés : les traits filent vers le bas.
    if let Some(last) = graph.rows.last_mut() {
        last.edges = pending
            .drain(..)
            .map(|(from, to, lane)| Edge { from, to, color: lane.color, dashed: lane.dashed })
            .collect();
    }
    graph
}

fn free(lanes: &mut Vec<Option<Lane>>) -> usize {
    lanes.iter().position(Option::is_none).unwrap_or_else(|| {
        lanes.push(None);
        lanes.len() - 1
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn build(commits: &[(&str, &[&str])]) -> Graph {
        let owned: Vec<(String, Vec<String>)> = commits
            .iter()
            .map(|(hash, parents)| (hash.to_string(), parents.iter().map(|parent| parent.to_string()).collect()))
            .collect();
        layout(owned.iter().map(|(hash, parents)| (hash.as_str(), parents.as_slice())))
    }

    /// Chaque trait doit partir d'où un trait est arrivé, ou d'un commit, et
    /// chaque commit chargé doit être atteint par les traits de ses enfants.
    fn check(commits: &[(&str, &[&str])]) -> Graph {
        let graph = build(commits);
        assert_eq!(graph.rows.len(), commits.len());
        for (ix, row) in graph.rows.iter().enumerate() {
            assert!(row.column < graph.width);
            let arriving: Vec<usize> =
                if ix == 0 { vec![] } else { graph.rows[ix - 1].edges.iter().map(|edge| edge.to).collect() };
            for edge in &row.edges {
                assert!(edge.to < graph.width && edge.from < graph.width);
                assert!(
                    edge.from == row.column || arriving.contains(&edge.from),
                    "ligne {ix} : le trait {edge:?} ne vient de nulle part"
                );
            }
            for column in &arriving {
                assert!(
                    *column == row.column || row.edges.iter().any(|edge| edge.from == *column),
                    "ligne {ix} : le trait en colonne {column} s'arrête dans le vide"
                );
            }
            let has_child = commits[..ix].iter().any(|(_, parents)| parents.contains(&commits[ix].0));
            assert_eq!(arriving.contains(&row.column), has_child, "ligne {ix}");
            let own = row.edges.iter().filter(|edge| edge.from == row.column).count();
            assert_eq!(own, commits[ix].1.len(), "ligne {ix} : un trait par parent");
        }
        graph
    }

    #[test]
    fn a_line_stays_in_one_column() {
        let graph = check(&[("c", &["b"]), ("b", &["a"]), ("a", &[])]);
        assert_eq!(graph.width, 1);
        assert!(graph.rows.iter().all(|row| row.column == 0 && row.color == 0));
        assert!(graph.rows[2].edges.is_empty());
    }

    #[test]
    fn a_merge_opens_a_lane_that_joins_its_base() {
        let graph = check(&[("m", &["b", "f"]), ("f", &["a"]), ("b", &["a"]), ("a", &[])]);
        assert_eq!(graph.width, 2);
        assert_eq!(graph.rows[1].column, 1);
        assert_eq!(graph.rows[2].column, 0);
        assert_eq!(graph.rows[3].column, 0);
        assert!(graph.rows[2].edges.iter().any(|edge| (edge.from, edge.to) == (1, 0)));
        assert_ne!(graph.rows[0].color, graph.rows[1].color);
    }

    #[test]
    fn two_heads_share_a_base_and_free_their_lane() {
        let graph = check(&[
            ("x", &["a"]),
            ("y", &["a"]),
            ("a", &["r"]),
            ("z", &["r"]),
            ("r", &[]),
        ]);
        assert_eq!(graph.width, 2, "la voie libérée par y sert à z");
        assert_eq!(graph.rows[3].column, 1);
    }

    #[test]
    fn a_merge_reuses_the_lane_already_waiting() {
        let graph = check(&[("t", &["f"]), ("m", &["b", "f"]), ("f", &["a"]), ("b", &["a"]), ("a", &[])]);
        assert_eq!(graph.width, 2);
    }

    #[test]
    fn octopus_merges_and_crossing_lanes_hold() {
        check(&[
            ("o", &["a", "b", "c"]),
            ("c", &["r"]),
            ("n", &["b", "c2"]),
            ("b", &["r"]),
            ("c2", &["a"]),
            ("a", &["r"]),
            ("r", &[]),
        ]);
    }

    #[test]
    fn uncommitted_changes_are_dashed_only_up_to_head() {
        let graph = check(&[("", &["h"]), ("h", &["a"]), ("a", &[])]);
        assert!(graph.rows[0].edges[0].dashed);
        assert!(!graph.rows[1].edges[0].dashed);
        assert_eq!(graph.width, 1);
    }

    #[test]
    fn parents_out_of_the_window_run_to_the_bottom() {
        let graph = check(&[("m", &["p", "q"])]);
        assert_eq!(graph.rows[0].edges.len(), 2);
    }

    #[test]
    fn random_histories_keep_the_invariants() {
        // Générateur congruentiel : reproductible, sans dépendance.
        let mut seed = 7u64;
        let mut random = move |bound: usize| {
            seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
            (seed >> 33) as usize % bound
        };
        for _ in 0..200 {
            let count = 2 + random(40);
            let names: Vec<String> = (0..count).map(|ix| format!("c{ix}")).collect();
            let commits: Vec<(&str, Vec<&str>)> = (0..count)
                .map(|ix| {
                    let mut parents: Vec<&str> = Vec::new();
                    for _ in 0..[1, 1, 1, 2, 2, 3][random(6)] {
                        if ix + 1 < count {
                            let parent = names[ix + 1 + random((count - ix - 1).min(8))].as_str();
                            if !parents.contains(&parent) {
                                parents.push(parent);
                            }
                        }
                    }
                    (names[ix].as_str(), parents)
                })
                .collect();
            let borrowed: Vec<(&str, &[&str])> =
                commits.iter().map(|(hash, parents)| (*hash, parents.as_slice())).collect();
            check(&borrowed);
        }
    }
}
