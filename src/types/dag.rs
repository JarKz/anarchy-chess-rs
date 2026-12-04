use std::{collections::VecDeque, fmt::Display, hash::Hash};

use bevy::platform::collections::{HashMap, HashSet};
use derive_more::{Display, From};
use serde::Deserialize;

#[derive(Debug, Clone, PartialEq, Eq, Hash, Deserialize, Display, Default, From)]
#[serde(from = "String")]
#[from(String)]
pub struct NodeId(Box<str>);

/// Represents the directed acyclic graph.
///
/// The implementation should ensure that the dependency graph
/// is build for the current list of items. In other words,
/// the caller's responsibility is ensuring the correctness
/// of dependency graph. Otherwise some methods of a DAG
/// may produce unexpected or invalid results.
#[allow(unused)]
pub trait DirectedAcyclicGraph<Id, Item>
where
    Item: Get<Id>,
    Id: PartialEq + Eq + Hash,
{
    fn items(&self) -> &[Item];
    fn into_items(self) -> Vec<Item>;
    fn dependency_grap(&self) -> &DependencyGraph<Id>;

    fn split_items(self) -> (Vec<Item>, HashMap<Id, Item>)
    where
        Id: Clone,
        Self: Sized,
    {
        let mut named_items = HashMap::new();
        let mut unnamed_items = vec![];

        for item in self.into_items() {
            match item.get() {
                Some(id) => {
                    named_items.insert(id.clone(), item);
                }
                None => {
                    unnamed_items.push(item);
                }
            }
        }

        (unnamed_items, named_items)
    }

    /// Splits items in two collections: named and unnamed items.
    ///
    /// Named items have id and can be get by this value.
    /// Unnamed items doesn't have id, and is not included in dependency graph.
    fn split_items_ref(&self) -> (Vec<&Item>, HashMap<Id, &Item>)
    where
        Id: Clone,
    {
        let mut named_items = HashMap::new();
        let mut unnamed_items = vec![];

        for item in self.items() {
            match item.get() {
                Some(id) => {
                    named_items.insert(id.clone(), item);
                }
                None => {
                    unnamed_items.push(item);
                }
            }
        }

        (unnamed_items, named_items)
    }

    /// Dependencies first, dependent last.
    ///
    /// If the dependency graph represented as A -> B, and
    /// it means A depens on B, then this execution yields
    /// B first and A last.
    ///
    /// If the dependency graph is invalid, then iterator won't be returned.
    fn reverse_topological_traverse<'a>(&'a self) -> Option<impl Iterator<Item = &'a Item>>
    where
        Item: 'a,
        Id: Clone + 'a,
    {
        let dependency_graph = self.dependency_grap().clone_inverted();
        let (unnamed_items, named_items) = self.split_items_ref();
        RefTopologicalTraverse::new(dependency_graph, unnamed_items, named_items)
    }

    /// Dependent first, dependencies last.
    ///
    /// If the dependency graph represented as A -> B, and
    /// it means A depends on B, then this execution yields
    /// A first and B last.
    ///
    /// If the dependency graph is invalid, then iterator won't be returned.
    fn topological_traverse<'a>(&'a self) -> Option<impl Iterator<Item = &'a Item>>
    where
        Item: 'a,
        Id: Clone + 'a,
    {
        let (unnamed_items, named_items) = self.split_items_ref();
        RefTopologicalTraverse::new(self.dependency_grap().clone(), unnamed_items, named_items)
    }

    /// Dependencies first, dependent last.
    ///
    /// If the dependency graph represented as A -> B, and
    /// it means A depens on B, then this execution yields
    /// B first and A last.
    ///
    /// If the dependency graph is invalid, then iterator won't be returned.
    fn into_reverse_topological_traverse(self) -> Option<impl Iterator<Item = Item>>
    where
        Self: Sized,
        Id: Clone,
    {
        let dependency_graph = self.dependency_grap().clone_inverted();
        let (unnamed_items, named_items) = self.split_items();
        TopologicalTraverse::new(dependency_graph, unnamed_items, named_items)
    }

    /// Dependent first, dependencies last.
    ///
    /// If the dependency graph represented as A -> B, and
    /// it means A depends on B, then this execution yields
    /// A first and B last.
    ///
    /// If the dependency graph is invalid, then iterator won't be returned.
    fn into_topological_traverse(self) -> Option<impl Iterator<Item = Item>>
    where
        Self: Sized,
        Id: Clone,
    {
        let dependency_graph = self.dependency_grap().clone();
        let (unnamed_items, named_items) = self.split_items();
        TopologicalTraverse::new(dependency_graph, unnamed_items, named_items)
    }

    /// Dependencies first, dependent last.
    ///
    /// If the dependency graph represented as A -> B, and
    /// it means A depens on B, then this execution yields
    /// B first and A last.
    ///
    /// If the dependency graph is invalid, then iterator won't be returned.
    fn into_reverse_topological_executor(self) -> Option<TopologicalExecutor<Id, Item>>
    where
        Id: Clone,
        Self: Sized,
    {
        let dependency_graph = self.dependency_grap().clone_inverted();
        let (unnamed_items, named_items) = self.split_items();
        TopologicalExecutor::new(dependency_graph, unnamed_items, named_items)
    }

    /// Dependent first, dependencies last.
    ///
    /// If the dependency graph represented as A -> B, and
    /// it means A depends on B, then this execution yields
    /// A first and B last.
    ///
    /// If the dependency graph is invalid, then iterator won't be returned.
    fn into_topological_executor(self) -> Option<TopologicalExecutor<Id, Item>>
    where
        Id: Clone,
        Self: Sized,
    {
        let dependency_graph = self.dependency_grap().clone();
        let (unnamed_items, named_items) = self.split_items();
        TopologicalExecutor::new(dependency_graph, unnamed_items, named_items)
    }
}

