//! The connections of the router, and the four steps on them that have a Verus proof:
//! `connect`, `disconnect`, `claim` and `forget`. The design is `docs/designs/verus-connections.md` in the repository.
#![deny(missing_docs)]

use std::collections::{BTreeMap, BTreeSet};
use vstd::prelude::*;

verus! {

#[cfg(verus_only)]
use vstd::std_specs::btree::*;
broadcast use vstd::std_specs::btree::group_btree_axioms;

/// A plugin connection's unique id within the router.
pub type ConnId = u64;

/// Dispatch constraints registered for a plugin command.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CommandReg {
    /// Only admins may invoke this command.
    pub admin_only: bool,
    /// If set, the router dispatches the command only in these rooms.
    pub rooms: Option<BTreeSet<String>>,
}

/// Per-connection state for one plugin.
#[derive(Debug, Clone, Default)]
pub struct Connection {
    /// The plugin's self-declared id, set once it authenticates.
    pub plugin_id: Option<String>,
    /// True when the plugin completed the `hello` handshake.
    pub authed: bool,
    /// The names of the events that the plugin subscribes to.
    pub subscriptions: BTreeSet<String>,
    /// The commands of the plugin, with the keyword as the key.
    pub commands: BTreeMap<String, CommandReg>,
}

/// The connection has the plugin id with the text `want`.
pub open spec fn has_id(conn: Connection, want: Seq<char>) -> bool {
    conn.plugin_id is Some && conn.plugin_id->0@ == want
}

/// No two connections have the same plugin id.
pub open spec fn ids_apart(m: Map<ConnId, Connection>) -> bool {
    forall|a: ConnId, b: ConnId| #![trigger m[a], m[b]]
        m.contains_key(a) && m.contains_key(b) && a != b && m[a].plugin_id is Some
            ==> !has_id(m[b], m[a].plugin_id->0@)
}

/// Another connection than `me` has the plugin id `want`.
pub open spec fn in_use(m: Map<ConnId, Connection>, me: ConnId, want: Seq<char>) -> bool {
    exists|o: ConnId| #![trigger m[o]] m.contains_key(o) && o != me && has_id(m[o], want)
}