pub trait Get<T> {
    fn get(&self) -> Option<&T>;
}

/// Dependent first, dependencies last.
///
/// If the dependency graph represented as A -> B, and
/// it means A depens on B, then this execution yields
/// A first and B last.
///
/// To get reverse execution, need to invert the dependency
/// graph.
///
/// And the "Topological" term is related to "Topological sorting"
/// in graph theory, which is applicable to DAGs. Uses Kahn's
/// algorithm as example to properly traverse the graph.
pub struct RefTopologicalTraverse<'a, Id, Item>
where
    Id: PartialEq + Eq + Hash,
{
    remaining_input_degrees: HashMap<Id, usize>,
    dependency_graph: DependencyGraph<Id>,
    named_items: HashMap<Id, &'a Item>,
    deque: VecDeque<&'a Item>,
}

impl<'a, Id, Item> RefTopologicalTraverse<'a, Id, Item>
where
    Item: 'a,
    Id: PartialEq + Eq + Hash + 'a,
{
    fn new(
        dependency_graph: DependencyGraph<Id>,
        unnamed_items: Vec<&'a Item>,
        named_items: HashMap<Id, &'a Item>,
    ) -> Option<Self>
    where
        Item: Get<Id>,
        Id: Clone,
    {
        let mut input_degrees = dependency_graph
            .keys()
            .cloned()
            .map(|node| (node, 0))
            .collect::<HashMap<_, _>>();

        for children in dependency_graph.values() {
            for child in children {
                let Some(degree) = input_degrees.get_mut(child) else {
                    // INFO: Invalid reference, not necessarily a cycle.
                    return None;
                };

                *degree += 1;
            }
        }

        let mut deque = VecDeque::from(unnamed_items);
        deque.extend(
            input_degrees
                .iter()
                .filter(|(_, degree)| **degree == 0)
                .filter_map(|(node, _)| named_items.get(node)),
        );

        Some(Self {
            remaining_input_degrees: input_degrees,
            dependency_graph,
            named_items,
            deque,
        })
    }
}

impl<'a, Id, Item> Iterator for RefTopologicalTraverse<'a, Id, Item>
where
    Item: Get<Id> + 'a,
    Id: PartialEq + Eq + Hash + 'a,
{
    type Item = &'a Item;

    fn next(&mut self) -> Option<Self::Item> {
        let item = self.deque.pop_front()?;

        if let Some(node_id) = item.get()
            && let Some(children) = self.dependency_graph.get(node_id)
        {
            for child in children {
                let degree = self.remaining_input_degrees.get_mut(child).unwrap();
                *degree = degree.saturating_sub(1);

                if *degree == 0 {
                    self.deque.push_back(
                        self.named_items
                            .get(child)
                            .expect("There should be a named node"),
                    );
                }
            }
        }

        Some(item)
    }
}

/// Dependent first, dependencies last.
///
/// If the dependency graph represented as A -> B, and
/// it means A depens on B, then this execution yields
/// A first and B last.
///
/// To get reverse execution, need to invert the dependency
/// graph.
///
/// And the "Topological" term is related to "Topological sorting"
/// in graph theory, which is applicable to DAGs. Uses Kahn's
/// algorithm as example to properly traverse the graph.
pub struct TopologicalTraverse<Id, Item>
where
    Id: PartialEq + Eq + Hash,
{
    remaining_input_degrees: HashMap<Id, usize>,
    dependency_graph: DependencyGraph<Id>,
    named_items: HashMap<Id, Item>,
    deque: VecDeque<Item>,
}

impl<Id, Item> TopologicalTraverse<Id, Item>
where
    Id: PartialEq + Eq + Hash,
{
    fn new(
        dependency_graph: DependencyGraph<Id>,
        unnamed_items: Vec<Item>,
        mut named_items: HashMap<Id, Item>,
    ) -> Option<Self>
    where
        Item: Get<Id>,
        Id: Clone,
    {
        let mut input_degrees = dependency_graph
            .keys()
            .cloned()
            .map(|node| (node, 0))
            .collect::<HashMap<_, _>>();

        for children in dependency_graph.values() {
            for child in children {
                let Some(degree) = input_degrees.get_mut(child) else {
                    // INFO: Invalid reference, not necessarily a cycle.
                    return None;
                };

                *degree += 1;
            }
        }

        let mut deque = VecDeque::from(unnamed_items);
        deque.extend(
            input_degrees
                .iter()
                .filter(|(_, degree)| **degree == 0)
                .filter_map(|(node, _)| named_items.remove(node)),
        );

        Some(Self {
            remaining_input_degrees: input_degrees,
            dependency_graph,
            named_items,
            deque,
        })
    }
}

impl<Id, Item> Iterator for TopologicalTraverse<Id, Item>
where
    Item: Get<Id>,
    Id: PartialEq + Eq + Hash,
{
    type Item = Item;

    fn next(&mut self) -> Option<Self::Item> {
        let item = self.deque.pop_front()?;

        if let Some(node_id) = item.get()
            && let Some(children) = self.dependency_graph.get(node_id)
        {
            for child in children {
                let degree = self.remaining_input_degrees.get_mut(child).unwrap();
                *degree = degree.saturating_sub(1);

                if *degree == 0 {
                    self.deque.push_back(
                        self.named_items
                            .remove(child)
                            .expect("There should be a named node"),
                    );
                }
            }
        }

        Some(item)
    }
}

pub struct TopologicalExecutor<Id, Item>
where
    Id: PartialEq + Eq + Hash,
{
    remaining_input_degrees: HashMap<Id, usize>,
    dependency_graph: DependencyGraph<Id>,
    named_items: HashMap<Id, Item>,
    deque: VecDeque<Item>,
    already_executed: HashSet<Id>,
}