/// Tells if another connection than `me` has the plugin id `want`.
fn plugin_id_in_use(connections: &BTreeMap<ConnId, Connection>, me: ConnId, want: &String) -> (used: bool)
    requires
        btree_map_inv(connections),
    ensures
        used == in_use(connections@, me, want@),
{
    let mut used = false;
    for entry in it: connections.iter()
        invariant
            forall|i: int| 0 <= i < it.seq().len() ==> connections@.contains_key(*(#[trigger] it.seq()[i]).0)
                && connections@[*it.seq()[i].0] == *it.seq()[i].1,
            forall|k: ConnId| #[trigger] connections@.contains_key(k) ==> it.seq().contains((&k, &connections@[k])),
            used <==> exists|j: int| 0 <= j < it.index() && *(#[trigger] it.seq()[j]).0 != me
                && has_id(*it.seq()[j].1, want@),
            it.index() == it.seq().len() ==> used == in_use(connections@, me, want@),
    {
        let (other, conn) = entry;
        if *other != me {
            if let Some(id) = &conn.plugin_id {
                if id == want {
                    used = true;
                }
            }
        }
        proof {
            if in_use(connections@, me, want@) {
                let o = choose|o: ConnId| #![trigger connections@[o]] connections@.contains_key(o) && o != me && has_id(connections@[o], want@);
                assert(it.seq().contains((&o, &connections@[o])));
                let j = choose|j: int| 0 <= j < it.seq().len() && it.seq()[j] == (&o, &connections@[o]);
                assert(*it.seq()[j].0 != me && has_id(*it.seq()[j].1, want@));
            }
            if used {
                let j = choose|j: int| 0 <= j < it.seq().len() && *(#[trigger] it.seq()[j]).0 != me && has_id(*it.seq()[j].1, want@);
                let o = *it.seq()[j].0;
                assert(connections@.contains_key(o) && o != me && has_id(connections@[o], want@));
            }
        }
    }
    used
}

/// Adds the connection `id`, with no plugin id. A connection with that number that exists is
/// replaced by the new one. No other connection changes, and the plugin ids stay apart.
pub fn connect(connections: &mut BTreeMap<ConnId, Connection>, id: ConnId)
    requires
        btree_map_inv(old(connections)),
    ensures
        btree_map_inv(final(connections)),
        final(connections)@.contains_key(id),
        final(connections)@[id].plugin_id is None,
        !final(connections)@[id].authed,
        forall|k: ConnId|
            k != id ==> (#[trigger] final(connections)@.contains_key(k) == old(connections)@.contains_key(k))
                && (old(connections)@.contains_key(k) ==> final(connections)@[k] == old(connections)@[k]),
        ids_apart(old(connections)@) ==> ids_apart(final(connections)@),
{
    connections.insert(
        id,
        Connection {
            plugin_id: None,
            authed: false,
            subscriptions: BTreeSet::new(),
            commands: BTreeMap::new(),
        },
    );
}

/// Removes the connection `id`. No other connection changes, and the plugin ids stay apart.
pub fn disconnect(connections: &mut BTreeMap<ConnId, Connection>, id: ConnId)
    requires
        btree_map_inv(old(connections)),
    ensures
        btree_map_inv(final(connections)),
        !final(connections)@.contains_key(id),
        forall|k: ConnId|
            k != id ==> (#[trigger] final(connections)@.contains_key(k) == old(connections)@.contains_key(k))
                && (old(connections)@.contains_key(k) ==> final(connections)@[k] == old(connections)@[k]),
        ids_apart(old(connections)@) ==> ids_apart(final(connections)@),
{
    connections.remove(&id);
}

/// Removes each connection in `closed`, and only those.
///
/// A connection that is not in `closed` stays and does not change. The plugin ids stay apart.
pub fn forget(connections: &mut BTreeMap<ConnId, Connection>, closed: &[ConnId])
    requires
        btree_map_inv(old(connections)),
    ensures
        btree_map_inv(final(connections)),
        forall|i: int|
            0 <= i < closed@.len() ==> !final(connections)@.contains_key(#[trigger] closed@[i]),
        forall|k: ConnId| #[trigger]
            final(connections)@.contains_key(k) ==> old(connections)@.contains_key(k) && final(connections)@[k] == old(connections)@[k],
        forall|k: ConnId| #[trigger]
            old(connections)@.contains_key(k) && !closed@.contains(k) ==> final(connections)@.contains_key(k),
        ids_apart(old(connections)@) ==> ids_apart(final(connections)@),
{
    let ghost start = connections@;
    let mut i: usize = 0;
    while i < closed.len()
        invariant
            btree_map_inv(connections),
            i <= closed@.len(),
            forall|j: int| 0 <= j < i ==> !connections@.contains_key(#[trigger] closed@[j]),
            forall|k: ConnId| #[trigger]
                connections@.contains_key(k) ==> start.contains_key(k) && connections@[k]
                    == start[k],
            forall|k: ConnId| #[trigger]
                start.contains_key(k) && !closed@.contains(k) ==> connections@.contains_key(k),
        decreases closed@.len() - i,
    {
        connections.remove(&closed[i]);
        i += 1;
    }
}

/// The step of `hello`: the connection `me` becomes authenticated with the plugin id `want`.
///
/// The function refuses the step, and nothing changes, when `me` is not a connection, when `me`
/// has a plugin id, or when another connection has the id `want`. The plugin ids stay apart. No
/// other connection changes, and `me` keeps its subscriptions and commands.
pub fn claim(connections: &mut BTreeMap<ConnId, Connection>, me: ConnId, want: String) -> (ok: bool)
    requires
        btree_map_inv(old(connections)),
        ids_apart(old(connections)@),
    ensures
        btree_map_inv(final(connections)),
        ids_apart(final(connections)@),
        ok == (old(connections)@.contains_key(me) && old(connections)@[me].plugin_id is None
            && !in_use(old(connections)@, me, want@)),
        ok ==> final(connections)@.contains_key(me) && has_id(final(connections)@[me], want@)
            && final(connections)@[me].authed
            && final(connections)@[me].subscriptions == old(connections)@[me].subscriptions
            && final(connections)@[me].commands == old(connections)@[me].commands,
        !ok ==> final(connections)@ == old(connections)@,
        forall|k: ConnId|
            k != me ==> (#[trigger] final(connections)@.contains_key(k) == old(connections)@.contains_key(k)) && (old(connections)@.contains_key(k) ==> final(connections)@[k]
                == old(connections)@[k]),
{
    if plugin_id_in_use(connections, me, &want) {
        return false;
    }
    match connections.get_mut(&me) {
        Some(conn) => {
            if conn.plugin_id.is_some() {
                return false;
            }
            conn.authed = true;
            conn.plugin_id = Some(want);
            true
        },
        None => false,
    }
}

} // verus!