impl<Id, Item> TopologicalExecutor<Id, Item>
where
    Id: PartialEq + Eq + Hash,
{
    fn new(
        dependency_graph: DependencyGraph<Id>,
        unnamed_items: Vec<Item>,
        mut named_items: HashMap<Id, Item>,
    ) -> Option<Self>
    where
        Id: Clone,
    {
        let mut input_degrees = dependency_graph
            .keys()
            .cloned()
            .map(|node| (node, 0))
            .collect::<HashMap<_, _>>();

        for children in dependency_graph.values() {
            for child in children {
                let Some(degree) = input_degrees.get_mut(child) else {
                    // INFO: Invalid reference, not necessarily a cycle.
                    return None;
                };

                *degree += 1;
            }
        }

        let mut deque = VecDeque::from(unnamed_items);
        deque.extend(
            input_degrees
                .iter()
                .filter(|(_, degree)| **degree == 0)
                .filter_map(|(node, _)| named_items.remove(node)),
        );

        Some(Self {
            remaining_input_degrees: input_degrees,
            dependency_graph,
            named_items,
            deque,
            already_executed: HashSet::new(),
        })
    }

    pub fn mark_executed(&mut self, id: &Id)
    where
        Id: Clone,
    {
        if !self.already_executed.insert(id.clone()) {
            return;
        }

        if let Some(children) = self.dependency_graph.get(id) {
            for child in children {
                let degree = self.remaining_input_degrees.get_mut(child).unwrap();
                *degree = degree.saturating_sub(1);

                if *degree == 0 {
                    self.deque.push_back(
                        self.named_items
                            .remove(child)
                            .expect("There should be a named node"),
                    );
                }
            }
        }
    }

    pub fn next_batch(&mut self) -> Option<Vec<Item>> {
        let mut batch = vec![];

        while let Some(item) = self.deque.pop_front() {
            batch.push(item);
        }

        if !batch.is_empty() {
            return Some(batch);
        }

        if !self.named_items.is_empty() {
            Some(batch)
        } else {
            None
        }
    }
}

/// The dependency graph that makes the relation between items
/// to represent them in DAG (Directed Acyclic Graph).
///
/// This struct has guarantees that each identifier of an item
/// is unique (no duplication), and there's no cycles. The guarantees
/// are enforced by constructing only by functions, in which the
/// verification happens.
#[derive(Debug, Clone, Default)]
pub struct DependencyGraph<Id>
where
    Id: PartialEq + Eq + Hash,
{
    inner: HashMap<Id, HashSet<Id>>,
}

impl<Id> DependencyGraph<Id>
where
    Id: PartialEq + Eq + Hash,
{
    /// Clones the dependency graph itself with inverted
    /// direction of DAG.
    ///
    /// Given `A -> B` in a graph, then this operation returns
    /// `B -> A`.
    fn clone_inverted(&self) -> Self
    where
        Id: Clone,
    {
        let mut new_graph = DependencyGraph {
            inner: self
                .keys()
                .map(|key| (key.clone(), HashSet::new()))
                .collect(),
        };

        for (dependent, dependencies) in &**self {
            for dependency in dependencies {
                let Some(children) = new_graph.inner.get_mut(dependency) else {
                    unreachable!();
                };

                children.insert(dependent.clone());
            }
        }

        new_graph
    }

    /// Clones the dependency graph itself without nodes
    /// that are skipped.
    ///
    /// The operation doesn't mean that a subtree will be removed.
    /// Instead, the skipped node will be removed and the connection
    /// will be transitive (e.g. given `A -> B -> C`, the result
    /// will be `A -> C` when the `B` node is skipped).
    ///
    /// About transitive nodes, let's condider the grap below:
    ///```
    ///   A
    ///  / \
    /// B   C
    ///  \ /
    ///   D
    /// ```
    ///
    /// The origin is `A` and the destination is `D` with such list:
    ///
    /// - `A -> B`
    /// - `A -> C`
    /// - `B -> D`
    /// - `C -> D`
    ///
    /// Removing the `B` node will make such result:
    /// ```
    ///   A
    ///   |\
    ///   | C
    ///   |  \
    ///   +---D
    /// ```
    ///
    /// With the list:
    ///
    /// - `A -> D`
    /// - `A -> C`
    /// - `C -> D`
    ///
    /// The `A` node depends on `D` now, but it depends on `C` as well.
    /// And the `C` node depends on `D`, therefore the topological traverse
    /// of these nodes will be: `[D, C, A]`. So, even with skippind nodes
    /// the order will remain correct.
    pub fn clone_with_skipped_nodes(&self, skipped_nodes: HashSet<Id>) -> Self
    where
        Id: Clone,
    {
        let mut dependency_graph = self.clone();
        let mut inverted_dependency_graph = self.clone_inverted();

        for skipped_node in skipped_nodes {
            let Some(dependencies) = dependency_graph.inner.remove(&skipped_node) else {
                continue;
            };

            let Some(dependents) = inverted_dependency_graph.inner.remove(&skipped_node) else {
                unreachable!();
            };

            for dependent in &dependents {
                let dependent_node = dependency_graph
                    .inner
                    .get_mut(dependent)
                    .expect("The node should exist.");
                dependent_node.remove(&skipped_node);
                dependent_node.extend(dependencies.clone());
            }

            for dependency in dependencies {
                let dependency_node = inverted_dependency_graph
                    .inner
                    .get_mut(&dependency)
                    .expect("The node should exist.");
                dependency_node.remove(&skipped_node);
                dependency_node.extend(dependents.clone());
            }
        }

        dependency_graph
    }

    pub fn extend(&mut self, other: DependencyGraph<Id>) -> Result<(), String> {
        {
            let left: HashSet<_> = self.inner.keys().collect();
            let right: HashSet<_> = other.inner.keys().collect();

            if !left.intersection(&right).collect::<Vec<_>>().is_empty() {
                return Err(
                    "Different dependency graphs contains intersection of keys.".to_string()
                );
            }
        }

        self.inner.extend(other.inner);
        Ok(())
    }

    /// Checks whether the dependency graph itself contains
    /// cycles or not.
    ///
    /// If the dependency graph contains cycles, it consideres
    /// invalid, because it's not the DAG (directed acyclic graph).
    fn contains_cycles(&self) -> bool
    where
        Id: Clone,
    {
        let mut incoming_degrees = self
            .keys()
            .cloned()
            .map(|node| (node, 0_u32))
            .collect::<HashMap<_, _>>();

        for children in self.values() {
            for child in children {
                let Some(degree) = incoming_degrees.get_mut(child) else {
                    // INFO: Invalid reference, not necessarily a cycle.
                    return true;
                };

                *degree += 1;
            }
        }

        let mut ready: std::collections::VecDeque<_> = incoming_degrees
            .iter()
            .filter(|(_, degree)| **degree == 0)
            .map(|(node, _)| node.clone())
            .collect();

        let mut processed = 0;

        while let Some(node) = ready.pop_front() {
            processed += 1;

            if let Some(children) = self.get(&node) {
                for child in children {
                    let degree = incoming_degrees.get_mut(child).unwrap();
                    *degree = degree.saturating_sub(1);

                    if *degree == 0 {
                        ready.push_back(child.clone());
                    }
                }
            }
        }

        processed != self.len()
    }
}

impl<Id> std::ops::Deref for DependencyGraph<Id>
where
    Id: PartialEq + Eq + Hash,
{
    type Target = HashMap<Id, HashSet<Id>>;

    fn deref(&self) -> &Self::Target {
        &self.inner
    }
}

#[derive(Debug, Display)]
pub enum DependencyGraphBuildError<Id>
where
    Id: Display,
{
    #[display("In list there are items with the same identifier: {id}.")]
    IdDuplication { id: Id },

    #[display(
        "An item has relation to parent, but the parent is not found in the list: {parent_id}."
    )]
    MissingParentId { parent_id: Id },

    #[display("An item has relation to child, but the child is not found in the list: {child_id}.")]
    MissingChildId { child_id: Id },

    #[display("There are relations of an item, but its identifier is absent.")]
    RelationsWithoutId,

    #[display("Item's relations makes the cycle in dependency graph and it's not permitted.")]
    ContainsCycles,
}

impl<Id> std::error::Error for DependencyGraphBuildError<Id> where Id: Display + std::fmt::Debug {}

impl<Item, Id> TryFrom<&[Item]> for DependencyGraph<Id>
where
    Item: Get<Id> + DependencyRelations<Id>,
    Id: PartialEq + Eq + Hash + Clone + Display,
{
    type Error = DependencyGraphBuildError<Id>;

    fn try_from(list: &[Item]) -> Result<Self, Self::Error> {
        let mut dependency_graph = DependencyGraph {
            inner: list
                .iter()
                .flat_map(|item| item.get().cloned())
                .map(|id| (id, HashSet::new()))
                .collect(),
        };

        let mut unique_identifiers = HashSet::new();

        for item in list {
            if let Some(id) = item.get() {
                if !unique_identifiers.insert(id.clone()) {
                    return Err(DependencyGraphBuildError::IdDuplication { id: id.clone() });
                }

                for parent in item.dependents() {
                    let Some(parent_node) = dependency_graph.inner.get_mut(parent) else {
                        return Err(DependencyGraphBuildError::MissingParentId {
                            parent_id: parent.clone(),
                        });
                    };

                    parent_node.insert(id.clone());
                }

                for child in item.depends_on() {
                    if !dependency_graph.contains_key(child) {
                        return Err(DependencyGraphBuildError::MissingChildId {
                            child_id: child.clone(),
                        });
                    }

                    let Some(children) = dependency_graph.inner.get_mut(id) else {
                        unreachable!();
                    };

                    children.insert(child.clone());
                }
            } else if !item.depends_on().is_empty() || !item.dependents().is_empty() {
                return Err(DependencyGraphBuildError::RelationsWithoutId);
            }
        }

        if dependency_graph.contains_cycles() {
            return Err(DependencyGraphBuildError::ContainsCycles);
        }

        Ok(dependency_graph)
    }
}

/// The dependency relations defines what are dependencies
/// and dependent items for a particular item.
///
/// It allows to correctly build the [`DependencyGraph`]
/// structure.
pub trait DependencyRelations<Id>
where
    Id: PartialEq + Eq + Hash,
{
    /// Given a relation `A -> B`.
    ///
    /// This method should return a list, containing
    /// the `B`, calling on the `A`.
    fn depends_on(&self) -> &HashSet<Id>;

    /// Given a relation `A -> B`.
    ///
    /// This method shouyld return a list, containing
    /// the `A`, calling on the `B.`
    fn dependents(&self) -> &HashSet<Id>;
}

#[cfg(test)]
mod test {
    use bevy::platform::collections::{HashMap, HashSet};

    use crate::types::dag::{DependencyGraph, DependencyRelations, Get, NodeId};

    struct Item {
        id: NodeId,
        dependencies: HashSet<NodeId>,
        dependents: HashSet<NodeId>,
    }

    impl Get<NodeId> for Item {
        fn get(&self) -> Option<&NodeId> {
            Some(&self.id)
        }
    }

    impl DependencyRelations<NodeId> for Item {
        fn dependents(&self) -> &HashSet<NodeId> {
            &self.dependents
        }

        fn depends_on(&self) -> &HashSet<NodeId> {
            &self.dependencies
        }
    }

    #[test]
    fn check_clone_with_skipped_nodes() {
        let dependency_graph = DependencyGraph::try_from(
            &[
                Item {
                    id: NodeId("A".into()),
                    dependencies: HashSet::from([NodeId("B".into())]),
                    dependents: HashSet::new(),
                },
                Item {
                    id: NodeId("B".into()),
                    dependencies: HashSet::from([NodeId("C".into())]),
                    dependents: HashSet::new(),
                },
                Item {
                    id: NodeId("C".into()),
                    dependencies: HashSet::new(),
                    dependents: HashSet::new(),
                },
            ][..],
        )
        .unwrap();

        let new_dependency_graph = dependency_graph
            .clone_with_skipped_nodes(HashSet::from([NodeId("B".into()), NodeId("C".into())]));

        assert_eq!(
            new_dependency_graph.inner,
            HashMap::from([(NodeId("A".into()), HashSet::new())])
        )
    }
}
