//! The live-edit reconciler: validating one delta against the live frontier,
//! and compiling it into the mutations the journal records.
//!
//! Every edit is **applied or rejected with a reason**, and the reason is the
//! one the reconciler would give — [`compile`] is the single validator both the
//! submission check and the reconciler run, so a planner is never told an edit
//! was accepted that the reconciler then quietly drops.
//!
//! An accepted delta compiles to a list of [`Operation`]s recorded as one
//! `edit-committed` event carrying both the submitted command and its compiled
//! operations. Replay therefore sees all of a delta's mutations or none of them,
//! and reconstructs the graph from what was actually submitted.

use std::collections::{BTreeMap, BTreeSet};

use onemessagebus::{CommandHook, HookCache, HookContext, HookOutcome, QueueName};
use onevcs::releases::TargetName;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use crate::channel::{Author, Command, Dependents, SettleOutcome};
use crate::error::{Error, Result};
use crate::graph::{self, Graph, NodeStatus};
use crate::plan::Node;

/// One compiled mutation inside an atomic edit commit.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "kebab-case")]
pub enum Operation {
    NodeSetsReplaced {
        node: String,
        sets: Vec<String>,
    },
    RunNodeSetsReplaced {
        sets: Vec<String>,
    },
    /// A node joined the graph.
    NodeAdded {
        /// The node's full definition.
        node: Box<Node>,
        /// The node this one supersedes, when it came from a `retry`.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        retry_of: Option<String>,
    },
    /// A dependency edge was added.
    EdgeAdded {
        /// The dependency.
        from: String,
        /// The dependent.
        to: String,
        /// The release target the dependent consumes this dependency at, where
        /// it states one.
        ///
        /// Carried because `consumes` is keyed by **dependency node id**, so an
        /// edge that moves moves the target with it — and replay reconstructs
        /// `deps` from these operations, so a target the reconciler rekeyed and
        /// this record did not carry would leave the projected graph differing
        /// from the executing one. Omitted where the edge has no target, which
        /// is every edge in every record written before this field existed.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        target: Option<TargetName>,
    },
    /// A dependency edge was removed.
    EdgeRemoved {
        /// The dependency.
        from: String,
        /// The dependent.
        to: String,
    },
    /// A node left the graph.
    NodeDropped {
        /// The node.
        node: String,
        /// What was asked of its dependents.
        dependents: Dependents,
    },
    /// A node's dependencies were replaced wholesale.
    Reparent {
        /// The node.
        node: String,
        /// Its dependencies before.
        from: Vec<String>,
        /// Its dependencies after.
        to: Vec<String>,
        /// The release target it consumes from each of those dependencies that has
        /// one after the reparent: the retained ones' and the ones the reparent
        /// stated. Omitted when empty, which is every record written before it was
        /// carried.
        #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
        consumes: BTreeMap<String, TargetName>,
    },
    /// A node was superseded by a fresh lineage.
    RetryRequested {
        /// The superseded node.
        node: String,
        /// The replacement's id.
        replacement: String,
        /// The dependents whose derived state the replacement resets.
        reset: Vec<String>,
    },
    // llmlint: ignore-block[invalid_states_unrepresentable] `reason` is the
    // `Option<String>` the wire spells it as, and it is a **durable record field**: a
    // newtype refusing a blank would have to deserialize a record this build did not
    // write, which is the one place the invariant cannot hold, and refusing to read one
    // would lose the park itself along with its empty reason. The state is narrowed at both
    // ends instead — `compile_cancel` refuses a blank reason at the trust boundary, and
    // `Park::of` is the only way to build the value anything judges a `requeue` against, so
    // a blank one an older build wrote reads as the park having stated none.
    /// A node was parked by a `cancel`.
    NodeParked {
        /// The node.
        node: String,
        /// The envelope author that issued the park.
        ///
        /// Written on every park, including the planner's, so the record says
        /// who decided rather than leaving a reader to infer it from the
        /// `edit-committed` around it. Absent from a record written before this
        /// field existed, which reads back as [`Author::planner()`] — every park
        /// written then was one, because no other author existed to make one.
        #[serde(default)]
        by: Author,
        /// Why, in that author's own words, when it stated one.
        ///
        /// The fact the record was missing: a park holding only a node id is
        /// indistinguishable downstream from a node idle for no reason anybody
        /// decided. Omitted where the `cancel` stated none, which is every park
        /// recorded before the command could carry one.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        reason: Option<String>,
    },
    // llmlint: ignore-end[invalid_states_unrepresentable]
    /// A parked node returned to the desired frontier.
    NodeRequeued {
        /// The node.
        node: String,
        /// The overrides merged onto it. Omitted when there were none, so
        /// "amended nothing" and "amended with nothing" are one record.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        amend: Option<Map<String, Value>>,
    },
    /// A human action was completed.
    HumanAttested {
        /// The action's reference.
        node: String,
    },
    /// The planner asked for completion, independently of graph mutation.
    CompletionRequested {
        /// Why.
        reason: String,
    },
    // llmlint: ignore-block[invalid_states_unrepresentable] all three fields are spelled
    // as the wire and every neighbouring variant already spell them, and both narrowable
    // ones are narrowed where they are judged: `compile_finding` refuses a node the graph
    // does not have and a message that is blank.
    /// A finding was raised to the planner, without touching the graph.
    FindingRaised {
        /// The node it is about, when it named one.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        node: Option<String>,
        /// The finding's text.
        message: String,
        /// Whether the planner's answer holds the node's subtree back.
        blocking: bool,
    },
    // llmlint: ignore-end[invalid_states_unrepresentable]
    // llmlint: ignore-block[invalid_states_unrepresentable] `node` is the `String` every
    // neighbouring variant spells a node id with, narrowed where it is judged —
    // `compile_settle` refuses a node the graph does not hold and one that has already
    // settled — and `evidence` is refused blank there too. `outcome` is not a string at
    // all: it is the closed `SettleOutcome`, so a record this build did not write carrying
    // a fourth word is refused by its own deserialization.
    /// A node was settled at what an operator could see it had reached, from
    /// evidence this run never observed.
    ///
    /// It mutates nothing about the graph — the node keeps its id, its lineage,
    /// and its dependents' edges — so replay reconstructs it by moving the
    /// node's recorded state and touching no edge, exactly as the reconciler
    /// did. What it says is a fact about the *record*, which is the thing that
    /// was wrong.
    SettledFromEvidence {
        /// The node.
        node: String,
        /// What it settled as.
        outcome: SettleOutcome,
        /// What the operator saw, journalled as the reason for the state.
        evidence: String,
    },
    // llmlint: ignore-end[invalid_states_unrepresentable]
    // llmlint: ignore-block[invalid_states_unrepresentable] both fields are the `String`
    // every neighbouring variant spells a node id and a reference with, and both are
    // narrowed where they are judged: `compile_settle` writes this only for a node it has
    // already established the graph holds, and only for a landing `vcs::usable` accepted —
    // the same check every branch, session token and commit this crate records crosses.
    /// Where a node's work landed, as the operator settling it from evidence
    /// stated it: the commit the change reached its base at, or the change
    /// request a person reads it in.
    ///
    /// **Its own operation beside [`SettledFromEvidence`](Self::SettledFromEvidence)
    /// rather than a field on it**, so a settlement stays byte for byte the
    /// settlement it was: a build that predates this variant folds the record it
    /// already understood, and a settle naming no landing writes nothing here.
    LandingFromEvidence {
        /// The node.
        node: String,
        /// Where its work landed.
        landing: String,
    },
    // llmlint: ignore-end[invalid_states_unrepresentable]
    // llmlint: ignore-block[invalid_states_unrepresentable] both fields are spelled as the
    // wire spells them, as every neighbouring variant is, and the narrowable one is
    // narrowed where it is judged: `compile_amend` refuses a node the graph does not have
    // and a ruling that is blank, and `graph::validate_node` refuses a blank one arriving
    // in a plan file. A newtype here would have to deserialize a record this build did not
    // write, which is the one place the invariant cannot hold.
    /// A node's effective task gained a binding amendment.
    ///
    /// Its own operation rather than a `requeue`-shaped merge, so replaying a
    /// run's journal reconstructs the amended task without re-judging the
    /// amendment — and so a reader of the record can see what a node was told,
    /// and when, after a later amendment has replaced it.
    TaskAmended {
        /// The node whose bar this moves — a node the graph still holds and can
        /// still dispatch, which is what `compile_amend` established.
        node: String,
        /// The binding text, which **replaces** whatever the node carried.
        text: String,
        /// Whose words the amendment is. Absent from a record written before the
        /// field existed, which reads as the manager's.
        #[serde(
            default,
            skip_serializing_if = "crate::provenance::Provenance::is_manager"
        )]
        provenance: crate::provenance::Provenance,
        /// The command envelope it came in, which with [`index`](Self::TaskAmended::index)
        /// is the ruling reference a dispatch declines it by. Absent from a record
        /// written before the field existed.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        envelope: Option<u64>,
        /// Its 0-based position among that envelope's commands. Present exactly
        /// where `envelope` is.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        index: Option<u32>,
    },
    // llmlint: ignore-end[invalid_states_unrepresentable]
    /// A planner note reached a node, as the removed `context` op recorded it.
    ///
    /// **Nothing writes this any more.** `context` was collapsed into the one
    /// manager-note op, which records [`NoteDelivered`](Self::NoteDelivered)
    /// instead — but a run store written before that collapse still carries these,
    /// and a record this build could not fold is a run whose graph cannot be
    /// projected at all. So the variant stays exactly as it was, folded exactly as
    /// it was, and is a reader rather than a writer.
    ContextAdded {
        /// The node.
        node: String,
        /// The note.
        note: String,
        /// Whether it went into the node's running turn or onto its next
        /// dispatch. Absent from a record written before delivery had modes,
        /// which is [`Delivery::Deferred`] — the only thing those records did.
        #[serde(default)]
        delivery: Delivery,
    },
    // llmlint: ignore-block[invalid_states_unrepresentable] `node` is the `String` every
    // neighbouring variant spells a node id with, narrowed where it is judged by
    // `compile_note`; the note's own two narrowable values are **not** strings here — the
    // addressee is a closed enum and the text and criterion are the seam's validated
    // newtypes, so a record this build did not write is refused by their own conversions.
    // `shown_to` and `routed_to` are **durable record fields** beside `reached` rather
    // than derivations of it, for the reason `NodeParked::reason` is one: each is written
    // from `Reached`'s own answer by the one function that builds this record, and a
    // record an older build wrote carries neither — a reader that re-derived them would
    // be inventing facts that build never recorded, and one that refused the triple would
    // lose the delivery along with them.
    /// A manager's note was delivered into a node's live conversation, or carried
    /// to that node's next dispatch because no turn of it took the note.
    ///
    /// Recorded for what only this event says: a note is delivered to whichever
    /// party is live, so *which* party took it — or that none did — is the answer a
    /// reader of the run has no second source for. Four of the five dispositions
    /// mutate nothing, because the note went into a conversation rather than onto
    /// the graph, so replay reconstructs them by changing nothing exactly as the
    /// reconciler did. [`Reached::Carried { reason: None }`](crate::note::Reached::Carried { reason: None }) is the
    /// one that does: it is the note still owed to the node's next dispatch, and
    /// folding it is what makes replay of the edit alone reconstruct that.
    NoteDelivered {
        /// The node whose conversation took it.
        node: String,
        /// Whose task it said it was updating.
        addressee: crate::note::Addressee,
        /// What that party read.
        text: crate::note::NoteText,
        /// The criterion it bound, when it bound one.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        criterion: Option<crate::note::Criterion>,
        /// Which party of the conversation actually took it.
        #[serde(flatten)]
        reached: crate::note::Reached,
        /// The parties the conversation had **already shown** it when it
        /// acknowledged it — a presentation that happened, never one intended.
        /// [`Reached::shown_at_delivery`](crate::note::Reached::shown_at_delivery)'s
        /// answer: the supervisor, for a decision re-taken or completed with the
        /// note in hand, and nobody for a worker turn reopened to carry it,
        /// because that turn has not opened when the acknowledgement is given.
        /// Omitted where it is nobody, and absent from a record written before
        /// the field existed, which reads back the same way.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        shown_to: Vec<crate::note::Party>,
        /// The parties the conversation said it **will** present it to, which
        /// the acknowledgement does not confirm —
        /// [`Reached::routed_to`](crate::note::Reached::routed_to)'s answer. Each
        /// presentation that then happens is its own `note-shown`, written when
        /// the relayed stream shows it; a dispatch that ends before one leaves
        /// this routing unconfirmed and no record saying otherwise. Omitted
        /// where nothing is routed onward.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        routed_to: Vec<crate::note::Party>,
        /// The command envelope the note came in, which is how a driver taking
        /// the run over finds a note already delivered rather than offering it a
        /// second time. Omitted where none did — a note `deliver` sent with
        /// nothing driving the run never entered the queue — and absent from a
        /// record written before the field existed, which reads back the same way.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        envelope: Option<u64>,
        /// The note's 0-based position among that envelope's commands, which is
        /// how a `withdraw-note` names it. Present exactly where `envelope` is,
        /// and absent from a record written before the field existed.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        index: Option<u32>,
        /// Whose words the note is. Absent from a record written before the
        /// field existed, which reads as the manager's.
        #[serde(
            default,
            skip_serializing_if = "crate::provenance::Provenance::is_manager"
        )]
        provenance: crate::provenance::Provenance,
        /// The id of the offer the note was admitted to its conversation's inbox
        /// under — the `offer` the relayed `note-admitted`, and the
        /// `turn-interrupted` or `note-withdrawn` that answered it, carry — so the
        /// run's record names the turn that took the note. Present where the
        /// note was offered to a conversation and that conversation answered it,
        /// and absent otherwise and from every record written before the field
        /// existed.
        // llmlint: ignore[invalid_states_unrepresentable] the sibling's own opaque offer id, `NoteOffer::id`, carried through untouched so it matches the relayed events that name it.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        offer: Option<String>,
        /// The conversation's own reason, where the note was offered and its
        /// conversation answered it **undelivered** rather than taking it: the
        /// record is then `carried` to the node's next dispatch. Absent otherwise,
        /// and from every record written before the field existed.
        // llmlint: ignore[invalid_states_unrepresentable] the conversation's own `Undelivered` sentence, carried verbatim as the run's record of why no turn took the note; the disposition beside it is the typed `reached`.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        undelivered: Option<String>,
    },
    // llmlint: ignore-end[invalid_states_unrepresentable]
    /// A note no turn had read, taken back by a `withdraw-note`: it is composed
    /// into no dispatch, and its own command is answered refused.
    NoteWithdrawn {
        /// The node the note was for.
        // llmlint: ignore[invalid_states_unrepresentable] the `String` every neighbouring variant spells a node id with; a withdrawal's node is never typed in — `withdrawal::validate` reads it off the envelope's own `note` command, whose node `compile_note` already judged against the graph — so there is no unjudged node id here to narrow.
        node: String,
        /// The envelope the note was sent in.
        envelope: u64,
        /// The note's 0-based position among that envelope's commands.
        index: u32,
        /// Why it was withdrawn, as the `withdraw-note` said.
        reason: crate::note::WithdrawalReason,
        /// Where the note was when it was withdrawn.
        from: crate::note::WithdrawnFrom,
        /// What the withdrawn note said: what replay takes back off the node a
        /// carried note was folded onto.
        text: crate::note::NoteText,
        /// How many notes still owed to the node, carried after this one, read
        /// the same: which of several identical carried entries replay takes
        /// out, counted back from the latest. Omitted where none does.
        #[serde(default, skip_serializing_if = "is_zero")]
        alike_after: u32,
    },
    // llmlint: ignore-block[invalid_states_unrepresentable] a durable record field, as
    // `NodeParked`'s `reason` is: the reason, the instruction and the title are the prose
    // the `rework` op carried, each refused blank or invalid where `compile_rework` judged
    // it, and a newtype here would have to deserialize a record an older build wrote. The
    // node ids are the plain `String` every operation of this enum carries them as.
    /// A node settled `done` as a review draft was superseded by a rework of it,
    /// on its own branch: a replacement joins its lineage in the same edit, and
    /// its dependents are rewired onto the replacement without being reset.
    ReworkRequested {
        /// The reworked node.
        node: String,
        /// The replacement's id.
        replacement: String,
        /// Why it was reworked.
        reason: String,
        /// What the rework changes.
        instruction: String,
        /// The review comments it answers.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        comments: Vec<crate::channel::ReworkComment>,
        /// The title the op stated, which takes precedence over the drafter's.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        title: Option<String>,
    },
    /// A node's open change request was retitled by a `retitle`, through
    /// `onevcs`'s `describe_change`, and the node's title moved with it.
    Retitled {
        /// The node.
        node: String,
        /// The change request's title before, as the host held it — absent from
        /// the compile that judged the op, and filled in by the write.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        from: Option<String>,
        /// The title it carries now.
        to: String,
        /// Why.
        reason: String,
    },
    /// Review comments on a node's draft were declined: a reply saying why was
    /// posted in each one's thread, labelled `declined` in its marker, before this
    /// was committed. The replies are the decline's whole record.
    DeclineApplied {
        /// The node whose draft carries the comments.
        node: String,
        /// The comments declined.
        comments: Vec<crate::channel::ReworkComment>,
        /// Why they were left.
        reason: String,
        /// Where each comment's reply is read, in the order `comments` names them —
        /// empty in the compile that judged the op, and filled in by the posting.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        replies: Vec<String>,
    },
    // llmlint: ignore-end[invalid_states_unrepresentable]
}

impl Operation {
    /// The wire tag this operation is recorded under.
    ///
    /// Read back out of the operation's own serialization rather than restated
    /// as a table of literals beside it: the enum is `#[serde(tag = "kind")]`, so
    /// the tag a record carries and the tag this answers are one derivation and
    /// cannot drift apart when a variant is renamed. The fallback is unreachable
    /// for a fieldless-tagged enum and carries the variant's own name rather than
    /// panicking, because losing a journal record is a worse answer than an
    /// unfamiliar tag in one.
    #[must_use]
    pub fn kind(&self) -> String {
        serde_json::to_value(self)
            .ok()
            .and_then(|value| value.get("kind").and_then(Value::as_str).map(str::to_owned))
            .unwrap_or_else(|| format!("{self:?}"))
    }

    /// Whether committing this operation is what *makes* the change it records.
    ///
    /// The question `edit-committed` exists to answer. Deliberately **not** "does
    /// it move the desired graph": it is about everything a reader folding this
    /// operation list moves, graph or not, because a park, an attestation and a
    /// settlement-from-evidence each move a node's recorded state and are read
    /// back off this record by name.
    ///
    /// The two that answer `false` are the two **reports** — a `finding-raised`
    /// went to the planner's surface queue and a `completion-request` is
    /// journalled as its own `completion-requested` — and nothing here or
    /// downstream reads either off an operation list, which is what makes moving
    /// them cost a preceding reader nothing. Entry 65 of
    /// `docs/contract-divergences.md` is where that classification is proposed.
    ///
    /// Exhaustive on purpose: a variant added later has to decide this rather
    /// than inherit an answer.
    #[must_use]
    pub fn commits_a_change(&self) -> bool {
        match self {
            Self::FindingRaised { .. } | Self::CompletionRequested { .. } => false,
            Self::NodeAdded { .. }
            | Self::NodeSetsReplaced { .. }
            | Self::RunNodeSetsReplaced { .. }
            | Self::EdgeAdded { .. }
            | Self::EdgeRemoved { .. }
            | Self::NodeDropped { .. }
            | Self::Reparent { .. }
            | Self::RetryRequested { .. }
            | Self::NodeParked { .. }
            | Self::NodeRequeued { .. }
            | Self::HumanAttested { .. }
            | Self::SettledFromEvidence { .. }
            | Self::LandingFromEvidence { .. }
            | Self::TaskAmended { .. }
            | Self::ReworkRequested { .. }
            | Self::Retitled { .. }
            | Self::DeclineApplied { .. }
            // llmlint: ignore-block[names_match_behavior] both are `true` for
            // every disposition on purpose, though only `ContextAdded`'s
            // `Deferred` and `NoteDelivered`'s `Carried` move anything a fold
            // moves. The test the two `false` answers above pass is that nothing
            // reads them off `edit-committed`; these fail it — `recorded` in
            // `tests/note/main.rs` reads a delivered note off that kind and
            // predates the split — so moving them is the regression the split was
            // written to avoid. Splitting them by disposition is worse again: one
            // op word would land under two kinds depending on what a conversation
            // answered, and no reader could key on `note` at all. Which operations
            // answer this is entry 65 of `docs/contract-divergences.md`, still open
            // and the planner's to resolve.
            | Self::ContextAdded { .. }
            | Self::NoteDelivered { .. } => true,
            // llmlint: ignore-end[names_match_behavior]
            // It takes a carried note out of what the node's next dispatch is
            // composed with, which the notes fold reads off this record.
            Self::NoteWithdrawn { .. } => true,
        }
    }
}

/// Every kind [`Operation`] can be recorded under, in declaration order.
///
/// The list entry 65 of `docs/contract-divergences.md` names, so a variant added
/// or reclassified without reconciling that entry fails rather than leaving the
/// document describing a build that no longer exists. It lives beside the enum
/// because that is where a reader looks for the set, and is held to it by
/// `every_operation_kind_is_one_the_enum_carries`. Nothing in the crate's own
/// paths reads it: the classification is [`Operation::commits_a_change`], which is
/// exhaustive on its own.
#[cfg(test)]
#[must_use]
pub(crate) fn every_operation_kind() -> Vec<String> {
    [
        "finding-raised",
        "completion-requested",
        "node-sets-replaced",
        "run-node-sets-replaced",
        "node-added",
        "edge-added",
        "edge-removed",
        "node-dropped",
        "reparent",
        "retry-requested",
        "node-parked",
        "node-requeued",
        "human-attested",
        "settled-from-evidence",
        "landing-from-evidence",
        "task-amended",
        "context-added",
        "note-delivered",
        "note-withdrawn",
        "rework-requested",
        "retitled",
        "decline-applied",
    ]
    .into_iter()
    .map(str::to_owned)
    .collect()
}

/// How a planner note actually reached its node.
///
/// The fact `edit-committed` records, and what tells replay whether the note is
/// still owed to a later dispatch: a note the running turn took has been read,
/// so carrying it onto the node's next dispatch would repeat a correction the
/// worker has already acted on.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Delivery {
    /// Into the turn that was running when the edit arrived.
    Live,
    /// Onto the node's next dispatch.
    #[default]
    Deferred,
}

/// What the reconciler knows about the run when it judges an edit.
#[derive(Debug, Clone, Default)]
pub struct Frontier {
    /// The statuses the journal actually recorded. A node absent from this map
    /// has not started, which is what `reparent` and `cancel` test for — except
    /// that `reparent` also takes a `kind: human` node recorded `waiting` and not
    /// attested, which has done nothing its new prerequisites could come after.
    pub recorded: BTreeMap<String, NodeStatus>,
    /// The human actions already attested.
    pub attestations: BTreeSet<String>,
    /// The human nodes naming an approval adapter whose item records that approval.
    ///
    /// Only a caller that can read the run's human items fills it in, and an
    /// `attest` of such a node absent from it is refused: left empty, every one
    /// of them is refused, never assumed approved.
    pub approved: BTreeSet<String>,
    /// What each parked node's park recorded about itself, by node.
    ///
    /// Carried because a `requeue` is judged against the **park** rather than
    /// against the node: an author other than the planner may return its own
    /// park to the frontier and may not undo one the planner made. A node this
    /// map has no entry for reads as the planner's park with no reason — which
    /// is what a park recorded before the record carried an author was, and
    /// what a `parked: true` written into the plan file itself is.
    pub parks: BTreeMap<String, Park>,
    /// The dispatches the loop still has running, by node.
    ///
    /// Not derivable from [`recorded`](Self::recorded), which is the whole
    /// reason it is carried: a `cancel` parks the node the moment it is
    /// committed and the dispatch it cancelled goes on running until it stops
    /// itself, so the journal says `parked` while a process still holds the
    /// node's workspace. Only the loop knows this, so only the loop fills it in;
    /// a caller judging an edit from the ledger alone leaves it empty and the
    /// reconciler is where the refusal lands.
    pub in_flight: BTreeMap<String, LiveDispatch>,
    // llmlint: ignore-block[invalid_states_unrepresentable] the validator stays the
    // `String` the launch record carries, for the reason `LaunchRecord`'s own graph
    // references do: this is a **durable record field** read strictly at the start of the
    // pass, and the record is the schema. A newtype could add exactly one invariant —
    // non-blank — which `LaunchConfig::load` and `start`'s own resolution already refuse
    // at the trust boundary, so it would carry no invariant of its own. The property a
    // command actually has to have is that it *runs*, which nothing but running it can
    // establish; `offer_to_validator` establishes it, and fails closed where it does not.
    /// The command this run's launch named to check a node before it joins the
    /// graph, when it named one.
    ///
    /// A launch that named none leaves this empty and every edit is judged
    /// exactly as it was before this field existed. The rules a validator
    /// applies are the **consuming host's** — which acceptance criteria name a
    /// property rather than a procedure, which review bar a node's own task must
    /// answer — and none of them are this crate's to hold: a plan file has been
    /// checked by one all along, and what was missing is that a node introduced
    /// by a live edit reached a dispatch having been checked by nothing.
    pub node_validator: Option<String>,
    // llmlint: ignore-end[invalid_states_unrepresentable]
    /// The effective run-wide node overrides, where a journal edit replaced them.
    pub run_node_sets: Option<Vec<String>>,
    /// Graph validation inputs supplied together by the driver.
    ///
    /// Present only where a caller holds the launch record, which is also where the
    /// repository publication boundary is judged: it asks `onevcs` about every
    /// repository the graph names, which a judgement off the ledger alone does not.
    pub graph_validation: Option<GraphValidation>,
    /// What a merge requires, as the host just said it for the envelope being judged. An
    /// edit of a repository it does not name asks for itself.
    pub required_checks: Option<std::sync::Arc<crate::channel::layout::RequiredChecksRead>>,
    /// The plan's export edges as they stand, each end following its retries.
    pub export_edges: Vec<crate::plan::ExportEdge>,
    /// Where an operator has already stated each node's work landed.
    ///
    /// Carried because a `settle` at the outcome a node already holds is a
    /// duplicate only if it also states nothing new about where the work landed.
    // llmlint: ignore[invalid_states_unrepresentable] a node id is the plain `String` every neighbouring map of this struct keys by — `landings`, `branches`, `change_urls` — and it was validated where the graph took the node; a node-id newtype on this one field would disagree with each of them and convert at every read, which `src/AGENTS.md` names as drift. The value is the typed half: `StatedLanding` holds only a spelling its own parser accepted.
    pub stated_landings: BTreeMap<String, StatedLanding>,
    // llmlint: ignore-block[invalid_states_unrepresentable] the node ids, branches and change
    // request URLs are the plain `String`s `RunState`'s own maps carry them as, copied from
    // there by `RunState::frontier`; each was checked where the fold took it in.
    /// Whether each published node's change reached its base, as the run recorded it:
    /// what a `rework` of a landed node is refused on.
    pub landings: BTreeMap<String, crate::graph::Landing>,
    /// The branch each settled node left behind: what a `rework` pins its
    /// replacement to.
    pub branches: BTreeMap<String, String>,
    /// The change request each published node opened: what a `retitle` needs open.
    pub change_urls: BTreeMap<String, String>,
    /// The replacement each superseded node was retried or reworked under: the
    /// lineages a `rework` reads its root and its in-flight refusal off.
    pub superseded: BTreeMap<String, String>,
    // llmlint: ignore-end[invalid_states_unrepresentable]
    /// The nodes a restack is bringing onto their stack parents' new heads now, as
    /// the run's record says: what a `rework` is refused over beside
    /// [`in_flight`](Self::in_flight), which only the loop knows.
    pub restacking: BTreeSet<String>,
    /// Each node whose change request was merged into another node's branch, and that
    /// node: a `rework` of one is refused naming it.
    // llmlint: ignore[invalid_states_unrepresentable] both are node ids, the plain `String` every neighbouring map of this struct keys by — `landings`, `branches`, `superseded` — validated where the graph took the node and copied from `RunState::absorbed`, which folds them off `node-absorbed`; a node-id newtype on this one field would disagree with each of them.
    pub absorbed: BTreeMap<String, String>,
}

/// What an edit's overrides are checked against, read off the launch record
/// rather than this process, because an `adopt`ing driver may have been started
/// somewhere else with a different default graph and environment.
#[derive(Debug, Clone)]
pub struct GraphValidation {
    /// Resolved default node-scope graph.
    pub default_graph: oneagentgraph::config::ConfigRef,
    /// The run-wide list a node edit composes onto until a `set-run-node-sets`
    /// edit replaces it.
    pub launch_node_sets: Vec<String>,
    /// Directory relative graph references resolve against.
    pub launch_dir: std::path::PathBuf,
}

/// What one park recorded about itself, as a later edit reads it.
///
/// The two facts a park carrying only a node id could not state: who decided,
/// and why. Its [`Default`] is the planner's park with no reason, which is what
/// every park recorded before this existed was.
///
/// A checkpoint of the fold carries this value, and one carrying a reason that is
/// present and says nothing is refused rather than read — see [`stated`].
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Park {
    /// The envelope author that issued it.
    #[serde(default)]
    pub by: Author,
    /// Why, when it stated one and that one says something.
    ///
    /// Private, and reachable only through [`Park::of`], because *present and
    /// blank* is the one state this type must not hold: `compile_cancel` refuses
    /// a blank reason at the boundary, but the operation this is folded from is a
    /// durable record that an older build — or a person with an editor — can have
    /// written one into, and a refusal reading "whose reason was:" with nothing
    /// after it is worse than one that says the park carried none.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "stated"
    )]
    reason: Option<String>,
}

/// A reason read back off a checkpoint, with one that says nothing refused.
///
/// The blank reason is normalized where it is *folded* — [`Park::of`] does that,
/// because a journal record an older build wrote can carry one and the run still
/// has to be readable. A checkpoint is not a record: it is this build's own cache,
/// so a blank reason in one is a value no writer here produced, and the document
/// goes back to the whole-store fold rather than into a park a refusal would
/// quote nothing out of.
fn stated<'de, D: serde::Deserializer<'de>>(
    reader: D,
) -> std::result::Result<Option<String>, D::Error> {
    use serde::Deserialize;
    let written = Option::<String>::deserialize(reader)?;
    if written
        .as_ref()
        .is_some_and(|reason| reason.trim().is_empty())
    {
        return Err(serde::de::Error::custom(
            "a park reason that is present and says nothing",
        ));
    }
    Ok(written)
}

impl Park {
    /// One park, with a reason that says nothing read as no reason at all.
    ///
    /// The single constructor, so the normalization happens once rather than at
    /// each of the places a park is folded or judged.
    pub(crate) fn of(by: Author, reason: Option<&str>) -> Self {
        Self {
            by,
            reason: reason
                .filter(|reason| !reason.trim().is_empty())
                .map(str::to_string),
        }
    }

    /// The park as a refusal names it: who made it, and what it said.
    ///
    /// A park that stated no reason says so outright rather than trailing off —
    /// "it carried none" is a different fact from a reason nobody quoted, and a
    /// reader acts differently on each.
    fn named(&self) -> String {
        match &self.reason {
            Some(reason) => format!("the {}, whose reason was: {reason}", self.by.as_str()),
            None => format!("the {}, which stated no reason", self.by.as_str()),
        }
    }
}

/// One dispatch the loop still has in flight, as an edit sees it.
///
/// Enough to *name* the thing an edit has to wait for: a refusal that said only
/// "it is still running" leaves a supervisor looking for something to look at.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct LiveDispatch {
    /// The `oneagentgraph` run carrying it, once its stream has named one.
    /// Absent before the dispatch has said anything, which is also when there is
    /// nothing to address.
    pub graph_run: Option<String>,
    /// How long it has been running.
    pub running_for_seconds: u64,
}

impl LiveDispatch {
    /// The dispatch as a refusal names it.
    fn named(&self) -> String {
        let run = match &self.graph_run {
            Some(run) => format!("graph run '{run}'"),
            // Nothing has named a turn yet, which is a dispatch that has started
            // and not spoken rather than no dispatch at all.
            None => "a graph run it has not yet named".to_string(),
        };
        format!(
            "{run}, running for {}",
            crate::telemetry::duration(self.running_for_seconds * 1_000)
        )
    }
}

/// Validate one command against the live frontier and compile its mutations.
///
/// The graph is mutated in place only on success: a command that fails
/// validation leaves it exactly as it was, so a rejected edit in the middle of
/// an envelope cannot half-apply.
///
/// The `author` is the envelope's, and it is part of the judgement rather than
/// only of the record: a `cancel` writes it onto the park it commits, and a
/// `requeue` is judged against the park it would undo. Which ops an author may
/// issue at all is [`crate::channel::allows`], asked before this.
pub fn compile(
    graph: &mut Graph,
    frontier: &Frontier,
    author: Author,
    command: &Command,
) -> Result<Vec<Operation>> {
    if graph_setting_requires_validation(command) && frontier.graph_validation.is_none() {
        return Err(refuse(
            "graph overrides require the run's resolved graph validation context",
        ));
    }
    // Validate against a copy, so a refusal partway through a multi-edge
    // mutation cannot leave the caller's graph in a state nothing submitted.
    let mut candidate = graph.clone();
    let mut resolved = command.clone();
    if let Some(base) = frontier
        .graph_validation
        .as_ref()
        .map(|c| c.launch_dir.as_path())
    {
        match &mut resolved {
            Command::Add { node } | Command::Retry { node, .. } => {
                crate::driver::resolve_node_graphs(node, base)
                    .map_err(|why| refuse(format!("node '{}': {why}", node.id)))?;
            }
            Command::Requeue {
                id,
                amend: Some(amend),
            } => {
                resolve_amended_graphs(id, amend, base)?;
            }
            _ => {}
        }
    }
    if let Command::Add { node } | Command::Retry { node, .. } = &resolved {
        if let Some(id) = &node.assets_from {
            let base = frontier
                .graph_validation
                .as_ref()
                .ok_or_else(|| refuse("assets_from requires the run's launch directory"))?;
            let built = crate::taskgraph::Store::at(&base.launch_dir)
                .engine(&onetaskgraph_core::config::Layer::default())
                .map_err(|why| refuse(format!("assets_from {id}: {why}")))?;
            let runtime = crate::taskgraph::runtime()
                .map_err(|why| refuse(format!("assets_from {id}: {why}")))?;
            crate::storeops::about(crate::storeops::Scope::Edit, || {
                crate::storeops::record(crate::storeops::Operation::TaskAssets);
                runtime
                    .block_on(built.engine.task_assets(id))
                    .map_err(|why| why.to_string())
            })
            .map_err(|why| refuse(format!("assets_from {id}: {why}")))?;
        }
    }
    let operations = compile_into(&mut candidate, frontier, author, &resolved)?;
    if !matches!(
        command,
        Command::Complete { .. }
            | Command::Attest { .. }
            | Command::Finding { .. }
            | Command::Settle { .. }
    ) {
        // The resulting graph must still satisfy the normal plan schema.
        let plan = candidate.to_plan(&crate::plan::Plan {
            schema_version: crate::plan::PLAN_SCHEMA_VERSION,
            goal: None,
            name: None,
            concurrency: candidate.concurrency,
            tasks: Vec::new(),
            export_edges: edges_after(command, &frontier.export_edges),
        });
        // And the publication boundary, by the same rules a plan is loaded under — asked
        // first where the graph's own rules refuse the edit too, since a graph refusal
        // names the nodes it concerns and the boundary's is the neutral one.
        let boundary = || {
            if frontier.graph_validation.is_none() {
                return Ok(());
            }
            crate::boundary::check(
                &plan,
                crate::boundary::Stage::Edit,
                &mut crate::boundary::Onevcs::default(),
            )
            .map(|_| ())
            .map_err(|refusal| Error::Refused(refusal.message))
        };
        if let Err(error) = graph::validate_edited(&plan) {
            boundary()?;
            return Err(Error::Refused(error.to_string()));
        }
        boundary()?;
        // And whether the release adoption of the node the edit adds or changes can ever
        // complete, as the linked onevcs answers it — asked of that node alone, so a
        // host whose configuration moved since launch refuses no edit to anything else.
        if frontier.graph_validation.is_some() {
            if let Some(changed) = adoption_changed_by(command) {
                let asked = crate::adoptable::ask(&plan, |node| node.id == changed);
                asked.report_unanswered();
                if let Some(lines) = asked.refusal() {
                    return Err(Error::Refused(format!(
                        "onevcs says the release adoption of node '{changed}' can never \
                         complete:\n{lines}"
                    )));
                }
            }
            // And whether the repository the edited node works in carries every skill
            // it names, by the rule a plan is loaded under.
            if let (Some(changed), Some(context)) =
                (skills_stated_by(command), &frontier.graph_validation)
            {
                crate::skills::check(
                    &plan,
                    Some(changed),
                    &crate::skills::launch_dir(Some(&context.launch_dir)),
                )
                .map_err(|refusal| Error::Refused(refusal.message))?;
            }
            // And whether every merge-path-verified criterion the edit states names a check
            // its node's repository's merge path runs, as the linked onevcs answers it —
            // asked only where the edit states one, so no other edit reaches a host.
            if let Some((id, scope)) = criteria_stated_by(command) {
                if let Some(node) = candidate.get(id) {
                    let prefix = match scope {
                        crate::merge_path::Scope::Amendment => "amend: ",
                        crate::merge_path::Scope::Whole => "",
                    };
                    crate::merge_path::refuse_edit(
                        &crate::merge_path::stated(node, scope),
                        prefix,
                        frontier.required_checks.as_deref(),
                    )?;
                }
            }
        }
    }
    if let Some(context) = &frontier.graph_validation {
        let run_sets = match command {
            Command::SetRunNodeSets { sets } => sets.as_slice(),
            _ => frontier
                .run_node_sets
                .as_deref()
                .unwrap_or(&context.launch_node_sets),
        };
        /// Which nodes' future dispatches one command can change the overrides of.
        enum Affected<'a> {
            One(&'a str),
            EveryUnsettled,
            Nothing,
        }
        let affected = match command {
            Command::SetNodeSets { id, .. } | Command::Requeue { id, .. } => {
                Affected::One(id.as_str())
            }
            Command::Add { node } | Command::Retry { node, .. } => Affected::One(node.id.as_str()),
            Command::SetRunNodeSets { .. } => Affected::EveryUnsettled,
            _ => Affected::Nothing,
        };
        for node in candidate.iter() {
            match affected {
                Affected::Nothing => break,
                Affected::One(id) if id != node.id => continue,
                Affected::One(_) | Affected::EveryUnsettled => {}
            }
            if frontier.recorded.get(&node.id).is_some_and(|status| {
                matches!(
                    status,
                    NodeStatus::Done | NodeStatus::Failed | NodeStatus::Skipped
                )
            }) {
                continue;
            }
            graph::validate_dispatch_sets(node, &context.default_graph.0, run_sets)
                .map_err(|why| Error::Refused(why.to_string()))?;
        }
        refuse_domain_change(graph, &candidate, frontier, context, command, run_sets)?;
    }
    // Last, and over the node the edit actually produced: the host's own rules
    // are the expensive check and the specific one, so a node this crate's own
    // schema would refuse never reaches them.
    if let Some(node) = node_whose_task_is_new(command, &candidate) {
        offer_to_validator(frontier.node_validator.as_deref(), command, node)?;
    }
    *graph = candidate;
    Ok(operations)
}

/// Refuse an edit that would move a node between confidentiality domains, or into
/// or out of one: a `retry`, a `requeue`'s `amend`, a `set-node-sets` and a
/// `set-run-node-sets` are each held to the domain the node's dispatch graph
/// resolved to before the edit, as [`crate::sealed::node_domain`] reads it.
fn refuse_domain_change(
    graph: &Graph,
    candidate: &Graph,
    frontier: &Frontier,
    context: &GraphValidation,
    command: &Command,
    run_sets: &[String],
) -> Result<()> {
    let before_sets = frontier
        .run_node_sets
        .as_deref()
        .unwrap_or(&context.launch_node_sets);
    let pairs: Vec<(&str, &str)> = match command {
        Command::Retry { id, node } => vec![(id.as_str(), node.id.as_str())],
        Command::Requeue { id, amend: Some(_) } | Command::SetNodeSets { id, .. } => {
            vec![(id.as_str(), id.as_str())]
        }
        Command::SetRunNodeSets { .. } => graph
            .iter()
            .filter(|node| {
                !frontier.recorded.get(&node.id).is_some_and(|status| {
                    matches!(
                        status,
                        NodeStatus::Done | NodeStatus::Failed | NodeStatus::Skipped
                    )
                })
            })
            .map(|node| (node.id.as_str(), node.id.as_str()))
            .collect(),
        _ => Vec::new(),
    };
    let default = context.default_graph.0.as_str();
    for (old_id, new_id) in pairs {
        let (Some(old), Some(new)) = (graph.get(old_id), candidate.get(new_id)) else {
            continue;
        };
        let refused = |why: Error| Error::Refused(why.to_string());
        let was = crate::sealed::node_domain(old, default, before_sets).map_err(refused)?;
        let will = crate::sealed::node_domain(new, default, run_sets).map_err(refused)?;
        if let Some(change) = crate::sealed::domain_change(old_id, was.as_deref(), will.as_deref())
        {
            return Err(change);
        }
    }
    Ok(())
}

/// The node whose release adoption one command adds or changes: the node an `add`
/// or a `retry` states, the node a `reparent` rewires, and the node a `requeue`
/// amends where its amendment states its repository, its rung, its `consumes` or its
/// publication policy — every fact onevcs's answer reads off the node.
fn adoption_changed_by(command: &Command) -> Option<&str> {
    match command {
        Command::Add { node } | Command::Retry { node, .. } => Some(node.id.as_str()),
        Command::Reparent { id, .. } => Some(id.as_str()),
        Command::Requeue {
            id,
            amend: Some(amend),
        } if ["repo", "adoption", "consumes", "merge_policy"]
            .iter()
            .any(|key| amend.contains_key(*key)) =>
        {
            Some(id.as_str())
        }
        _ => None,
    }
}

/// The node whose skills one command states, or moves where they are looked for:
/// the node an `add` or a `retry` writes, the node a `reparent` rewires — which
/// may take away the dependency its check was deferred to — and the node a
/// `requeue` amends where the amendment states its skills or its repository.
fn skills_stated_by(command: &Command) -> Option<&str> {
    match command {
        Command::Add { node } | Command::Retry { node, .. } => Some(node.id.as_str()),
        Command::Reparent { id, .. } => Some(id.as_str()),
        Command::Requeue {
            id,
            amend: Some(amend),
        } if ["skills", "repo"]
            .iter()
            .any(|key| amend.contains_key(*key)) =>
        {
            Some(id.as_str())
        }
        _ => None,
    }
}

// llmlint: ignore[changed_behavior_has_e2e] this only decides whether a caller holding
// **no** graph context is refused, and the driver and the engine always hold one, so no
// invocation reaches it: what a user's edit meets is the graph's own answer, driven for
// `add`, `retry` and `requeue` in `tests/e2e/node_skills.rs`. The refusal itself is held
// by `an_edit_stating_skills_is_refused_without_the_runs_graph_context` below.
fn graph_setting_requires_validation(command: &Command) -> bool {
    match command {
        Command::SetNodeSets { .. } | Command::SetRunNodeSets { .. } => true,
        Command::Add { node } | Command::Retry { node, .. } => {
            !node.sets.is_empty()
                || !node.skills.is_empty()
                || node.agent_graph.is_some()
                || node
                    .steps
                    .as_ref()
                    .is_some_and(|steps| steps.iter().any(|step| step.agent_graph.is_some()))
        }
        Command::Requeue {
            amend: Some(amend), ..
        } => ["sets", "skills", "agent_graph", "steps"]
            .iter()
            .any(|key| amend.contains_key(*key)),
        _ => false,
    }
}

fn resolve_amended_graphs(
    id: &str,
    amend: &mut Map<String, Value>,
    base: &std::path::Path,
) -> Result<()> {
    let resolve = |reference: &mut Value| -> Result<()> {
        if let Some(written) = reference.as_str() {
            *reference = Value::String(
                crate::driver::resolve_graph(written, base)
                    .map_err(|why| refuse(format!("requeue: node '{id}': {why}")))?,
            );
        }
        Ok(())
    };
    if let Some(reference) = amend.get_mut("agent_graph") {
        resolve(reference)?;
    }
    if let Some(steps) = amend.get_mut("steps").and_then(Value::as_array_mut) {
        for step in steps {
            if let Some(reference) = step.get_mut("agent_graph") {
                resolve(reference)?;
            }
        }
    }
    Ok(())
}

/// Carry one command's compiled operations onto the frontier the **next**
/// command of the same envelope is judged against.
///
/// A caller that validates a whole envelope before committing any of it holds
/// one frontier for all of it, and two of the facts this vocabulary judges
/// against move *within* an envelope. A park is a decision a later `requeue` is
/// judged against: without this, an observer that parks a node and requeues it in
/// one envelope is refused for undoing "the planner's" park — the park it just
/// made itself. And a settlement is the state a later `settle` would be saying
/// nothing about.
///
/// The graph itself needs no such call: [`compile`] mutates it in place, so the
/// next command already sees it. This is the rest of the frontier, and only the
/// parts a command can move — what a *dispatch* does is the loop's to observe
/// rather than an envelope's to predict.
pub fn advance(frontier: &mut Frontier, operations: &[Operation]) {
    for operation in operations {
        match operation {
            Operation::RunNodeSetsReplaced { sets } => {
                frontier.run_node_sets = Some(sets.clone());
            }
            Operation::NodeParked { node, by, reason } => {
                frontier
                    .parks
                    .insert(node.clone(), Park::of(by.clone(), reason.as_deref()));
            }
            Operation::NodeRequeued { node, .. } => {
                frontier.parks.remove(node);
                frontier.recorded.remove(node);
            }
            // The wait a reparent re-gates, as the fold reads it: see
            // [`awaits_attestation`].
            Operation::Reparent { node, .. } => {
                if frontier.recorded.get(node) == Some(&NodeStatus::Waiting) {
                    frontier.recorded.remove(node);
                }
            }
            // An attestation folds the node to `done`, so a later command of the
            // same envelope — a `reparent` of it above all — is judged against
            // the approval it just became rather than the wait it was.
            Operation::HumanAttested { node } => {
                frontier.attestations.insert(node.clone());
                frontier.recorded.insert(node.clone(), NodeStatus::Done);
            }
            Operation::SettledFromEvidence { node, outcome, .. } => {
                frontier
                    .recorded
                    .insert(node.clone(), settled_status(*outcome));
                // A settled node is no longer idle by anybody's decision, so a
                // later `cancel` of it in the same envelope is judged against no
                // park — exactly as the fold reads it. See [`apply`].
                frontier.parks.remove(node);
            }
            Operation::LandingFromEvidence { node, landing } => {
                if let Some(stated) = StatedLanding::parse(landing) {
                    frontier.stated_landings.insert(node.clone(), stated);
                }
            }
            // A retry moves the lineage, and the export edges with it, exactly as the
            // fold reads them: a later command of the same envelope is compiled
            // against a graph the replaced node has already left, so an edge still
            // naming that node would read as dangling and refuse the whole envelope.
            Operation::RetryRequested {
                node, replacement, ..
            } => {
                frontier
                    .superseded
                    .insert(node.clone(), replacement.clone());
                frontier.export_edges = crate::boundary::edges_now(
                    &frontier.export_edges,
                    &std::iter::once((node.clone(), replacement.clone())).collect(),
                );
            }
            _ => {}
        }
    }
}

/// The node whose task one command puts in front of a dispatch, once the command
/// has been compiled against the candidate graph.
///
/// Four ops reach a validator, and they are exactly the ones that put task prose
/// in front of a dispatch that nothing has checked: `add` and `retry` introduce
/// a node, `amend` changes the bar an existing one is judged against, and a
/// `requeue` is only one of them when its amendment touches `task` — a requeue
/// that raises a turn budget changes nothing a validator has an opinion about.
/// Every other op moves edges, parks, attests, or reports.
fn node_whose_task_is_new<'a>(command: &Command, graph: &'a Graph) -> Option<&'a Node> {
    let id = match command {
        Command::Add { node } | Command::Retry { node, .. } => node.id.as_str(),
        Command::Amend { id, .. } => id.as_str(),
        Command::Requeue { id, amend } => {
            amend.as_ref().filter(|a| a.contains_key("task"))?;
            id.as_str()
        }
        _ => return None,
    };
    graph.get(id)
}

/// How much of a hook's stderr reaches the refusal it becomes.
///
/// A hook is an external program and its stderr is **external input**: it is
/// rendered into a refusal, surfaced to the planner, and written to the journal,
/// where every payload text this crate writes is already bounded. So it is
/// bounded before it becomes one.
const MAX_HOOK_STDERR: usize = crate::event::MAX_PAYLOAD_TEXT_BYTES;

/// What a hook said, as a refusal carries it.
///
/// Bounded, control characters stripped and kept to one line: this reaches a
/// terminal, a planner's queue, and the journal, and a hook that emitted escape
/// sequences would be writing into all three. A hook that said nothing is never
/// reported silently either — `otherwise` names what happened instead.
fn hook_words(said: &str, otherwise: &str) -> String {
    let mut end = said.len().min(MAX_HOOK_STDERR);
    while !said.is_char_boundary(end) {
        end -= 1;
    }
    let said = crate::views::one_line(&said[..end]).trim().to_string();
    if said.is_empty() {
        otherwise.to_string()
    } else {
        said
    }
}

/// The queue a live edit's envelope is offered on, which is what a hook judging
/// one of its nodes is told it judges.
fn offered_on(name: &str) -> QueueName {
    QueueName::try_from(name)
        .unwrap_or_else(|_| unreachable!("{name} is a queue the planner-channel layout declares"))
}

/// A node validator's answer: its protocol is an exit status and stderr alone,
/// so anything it narrates on stdout is left where it printed it.
enum NodeVerdict {
    /// Exit 0.
    Pass,
    /// Exit 1, in the validator's own words.
    Refuse(String),
    /// Anything else, or a process that could not be run.
    Unjudged(String),
}

/// Run a node validator: the node as one line of JSON on its stdin, its queue in
/// the variable a validator has always been told it in, and its status the answer.
fn judge_node(validator: &str, document: &[u8], queue: &QueueName) -> NodeVerdict {
    use std::io::Write as _;
    use std::process::{Command as Process, Stdio};
    let spawned = Process::new(validator)
        .env("ONEMESSAGEBUS_VALIDATE_QUEUE", queue.as_str())
        .env_remove("ONEMESSAGEBUS_VALIDATE_CORRELATION")
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn();
    let mut child = match spawned {
        Ok(child) => child,
        Err(failure) => {
            return NodeVerdict::Unjudged(format!(
                "the validator `{validator}` could not be run: {failure}"
            ));
        }
    };
    let stdin = child.stdin.take();
    let mut offered = document.to_vec();
    offered.push(b'\n');
    // From a thread of its own, so a validator writing a long refusal before it
    // reads its input cannot deadlock against this one, and one that exits
    // without reading it is answered by its status.
    let writing = std::thread::spawn(move || {
        if let Some(mut stdin) = stdin {
            let _ = stdin.write_all(&offered);
        }
    });
    let output = child.wait_with_output();
    let _ = writing.join();
    let output = match output {
        Ok(output) => output,
        Err(failure) => {
            return NodeVerdict::Unjudged(format!(
                "the validator `{validator}` did not finish: {failure}"
            ));
        }
    };
    let stderr = String::from_utf8_lossy(&output.stderr).into_owned();
    let said = if stderr.trim().is_empty() {
        String::new()
    } else {
        format!("; it said: {}", stderr.trim())
    };
    match output.status.code() {
        Some(0) => NodeVerdict::Pass,
        Some(1) if stderr.trim().is_empty() => NodeVerdict::Refuse(format!(
            "the validator `{validator}` refused the message and wrote no reason on stderr"
        )),
        Some(1) => NodeVerdict::Refuse(stderr),
        Some(code) => NodeVerdict::Unjudged(format!(
            "the validator `{validator}` exited {code}, which is neither a pass (0) nor a \
             refusal (1){said}"
        )),
        None => NodeVerdict::Unjudged(format!(
            "the validator `{validator}` was ended by a signal before it answered{said}"
        )),
    }
}

/// Offer one node to the validator this run's launch named, if it named one.
///
/// The node crosses as JSON on the validator's stdin — the same document a plan
/// file states it in, so a host that already checks plan files reads one shape.
/// The validator is the bus's `CommandValidator`: exit 0 accepts the edit, exit 1
/// refuses it carrying the validator's own stderr — the rules are the host's and
/// only it can say which one this node broke — and anything else, a command that
/// cannot be run or one a signal ended, is no verdict at all and refuses the
/// edit naming the validator. Its stdout goes nowhere: this runs inside `reply`,
/// whose own stdout is the JSON verdict its caller parses.
///
/// **Fails closed.** A validator that gives no verdict is a launch configured
/// wrongly; accepting the edit anyway would decide that an unenforced rule is no
/// rule, silently, on the path a manager reaches for under pressure.
///
/// An accepted edit is offered **twice**, by the submission check and again by
/// the reconciler, because [`compile`] is the one validator both run. Asking a
/// read-only check twice asks the same question; a refused edit is asked once.
fn offer_to_validator(validator: Option<&str>, command: &Command, node: &Node) -> Result<()> {
    let Some(validator) = validator.filter(|command| !command.trim().is_empty()) else {
        return Ok(());
    };
    let op = crate::channel::op_of(command);
    let document = serde_json::to_vec(node)
        .map_err(|e| refuse(format!("{op}: node '{}' does not serialize: {e}", node.id)))?;
    match judge_node(
        validator,
        &document,
        &offered_on(crate::channel::layout::COMMANDS),
    ) {
        NodeVerdict::Pass => Ok(()),
        NodeVerdict::Refuse(reason) => Err(refuse(format!(
            "{op}: the node validator refused node '{}': {}",
            node.id,
            hook_words(&reason, "it refused and said nothing on stderr")
        ))),
        NodeVerdict::Unjudged(reason) => Err(refuse(format!(
            "{op}: the node validator '{validator}' this run was launched with gave no verdict \
             on node '{}' — {} — so it was checked by nothing and the edit was not applied",
            node.id,
            hook_words(&reason, "it gave no reason")
        ))),
    }
}

/// The directory under a run's own root an envelope reviewer's passes are
/// recorded in.
pub(crate) const VALIDATOR_PASSES: &str = "validator-passes";

/// One node an envelope introduces or changes, as the reviewer is handed it.
///
/// The op is carried beside the node because the same node reads differently
/// depending on how it got there: a node an `add` introduced is prose nothing
/// has checked, and the same node under an `amend` is a bar that was moved on a
/// node already in flight.
// llmlint: ignore-block[invalid_states_unrepresentable] the op is a `&'static str` because
// it is **produced** rather than accepted: every value comes from `channel::op_of`, which
// is `Command`'s own discriminant already spelled for the wire and published as this
// crate's one word for an op. An enum here could hold no value that one does not, and
// would be a second vocabulary to keep in step with the first.
#[derive(Debug, Serialize)]
struct ChangedNode<'a> {
    op: &'static str,
    /// Not the node the command carried: the one the whole envelope leaves
    /// behind. Two commands that touched one node are two entries, under the op
    /// each carried, and both show the node as it will be dispatched.
    node: &'a Node,
}
// llmlint: ignore-end[invalid_states_unrepresentable]

/// The document the envelope reviewer reads on its stdin.
///
/// Everything a plan-quality review needs and no per-command check can carry:
/// the goal the run is judged against, every node this one envelope introduces
/// or changes with the op that produced each, and the plan they are being edited
/// into — as the envelope leaves it, so a reviewer sees the graph the run would
/// actually converge on rather than one it has to assemble. Which nodes are the
/// edit and which are its context is [`changes`](Self::changes) rather than a
/// diff the reviewer works out.
///
/// The goal is hoisted out of the plan it is also part of, because it is what
/// the whole envelope is judged against: a reviewer reading this document should
/// not have to know the plan schema to find the one sentence stating what the
/// run is for.
#[derive(Debug, Serialize)]
struct EnvelopeUnderReview<'a> {
    /// What the run is for, in the launching plan's own words. Omitted when the
    /// plan states none, which is what a plan with no `goal` already means.
    #[serde(skip_serializing_if = "Option::is_none")]
    goal: Option<&'a str>,
    /// Every node this envelope introduces or changes, in the order the
    /// envelope wrote them. Empty for an envelope that only drops, parks, or
    /// asks for completion — those change the plan without putting new prose in
    /// front of a dispatch, and the plan below is where the reviewer sees it.
    changes: Vec<ChangedNode<'a>>,
    plan: crate::plan::Plan,
}

/// The node one command introduces or changes, once the envelope has been
/// compiled against the candidate graph.
///
/// A wider set than [`node_whose_task_is_new`]'s four, and deliberately: that
/// one answers *whose task prose is unchecked*, which is the per-node question,
/// while this one answers *what this envelope did to the graph*. So a `reparent`
/// is here — it changes the edges a whole-plan review is about — and so is a
/// `requeue` carrying any amendment, whose changed turn budget is part of the
/// node the reviewer reads even though no per-node rule has an opinion about it.
/// A `drop` names no node here because the node it names is gone from the plan
/// below, which is where a review sees it; `cancel`, `context`, `attest`,
/// `complete`, and `finding` leave every node's definition exactly as it was.
fn node_the_command_changes<'a>(command: &Command, graph: &'a Graph) -> Option<&'a Node> {
    let id = match command {
        Command::Add { node } | Command::Retry { node, .. } => node.id.as_str(),
        Command::Amend { id, .. } | Command::Reparent { id, .. } => id.as_str(),
        Command::Requeue { id, amend } => {
            amend.as_ref()?;
            id.as_str()
        }
        _ => return None,
    };
    graph.get(id)
}

/// One whole envelope, as the reviewer this run's launch named reviews it.
///
/// The seam the per-node validator cannot reach. That one is handed a single
/// node serialized on its own, so a reply carrying several related ops is seen
/// as several unrelated nodes: nothing checks two added nodes that duplicate
/// each other, a contract seam *between* two nodes of one edit, the dependency
/// edges the edit introduces, or whether the edited graph still delivers the
/// run's goal. Those are the checks a plan-quality reviewer makes over a whole
/// plan, and this is the invocation that can carry them —
/// [`EnvelopeUnderReview`] is what crosses its stdin.
///
/// Exit 0 accepts the envelope. A non-zero exit refuses it **whole**: this runs
/// before any of its commands is compiled into the journal, so no command of a
/// refused envelope half-applies. The refusal carries the reviewer's own words,
/// bounded and control-stripped exactly as the per-node validator's are, and
/// names two sets that are not the same one: the node the reviewer **objected
/// to**, declared on an [`OBJECTION_PREFIX`] line of its stderr, and every op
/// and node the envelope **carried**. An envelope is no longer one command, so
/// what it carried is not what the reviewer turned down, and a reader given only
/// the first still cannot tell which node to go and change. A reviewer that
/// declared no
/// node is reported as having declared none, rather than having the whole
/// envelope read back as its objection — those are different facts about a
/// refusal and a reader acts differently on each.
///
/// **Fails closed**, for the reason the per-node validator does: a reviewer that
/// cannot be started is a launch configured wrongly, and letting the envelope
/// through would decide silently that an unenforced rule is no rule.
///
/// An accepted envelope is offered **once**, and this is the difference from the
/// per-node validator, which is offered an accepted edit twice. Three reasons,
/// and they point the same way. Asking twice is only free for a read-only script;
/// this hook exists for a review no deterministic check can make, so the host
/// answering it is plausibly an agent, and a second offer is a second bill for
/// one question. The submission check is the only place a refusal can still be
/// **whole** — the reconciler applies an envelope's commands one at a time and
/// stops at the first refusal, so a reviewer consulted there would be answering
/// about edits that are already committed. And it is the one door: every
/// envelope carrying commands reaches the durable queue through this check, so
/// once here is once per envelope rather than once per path.
// llmlint: ignore-block[invalid_states_unrepresentable] the reviewer stays the
// `Option<&str>` `offer_to_validator` takes beside it, and for the same reason: what a
// launch record holds is a `String`, and *blank means this launch names none* is a rule of
// the rungs rather than a state to be made unrepresentable — `driver::start` applies it
// once for all three, `LaunchConfig::load` refuses a blank key outright, and this filter is
// the last of the three rather than a reinterpretation of a value that got past them.
pub(crate) struct EnvelopeReview {
    /// The command, as the launch named it.
    reviewer: String,
    /// The bus's external hook runner, running that command.
    hook: CommandHook,
    /// The [`EnvelopeUnderReview`] this envelope is, as it crosses the stdin.
    document: Vec<u8>,
    /// Every op the envelope carried, as a refusal names them.
    carried: String,
    /// The nodes those ops are about, which a declared objection is held against.
    envelope_named: BTreeSet<String>,
}
// llmlint: ignore-end[invalid_states_unrepresentable]

impl EnvelopeReview {
    /// The review of one envelope by the reviewer this run's launch named, or
    /// `None` where it named none.
    ///
    /// The graph it is handed is the one the envelope leaves behind, and the
    /// plan it came from is where the run's goal is stated.
    pub(crate) fn of(
        reviewer: Option<&str>,
        commands: &[Command],
        edited: &Graph,
        launched_with: Option<&crate::plan::Plan>,
    ) -> Result<Option<Self>> {
        let Some(reviewer) = reviewer.filter(|command| !command.trim().is_empty()) else {
            return Ok(None);
        };
        // The launching plan's own fields, for the two a graph does not carry. A
        // run whose ledger has no plan — one launched before that was recorded —
        // still gets a review of its edited graph, with the goal stated as absent
        // rather than invented.
        let source = launched_with.cloned().unwrap_or_else(|| crate::plan::Plan {
            schema_version: crate::plan::PLAN_SCHEMA_VERSION,
            goal: None,
            name: None,
            concurrency: edited.concurrency,
            tasks: Vec::new(),
            export_edges: Vec::new(),
        });
        let under_review = EnvelopeUnderReview {
            goal: source.goal.as_ref().map(|goal| goal.text.as_str()),
            changes: commands
                .iter()
                .filter_map(|command| {
                    node_the_command_changes(command, edited).map(|node| ChangedNode {
                        op: crate::channel::op_of(command),
                        node,
                    })
                })
                .collect(),
            plan: edited.to_plan(&source),
        };
        let document = serde_json::to_vec(&under_review)
            .map_err(|e| refuse(format!("this envelope does not serialize: {e}")))?;
        let hook = CommandHook::new([reviewer])
            .map_err(|e| refuse(format!("the envelope reviewer names no command: {e}")))?;
        Ok(Some(Self {
            reviewer: reviewer.to_string(),
            hook,
            document,
            carried: carried(commands),
            envelope_named: commands
                .iter()
                .filter_map(crate::channel::target_of)
                .collect(),
        }))
    }

    /// The same review, recording each pass it gives under `dir`, keyed on the
    /// document it judged and on what `bar` prints when the pass is looked for.
    ///
    /// A bar that prints no fingerprint — the command fails, or prints nothing —
    /// keys nothing: this envelope is reviewed uncached, nothing is recorded, and
    /// that is said on stderr rather than a pass being kept under an empty key.
    pub(crate) fn recording_passes(self, bar: &str, dir: &std::path::Path) -> Result<Self> {
        // llmlint: ignore[changed_behavior_has_e2e] that a pass recorded by the previous protocol reads as a keep is `HookCache`'s own promise, proven in onemessagebus's journeys; `a_pass_is_kept_under_the_bar_and_a_moved_bar_runs_the_reviewer_again` proves this crate's use of it end to end.
        let cache = HookCache::new(dir, [bar])
            .map_err(|e| refuse(format!("the envelope reviewer's bar names no command: {e}")))?;
        if cache.fingerprint().is_none() {
            eprintln!(
                "onepipeline: the envelope reviewer's bar '{bar}' printed no fingerprint, so this \
                 envelope is reviewed uncached and no pass of it is recorded"
            );
            return Ok(self);
        }
        Ok(Self {
            hook: self.hook.with_cache(cache),
            ..self
        })
    }

    /// The reviewer's answer on this envelope, as the submission's check.
    ///
    /// A reviewer judges a document it does not own, so it passes by printing it
    /// back byte for byte; a change, a reroute or a drop of it is no verdict.
    pub(crate) fn run(&self) -> Result<()> {
        let context = HookContext::new(offered_on(crate::channel::layout::REPLIES));
        match self.hook.run(&self.document, &context) {
            HookOutcome::Keep => Ok(()),
            // What the reviewer declared it objected to, held against the names
            // this envelope actually carries — the same set `carried` prints, so
            // a node the refusal points at is one a reader finds again beside it.
            HookOutcome::Refuse { reason } => {
                let objection = Objection::read(&reason);
                Err(refuse(format!(
                    "the envelope reviewer refused this envelope{}, so none of its edits \
                     were applied — it carried {}: {}",
                    objection.against(&self.envelope_named),
                    self.carried,
                    hook_words(&objection.said, "it refused and said nothing on stderr")
                )))
            }
            HookOutcome::Unjudged { reason } => {
                Err(self.unjudged(&hook_words(&reason, "it gave no reason")))
            }
            // llmlint: ignore[changed_behavior_has_e2e] `Reroute` cannot occur here: this hook declares no routes, so the bus offers it no route file; the arm exists to be exhaustive, and `Change` and `Drop` are driven by `a_reviewer_that_prints_nothing_or_a_changed_document_is_refused_as_unjudged`.
            HookOutcome::Change(_) | HookOutcome::Reroute { .. } | HookOutcome::Drop => {
                Err(self.unjudged("it changed or dropped a document it reviews but cannot change"))
            }
        }
    }

    fn unjudged(&self, why: &str) -> Error {
        refuse(format!(
            "the envelope reviewer '{}' this run was launched with gave no verdict on this \
             envelope — {why} — so it was reviewed by nothing and none of its edits were applied",
            self.reviewer,
        ))
    }
}

/// The reviewer's verdict on one envelope, as an answer: what the reply queue's
/// validation of it answers, without a queue.
#[cfg(test)]
fn offer_envelope_to_reviewer(
    reviewer: Option<&str>,
    commands: &[Command],
    edited: &Graph,
    launched_with: Option<&crate::plan::Plan>,
) -> Result<()> {
    match EnvelopeReview::of(reviewer, commands, edited, launched_with)? {
        Some(review) => review.run(),
        None => Ok(()),
    }
}

/// What the envelope held, as its refusal names it: every op in it with the node
/// that op is about.
///
/// Not what crossed the reviewer's stdin, which is a narrower thing:
/// [`EnvelopeUnderReview`] lists only the nodes the envelope changes, and a
/// `drop` or a `cancel` reaches the reviewer as the plan it leaves behind rather
/// than as an op of its own. Every op is named here anyway, because a refusal is
/// read by somebody looking for what to change and an envelope's `drop` is as
/// much a reason to refuse it as its `add` is.
fn carried(commands: &[Command]) -> String {
    commands
        .iter()
        .map(|command| {
            let op = crate::channel::op_of(command);
            match crate::channel::target_of(command) {
                Some(id) => format!("{op} '{id}'"),
                None => op.to_string(),
            }
        })
        .collect::<Vec<_>>()
        .join(", ")
}

/// The line prefix a reviewer names the node it objected to on.
///
/// The refusal has to say *which* node, and only the reviewer can: it read the
/// whole envelope and the objection is its own reasoning. So it declares the
/// node on a line of its stderr reading `objection: cover` — one line per node,
/// matched case-insensitively, anywhere in what it says, and repeatable for an
/// objection that is about a seam between two of them.
///
/// A prefix on the stream a hook already has, rather than a second channel: this
/// crate's half of the answer is an exit status and prose, its stdout is not
/// available — `reply`'s own stdout is a parsed verdict — and a JSON answer
/// would make every host's reviewer a serializer to say one node's name. A hook
/// that declares nothing is not refused for it either; it is reported as having
/// declared nothing, which is what the shell scripts written against this hook
/// before the line existed do.
const OBJECTION_PREFIX: &str = "objection:";

/// What a reviewer declared it objected to, lifted out of what it said.
#[derive(Debug)]
struct Objection {
    /// The names it declared, in the order it declared them and none twice.
    /// Empty for a reviewer that declared none, which is a fact about the
    /// refusal rather than a reason to invent one.
    named: Vec<String>,
    /// Everything else it said: its own sentence, with the declarations taken
    /// out so a refusal does not read the same name back in front of it.
    said: String,
}

impl Objection {
    /// Read one reviewer's declarations out of its stderr.
    fn read(stderr: &str) -> Self {
        let mut named: Vec<String> = Vec::new();
        let mut said: Vec<&str> = Vec::new();
        for line in stderr.lines() {
            let trimmed = line.trim();
            let declared = trimmed
                .get(..OBJECTION_PREFIX.len())
                .filter(|start| start.eq_ignore_ascii_case(OBJECTION_PREFIX))
                .map(|_| &trimmed[OBJECTION_PREFIX.len()..]);
            let Some(declared) = declared else {
                said.push(line);
                continue;
            };
            // A declaration is external input on its way to a terminal, a
            // planner's queue, and the journal, so it is control-stripped where
            // the reviewer's prose beside it is. One that names nothing declares
            // nothing — it is still lifted out of the prose, and a reviewer
            // whose every declaration was blank named no node, which the refusal
            // says outright rather than pointing at an empty name.
            let name = crate::views::one_line(declared).trim().to_string();
            if !name.is_empty() && !named.contains(&name) {
                named.push(name);
            }
        }
        Self {
            named,
            said: said.join("\n"),
        }
    }

    /// How a refusal names what the reviewer objected to, against the names the
    /// envelope put in front of it.
    ///
    /// Three different facts, and a reader acts differently on each: a node this
    /// envelope changes is one to go and fix, a name it does not carry is a
    /// reviewer pointing somewhere else — at a node already in the plan, or at
    /// nothing — and no declaration at all is a refusal whose target is simply
    /// unstated. Reporting the first for the third by listing every node the
    /// envelope carried is the failure this whole line exists to end.
    fn against(&self, envelope_named: &BTreeSet<String>) -> String {
        let (changed, elsewhere): (Vec<&String>, Vec<&String>) = self
            .named
            .iter()
            .partition(|name| envelope_named.contains(*name));
        let unknown = |names| {
            listed("the name", names)
                .map(|named| format!("{named}, which no node this envelope changes goes by"))
        };
        match (listed("node", &changed), unknown(&elsewhere)) {
            (Some(changed), Some(elsewhere)) => format!(" over {changed}, and over {elsewhere}"),
            (Some(changed), None) => format!(" over {changed}"),
            (None, Some(elsewhere)) => format!(" over {elsewhere}"),
            (None, None) => " without declaring the node it objected to".to_string(),
        }
    }
}

/// One list of names as a refusal says it — `node 'a'`, `nodes 'a', 'b'` — and
/// `None` for no names at all, which is a clause the sentence leaves out rather
/// than an empty one it keeps.
fn listed(noun: &str, names: &[&String]) -> Option<String> {
    let (first, rest) = names.split_first()?;
    let plural = match rest.is_empty() {
        true => String::new(),
        false => "s".to_string(),
    };
    let quoted = std::iter::once(first)
        .chain(rest)
        .map(|name| format!("'{name}'"))
        .collect::<Vec<_>>()
        .join(", ");
    Some(format!("{noun}{plural} {quoted}"))
}

fn compile_into(
    graph: &mut Graph,
    frontier: &Frontier,
    author: Author,
    command: &Command,
) -> Result<Vec<Operation>> {
    match command {
        Command::SetNodeSets { id, sets } => {
            let Some(node) = graph.get_mut(id) else {
                return Err(refuse(format!("set-node-sets: no node '{id}'")));
            };
            if frontier.recorded.get(id).is_some_and(|status| {
                matches!(
                    status,
                    NodeStatus::Done | NodeStatus::Failed | NodeStatus::Skipped
                )
            }) {
                return Err(refuse(format!("set-node-sets: node '{id}' is settled")));
            }
            node.sets.clone_from(sets);
            Ok(vec![Operation::NodeSetsReplaced {
                node: id.clone(),
                sets: sets.clone(),
            }])
        }
        Command::SetRunNodeSets { sets } => {
            for entry in sets {
                oneagentgraph::run::parse_set(entry).map_err(|why| {
                    refuse(format!("set-run-node-sets: invalid entry {entry:?}: {why}"))
                })?;
            }
            Ok(vec![Operation::RunNodeSetsReplaced { sets: sets.clone() }])
        }
        Command::Review { .. } => Err(refuse(
            "review discovery must be requested alone".to_owned(),
        )),
        Command::Readjust { .. } => {
            Err(refuse("a readjustment must be requested alone".to_owned()))
        }
        Command::MigrateHook { .. } => Err(refuse(
            "a hook migration is requested alone, through `onepipeline hook migrate`".to_owned(),
        )),
        Command::Add { node } => compile_add(graph, node),
        Command::Drop {
            id,
            dependents,
            reason,
            close_change_request,
        } => compile_drop(
            graph,
            frontier,
            id,
            *dependents,
            reason.as_deref(),
            *close_change_request,
        ),
        Command::Reparent { id, deps, consumes } => {
            compile_reparent(graph, frontier, id, deps, consumes)
        }
        Command::Retry { id, node } => compile_retry(graph, frontier, id, node),
        Command::Cancel { id, reason } => {
            compile_cancel(graph, frontier, author, id, reason.as_deref())
        }
        Command::Requeue { id, amend } => {
            compile_requeue(graph, frontier, author, id, amend.as_ref())
        }
        Command::Settle {
            id,
            outcome,
            evidence,
            landing,
            release,
        } => {
            // The wire carries the two as separate optional fields; judged here into
            // the three states a settle can mean, each holding only values already
            // checked, so a release with no landing to carry, a landing nothing can
            // resolve, and a version that is not one word are refused before they
            // are anything.
            let stated = match (landing.as_deref(), release.as_ref()) {
                (None, None) => StatedAt::Unstated,
                (Some(landing), None) => StatedAt::Landing(stated_landing(id, landing)?),
                (Some(landing), Some(release)) => {
                    let landing = stated_landing(id, landing)?;
                    one_word_version(id, release)?;
                    StatedAt::Released(landing)
                }
                (None, Some(release)) => {
                    return Err(refuse(format!(
                        "settle: node '{id}' states the release {} {} and no landing for it to \
                         carry; a release is recorded against the landing it carries, so name \
                         that landing — the commit the change reached its base at, or the \
                         change request's URL",
                        release.target, release.version
                    )))
                }
            };
            compile_settle(graph, frontier, id, *outcome, evidence, &stated)
        }
        Command::Attest { reference } => compile_attest(graph, frontier, reference),
        Command::Complete { reason } => Ok(vec![Operation::CompletionRequested {
            reason: reason.clone(),
        }]),
        Command::Amend { id, text } => compile_amend(graph, frontier, id, text),
        Command::Note {
            id,
            criterion,
            deliver,
            persist,
            delivery_timeout_seconds,
            ..
        } => {
            // A note's criterion binds the one conversation it reaches and is always
            // judge-verified: a criterion the merge path proves belongs to the node's stored
            // bar, which a task or an amendment states.
            if criterion
                .as_ref()
                .is_some_and(|criterion| crate::criteria_groups::states_a_group(criterion.as_str()))
            {
                return Err(refuse(format!(
                    "note: node '{id}': {}",
                    crate::criteria_groups::RULE_GROUPS_IN_NOTE
                )));
            }
            compile_note(
                graph,
                frontier,
                id,
                crate::note::Reach::of(id, *deliver, *persist, *delivery_timeout_seconds),
            )
        }
        // What it takes back is a record of the run's, which a graph cannot
        // judge, so every refusal it earns is the reconciler's to journal:
        // `withdrawal::validate` decides it against that record.
        Command::WithdrawNote { .. } => Ok(Vec::new()),
        Command::Finding {
            message,
            blocking,
            id,
        } => compile_finding(graph, id.as_deref(), message, *blocking),
        Command::Rework {
            id,
            reason,
            instruction,
            comments,
            title,
            replacement,
        } => compile_rework(
            graph,
            frontier,
            &Rework {
                id,
                reason,
                instruction,
                comments,
                title: title.as_deref(),
                replacement: replacement.as_deref(),
            },
        ),
        Command::Retitle { id, title, reason } => {
            compile_retitle(graph, frontier, id, title, reason)
        }
        Command::Decline {
            id,
            comments,
            reason,
        } => compile_decline(graph, frontier, id, comments, reason),
    }
}

/// The repositories whose merge paths `commands` are held to: those of the nodes an edit
/// leaves stating a merge-path-verified criterion it stated. Empty past the first edit the
/// graph refuses, which is refused before any host is asked about it.
pub(crate) fn merging(
    state: &crate::projection::RunState,
    author: &crate::channel::Author,
    commands: &[Command],
) -> BTreeSet<String> {
    let mut repos = BTreeSet::new();
    if !commands
        .iter()
        .any(|command| criteria_stated_by(command).is_some())
    {
        return repos;
    }
    let mut graph = state.graph.clone();
    let mut frontier = state.frontier();
    for command in commands {
        let Ok(operations) = compile(&mut graph, &frontier, author.clone(), command) else {
            break;
        };
        advance(&mut frontier, &operations);
        let Some(node) = criteria_stated_by(command)
            .and_then(|(id, scope)| Some((graph.get(id)?, scope)))
            .filter(|(node, scope)| !crate::merge_path::stated(node, *scope).is_empty())
            .map(|(node, _)| node)
        else {
            continue;
        };
        repos.extend(node.repo.clone());
    }
    repos
}

/// The node whose criteria an edit states, and which of them it states: the
/// node an `add` or `retry` carries, the node a `requeue` produces where its `amend` states
/// `task`, `steps` or `kind`, and the node an `amend` amends. Every other edit states none.
fn criteria_stated_by(command: &Command) -> Option<(&str, crate::merge_path::Scope)> {
    use crate::merge_path::Scope;
    match command {
        Command::Add { node } | Command::Retry { node, .. } => {
            Some((node.id.as_str(), Scope::Whole))
        }
        Command::Requeue {
            id,
            amend: Some(amend),
        } if ["task", "steps", "kind"]
            .iter()
            .any(|key| amend.contains_key(*key)) =>
        {
            Some((id.as_str(), Scope::Whole))
        }
        Command::Amend { id, .. } => Some((id.as_str(), Scope::Amendment)),
        _ => None,
    }
}

fn refuse(what: impl Into<String>) -> Error {
    Error::Refused(what.into())
}

/// Refuse a node an edit submitted with a `task_record` of its own.
///
/// The record is the task a node was read out of, filled by `taskgraph` from the
/// store and nowhere else; the branch its session cuts is named from it. An edit
/// is a planner's document, so a record it stated would name a branch for a task
/// nobody read — the provenance the field exists to carry.
fn refuse_stated_task_record(op: &str, node: &Node) -> Result<()> {
    if node.task_record.is_some() {
        return Err(refuse(format!(
            "{op}: node '{}' states `task_record`, which is read from the task a node \
             came from and never stated by an edit",
            node.id
        )));
    }
    Ok(())
}

/// C6b over what an edit states, and only that: the rest of an edited graph was
/// held to it where the run was loaded, and one launched before C6b would
/// otherwise refuse every later edit over a task nobody restated.
fn refuse_breaking_c6b(node: &Node) -> Result<()> {
    graph::check_criteria(node).map_err(|refusal| refuse(Error::from(refusal).to_string()))
}

fn compile_add(graph: &mut Graph, node: &Node) -> Result<Vec<Operation>> {
    if graph.contains(&node.id) {
        return Err(refuse(format!("add: node '{}' already exists", node.id)));
    }
    refuse_stated_task_record("add", node)?;
    graph::validate_node(node).map_err(|e| refuse(e.to_string()))?;
    refuse_breaking_c6b(node)?;
    let mut operations = vec![Operation::NodeAdded {
        node: Box::new(node.clone()),
        retry_of: None,
    }];
    for dep in &node.deps {
        operations.push(Operation::EdgeAdded {
            from: dep.clone(),
            to: node.id.clone(),
            target: node.consumes.get(dep).cloned(),
        });
    }
    graph.insert(node.clone());
    Ok(operations)
}

fn compile_reparent(
    graph: &mut Graph,
    frontier: &Frontier,
    id: &str,
    deps: &[String],
    stated: &BTreeMap<String, TargetName>,
) -> Result<Vec<Operation>> {
    let Some(node) = graph.get(id) else {
        return Err(refuse(format!("reparent: no node '{id}'")));
    };
    if frontier.recorded.contains_key(id) && !awaits_attestation(node, frontier) {
        return Err(refuse(format!("reparent: node '{id}' has already started")));
    }
    // A target is stated for a dependency the node will have, or it names nothing:
    // refused before anything moves, rather than dropped as a retained one is.
    if let Some(stray) = stated.keys().find(|dep| !deps.contains(dep)) {
        return Err(refuse(format!(
            "reparent: node '{id}': `consumes` names '{stray}', which is not one of the \
             dependencies it is reparented onto"
        )));
    }
    let previous = node.deps.clone();
    // The targets after the reparent: a retained dependency keeps the one it had — the
    // edge is the same edge, moved nowhere — unless the reparent states another, and a
    // dependency the new list no longer carries keeps none, since `validate_node`
    // refuses a `consumes` key that is not a dep.
    let mut consumes: BTreeMap<String, TargetName> = node
        .consumes
        .iter()
        .filter(|(dep, _)| deps.contains(dep))
        .map(|(dep, target)| (dep.clone(), target.clone()))
        .collect();
    consumes.extend(
        stated
            .iter()
            .map(|(dep, target)| (dep.clone(), target.clone())),
    );
    let mut operations: Vec<Operation> = previous
        .iter()
        .map(|dep| Operation::EdgeRemoved {
            from: dep.clone(),
            to: id.to_string(),
        })
        .collect();
    operations.extend(deps.iter().map(|dep| Operation::EdgeAdded {
        from: dep.clone(),
        to: id.to_string(),
        target: consumes.get(dep).cloned(),
    }));
    operations.push(Operation::Reparent {
        node: id.to_string(),
        from: previous,
        to: deps.to_vec(),
        consumes: consumes.clone(),
    });
    if let Some(node) = graph.get_mut(id) {
        node.deps = deps.to_vec();
        // No target is invented for a new dep the reparent named none for: the
        // edited graph is validated whole — the dependencies and their targets
        // together — before anything applies, and a dependency that needs one is
        // refused there.
        node.consumes = consumes;
    }
    Ok(operations)
}

/// Whether a node with a recorded status is a `kind: human` approval still
/// waiting for its attestation — the one recorded node `reparent` takes.
///
/// Nothing was dispatched for it, so new prerequisites come after nothing it
/// did, and the recorded wait is cleared when the reparent applies (see
/// `projection::fold_operations` and [`advance`]) so it re-derives from them. A
/// lifecycle node waiting on a human *step* records the same `waiting` but has
/// run its earlier steps on a branch, so it is not one.
fn awaits_attestation(node: &Node, frontier: &Frontier) -> bool {
    node.kind == crate::plan::NodeKind::Human
        && frontier.recorded.get(&node.id) == Some(&NodeStatus::Waiting)
        && !frontier.attestations.contains(&node.id)
}

fn compile_drop(
    graph: &mut Graph,
    frontier: &Frontier,
    id: &str,
    dependents: Dependents,
    reason: Option<&str>,
    close_change_request: bool,
) -> Result<Vec<Operation>> {
    // Absent, the drop states no reason, which is every drop written before the
    // field existed. Present and blank is a reason the planner meant to give and
    // did not, so it is refused rather than journalled as nothing, as `cancel`'s is.
    if reason.is_some_and(|reason| reason.trim().is_empty()) {
        return Err(refuse(format!(
            "drop: node '{id}' would be dropped stating an empty reason; say why it is \
             being retired, or state no reason at all"
        )));
    }
    let Some(target) = graph.get(id).cloned() else {
        return Err(refuse(format!("drop: no node '{id}'")));
    };
    let direct = graph.dependents_of(id);

    // A lifecycle node is its repository's publication anchor. Removing the last
    // one while an unresolved dependent still targets that repository would cut
    // that dependent's branch from its root.
    if let Some(repo) = target
        .repo
        .as_ref()
        .filter(|_| !close_change_request || dependents == Dependents::Detach)
    {
        let unresolved_same_identity = direct.iter().any(|dependent| {
            graph.get(dependent).and_then(|n| n.repo.as_ref()) == Some(repo)
                && frontier.recorded.get(dependent) != Some(&NodeStatus::Done)
        });
        let alternative_anchor = graph.iter().any(|node| {
            node.id != id
                && node.repo.as_ref() == Some(repo)
                && frontier.recorded.get(&node.id) == Some(&NodeStatus::Done)
        });
        if unresolved_same_identity && !alternative_anchor {
            return Err(refuse(
                "drop: would remove the last unresolved publication anchor",
            ));
        }
    }

    let mut operations = Vec::new();
    let mut removed: BTreeSet<String> = BTreeSet::from([id.to_string()]);
    match dependents {
        Dependents::Drop => {
            let mut pending = direct;
            while let Some(candidate) = pending.pop() {
                if !removed.insert(candidate.clone()) {
                    continue;
                }
                pending.extend(graph.dependents_of(&candidate));
            }
        }
        Dependents::Detach => {
            for dependent in &direct {
                if let Some(node) = graph.get_mut(dependent) {
                    node.deps.retain(|dep| dep != id);
                    // The dependency is gone, so a target naming it names
                    // nothing — and `validate_node` refuses a `consumes` key
                    // that is not a dep, which is what left this edit refusable
                    // in every order an operator could try.
                    node.consumes.remove(id);
                }
                operations.push(Operation::EdgeRemoved {
                    from: id.to_string(),
                    to: dependent.clone(),
                });
            }
        }
    }
    for dropped in &removed {
        graph.remove(dropped);
        operations.push(Operation::NodeDropped {
            node: dropped.clone(),
            dependents,
        });
    }
    Ok(operations)
}

/// The export edges after `command`: a `retry` re-points every edge naming the node it
/// supersedes at its replacement, as it re-points that node's dependents.
fn edges_after(
    command: &Command,
    edges: &[crate::plan::ExportEdge],
) -> Vec<crate::plan::ExportEdge> {
    match command {
        Command::Retry { id, node } => crate::boundary::edges_now(
            edges,
            &std::iter::once((id.clone(), node.id.clone())).collect(),
        ),
        _ => edges.to_vec(),
    }
}

fn compile_retry(
    graph: &mut Graph,
    frontier: &Frontier,
    id: &str,
    replacement: &Node,
) -> Result<Vec<Operation>> {
    let Some(target) = graph.get(id).cloned() else {
        return Err(refuse(format!("retry: no node '{id}'")));
    };
    match frontier.recorded.get(id) {
        Some(NodeStatus::Running | NodeStatus::Failed | NodeStatus::Cancelled) => {}
        _ => {
            return Err(refuse(format!(
                "retry: node '{id}' is not running, failed, or cancelled"
            )))
        }
    }
    if replacement.id.trim().is_empty() {
        return Err(refuse("retry: the replacement needs a non-empty id"));
    }
    if graph.contains(&replacement.id) {
        return Err(refuse(format!(
            "retry: replacement id '{}' must be new",
            replacement.id
        )));
    }
    // Before anything is inherited, so what is refused is what the edit stated.
    refuse_stated_task_record("retry", replacement)?;
    // An export's consumer is never pinned to the branch it was working on: its session
    // starts from the export the run recorded, which a replacement is handed the same way.
    let consumes_an_export = frontier.export_edges.iter().any(|edge| edge.to == id);
    let replacement = if consumes_an_export {
        validate_retry_pin(replacement)?
    } else {
        pin_retry_branch(inherit_preserved_branch(
            validate_retry_pin(replacement)?,
            &target,
        ))
    };
    graph::validate_node(&replacement).map_err(|e| refuse(e.to_string()))?;
    refuse_breaking_c6b(&replacement)?;

    let mut replacement = replacement;
    if replacement.deps.is_empty() {
        replacement.deps = target.deps.clone();
        // On the same condition and in the same way: a replacement that states
        // no dependencies of its own consumes them at the targets the node it
        // supersedes stated. `validate_node` above already refused a
        // replacement that named targets without naming the deps they key on,
        // so there is nothing of its own here to overwrite.
        replacement.consumes.clone_from(&target.consumes);
    }
    // Its own condition rather than a rider on the one above: a replacement that
    // restates its dependencies and says nothing about the tickets still
    // delivers what the node it supersedes delivered. The board item the lineage
    // keeps — see `writeback` — then keeps its `delivers`, and the ticket the
    // store resolves over it stays claimed across the retry instead of falling
    // back to `todo` for want of a deliverer.
    if replacement.delivers.is_empty() {
        replacement.delivers.clone_from(&target.delivers);
    }
    // And the task it was read out of, on the same terms: a replacement is the
    // same task's work, so a branch it cuts is named for that task's ticket rather
    // than falling back to the plan's name for want of a record.
    if replacement.task_record.is_none() {
        replacement.task_record.clone_from(&target.task_record);
    }
    // A replacement is the same work, so it is never less private than what it replaces.
    replacement.classification = replacement.classification.strictest(target.classification);

    let direct = graph.dependents_of(id);
    let mut reset: BTreeSet<String> = direct.iter().cloned().collect();
    let mut pending: Vec<String> = direct.clone();
    while let Some(predecessor) = pending.pop() {
        for dependent in graph.dependents_of(&predecessor) {
            if reset.insert(dependent.clone()) {
                pending.push(dependent);
            }
        }
    }

    let mut operations = vec![
        Operation::RetryRequested {
            node: id.to_string(),
            replacement: replacement.id.clone(),
            reset: reset.into_iter().collect(),
        },
        Operation::NodeAdded {
            node: Box::new(replacement.clone()),
            retry_of: Some(id.to_string()),
        },
    ];
    for dep in &replacement.deps {
        operations.push(Operation::EdgeAdded {
            from: dep.clone(),
            to: replacement.id.clone(),
            target: replacement.consumes.get(dep).cloned(),
        });
    }
    graph.insert(replacement.clone());
    for dependent in &direct {
        // `consumes` is keyed by dependency node id, so an edge rewired onto
        // the replacement takes the target keyed on the superseded id with it.
        // Rekeyed rather than re-derived: the value is the one the plan or an
        // accepted edit stated, carried across unchanged.
        let mut carried = None;
        if let Some(node) = graph.get_mut(dependent) {
            for dep in &mut node.deps {
                if dep == id {
                    dep.clone_from(&replacement.id);
                }
            }
            carried = node.consumes.remove(id);
            if let Some(carried) = carried.clone() {
                node.consumes.insert(replacement.id.clone(), carried);
            }
        }
        operations.push(Operation::EdgeRemoved {
            from: id.to_string(),
            to: dependent.clone(),
        });
        operations.push(Operation::EdgeAdded {
            from: replacement.id.clone(),
            to: dependent.clone(),
            target: carried,
        });
    }
    // The superseded node leaves the graph, exactly as a `drop` would take it:
    // its dependents are already rewired onto the replacement, and its work is
    // the replacement's now. Left in, it would hold the whole run in `waiting`
    // for a node nothing will ever dispatch again — a graph that can never
    // settle because something was retried.
    graph.remove(id);
    operations.push(Operation::NodeDropped {
        node: id.to_string(),
        dependents: Dependents::Detach,
    });
    Ok(operations)
}

/// A retry may name only one branch, and it gets that branch every time.
///
/// A replacement carrying both a `branch` pin and a `resume` checkpoint that
/// name different branches is answering "which branch does this work live on?"
/// twice, and the lifecycle honours the checkpoint. The planner would not get
/// the branch it named, so the disagreement is refused at submission rather than
/// resolved silently.
fn validate_retry_pin(node: &Node) -> Result<Node> {
    if let (Some(branch), Some(resume)) = (&node.branch, &node.resume) {
        if &resume.branch != branch {
            return Err(refuse(format!(
                "retry: replacement '{}' pins branch '{branch}' but resumes branch '{}'; \
                 a retry may name only one branch",
                node.id, resume.branch
            )));
        }
    }
    Ok(node.clone())
}

/// A replacement that names no branch of its own continues the one the node it
/// supersedes left behind.
///
/// The superseded node's attempt ran, committed, and stopped, so its branch
/// holds work. A replacement that cut a fresh branch beside it would retry the
/// publication against an empty tree and leave the committed work for a person
/// to find. The pin is on the node because the fold put it there when the
/// attempt settled — see `projection::pin_preserved_branch` — so this reads what
/// the run recorded rather than guessing a name.
///
/// A planner who named either field is answered with what they named: naming a
/// branch is a decision somebody made after reading the result.
fn inherit_preserved_branch(mut node: Node, superseded: &Node) -> Node {
    if node.branch.is_some() || node.resume.is_some() {
        return node;
    }
    node.branch.clone_from(&superseded.branch);
    node.resume.clone_from(&superseded.resume);
    node
}

/// A retry that states a `resume` and no `branch` is pinned to the resume's own
/// branch, because naming a continuation is naming the branch it lives on.
fn pin_retry_branch(mut node: Node) -> Node {
    if node.branch.is_none() {
        if let Some(resume) = &node.resume {
            if !resume.branch.is_empty() {
                node.branch = Some(resume.branch.clone());
            }
        }
    }
    node
}

fn compile_cancel(
    graph: &mut Graph,
    frontier: &Frontier,
    author: Author,
    id: &str,
    reason: Option<&str>,
) -> Result<Vec<Operation>> {
    // Blank is refused rather than recorded, exactly as `amend`'s ruling and a
    // `finding`'s message are: a park whose stated reason is nothing at all
    // reads, everywhere downstream, as a park that stated no reason — and the
    // two are different decisions.
    let reason = match reason {
        Some(reason) if reason.trim().is_empty() => {
            return Err(refuse(format!(
                "cancel: node '{id}' would be parked stating an empty reason; say why it is \
                 being held, or state no reason at all"
            )))
        }
        Some(reason) => Some(reason.to_string()),
        None => None,
    };
    let Some(node) = graph.get(id) else {
        return Err(refuse(format!("cancel: no node '{id}'")));
    };
    // The definition is the authoritative record of parking, not the frontier: a
    // node parked before it was ever dispatched has nothing journalled about it
    // there, so a frontier lookup alone would let the same node be parked twice.
    if node.parked {
        return Err(refuse(format!("cancel: node '{id}' is already parked")));
    }
    match frontier.recorded.get(id) {
        None | Some(NodeStatus::Running) => {}
        // A waiting node is a human action, and parking it is not how one is put
        // down: the refusal names the two edits that are.
        Some(NodeStatus::Waiting) => {
            return Err(refuse(format!(
                "cancel: node '{id}' is waiting, not pending or running: a waiting human \
                 action is completed with `attest`, or retired with `drop` (its \
                 `dependents` `detach` or `drop`, and an optional `reason`)"
            )))
        }
        Some(status) => {
            return Err(refuse(format!(
                "cancel: node '{id}' is {}, not pending or running",
                status.as_str()
            )))
        }
    }
    if let Some(node) = graph.get_mut(id) {
        node.parked = true;
    }
    Ok(vec![Operation::NodeParked {
        node: id.to_string(),
        by: author,
        reason,
    }])
}

fn compile_requeue(
    graph: &mut Graph,
    frontier: &Frontier,
    author: Author,
    id: &str,
    amend: Option<&Map<String, Value>>,
) -> Result<Vec<Operation>> {
    let Some(node) = graph.get(id).cloned() else {
        return Err(refuse(format!("requeue: no node '{id}'")));
    };
    if !node.parked {
        return Err(refuse(format!("requeue: node '{id}' is not parked")));
    }
    // A park is a decision, and whose it was decides who may undo it. An
    // observing author exists to apply unambiguous fixes without waiting for a
    // planner, and an idle node is exactly what one looks like — so a node the
    // planner held is the one case where the fix is not unambiguous, and the
    // refusal hands over the decision itself rather than only turning the edit
    // down. A park this frontier has no record of reads as the planner's: that
    // is what a record written before parks carried an author was, and what a
    // `parked: true` a plan file states is.
    let park = frontier.parks.get(id).cloned().unwrap_or_default();
    if !author.is_planner() && park.by != author {
        return Err(refuse(format!(
            "requeue: node '{id}' was parked by {}. Undoing that is the parking author's \
             decision rather than an observation: surface it to the planner instead",
            park.named()
        )));
    }
    // Parked is not the same as stopped. A `cancel` parks the node and *asks*
    // its dispatch to end; until that dispatch settles it still holds the
    // node's workspace, so a requeue accepted here returns the node to the
    // frontier where it waits on the occupancy lease its own predecessor holds,
    // with nothing said about why. That is the state right after every cancel,
    // and it is refused rather than accepted-and-stuck.
    if let Some(live) = frontier.in_flight.get(id) {
        return Err(refuse(format!(
            "requeue: node '{id}' still has a dispatch in flight ({}); a cancel asks that \
             dispatch to stop rather than stopping it, so wait for the node to settle and \
             requeue it then",
            live.named()
        )));
    }
    // `id` names the node being requeued and `deps` is `reparent`'s to change;
    // letting an amendment rewrite either would make one op silently do the work
    // of another, with no separate record of the rewiring.
    if let Some(amend) = amend {
        let forbidden: Vec<&str> = ["id", "deps"]
            .into_iter()
            .filter(|key| amend.contains_key(*key))
            .collect();
        if !forbidden.is_empty() {
            return Err(refuse(format!(
                "requeue: cannot amend {}: use 'add' or 'reparent' for that",
                forbidden.join(", ")
            )));
        }
    }

    if amend.is_some_and(|amend| amend.contains_key("assets_from")) {
        return Err(refuse(format!(
            "requeue: node '{id}' cannot amend `assets_from`, which only add and retry may state"
        )));
    }

    if amend.is_some_and(|amend| amend.contains_key("task_record")) {
        return Err(refuse(format!(
            "requeue: node '{id}' cannot amend `task_record`, which is read from the task a \
             node came from and never stated by an edit"
        )));
    }

    let mut merged =
        serde_json::to_value(&node).map_err(|e| refuse(format!("requeue: node '{id}': {e}")))?;
    if let (Some(object), Some(amend)) = (merged.as_object_mut(), amend) {
        for (key, value) in amend {
            object.insert(key.clone(), value.clone());
        }
    }
    if let Some(object) = merged.as_object_mut() {
        object.remove("parked");
    }
    // A retired field can only have come from the amendment — the node's own
    // serialization no longer carries one — and it is named here rather than
    // reaching the schema as an unknown field, because a retry that carries a
    // corrected review bar is exactly where a planner writes one.
    if let Some(retired) = crate::plan::retired_field_refusal(&merged) {
        return Err(refuse(format!("requeue: node {retired}")));
    }
    // The amended node is validated as the node it produces, so a malformed pin
    // is refused at submission rather than at the next dispatch.
    let mut amended: Node = serde_json::from_value(merged)
        .map_err(|e| refuse(format!("requeue: amended node '{id}' is invalid: {e}")))?;
    // An amendment states what a node is to do, never that it is less private than it was.
    amended.classification = amended.classification.strictest(node.classification);
    graph::validate_node(&amended).map_err(|e| refuse(e.to_string()))?;
    // What the requeue states, and only that: a node left as it was launched is
    // the run's graph, which was held to C6b where it was loaded.
    if amend.is_some_and(|amend| {
        ["task", "steps", "kind"]
            .iter()
            .any(|key| amend.contains_key(*key))
    }) {
        refuse_breaking_c6b(&amended)?;
    }
    graph.insert(amended);

    Ok(vec![Operation::NodeRequeued {
        node: id.to_string(),
        amend: amend.filter(|a| !a.is_empty()).cloned(),
    }])
}

/// The widths a stated landing's commit may be spelled at: git's own floor for
/// `--abbrev`, and the full object name of the widest hash git names one with.
///
/// Shorter than the floor is not a commit anybody could have read off a merge —
/// it is a word that happens to be hexadecimal — and longer than the ceiling is
/// not an object name at all, whichever hash the repository uses.
const OBJECT_NAME_WIDTHS: std::ops::RangeInclusive<usize> = 7..=64;

// llmlint: ignore[boundary_inputs_validated] what this checks is the whole of what can be
// checked here, and the rest is not this boundary's to answer. Whether a URL names a change
// request `onevcs` can resolve is that library's question, asked against host state that
// changes *while a run waits*: the case this op exists for is a change request that has not
// merged yet, and the run goes on asking about it until it does — so a boundary that refused
// a reference the host cannot resolve yet would refuse exactly the settlement this field was
// added for. The sibling answers an unresolvable reference itself, by name.
/// Whether a stated landing is spelled as a **URL**, which is how a change
/// request is named.
///
/// Asked through `onevcs`'s own URL parser — re-exported by that library for
/// exactly this, so a caller validating a change-request URL needs no parser of
/// its own — and narrowed to the two schemes a change request is served over. It
/// says what it asks: a landing that is a URL. Which *kind* of change one names
/// is the sibling's to resolve.
fn landing_is_a_url(landing: &str) -> bool {
    onevcs::Url::parse(landing).is_ok_and(|url| matches!(url.scheme(), "http" | "https"))
}

/// Whether a stated landing is spelled as a **commit**: an object name, within
/// the widths git names one at.
fn landing_is_an_object_name(landing: &str) -> bool {
    OBJECT_NAME_WIDTHS.contains(&landing.len()) && landing.chars().all(|c| c.is_ascii_hexdigit())
}

/// Where an operator stated a node's work landed, read **once**, here, as the one
/// interpretation every reader of a run takes of it.
///
/// A `settle` naming a landing is a statement that the node's work reached its
/// base there. So the run records the node's landing as `landed` — on this tier,
/// which is what separates it from a landing the run itself watched happen — and
/// the views, `results`, the listing and the status write-back all present that
/// statement rather than a fresh read of the branch the dispatch left behind,
/// which is the very record the settle corrected. Release correlation asks
/// `onevcs` about [`reference`](Self::reference), so no release is attributed to
/// work that library says has not landed. `docs/contract-divergences.md` entry 57
/// records the ruling.
///
/// The two variants are the two spellings the op takes, decided from the value
/// itself: a commit is an object name, and a change request is a URL.
// llmlint: ignore[invalid_states_unrepresentable] each variant holds the plain `String`
// every reference in this crate is spelled with, and none can be built unchecked from
// outside this module: `StatedLanding::parse` is the only constructor, and the serde
// conversion below goes through it, so a checkpoint another build wrote is held to the
// same two spellings a reply envelope is.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub enum StatedLanding {
    /// The commit the change reached its base at.
    Commit(String),
    /// The change request a person reads the change in.
    ChangeRequest(String),
}

impl StatedLanding {
    /// One stated landing, where it is one of the two spellings the op takes.
    ///
    /// The check every boundary the value crosses makes, so they cannot come to
    /// disagree: the reply envelope, where a person types it, and the journal and
    /// checkpoint it is read back out of — files another build wrote and a person
    /// can edit. What a value that is neither spelling costs is the same
    /// everywhere: a release question `onevcs` cannot be asked, about work nothing
    /// can read, printed onto a line it would forge.
    pub(crate) fn parse(landing: &str) -> Option<Self> {
        let usable = crate::vcs::usable(landing)?;
        if landing_is_an_object_name(&usable) {
            return Some(Self::Commit(usable));
        }
        landing_is_a_url(&usable).then_some(Self::ChangeRequest(usable))
    }

    /// The reference as the operator stated it, which is what `onevcs` is asked
    /// about.
    pub fn reference(&self) -> &str {
        match self {
            Self::Commit(reference) | Self::ChangeRequest(reference) => reference,
        }
    }

    /// The evidence tier a landing resting on this statement is shown under.
    ///
    /// Named for what was stated, so a reader can tell a landing an operator
    /// stated from one the run observed, and a stated commit from a stated change
    /// request, without opening the journal.
    pub fn tier(&self) -> &'static str {
        match self {
            Self::Commit(_) => "stated-commit",
            Self::ChangeRequest(_) => "stated-change-request",
        }
    }
}

impl TryFrom<String> for StatedLanding {
    type Error = String;

    fn try_from(landing: String) -> std::result::Result<Self, Self::Error> {
        Self::parse(&landing).ok_or_else(|| {
            format!("{landing:?} is neither a commit's object name nor a change request's URL")
        })
    }
}

impl From<StatedLanding> for String {
    fn from(landing: StatedLanding) -> Self {
        match landing {
            StatedLanding::Commit(reference) | StatedLanding::ChangeRequest(reference) => reference,
        }
    }
}

/// What a `settle` states about where its node's work landed.
///
/// The wire's two optional fields admit a release with no landing; this does not,
/// because a release is recorded against the landing it carries. Nor does it admit
/// a landing or a version nobody has checked: each variant holds the value its
/// check produced, so what [`compile_settle`] judges is already one of the states
/// a settle can record.
enum StatedAt {
    /// No landing, and so no release.
    Unstated,
    /// A landing, with no release stated for it.
    Landing(StatedLanding),
    /// A landing, and a release an operator verified carries it — built only once
    /// [`one_word_version`] has held that release's version to one word. The
    /// release itself is the reply's to record, so the settlement keeps only that
    /// one was stated.
    Released(StatedLanding),
}

impl StatedAt {
    fn landing(&self) -> Option<&StatedLanding> {
        match self {
            Self::Unstated => None,
            Self::Landing(landing) | Self::Released(landing) => Some(landing),
        }
    }
}

/// Hold a stated release's version to **one usable word**.
///
/// The version is printed into the acknowledgement and every wait it releases, so
/// it is held to one word before a settle stating it is anything — whether it is a
/// *version* is `onevcs`'s to say, when it records it.
fn one_word_version(id: &str, release: &crate::channel::StatedRelease) -> Result<()> {
    if crate::vcs::usable(&release.version).as_deref() != Some(release.version.as_str()) {
        return Err(refuse(format!(
            "settle: node '{id}' states a release of {} at version {:?}, which is not one \
             word; state the version the release carries, e.g. 0.2.31",
            release.target, release.version
        )));
    }
    Ok(())
}

/// One stated landing, or the refusal naming the two spellings the op takes.
fn stated_landing(id: &str, named: &str) -> Result<StatedLanding> {
    StatedLanding::parse(named).ok_or_else(|| {
        refuse(format!(
            "settle: node '{id}' would be settled at a landing of {named:?}, which is neither \
             the commit the change reached its base at — {floor} to {ceiling} hexadecimal \
             characters — nor the change request's URL; state one of those, or omit the field",
            floor = OBJECT_NAME_WIDTHS.start(),
            ceiling = OBJECT_NAME_WIDTHS.end()
        ))
    })
}

/// The status a `settle` puts a node's record at.
///
/// Exhaustive over the outcome the wire carries, so a fourth word cannot arrive
/// here as a status this build had to guess at.
pub(crate) fn settled_status(outcome: SettleOutcome) -> NodeStatus {
    match outcome {
        SettleOutcome::Done => NodeStatus::Done,
        SettleOutcome::Failed => NodeStatus::Failed,
    }
}

/// Validate one `settle`: the operator is writing down what this run could not
/// observe, so what there is to judge is whether the run can still be told.
///
/// It mutates no edge and nothing of the node's definition but its park, which
/// is the whole point of it existing: the alternative a planner had was
/// replacing the node with a stand-in, which renames it in every downstream
/// reference and forces a rewiring cascade through its dependents. So the record
/// of what became of the node moves, the node keeps its id and its lineage by
/// construction rather than by care — and the park comes off, because a node
/// whose outcome is recorded is idle by nobody's decision and `requeue`, the only
/// other op that clears one, sends the node back for a redispatch.
///
/// Six refusals, and each one is a different thing to do next. Blank evidence:
/// the journal would record the reason for a state as nothing. A landing that is
/// not one word naming a commit or a change request: it is asked of `onevcs` as
/// the reference a release is measured against and printed into the views, so
/// there is nothing to be done with one nothing can resolve. A release stated with
/// no landing beside it, or at a version that is not one word: it is recorded
/// against the landing it carries and printed into every wait it releases. Whether
/// `onevcs` will record that release is not judged here — it is the reply's to
/// ask, once, before anything is queued. A node the graph
/// does not hold: the settlement would be about no work at all, so the ids it
/// does hold are named. A node whose record **already says what the settle
/// states**: it is named as having settled that way, because a settle that
/// changes nothing is either a mistake or a duplicate and neither should read as
/// a correction. And a node whose dispatch is still in flight, for the reason a
/// `requeue` refuses one: the dispatch will settle the node itself, on top of
/// this, and a settlement silently overwritten is worse than one refused.
///
/// A node that settled **something else** is deliberately not refused, and that
/// is the whole point of the op: the case it exists for is a change that merged
/// while the node read `failed`. `attest` already accepts a node that settled
/// failed for the same reason (open divergence 36). The settlement is not
/// erased — the earlier `node-settled` stays in the journal, and this writes a
/// second one carrying the evidence — so what a reader sees is a record that was
/// corrected rather than one that was rewritten.
fn compile_settle(
    graph: &mut Graph,
    frontier: &Frontier,
    id: &str,
    outcome: SettleOutcome,
    evidence: &str,
    stated: &StatedAt,
) -> Result<Vec<Operation>> {
    let landing = stated.landing();
    if evidence.trim().is_empty() {
        return Err(refuse(format!(
            "settle: node '{id}' would be settled {} on no evidence at all; the evidence is \
             journalled as the reason the node is in that state, so state what was seen",
            outcome.as_str()
        )));
    }
    if !graph.contains(id) {
        return Err(refuse(format!(
            "settle: no node '{id}' in this run; it has: {}",
            graph.ids().cloned().collect::<Vec<_>>().join(", ")
        )));
    }
    // A settle that states a landing other than the one standing, or a release, is a
    // correction even at the outcome the record already holds: where the work landed
    // is part of the record, and a landing `onevcs` cannot resolve is corrected by
    // stating one it can.
    let corrects_the_landing = matches!(stated, StatedAt::Released(_))
        || landing.is_some_and(|named| frontier.stated_landings.get(id) != Some(named));
    if frontier.recorded.get(id).copied() == Some(settled_status(outcome)) && !corrects_the_landing
    {
        return Err(refuse(format!(
            "settle: node '{id}' has already settled {0}, so this settles nothing — the \
             record already says {0}. A settle stating a **different** outcome is accepted, \
             and so is one stating a different landing or the release that carries it: \
             correcting a record the world has moved past is what this op is for",
            outcome.as_str()
        )));
    }
    if let Some(live) = frontier.in_flight.get(id) {
        return Err(refuse(format!(
            "settle: node '{id}' still has a dispatch in flight ({}); that dispatch will \
             settle the node itself, so wait for it and settle it then if it settled wrongly",
            live.named()
        )));
    }
    // The one thing a settlement takes off the definition, here as `cancel` puts
    // it on: a settled node is idle by nobody's decision, so the next command of
    // the same envelope — and replay, through [`apply`] — sees no park.
    if let Some(node) = graph.get_mut(id) {
        node.parked = false;
    }
    let mut operations = vec![Operation::SettledFromEvidence {
        node: id.to_string(),
        outcome,
        evidence: evidence.to_string(),
    }];
    if let Some(landing) = landing {
        operations.push(Operation::LandingFromEvidence {
            node: id.to_string(),
            landing: String::from(landing.clone()),
        });
    }
    Ok(operations)
}

/// Validate one finding: it changes nothing, so all there is to judge is
/// whether it says something about a node this graph has.
///
/// A finding naming a node the graph does not carry is refused rather than
/// queued about nothing. That matters most when it is blocking: the subtree it
/// would hold is derived from the node it names, so a name nothing matches holds
/// nothing back while still reading, to every planner view, as a decision the
/// run is waiting on.
fn compile_finding(
    graph: &Graph,
    id: Option<&str>,
    message: &str,
    blocking: bool,
) -> Result<Vec<Operation>> {
    if message.trim().is_empty() {
        return Err(refuse(
            "a finding carries what was found: this one has an empty message",
        ));
    }
    if let Some(node) = id {
        if !graph.contains(node) {
            return Err(refuse(format!(
                "cannot raise a finding about node '{node}', which this run does not have; \
                 it has: {}",
                graph.ids().cloned().collect::<Vec<_>>().join(", ")
            )));
        }
    }
    Ok(vec![Operation::FindingRaised {
        node: id.map(str::to_string),
        message: message.to_string(),
        blocking,
    }])
}

/// Compile an `attest`, whose accepted settlements are open divergence 36's —
/// argued and sourced there, not here.
fn compile_attest(graph: &Graph, frontier: &Frontier, reference: &str) -> Result<Vec<Operation>> {
    // Before the settlement check, because an attestation folds the node to
    // `done`: asked the other way round, a second one is answered with the
    // reference this op does not take rather than with what it needs to hear.
    if frontier.attestations.contains(reference) {
        return Err(refuse(format!(
            "attest: '{reference}' was already attested"
        )));
    }
    if !matches!(
        frontier.recorded.get(reference),
        Some(NodeStatus::Waiting | NodeStatus::Failed)
    ) {
        return Err(refuse(format!(
            "attest: '{reference}' is not a ready, waiting human action, nor a node \
             that settled failed; attest accepts one of those two references"
        )));
    }
    // A node that names an approval adapter is approved by that authority alone, so
    // nothing attests it until its item records the approval the adapter gave.
    let adapter = graph
        .get(reference)
        .and_then(|node| node.human_item.as_ref()?.approval.as_ref())
        .map(|approval| approval.adapter.as_str());
    if let Some(adapter) = adapter.filter(|_| !frontier.approved.contains(reference)) {
        return Err(unapproved(reference, adapter));
    }
    Ok(vec![Operation::HumanAttested {
        node: reference.to_string(),
    }])
}

/// The refusal of an `attest` naming a step its approval adapter has recorded no
/// approval of: when the command is judged, and again where it is committed.
pub(crate) fn unapproved(reference: &str, adapter: &str) -> Error {
    refuse(format!(
        "attest: '{reference}' is approved through its human item, by approval adapter \
         '{adapter}', which has recorded no approval of it; resolve that item as its \
         approval and the step is attested for you"
    ))
}

/// Validate one note, and record nothing.
///
/// The two halves of a note are judged in two places, deliberately. **Whether the
/// ask is one this run can act on** is a question about the graph and is answered
/// here: a node the graph does not hold has no conversation to reach and no
/// dispatch to carry it to, and the note's own text and criterion were already
/// refused by their newtypes at the envelope's boundary if they were unusable.
/// **Whether it was delivered** is a question only the conversation can answer, so
/// it is asked where the delivery is made and recorded there — which is why
/// nothing comes back from here.
///
/// The reach-nobody rule is [`crate::note::reaches_nobody`]'s one sentence, and the
/// half of it the *fields* decide is [`crate::note::Reach::of`]: `deliver: next`
/// attempts no live delivery and `persist: false` composes the note into no
/// dispatch, so together they reach nobody by construction, whatever the run is
/// doing. Building the pair here is what refuses it, before the run is reached and
/// without a special case beside the delivery-time half.
///
/// Notably *not* refused here: a node that has settled. A note is not attached to
/// anything until a delivery has failed to reach a turn — it is handed to a
/// conversation, and the conversation's own answer, which names how it ended, is a
/// better refusal than this module could compose. Refusing here would also record
/// nothing, and a non-delivery the run does not record is the silence this seam
/// exists to end.
fn compile_note(
    graph: &mut Graph,
    frontier: &Frontier,
    id: &str,
    reach: Result<crate::note::Reach>,
) -> Result<Vec<Operation>> {
    if !graph.contains(id) {
        return Err(refuse(format!("note: no node '{id}'")));
    }
    let reach = reach?;
    // A note that can only be carried has to have somewhere to be carried to. A
    // node that settled `done` will never be dispatched again, so `deliver: next`
    // to one is the same reach-nobody rule with the run's own record deciding it
    // rather than the fields. `deliver: live` is not judged here: it has a turn to
    // try first, and the conversation's own answer is the better refusal.
    if !reach.attempts_a_live_turn() && frontier.recorded.get(id) == Some(&NodeStatus::Done) {
        return Err(crate::note::reaches_nobody(
            id,
            "it has settled done, so no dispatch of it will ever take the note and \
             `deliver: next` asks for no live delivery",
        ));
    }
    Ok(Vec::new())
}

/// Validate one amendment and record it: the node's whole amendment, replacing
/// whatever it carried.
///
/// The three refusals are the three ways an amendment reaches nobody, and each
/// says which one it was. A node the graph does not hold has no bar to move; a
/// node that has settled `done` will never be judged again, which is why
/// `context` refuses one for the same reason; and a blank amendment is a bar
/// nobody can clear, so it is refused rather than recorded as one.
fn compile_amend(
    graph: &mut Graph,
    frontier: &Frontier,
    id: &str,
    text: &str,
) -> Result<Vec<Operation>> {
    if !graph.contains(id) {
        return Err(refuse(format!("amend: no node '{id}'")));
    }
    if text.trim().is_empty() {
        return Err(refuse(format!(
            "amend: node '{id}': the amendment cannot be blank"
        )));
    }
    if frontier.recorded.get(id) == Some(&NodeStatus::Done) {
        return Err(refuse(format!(
            "amend: node '{id}' has settled done, so nothing will read the amendment"
        )));
    }
    // An amendment states its bar in a task body's shape, so it is held to the same
    // structural rules a task is, before anything is recorded.
    crate::plan::check_amendment_groups(text)
        .map_err(|rule| refuse(format!("amend: node '{id}': {rule}")))?;
    if let Some(node) = graph.get_mut(id) {
        node.amendment = Some(text.to_string());
    }
    Ok(vec![Operation::TaskAmended {
        node: id.to_string(),
        text: text.to_string(),
        envelope: None,
        index: None,
        provenance: crate::provenance::Provenance::Manager,
    }])
}

/// One `rework` as the compiler reads it: the op's own fields, borrowed.
struct Rework<'a> {
    id: &'a str,
    reason: &'a str,
    instruction: &'a str,
    comments: &'a [crate::channel::ReworkComment],
    title: Option<&'a str>,
    replacement: Option<&'a str>,
}

/// The heading the section a rework appends to its replacement's task opens with.
pub(crate) const REWORK_HEADING: &str = "## Rework";

/// The heading the section a launch appends to a redone node's task opens with, where the node
/// is redone because its task changed and carries on work it already published: a review draft
/// reworked in place, or a landed change carried on as a follow-on change. Re-exported as
/// [`crate::plan::TASK_CHANGE_HEADING`], which the journeys read.
pub const TASK_CHANGE_HEADING: &str = "## Task change";

/// What a redone node's `## Task change` section carries on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum TaskChangeOf<'a> {
    /// An unlanded review draft, reworked in place on the branch that already carries its work.
    Draft,
    /// A change that landed, carried on as a follow-on change from a base that carries it, at
    /// the commit it landed at where the record names one.
    Landed {
        /// The commit the earlier change reached its base at.
        commit: Option<&'a onevcs::Sha>,
    },
}

/// The `## Task change` section a launch composes for a node redone because its task changed,
/// up to — not including — the branch's net diff, which only the dispatch's session can read:
/// what the node's change is, then the task as the dispatch that settled the node read it
/// against the task now, as a fenced unified diff, or that the earlier task text is not on
/// this host.
pub(crate) fn task_change_section(
    of: TaskChangeOf<'_>,
    earlier: Option<&str>,
    now: &str,
) -> String {
    let opening = match of {
        TaskChangeOf::Draft => {
            "This node's change request is a draft in review, and this dispatch \
             reworks it in place: its branch already carries the earlier work, so build on those \
             commits rather than redoing them. The node's task changed since that work was done; \
             make the branch do what the task asks now."
                .to_owned()
        }
        TaskChangeOf::Landed { commit } => format!(
            "This node's earlier change landed{}, and its task changed since. This dispatch \
             carries the work on as a follow-on change: its branch starts from a base that \
             already carries the landed work, so change only what the task now asks beyond it.",
            commit.map_or_else(String::new, |commit| format!(" at commit {}", commit.0))
        ),
    };
    let diff = match earlier {
        Some(earlier) => format!(
            "The task as the dispatch that settled this node read it, against the task now:\n\n\
             ```diff\n{}```",
            unified_diff(earlier, now)
        ),
        None => "The earlier task text is unavailable on this host: the run that settled this \
                 node keeps no record of it here."
            .to_owned(),
    };
    format!("{TASK_CHANGE_HEADING}\n\n{opening}\n\n{diff}\n")
}

/// A unified diff of `old` against `new`, line by line, with three lines of context around
/// each change and the `---`/`+++` header naming the two versions.
pub(crate) fn unified_diff(old: &str, new: &str) -> String {
    let old: Vec<&str> = old.lines().collect();
    let new: Vec<&str> = new.lines().collect();
    // The longest common subsequence, by length table from the ends: tasks are short prose.
    let mut lcs = vec![vec![0usize; new.len() + 1]; old.len() + 1];
    for i in (0..old.len()).rev() {
        for j in (0..new.len()).rev() {
            lcs[i][j] = if old[i] == new[j] {
                lcs[i + 1][j + 1] + 1
            } else {
                lcs[i + 1][j].max(lcs[i][j + 1])
            };
        }
    }
    // Each line as kept, removed or added, with its line number in either version.
    let mut ops: Vec<(char, usize, usize)> = Vec::new();
    let (mut i, mut j) = (0, 0);
    while i < old.len() || j < new.len() {
        if i < old.len() && j < new.len() && old[i] == new[j] {
            ops.push((' ', i, j));
            i += 1;
            j += 1;
        } else if i < old.len() && (j == new.len() || lcs[i + 1][j] >= lcs[i][j + 1]) {
            // A line taken out before the one put in its place, as a unified diff reads.
            ops.push(('-', i, j));
            i += 1;
        } else {
            ops.push(('+', i, j));
            j += 1;
        }
    }
    const CONTEXT: usize = 3;
    let mut out = String::from("--- the task as settled\n+++ the task now\n");
    let changed: Vec<usize> = (0..ops.len()).filter(|&at| ops[at].0 != ' ').collect();
    let mut at = 0;
    while at < changed.len() {
        let start = changed[at].saturating_sub(CONTEXT);
        let mut end = (changed[at] + CONTEXT + 1).min(ops.len());
        while at + 1 < changed.len() && changed[at + 1] <= end + CONTEXT {
            at += 1;
            end = (changed[at] + CONTEXT + 1).min(ops.len());
        }
        let hunk = &ops[start..end];
        let old_count = hunk.iter().filter(|op| op.0 != '+').count();
        let new_count = hunk.iter().filter(|op| op.0 != '-').count();
        let old_start = hunk.first().map_or(0, |op| op.1) + usize::from(old_count > 0);
        let new_start = hunk.first().map_or(0, |op| op.2) + usize::from(new_count > 0);
        out.push_str(&format!(
            "@@ -{old_start},{old_count} +{new_start},{new_count} @@\n"
        ));
        for (kind, i, j) in hunk {
            let line = if *kind == '+' { new[*j] } else { old[*i] };
            out.push(*kind);
            out.push_str(line);
            out.push('\n');
        }
        at += 1;
    }
    out
}

/// Validate one `rework` and compile the supersession it is.
///
/// Every refusal names why, in the order a reader would check them: the node is
/// unknown, has nothing a rework could publish onto, is still being worked on, or
/// is not finished; its change landed; its branch is not on the record; or what
/// the op carries is blank or not a subject `onevcs` would publish.
fn compile_rework(
    graph: &mut Graph,
    frontier: &Frontier,
    rework: &Rework<'_>,
) -> Result<Vec<Operation>> {
    let id = rework.id;
    let Some(target) = graph.get(id).cloned() else {
        return Err(refuse(format!("rework: no node '{id}'")));
    };
    if target.repo.is_none() {
        return Err(refuse(format!(
            "rework: node '{id}' is not a lifecycle node: it names no repo, so it has no branch \
             or change request to rework"
        )));
    }
    // What is still being worked on, named before the node's own status: a node
    // whose restack is running is recorded running, and the refusal a reader can
    // act on is the restack's rather than "not done".
    //
    // llmlint: ignore-block[changed_behavior_has_e2e] three refusals no journey can put a
    // run in front of on purpose. The in-flight one needs a `reply` to land inside the
    // seconds a restack or dispatch of the node, its lineage or a draft above it is running,
    // which the doubles' holds cannot pin to the reconciler's own judgement of it; a landed
    // node needs a host that merges a change request the run then reads, which a team
    // repository — the only one a draft in review is on — never does; and a done lifecycle
    // node with no branch is a settlement this build never writes. Each is held by its own
    // test in this module's `tests` (`a_rework_while_its_node_lineage_or_a_draft_above_it_
    // is_in_flight_is_refused`, `..._of_a_landed_node_...`, `..._with_no_recorded_branch_...`)
    // over the same `compile`, and every refusal a journey can reach is driven through the
    // binary by `tests/e2e/rework.rs`'s `a_rework_the_run_cannot_take_is_refused_naming_why`.
    if let Some(busy) = busy_around(graph, frontier, id) {
        return Err(refuse(format!(
            "rework: {busy}; rework node '{id}' once it settles"
        )));
    }
    match frontier.recorded.get(id) {
        Some(NodeStatus::Done) => {}
        other => {
            return Err(refuse(format!(
                "rework: node '{id}' is {}, not done; a rework takes a node settled as a review \
                 draft, and `retry` is the op for one that is running, failed or cancelled",
                other.map_or("not started", |status| status.as_str())
            )))
        }
    }
    if frontier.landings.get(id) == Some(&crate::graph::Landing::Landed) {
        return Err(refuse(format!(
            "rework: node '{id}''s change landed, so there is no open change request to rework; \
             build on the landed work with `add`"
        )));
    }
    if let Some(into) = frontier.absorbed.get(id) {
        return Err(refuse(format!(
            "rework: node '{id}''s change request was merged into the branch of '{into}', so its \
             work is in '{into}''s draft now; rework '{into}' instead"
        )));
    }
    let Some(branch) = frontier.branches.get(id).cloned() else {
        return Err(refuse(format!(
            "rework: node '{id}' has no branch on the run's record, so there is nothing to \
             rework it on"
        )));
    }; // llmlint: ignore-end[changed_behavior_has_e2e]
    if rework.reason.trim().is_empty() {
        return Err(refuse(format!(
            "rework: node '{id}': the reason cannot be blank"
        )));
    }
    if rework.instruction.trim().is_empty() {
        return Err(refuse(format!(
            "rework: node '{id}': the instruction cannot be blank"
        )));
    }
    if let Some(title) = rework.title {
        graph::validate_subject(title)
            .map_err(|why| refuse(format!("rework: node '{id}': the title {title:?}: {why}")))?;
    }
    let replacement_id = match rework.replacement {
        Some(named) => {
            if named.trim().is_empty() {
                return Err(refuse("rework: the replacement needs a non-empty id"));
            }
            if used(graph, frontier, named) {
                return Err(refuse(format!(
                    "rework: replacement id '{named}' must be new"
                )));
            }
            named.to_owned()
        }
        None => {
            let root = lineage_root(frontier, id);
            (1u32..)
                .map(|n| format!("{root}-rework-{n}"))
                .find(|candidate| !used(graph, frontier, candidate))
                .unwrap_or_else(|| unreachable!("an unbounded range always finds a free id"))
        }
    };

    let mut replacement = target.clone();
    replacement.id = replacement_id.clone();
    replacement.branch = Some(branch);
    // The work lives on the branch, so there is nothing to resume beside it.
    replacement.resume = None;
    replacement.parked = false;
    if let Some(title) = rework.title {
        replacement.title = Some(title.trim().to_owned());
    }
    // The node's approved task, amendment and carried note, unchanged: what the rework
    // asks is the dispatch's alone, composed into its prompt from the `rework-requested`
    // record below (see `crate::composition::rework_of`), so the write-back projects the
    // approved body and a later retry is read against the task as it was approved.
    graph::validate_node(&replacement).map_err(|e| refuse(e.to_string()))?;

    let direct = graph.dependents_of(id);
    let mut operations = vec![
        Operation::ReworkRequested {
            node: id.to_owned(),
            replacement: replacement_id.clone(),
            reason: rework.reason.trim().to_owned(),
            instruction: rework.instruction.trim().to_owned(),
            comments: rework.comments.to_vec(),
            title: rework.title.map(|title| title.trim().to_owned()),
        },
        Operation::NodeAdded {
            node: Box::new(replacement.clone()),
            retry_of: Some(id.to_owned()),
        },
    ];
    for dep in &replacement.deps {
        operations.push(Operation::EdgeAdded {
            from: dep.clone(),
            to: replacement_id.clone(),
            target: replacement.consumes.get(dep).cloned(),
        });
    }
    graph.insert(replacement);
    // Rewired exactly as a `retry` rewires them, and **not** reset: each dependent
    // settled on the node's work, which the replacement continues on the same
    // branch, so it stays `done` and is restacked rather than redone.
    for dependent in &direct {
        let mut carried = None;
        if let Some(node) = graph.get_mut(dependent) {
            for dep in &mut node.deps {
                if dep == id {
                    dep.clone_from(&replacement_id);
                }
            }
            carried = node.consumes.remove(id);
            if let Some(carried) = carried.clone() {
                node.consumes.insert(replacement_id.clone(), carried);
            }
        }
        operations.push(Operation::EdgeRemoved {
            from: id.to_owned(),
            to: dependent.clone(),
        });
        operations.push(Operation::EdgeAdded {
            from: replacement_id.clone(),
            to: dependent.clone(),
            target: carried,
        });
    }
    graph.remove(id);
    operations.push(Operation::NodeDropped {
        node: id.to_owned(),
        dependents: Dependents::Detach,
    });
    Ok(operations)
}

/// The section a rework's replacement dispatch is composed with, after its task: the
/// reason, the instruction, and each review comment it answers. Never part of the
/// node's stored task, which stays the one its plan approved.
pub(crate) fn rework_section(
    reason: &str,
    instruction: &str,
    comments: &[crate::channel::ReworkComment],
) -> String {
    let mut section = format!(
        "{REWORK_HEADING}\n\nThis node's change request is in review, and this dispatch reworks \
         it in place: its branch already carries the work below, so build on those commits \
         rather than redoing them.\n\nReason: {}\n\nInstruction: {}\n",
        reason.trim(),
        instruction.trim()
    );
    if !comments.is_empty() {
        section.push_str("\nThe review comments it answers:\n");
        for comment in comments {
            section.push_str(&format!("- {}\n", comment.url));
        }
    }
    section
}

/// Whether `id` names a node the run has used: one the graph holds, one the
/// record settled, or one a lineage carries.
fn used(graph: &Graph, frontier: &Frontier, id: &str) -> bool {
    graph.contains(id)
        || frontier.recorded.contains_key(id)
        || frontier.superseded.contains_key(id)
        || frontier.superseded.values().any(|by| by == id)
}

/// The first node of `id`'s lineage: what nothing superseded into it.
fn lineage_root<'a>(frontier: &'a Frontier, id: &'a str) -> &'a str {
    let mut at = id;
    let mut seen = BTreeSet::new();
    while let Some((before, _)) = frontier
        .superseded
        .iter()
        .find(|(_, replacement)| replacement.as_str() == at)
    {
        if !seen.insert(before.as_str()) {
            break;
        }
        at = before.as_str();
    }
    at
}

/// The dispatch or restack still working on `id`, its lineage, or a draft stacked
/// above it, as a refusal names it — or `None` where nothing is.
fn busy_around(graph: &Graph, frontier: &Frontier, id: &str) -> Option<String> {
    let mut lineage = vec![lineage_root(frontier, id).to_owned()];
    while let Some(next) = lineage
        .last()
        .and_then(|at| frontier.superseded.get(at))
        .filter(|next| !lineage.contains(next))
    {
        lineage.push(next.clone());
    }
    let mut above = Vec::new();
    let mut pending = graph.dependents_of(id);
    while let Some(next) = pending.pop() {
        if !above.contains(&next) {
            pending.extend(graph.dependents_of(&next));
            above.push(next);
        }
    }
    let named = |node: &str, whose: &str| {
        if frontier.restacking.contains(node) {
            Some(format!("{whose} '{node}' is being restacked"))
        } else {
            frontier.in_flight.get(node).map(|dispatch| {
                format!(
                    "{whose} '{node}' has a dispatch in flight — {}",
                    dispatch.named()
                )
            })
        }
    };
    lineage
        .iter()
        .find_map(|node| {
            named(
                node,
                if node == id {
                    "node"
                } else {
                    "its lineage's node"
                },
            )
        })
        .or_else(|| {
            above
                .iter()
                .find_map(|node| named(node, "the draft stacked above it"))
        })
}

/// Validate one `retitle`: a lifecycle node whose work has not landed — whose change
/// request is open on the run's record, or whose publication is still ahead of it — a
/// title `onevcs` would publish, and a reason. The write itself is the delivery's,
/// which fills in the title it replaced and refuses a publication that has already
/// fixed its subject.
fn compile_retitle(
    graph: &mut Graph,
    frontier: &Frontier,
    id: &str,
    title: &str,
    reason: &str,
) -> Result<Vec<Operation>> {
    let Some(node) = graph.get(id) else {
        return Err(refuse(format!("retitle: no node '{id}'")));
    };
    if node.repo.is_none() {
        return Err(refuse(format!(
            "retitle: node '{id}' is not a lifecycle node: it names no repo, so it has no \
             change request to retitle"
        )));
    }
    // With no change request on the record, only a node whose publication is still
    // ahead has a subject a new title can reach: one settled `done` published all it
    // ever will, and one superseded publishes nothing more under its own id.
    // llmlint: ignore[changed_behavior_has_e2e] every status this admits reaches the one
    // delivery `tests/e2e/rework.rs` drives for a node not yet dispatched and a running one;
    // a journey per further status — failed, cancelled, parked — would rebuild that status
    // to replay the same delivery, so `tests::a_retitle_with_no_change_request_on_record_is_
    // judged_by_the_publication_ahead` holds the admission status by status instead.
    let publication_ahead = frontier.recorded.get(id) != Some(&NodeStatus::Done)
        && !frontier.superseded.contains_key(id);
    if frontier.landings.get(id) == Some(&crate::graph::Landing::Landed)
        || !(frontier.change_urls.contains_key(id) || publication_ahead)
    {
        return Err(refuse(format!(
            "retitle: node '{id}' has no open change request on the run's record to retitle"
        )));
    }
    graph::validate_subject(title)
        .map_err(|why| refuse(format!("retitle: node '{id}': the title {title:?}: {why}")))?;
    if reason.trim().is_empty() {
        return Err(refuse(format!(
            "retitle: node '{id}': the reason cannot be blank"
        )));
    }
    let to = title.trim().to_owned();
    if let Some(node) = graph.get_mut(id) {
        node.title = Some(to.clone());
    }
    Ok(vec![Operation::Retitled {
        node: id.to_owned(),
        from: None,
        to,
        reason: reason.trim().to_owned(),
    }])
}

/// Validate one `decline`: a lifecycle node whose draft is open on the run's
/// record, and at least one comment, each named once by a usable id and URL.
/// Whether its reason is blank and each comment was read for the node are judged by
/// the reconciler against the run's record (`reply::staged_decline`), so each
/// refusal reaches the command's outcome by kind; whether a reply already answers
/// a comment is the delivery's, against the host.
fn compile_decline(
    graph: &mut Graph,
    frontier: &Frontier,
    id: &str,
    comments: &[crate::channel::ReworkComment],
    reason: &str,
) -> Result<Vec<Operation>> {
    let Some(node) = graph.get(id) else {
        return Err(refuse(format!("decline: no node '{id}'")));
    };
    if node.repo.is_none() {
        return Err(refuse(format!(
            "decline: node '{id}' is not a lifecycle node: it names no repo, so it has no \
             draft to carry review comments"
        )));
    }
    if !frontier.change_urls.contains_key(id)
        || frontier.landings.get(id) == Some(&crate::graph::Landing::Landed)
    {
        return Err(refuse(format!(
            "decline: node '{id}' has no open change request on the run's record"
        )));
    }
    if comments.is_empty() {
        return Err(refuse(format!(
            "decline: node '{id}': name at least one comment to decline"
        )));
    }
    let mut named = BTreeSet::new();
    for comment in comments {
        if comment.id.trim().is_empty()
            || comment.id.chars().any(char::is_control)
            || !onevcs::Url::parse(&comment.url)
                .is_ok_and(|url| matches!(url.scheme(), "http" | "https"))
        {
            return Err(refuse(format!(
                "decline: node '{id}': {:?} at {:?} is not a comment's id and URL",
                comment.id, comment.url
            )));
        }
        if !named.insert(comment.id.as_str()) {
            return Err(refuse(format!(
                "decline: node '{id}' names comment {} twice",
                comment.id
            )));
        }
    }
    Ok(vec![Operation::DeclineApplied {
        node: id.to_owned(),
        comments: comments.to_vec(),
        // Byte-for-byte: it is what the reply drafter is handed as the decline's reason.
        reason: reason.to_owned(),
        replies: Vec::new(),
    }])
}

/// Whether a count is zero, so a record omits it.
#[allow(
    clippy::trivially_copy_pass_by_ref,
    reason = "the signature serde's `skip_serializing_if` requires"
)]
fn is_zero(count: &u32) -> bool {
    *count == 0
}

/// Fold one recorded operation back onto a graph.
///
/// This is replay's half of [`compile`]: the reconciler validated and mutated,
/// and this reconstructs the same mutation from the journal without re-judging
/// it. A rejected edit was never recorded, so nothing here can refuse.
pub fn apply(graph: &mut Graph, operation: &Operation) {
    match operation {
        Operation::NodeSetsReplaced { node, sets } => {
            if let Some(existing) = graph.get_mut(node) {
                existing.sets.clone_from(sets);
            }
        }
        Operation::RunNodeSetsReplaced { .. } => {}
        Operation::NodeAdded { node, .. } => graph.insert((**node).clone()),
        Operation::NodeDropped { node, .. } => {
            graph.remove(node);
            // No node can consume one that has left the graph, and
            // `validate_node` refuses a `consumes` key that is not a dep. This
            // is where the removal belongs rather than on `edge-removed`: a
            // `reparent` records an edge it keeps as removed and then re-added,
            // and a record written before an edge carried a target cannot
            // restore what an unconditional removal there would have dropped.
            for id in graph.ids().cloned().collect::<Vec<_>>() {
                if let Some(other) = graph.get_mut(&id) {
                    other.consumes.remove(node);
                }
            }
        }
        Operation::Reparent {
            node, to, consumes, ..
        } => {
            if let Some(node) = graph.get_mut(node) {
                node.deps.clone_from(to);
                node.consumes.retain(|dep, _| to.iter().any(|d| d == dep));
                node.consumes.extend(
                    consumes
                        .iter()
                        .map(|(dep, target)| (dep.clone(), target.clone())),
                );
            }
        }
        Operation::EdgeRemoved { from, to } => {
            if let Some(node) = graph.get_mut(to) {
                node.deps.retain(|dep| dep != from);
            }
        }
        // llmlint: ignore-block[changed_behavior_has_e2e] the `None` half has no
        // invocation a user can type behind it, and it changes nothing: a record
        // stating no target needs a journal an *older build* wrote, and what this
        // arm does with one is byte-for-byte what that build's own `apply` did —
        // push the dep, touch no target. The removals were moved off
        // `edge-removed` so that stays true, which is what
        // `a_record_written_before_an_edge_carried_a_target_replays_unchanged`
        // holds over the real `apply`. What a user *can* reach is the `Some` half,
        // driven end to end through the compiled binary by the four journeys in
        // `tests/e2e/live_edit.rs` that read a target back out of the record.
        Operation::EdgeAdded { from, to, target } => {
            if let Some(node) = graph.get_mut(to) {
                if !node.deps.contains(from) {
                    node.deps.push(from.clone());
                }
                // Only where the record states one, so a node's own definition —
                // which `node-added` carried whole — is left as it stands.
                if let Some(target) = target {
                    node.consumes.insert(from.clone(), target.clone());
                }
            }
        }
        // llmlint: ignore-end[changed_behavior_has_e2e]
        Operation::NodeParked { node, .. } => {
            if let Some(node) = graph.get_mut(node) {
                node.parked = true;
            }
        }
        // A settlement from evidence is a fact about the run's *record*: the
        // node keeps its id, its lineage, and its dependents' edges, and what
        // moves is folded where the recorded statuses are. The one thing it
        // takes off the definition is the park, which `graph::derive` reads
        // ahead of every recorded status: a node whose outcome is recorded is
        // idle by nobody's decision. See `compile_settle`.
        Operation::SettledFromEvidence { node, .. } => {
            if let Some(node) = graph.get_mut(node) {
                node.parked = false;
            }
        }
        // Nor does the landing beside it: where a node's work *is* was never a
        // property of the graph, so replay reconstructs it by reading the record
        // rather than by moving a node.
        Operation::LandingFromEvidence { .. } => {}
        Operation::NodeRequeued { node, amend } => {
            let Some(existing) = graph.get(node).cloned() else {
                return;
            };
            let mut merged = match serde_json::to_value(&existing) {
                Ok(value) => value,
                Err(_) => return,
            };
            if let Some(object) = merged.as_object_mut() {
                object.remove("parked");
                for (key, value) in amend.iter().flatten() {
                    object.insert(key.clone(), value.clone());
                }
            }
            if let Ok(mut amended) = serde_json::from_value::<Node>(merged) {
                // As the requeue compiled it: never less private than the node it amends.
                amended.classification = amended.classification.strictest(existing.classification);
                graph.insert(amended);
            }
        }
        // Replace, exactly as the reconciler replaced: the last one recorded is
        // the node's amendment, so replaying them in order lands on it.
        // Kept with its attribution as the amendment's first line, so every later
        // dispatch of the node — after a checkpoint, after an adoption — renders
        // whose ruling it is from the node alone.
        Operation::TaskAmended {
            node,
            text,
            provenance,
            envelope,
            index,
        } => {
            if let Some(node) = graph.get_mut(node) {
                node.amendment = Some(
                    crate::ruling::Origin::of_record(*provenance, *envelope, *index).stored(text),
                );
            }
        }
        // A live delivery went into a turn rather than onto the graph, so
        // replay reconstructs it by changing nothing — exactly as the
        // reconciler did. Written by the removed `context` op and read here for
        // the run stores that still carry it.
        Operation::ContextAdded {
            node,
            note,
            delivery: Delivery::Deferred,
        } => {
            if let Some(node) = graph.get_mut(node) {
                node.context = Some(note.clone());
            }
        }
        Operation::ContextAdded { .. } => {}
        // A carried note taken back is owed to no dispatch, so the context it
        // was folded onto the node as comes off again — and only that note's.
        // A live note was folded onto nothing, so nothing comes off for it.
        Operation::NoteWithdrawn {
            node,
            text,
            alike_after,
            from: crate::note::WithdrawnFrom::Carried,
            ..
        } => {
            if let Some(node) = graph.get_mut(node) {
                node.context = node.context.as_deref().and_then(|context| {
                    crate::note::without_carried(context, text.as_str(), *alike_after)
                });
            }
        }
        Operation::NoteWithdrawn { .. } => {}
        // The one disposition that moved the graph: no turn took the note, so it
        // is owed to the node's next dispatch and replay has to put it back
        // where the reconciler did.
        // Carried with its attribution as the entry's first line, so the node's
        // next dispatch — after a checkpoint, after an adoption — reads whose
        // ruling it is from the node alone.
        Operation::NoteDelivered {
            node,
            text,
            reached: crate::note::Reached::Carried { .. },
            envelope,
            index,
            provenance,
            ..
        } => {
            if let Some(node) = graph.get_mut(node) {
                node.context = Some(crate::note::with_carried(
                    node.context.as_deref(),
                    &crate::ruling::Origin::of_record(*provenance, *envelope, *index)
                        .stored(text.as_str()),
                ));
            }
        }
        // None mutates the graph: an attestation settles a node, a completion
        // request is journalled for audit, a finding went to the planner's
        // queue, and a note a turn took went into a conversation — all folded
        // elsewhere, or nowhere.
        // The title moves with the change request it was written onto, so the
        // write-back projects it.
        Operation::Retitled { node, to, .. } => {
            if let Some(node) = graph.get_mut(node) {
                node.title = Some(to.clone());
            }
        }
        Operation::NoteDelivered { .. }
        | Operation::HumanAttested { .. }
        | Operation::CompletionRequested { .. }
        | Operation::FindingRaised { .. }
        | Operation::RetryRequested { .. }
        | Operation::ReworkRequested { .. }
        | Operation::DeclineApplied { .. } => {}
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;
    use crate::channel::Deliver;
    use crate::plan::{NodeKind, Plan, Resume, PLAN_SCHEMA_VERSION};

    /// A task change's diff takes the old sentence out and puts the new one in, with the
    /// unchanged lines around it as context, under one hunk header counting each side.
    #[test]
    fn a_task_change_diff_is_a_unified_diff_of_the_settled_task_against_the_task_now() {
        let earlier =
            "## What\nShip a.\n\n## Why\nUsers need it.\n\n## Acceptance criteria\n- done";
        let now =
            "## What\nShip a.\n\n## Why\nUsers need it today.\n\n## Acceptance criteria\n- done";
        let diff = unified_diff(earlier, now);
        assert_eq!(
            diff,
            "--- the task as settled\n+++ the task now\n@@ -2,7 +2,7 @@\n Ship a.\n \n \
             ## Why\n-Users need it.\n+Users need it today.\n \n ## Acceptance criteria\n \
             - done\n"
        );
        // Two changes far apart are two hunks; an unchanged task is no hunk at all.
        let long: Vec<String> = (0..20).map(|line| format!("line {line}")).collect();
        let mut moved = long.clone();
        moved[1] = "first".to_owned();
        moved[18] = "second".to_owned();
        let diff = unified_diff(&long.join("\n"), &moved.join("\n"));
        assert_eq!(diff.matches("\n@@ ").count(), 2, "{diff}");
        assert_eq!(
            unified_diff("same", "same"),
            "--- the task as settled\n+++ the task now\n"
        );
        // An added line and a removed one at either end.
        assert!(unified_diff("a", "a\nb").contains("\n+b\n"));
        assert!(unified_diff("a\nb", "b").contains("\n-a\n"));
    }

    /// The section opens on what the node's change is — a draft reworked in place, or a
    /// landed change carried on, naming its landing commit where it has one — then gives the
    /// diff, or says the earlier task is not on this host.
    #[test]
    fn a_task_change_section_says_what_it_carries_on_and_how_the_task_changed() {
        let draft = task_change_section(TaskChangeOf::Draft, Some("one"), "two");
        assert!(draft.starts_with(TASK_CHANGE_HEADING), "{draft}");
        assert!(draft.contains("draft in review"), "{draft}");
        assert!(
            draft.contains("```diff\n--- the task as settled"),
            "{draft}"
        );
        assert!(draft.contains("\n-one\n+two\n```"), "{draft}");
        let landed = task_change_section(
            TaskChangeOf::Landed {
                commit: Some(&onevcs::Sha("abc123".into())),
            },
            None,
            "two",
        );
        assert!(landed.contains("landed at commit abc123"), "{landed}");
        assert!(
            landed.contains("The earlier task text is unavailable on this host"),
            "{landed}"
        );
        let unnamed = task_change_section(TaskChangeOf::Landed { commit: None }, None, "two");
        assert!(unnamed.contains("earlier change landed, and"), "{unnamed}");
    }

    /// [`every_operation_kind`] is every kind the enum carries, and no others.
    ///
    /// Counted against the **source file's** own variant declarations rather than
    /// against a second list, because there is no way to enumerate an enum's
    /// variants at run time: a variant added to `Operation` without a line in
    /// that list fails here, which is what makes the classification entry 65
    /// states complete rather than a sample.
    #[test]
    fn every_operation_kind_is_one_the_enum_carries() {
        let source = include_str!("edits.rs");
        let declared = source
            .split("pub enum Operation {")
            .nth(1)
            .expect("the enum is declared here")
            .split("\n}\n")
            .next()
            .expect("the declaration ends")
            .lines()
            // A variant is the only thing declared at four spaces and starting
            // upper-case: the doc lines, the attributes and the fields are all
            // either indented further or start with `/`, `#` or lower-case.
            .filter(|line| {
                line.starts_with("    ")
                    && !line.starts_with("     ")
                    && line
                        .trim_start()
                        .starts_with(|c: char| c.is_ascii_uppercase())
            })
            .count();
        assert_eq!(
            every_operation_kind().len(),
            declared,
            "`Operation` declares {declared} variants and `every_operation_kind` names {}",
            every_operation_kind().len()
        );

        // And each named kind is one a variant of the enum really serializes to,
        // so a rename fails here rather than leaving the list spelling a tag
        // nothing writes.
        let written: BTreeSet<String> = every_operation_kind().into_iter().collect();
        assert_eq!(written.len(), declared, "the list repeats a kind");
        for kind in &written {
            assert!(
                variant_of(source, kind),
                "no variant of `Operation` serializes to '{kind}'"
            );
        }
    }

    /// Whether the enum declares a variant whose kebab-case tag is `kind`.
    fn variant_of(source: &str, kind: &str) -> bool {
        let camel: String = kind
            .split('-')
            .map(|word| {
                let mut chars = word.chars();
                match chars.next() {
                    Some(first) => first.to_ascii_uppercase().to_string() + chars.as_str(),
                    None => String::new(),
                }
            })
            .collect();
        source.contains(&format!("    {camel} {{"))
    }

    /// The reconciler as the planner reaches it.
    ///
    /// Shadows [`super::compile`] deliberately: the author is part of the
    /// judgement for two ops and irrelevant to the other eleven, so every test
    /// below that is not about authorship reads as the planner — which is what
    /// an envelope stating no author is. The other author's own cases call
    /// `super::compile` with the author spelt out, which is what makes them
    /// visible as the cases about authorship.
    fn compile(
        graph: &mut Graph,
        frontier: &Frontier,
        command: &Command,
    ) -> Result<Vec<Operation>> {
        super::compile(graph, frontier, Author::planner(), command)
    }

    fn agent(id: &str, deps: &[&str]) -> Node {
        Node {
            id: id.into(),
            persona: Some("engineer".into()),
            task: Some("## What\ndo it\n\n## Acceptance criteria\n- it is done.".into()),
            deps: deps.iter().map(|d| (*d).to_string()).collect(),
            ..Node::default()
        }
    }

    /// A release target, spelled the one way a plan spells one.
    fn target(name: &str) -> TargetName {
        name.parse().expect("a release target name")
    }

    /// Every release target the graph holds, as `(node, dep, target)`.
    ///
    /// The whole of what an edit is allowed to move: a target that appears here
    /// afterwards and was not stated by a plan or by the edit itself is one this
    /// crate invented.
    fn targets_in(graph: &Graph) -> BTreeSet<(String, String, String)> {
        graph
            .iter()
            .flat_map(|node| {
                node.consumes
                    .iter()
                    .map(|(dep, target)| (node.id.clone(), dep.clone(), target.to_string()))
            })
            .collect()
    }

    fn graph_of(nodes: Vec<Node>) -> Graph {
        Graph::from_plan(&Plan {
            schema_version: PLAN_SCHEMA_VERSION,
            goal: None,
            name: None,
            concurrency: 4,
            tasks: nodes,
            export_edges: Vec::new(),
        })
    }

    /// A `note` edit as a manager who says nothing about either axis writes one:
    /// `deliver: live` with `persist` on.
    fn note_for(id: &str, note: &str) -> Command {
        note_with(id, note, Deliver::Live, true)
    }

    /// The same, naming both axes.
    fn note_with(id: &str, note: &str, deliver: Deliver, persist: bool) -> Command {
        Command::Note {
            id: id.into(),
            addressee: crate::note::Addressee::Worker,
            text: note.parse().expect("a usable note"),
            criterion: None,
            deliver,
            persist,
            delivery_timeout_seconds: None,
        }
    }

    fn frontier(entries: &[(&str, NodeStatus)]) -> Frontier {
        Frontier {
            recorded: entries
                .iter()
                .map(|(id, status)| ((*id).to_string(), *status))
                .collect(),
            ..Frontier::default()
        }
    }

    #[test]
    fn add_inserts_a_node_and_records_its_edges() {
        let mut graph = graph_of(vec![agent("a", &[])]);
        let operations = compile(
            &mut graph,
            &Frontier::default(),
            &Command::Add {
                node: agent("b", &["a"]),
            },
        )
        .expect("the add is legal");
        assert!(graph.contains("b"));
        assert!(matches!(operations[0], Operation::NodeAdded { .. }));
        assert!(
            matches!(&operations[1], Operation::EdgeAdded { from, to, .. } if from == "a" && to == "b")
        );
    }

    /// An edit bringing skills to a node is one the graph must be asked about, so
    /// a caller holding no graph context is refused rather than taken unasked.
    #[test]
    fn an_edit_stating_skills_is_refused_without_the_runs_graph_context() {
        let mut skilled = agent("b", &[]);
        skilled.skills = vec!["run-e2e".into()];
        let mut amend = Map::new();
        amend.insert("skills".into(), serde_json::json!(["run-e2e"]));
        for command in [
            Command::Add {
                node: skilled.clone(),
            },
            Command::Requeue {
                id: "a".into(),
                amend: Some(amend),
            },
        ] {
            let mut graph = graph_of(vec![agent("a", &[])]);
            let refused = compile(&mut graph, &Frontier::default(), &command)
                .expect_err("skills with no graph context are refused")
                .to_string();
            assert!(
                refused.contains("graph validation context"),
                "{command:?}: {refused}"
            );
            assert!(!graph.contains("b"), "the refused add was applied");
        }
    }

    #[test]
    fn add_refuses_a_duplicate_id_an_invalid_node_and_a_dangling_dependency() {
        let mut graph = graph_of(vec![agent("a", &[])]);
        let refusals = [
            (
                Command::Add {
                    node: agent("a", &[]),
                },
                "already exists",
            ),
            (
                Command::Add {
                    node: Node {
                        id: "b".into(),
                        ..Node::default()
                    },
                },
                "needs a persona",
            ),
            (
                Command::Add {
                    node: agent("c", &["nowhere"]),
                },
                "not in the plan",
            ),
        ];
        for (command, expected) in refusals {
            let message = compile(&mut graph, &Frontier::default(), &command)
                .unwrap_err()
                .to_string();
            assert!(message.contains(expected), "{message:?} lacks {expected:?}");
        }
        assert_eq!(graph.len(), 1, "a refused add mutated the graph");
    }

    #[test]
    fn an_add_that_would_create_a_cycle_is_refused_and_changes_nothing() {
        let mut graph = graph_of(vec![agent("a", &["b"]), agent("b", &[])]);
        // `b` already exists, so this is a reparent-shaped cycle through add's
        // validation of the resulting graph.
        let message = compile(
            &mut graph,
            &Frontier::default(),
            &Command::Reparent {
                consumes: Default::default(),
                id: "b".into(),
                deps: vec!["a".into()],
            },
        )
        .unwrap_err()
        .to_string();
        assert!(message.contains("cycle"), "{message}");
        assert!(graph.get("b").expect("b").deps.is_empty());
    }

    #[test]
    fn a_reparent_states_new_targets_keeps_retained_ones_and_replays_the_same() {
        let mut ship = agent("ship", &["slow", "packager"]);
        ship.consumes = BTreeMap::from([
            ("slow".into(), target("crate")),
            ("packager".into(), target("wheel")),
        ]);
        let nodes = vec![
            agent("slow", &[]),
            agent("packager", &[]),
            agent("repair", &[]),
            ship,
        ];
        let mut graph = graph_of(nodes.clone());
        // A key naming no dependency of the result is refused, and nothing moves.
        let stray = compile(
            &mut graph,
            &Frontier::default(),
            &Command::Reparent {
                id: "ship".into(),
                deps: vec!["packager".into(), "repair".into()],
                consumes: BTreeMap::from([("slow".into(), target("crate"))]),
            },
        )
        .unwrap_err()
        .to_string();
        assert!(
            stray.contains("`consumes` names 'slow', which is not one of the dependencies"),
            "{stray}"
        );
        assert_eq!(graph.get("ship").expect("ship").deps, ["slow", "packager"]);

        let operations = compile(
            &mut graph,
            &Frontier::default(),
            &Command::Reparent {
                id: "ship".into(),
                deps: vec!["packager".into(), "repair".into()],
                consumes: BTreeMap::from([("repair".into(), target("crate"))]),
            },
        )
        .expect("the reparent applies");
        let expected = BTreeMap::from([
            ("packager".to_string(), target("wheel")),
            ("repair".to_string(), target("crate")),
        ]);
        assert_eq!(graph.get("ship").expect("ship").consumes, expected);
        assert!(operations.iter().any(|op| matches!(
            op,
            Operation::Reparent { consumes, .. } if *consumes == expected
        )));
        // Replay reconstructs exactly what the compile did.
        let mut replayed = graph_of(nodes);
        for operation in &operations {
            apply(&mut replayed, operation);
        }
        assert_eq!(targets_in(&replayed), targets_in(&graph));
    }

    #[test]
    fn reparent_requires_an_unstarted_node() {
        let mut graph = graph_of(vec![agent("a", &[]), agent("b", &[])]);
        let started = frontier(&[("b", NodeStatus::Running)]);
        let message = compile(
            &mut graph,
            &started,
            &Command::Reparent {
                consumes: Default::default(),
                id: "b".into(),
                deps: vec!["a".into()],
            },
        )
        .unwrap_err()
        .to_string();
        assert!(message.contains("already started"), "{message}");

        let operations = compile(
            &mut graph,
            &Frontier::default(),
            &Command::Reparent {
                consumes: Default::default(),
                id: "b".into(),
                deps: vec!["a".into()],
            },
        )
        .expect("an unstarted node reparents");
        assert_eq!(graph.get("b").expect("b").deps, vec!["a".to_string()]);
        assert!(operations
            .iter()
            .any(|op| matches!(op, Operation::Reparent { .. })));

        assert!(compile(
            &mut graph,
            &Frontier::default(),
            &Command::Reparent {
                consumes: Default::default(),
                id: "nowhere".into(),
                deps: vec![],
            },
        )
        .unwrap_err()
        .to_string()
        .contains("no node"));
    }

    fn approval(id: &str, deps: &[&str]) -> Node {
        Node {
            id: id.into(),
            kind: NodeKind::Human,
            task: Some("approve it".into()),
            deps: deps.iter().map(|d| (*d).to_string()).collect(),
            ..Node::default()
        }
    }

    #[test]
    fn reparent_takes_a_waiting_unattested_approval_and_clears_its_wait() {
        let mut graph = graph_of(vec![
            agent("build", &[]),
            agent("docs", &[]),
            approval("approve", &["build"]),
        ]);
        let mut waiting = frontier(&[
            ("build", NodeStatus::Done),
            ("approve", NodeStatus::Waiting),
        ]);
        let operations = compile(
            &mut graph,
            &waiting,
            &Command::Reparent {
                consumes: Default::default(),
                id: "approve".into(),
                deps: vec!["build".into(), "docs".into()],
            },
        )
        .expect("a waiting, unattested approval reparents");
        assert_eq!(
            graph.get("approve").expect("approve").deps,
            vec!["build".to_string(), "docs".to_string()]
        );

        // The wait was derived from the prerequisites it just replaced, so it
        // comes off the frontier, and an attest later in the same envelope is
        // refused rather than releasing the approval ahead of `docs`.
        advance(&mut waiting, &operations);
        assert!(!waiting.recorded.contains_key("approve"));
        let refused = compile(
            &mut graph,
            &waiting,
            &Command::Attest {
                reference: "approve".into(),
            },
        )
        .unwrap_err()
        .to_string();
        assert!(
            refused.contains("not a ready, waiting human action"),
            "{refused}"
        );
    }

    #[test]
    fn reparent_still_refuses_every_other_recorded_node() {
        let reparent = |id: &str| Command::Reparent {
            consumes: Default::default(),
            id: id.into(),
            deps: vec!["build".into()],
        };
        // A non-human node recorded `waiting` — a lifecycle node at a human
        // step — has run steps on a branch; an attested approval is done; and
        // an approval recorded anything other than `waiting` is not waiting.
        let mut attested = frontier(&[("approve", NodeStatus::Waiting)]);
        attested.attestations.insert("approve".into());
        for (what, node, recorded) in [
            (
                "a lifecycle node waiting on a human step",
                agent("work", &[]),
                frontier(&[("work", NodeStatus::Waiting)]),
            ),
            (
                "an attested approval",
                approval("approve", &[]),
                frontier(&[("approve", NodeStatus::Done)]),
            ),
            (
                "an approval attested while its record still reads waiting",
                approval("approve", &[]),
                attested,
            ),
            (
                "running work",
                agent("work", &[]),
                frontier(&[("work", NodeStatus::Running)]),
            ),
        ] {
            let id = node.id.clone();
            let mut graph = graph_of(vec![agent("build", &[]), node]);
            let message = compile(&mut graph, &recorded, &reparent(&id))
                .expect_err(what)
                .to_string();
            assert!(message.contains("already started"), "{what}: {message}");
            assert!(graph.get(&id).expect("node").deps.is_empty(), "{what}");
        }
    }

    /// `reply` judges an envelope through [`advance`] and the reconciler through
    /// the fold, which records an attestation `done`: both must refuse a reparent
    /// of the approval the same envelope has just attested.
    #[test]
    fn an_attest_then_a_reparent_of_the_same_approval_is_refused() {
        let mut graph = graph_of(vec![agent("build", &[]), approval("approve", &[])]);
        let mut checking = frontier(&[("approve", NodeStatus::Waiting)]);
        let attested = compile(
            &mut graph,
            &checking,
            &Command::Attest {
                reference: "approve".into(),
            },
        )
        .expect("a waiting approval attests");
        advance(&mut checking, &attested);
        assert!(checking.attestations.contains("approve"));
        assert_eq!(checking.recorded.get("approve"), Some(&NodeStatus::Done));
        let message = compile(
            &mut graph,
            &checking,
            &Command::Reparent {
                consumes: Default::default(),
                id: "approve".into(),
                deps: vec!["build".into()],
            },
        )
        .unwrap_err()
        .to_string();
        assert!(message.contains("already started"), "{message}");
    }

    #[test]
    fn drop_detaches_or_recursively_removes_and_must_state_which() {
        let mut graph = graph_of(vec![
            agent("a", &[]),
            agent("b", &["a"]),
            agent("c", &["b"]),
        ]);
        compile(
            &mut graph,
            &Frontier::default(),
            &Command::Drop {
                id: "a".into(),
                dependents: Dependents::Detach,
                reason: None,
                close_change_request: false,
            },
        )
        .expect("detaching is legal");
        assert!(!graph.contains("a"));
        assert!(graph.get("b").expect("b").deps.is_empty());
        assert!(graph.contains("c"));

        let mut graph = graph_of(vec![
            agent("a", &[]),
            agent("b", &["a"]),
            agent("c", &["b"]),
        ]);
        compile(
            &mut graph,
            &Frontier::default(),
            &Command::Drop {
                id: "a".into(),
                dependents: Dependents::Drop,
                reason: None,
                close_change_request: false,
            },
        )
        .expect("recursive dropping is legal");
        assert!(graph.is_empty(), "the dependents were not dropped too");

        // A stated reason drops it the same way; a blank one is refused by name
        // and leaves the graph as it was.
        let mut graph = graph_of(vec![agent("a", &[]), agent("b", &["a"])]);
        compile(
            &mut graph,
            &frontier(&[("a", NodeStatus::Waiting)]),
            &Command::Drop {
                id: "a".into(),
                dependents: Dependents::Detach,
                reason: Some("superseded".into()),
                close_change_request: false,
            },
        )
        .expect("a reason is legal");
        assert!(!graph.contains("a"));
        assert!(graph.get("b").expect("b").deps.is_empty());

        let mut graph = graph_of(vec![agent("a", &[])]);
        let message = compile(
            &mut graph,
            &Frontier::default(),
            &Command::Drop {
                id: "a".into(),
                dependents: Dependents::Detach,
                reason: Some("  ".into()),
                close_change_request: false,
            },
        )
        .unwrap_err()
        .to_string();
        assert!(
            message.contains("drop: node 'a' would be dropped stating an empty reason"),
            "{message}"
        );
        assert!(graph.contains("a"));
    }

    #[test]
    fn drop_refuses_to_remove_the_last_unresolved_publication_anchor() {
        let lifecycle = |id: &str, deps: &[&str]| Node {
            repo: Some("owner/repo".into()),
            ..agent(id, deps)
        };
        let mut graph = graph_of(vec![
            lifecycle("anchor", &[]),
            lifecycle("stacked", &["anchor"]),
        ]);
        let message = compile(
            &mut graph,
            &Frontier::default(),
            &Command::Drop {
                id: "anchor".into(),
                dependents: Dependents::Detach,
                reason: None,
                close_change_request: false,
            },
        )
        .unwrap_err()
        .to_string();
        assert!(message.contains("publication anchor"), "{message}");
        assert!(graph.contains("anchor"));

        // Another settled anchor on the same identity makes it legal.
        let mut graph = graph_of(vec![
            lifecycle("anchor", &[]),
            lifecycle("stacked", &["anchor"]),
            lifecycle("landed", &[]),
        ]);
        compile(
            &mut graph,
            &frontier(&[("landed", NodeStatus::Done)]),
            &Command::Drop {
                id: "anchor".into(),
                dependents: Dependents::Detach,
                reason: None,
                close_change_request: false,
            },
        )
        .expect("a settled alternative anchor allows the drop");
    }

    #[test]
    fn retry_supersedes_only_a_running_failed_or_cancelled_node() {
        let mut graph = graph_of(vec![agent("build", &[]), agent("ship", &["build"])]);
        let message = compile(
            &mut graph,
            &Frontier::default(),
            &Command::Retry {
                id: "build".into(),
                node: agent("build-2", &[]),
            },
        )
        .unwrap_err()
        .to_string();
        assert!(
            message.contains("not running, failed, or cancelled"),
            "{message}"
        );

        let operations = compile(
            &mut graph,
            &frontier(&[("build", NodeStatus::Failed)]),
            &Command::Retry {
                id: "build".into(),
                node: agent("build-2", &[]),
            },
        )
        .expect("a failed node retries");
        assert!(graph.contains("build-2"));
        assert_eq!(
            graph.get("ship").expect("ship").deps,
            vec!["build-2".to_string()],
            "the dependent was not redirected"
        );
        assert!(operations
            .iter()
            .any(|op| matches!(op, Operation::RetryRequested { .. })));
    }

    #[test]
    fn retry_demands_a_new_id() {
        let mut graph = graph_of(vec![agent("build", &[])]);
        let failed = frontier(&[("build", NodeStatus::Failed)]);
        for (node, expected) in [
            (agent("build", &[]), "must be new"),
            (
                Node {
                    id: String::new(),
                    ..agent("x", &[])
                },
                "non-empty id",
            ),
        ] {
            let message = compile(
                &mut graph,
                &failed,
                &Command::Retry {
                    id: "build".into(),
                    node,
                },
            )
            .unwrap_err()
            .to_string();
            assert!(message.contains(expected), "{message:?} lacks {expected:?}");
        }
        assert!(compile(
            &mut graph,
            &failed,
            &Command::Retry {
                id: "nowhere".into(),
                node: agent("x", &[])
            }
        )
        .unwrap_err()
        .to_string()
        .contains("no node"));
    }

    #[test]
    fn a_retry_may_name_only_one_branch() {
        let mut graph = graph_of(vec![Node {
            repo: Some("owner/repo".into()),
            ..agent("build", &[])
        }]);
        let failed = frontier(&[("build", NodeStatus::Failed)]);

        let disagreeing = Node {
            repo: Some("owner/repo".into()),
            branch: Some("pinned".into()),
            resume: Some(Resume {
                branch: "preserved".into(),
                checkpoint: None,
                completed_steps: Vec::new(),
            }),
            ..agent("build-2", &[])
        };
        let message = compile(
            &mut graph,
            &failed,
            &Command::Retry {
                id: "build".into(),
                node: disagreeing,
            },
        )
        .unwrap_err()
        .to_string();
        assert!(message.contains("only one branch"), "{message}");

        // A resume with no pin *is* the pin.
        let resuming = Node {
            repo: Some("owner/repo".into()),
            resume: Some(Resume {
                branch: "preserved".into(),
                checkpoint: Some("abc123".into()),
                completed_steps: Vec::new(),
            }),
            ..agent("build-3", &[])
        };
        compile(
            &mut graph,
            &failed,
            &Command::Retry {
                id: "build".into(),
                node: resuming,
            },
        )
        .expect("naming a continuation is naming its branch");
        assert_eq!(
            graph.get("build-3").expect("build-3").branch.as_deref(),
            Some("preserved")
        );
    }

    #[test]
    fn cancel_parks_a_pending_or_running_node_and_nothing_else() {
        let mut graph = graph_of(vec![agent("sweep", &[])]);
        compile(
            &mut graph,
            &Frontier::default(),
            &Command::Cancel {
                id: "sweep".into(),
                reason: None,
            },
        )
        .expect("a pending node parks");
        assert!(graph.get("sweep").expect("sweep").parked);

        let message = compile(
            &mut graph,
            &Frontier::default(),
            &Command::Cancel {
                id: "sweep".into(),
                reason: None,
            },
        )
        .unwrap_err()
        .to_string();
        assert!(message.contains("already parked"), "{message}");

        let mut graph = graph_of(vec![agent("done", &[])]);
        let message = compile(
            &mut graph,
            &frontier(&[("done", NodeStatus::Done)]),
            &Command::Cancel {
                id: "done".into(),
                reason: None,
            },
        )
        .unwrap_err()
        .to_string();
        assert!(
            message.ends_with("cancel: node 'done' is done, not pending or running"),
            "{message}"
        );

        // A waiting human action is refused naming the two edits that put one
        // down, and is left where it was.
        let mut graph = graph_of(vec![agent("sign-off", &[])]);
        let message = compile(
            &mut graph,
            &frontier(&[("sign-off", NodeStatus::Waiting)]),
            &Command::Cancel {
                id: "sign-off".into(),
                reason: None,
            },
        )
        .unwrap_err()
        .to_string();
        assert!(
            message.ends_with(
                "cancel: node 'sign-off' is waiting, not pending or running: a waiting human \
                 action is completed with `attest`, or retired with `drop` (its `dependents` \
                 `detach` or `drop`, and an optional `reason`)"
            ),
            "{message}"
        );
        assert!(!graph.get("sign-off").expect("still in the graph").parked);

        assert!(compile(
            &mut graph,
            &Frontier::default(),
            &Command::Cancel {
                id: "nowhere".into(),
                reason: None
            }
        )
        .unwrap_err()
        .to_string()
        .contains("no node"));
    }

    /// A park says who decided and why, and a `cancel` that states no reason is
    /// still a park.
    #[test]
    fn a_park_records_the_author_who_issued_it_and_the_reason_it_carried() {
        let disk = "a third very large build would fill the disk this host has 8G left on";
        let mut graph = graph_of(vec![agent("build", &[])]);
        let operations = super::compile(
            &mut graph,
            &Frontier::default(),
            Author::from("watcher"),
            &Command::Cancel {
                id: "build".into(),
                reason: Some(disk.into()),
            },
        )
        .expect("a pending node parks");
        assert_eq!(
            operations,
            vec![Operation::NodeParked {
                node: "build".into(),
                by: Author::from("watcher"),
                reason: Some(disk.into()),
            }],
            "the park does not say who made it or why"
        );

        // A park stating no reason still parks, and is the planner's when the
        // planner made it.
        let mut graph = graph_of(vec![agent("sweep", &[])]);
        let operations = compile(
            &mut graph,
            &Frontier::default(),
            &Command::Cancel {
                id: "sweep".into(),
                reason: None,
            },
        )
        .expect("a park stating no reason still parks");
        assert_eq!(
            operations,
            vec![Operation::NodeParked {
                node: "sweep".into(),
                by: Author::planner(),
                reason: None,
            }]
        );
        assert!(graph.get("sweep").expect("sweep").parked);

        // Present and blank is refused rather than recorded: a reason nobody can
        // read is indistinguishable downstream from a park that stated none.
        let mut graph = graph_of(vec![agent("sweep", &[])]);
        let message = compile(
            &mut graph,
            &Frontier::default(),
            &Command::Cancel {
                id: "sweep".into(),
                reason: Some("   ".into()),
            },
        )
        .unwrap_err()
        .to_string();
        assert!(message.contains("empty reason"), "{message}");
        assert!(
            !graph.get("sweep").expect("sweep").parked,
            "a refused cancel parked the node anyway"
        );
    }

    /// A park written before the record carried an author or a reason reads back
    /// as the planner's, with none — and replays into the same graph.
    #[test]
    fn a_park_recorded_before_those_fields_existed_reads_back_as_the_planners() {
        let old: Operation = serde_json::from_value(json!({
            "kind": "node-parked",
            "node": "sweep",
        }))
        .expect("a record written before the fields existed still reads");
        assert_eq!(
            old,
            Operation::NodeParked {
                node: "sweep".into(),
                by: Author::planner(),
                reason: None,
            }
        );

        // And it replays into the graph that record's own build reconstructed.
        let mut graph = graph_of(vec![agent("sweep", &[])]);
        apply(&mut graph, &old);
        let mut expected = agent("sweep", &[]);
        expected.parked = true;
        assert_eq!(graph.get("sweep"), Some(&expected));
    }

    /// A park whose recorded reason says nothing reads as one that stated none.
    ///
    /// `compile_cancel` refuses a blank reason at the boundary, so the only way
    /// one reaches this type is a record an older build — or a person with an
    /// editor — wrote. A refusal quoting it would read "whose reason was:" and
    /// then stop.
    #[test]
    fn a_recorded_reason_that_says_nothing_reads_as_a_park_that_stated_none() {
        assert_eq!(
            Park::of(Author::planner(), Some("  \n ")),
            Park::of(Author::planner(), None),
            "a blank recorded reason was kept as a reason"
        );
        assert_ne!(
            Park::of(Author::from("watcher"), Some("it is redundant")),
            Park::of(Author::from("watcher"), None),
            "a reason that says something was dropped"
        );

        let mut graph = graph_of(vec![{
            let mut node = agent("build", &[]);
            node.parked = true;
            node
        }]);
        let message = super::compile(
            &mut graph,
            &Frontier {
                parks: [(
                    "build".to_string(),
                    Park::of(Author::planner(), Some("   ")),
                )]
                .into_iter()
                .collect(),
                ..Frontier::default()
            },
            Author::from("watcher"),
            &Command::Requeue {
                id: "build".into(),
                amend: None,
            },
        )
        .unwrap_err()
        .to_string();
        assert!(
            message.contains("stated no reason"),
            "a blank reason was quoted as one: {message}"
        );
    }

    /// A `requeue` is judged against the park it would undo, not against the
    /// node: an author other than the planner may return its own park and not the planner's.
    #[test]
    fn another_author_may_requeue_only_a_park_it_made_itself() {
        let disk = "a third very large build would fill the disk this host has 8G left on";
        let parked = |by: Author, reason: Option<&str>| Frontier {
            parks: [("build".to_string(), Park::of(by, reason))]
                .into_iter()
                .collect(),
            ..Frontier::default()
        };
        let requeue = Command::Requeue {
            id: "build".into(),
            amend: None,
        };
        let graph = || {
            let mut node = agent("build", &[]);
            node.parked = true;
            graph_of(vec![node])
        };

        // The refusal names the park's author and quotes what it said.
        let message = super::compile(
            &mut graph(),
            &parked(Author::planner(), Some(disk)),
            Author::from("watcher"),
            &requeue,
        )
        .unwrap_err()
        .to_string();
        assert!(
            message.contains("parked by the planner") && message.contains(disk),
            "{message}"
        );
        assert!(
            message.contains("surface it to the planner"),
            "the refusal does not say what to do instead: {message}"
        );

        // A park that carried no reason says so, rather than trailing off.
        let message = super::compile(
            &mut graph(),
            &parked(Author::planner(), None),
            Author::from("watcher"),
            &requeue,
        )
        .unwrap_err()
        .to_string();
        assert!(message.contains("stated no reason"), "{message}");

        // A park nothing recorded reads as the planner's, which is what a
        // `parked: true` written into the plan file itself is.
        let message = super::compile(
            &mut graph(),
            &Frontier::default(),
            Author::from("watcher"),
            &requeue,
        )
        .unwrap_err()
        .to_string();
        assert!(message.contains("parked by the planner"), "{message}");

        // Its own park it may undo, and the planner may undo any park.
        let mut live = graph();
        super::compile(
            &mut live,
            &parked(Author::from("watcher"), Some("it was plainly redundant")),
            Author::from("watcher"),
            &requeue,
        )
        .expect("an author may requeue its own park");
        assert!(!live.get("build").expect("build").parked);

        let mut live = graph();
        super::compile(
            &mut live,
            &parked(Author::planner(), Some(disk)),
            Author::planner(),
            &requeue,
        )
        .expect("the planner may requeue any park");
        assert!(!live.get("build").expect("build").parked);
    }

    /// A settle keeps the node it is about: id, lineage, dependents' edges.
    #[test]
    fn a_settle_moves_the_record_and_leaves_the_graph_exactly_as_it_was() {
        let evidence = "the change merged at 3f9a1c2 while the dispatch was dying";
        let mut graph = graph_of(vec![agent("publish", &[]), agent("announce", &["publish"])]);
        let before = graph.clone();
        let operations = compile(
            &mut graph,
            &frontier(&[("publish", NodeStatus::Running)]),
            &Command::Settle {
                id: "publish".into(),
                outcome: crate::channel::SettleOutcome::Done,
                evidence: evidence.into(),
                landing: None,
                release: None,
            },
        )
        .expect("a node the graph holds settles from evidence");
        assert_eq!(
            operations,
            vec![Operation::SettledFromEvidence {
                node: "publish".into(),
                outcome: crate::channel::SettleOutcome::Done,
                evidence: evidence.into(),
            }]
        );
        assert_eq!(
            graph.get("publish"),
            before.get("publish"),
            "the settled node's own definition moved"
        );
        assert_eq!(
            graph.get("announce").map(|node| node.deps.clone()),
            Some(vec!["publish".to_string()]),
            "the dependent's edge was rewired"
        );

        // Replay reconstructs the same graph, because the operation touches none
        // of it.
        let mut replayed = before.clone();
        apply(&mut replayed, &operations[0]);
        assert_eq!(replayed, before);
    }

    /// The operation a stated landing is persisted as is the one the divergence
    /// record names.
    ///
    /// The record is the document a planner rules on and the journal is what a
    /// consumer folds, so a kind renamed on one side and not the other is a
    /// record nobody can join to the run it describes. Read out of that document
    /// rather than restated here, in the same way `src/release.rs` reconciles the
    /// probe interval it states.
    #[test]
    fn the_operation_a_stated_landing_is_recorded_as_is_the_one_the_record_names() {
        let record = include_str!("../docs/contract-divergences.md");
        let key = "\"settle_landing_operation\": \"";
        let at = record.find(key).expect(
            "docs/contract-divergences.md names the operation a stated landing is recorded as",
        ) + key.len();
        let named = &record[at..][..record[at..].find('"').expect("the name is quoted")];
        let written = serde_json::to_value(Operation::LandingFromEvidence {
            node: "publish".into(),
            landing: "3f9a1c2e5b7d9081f2a3b4c5d6e7f8091a2b3c4d".into(),
        })
        .expect("the operation serializes");
        assert_eq!(
            written["kind"],
            serde_json::json!(named),
            "the divergence record tells a planner a stated landing is recorded as \
             `{named}`, and this build writes {}",
            written["kind"]
        );
    }

    /// A release is only stated beside the landing it carries, at a version that
    /// is one word, and it compiles to nothing of its own: what records it is
    /// `onevcs`, asked by the reply before the envelope is queued.
    #[test]
    fn a_settle_states_a_release_only_beside_a_landing_and_at_a_usable_version() {
        let release = |version: &str| crate::channel::StatedRelease {
            target: target("crate"),
            version: version.into(),
        };
        let settle = |landing: Option<&str>, version: &str| Command::Settle {
            id: "publish".into(),
            outcome: crate::channel::SettleOutcome::Done,
            evidence: "the change merged and 0.2.31 carries it".into(),
            landing: landing.map(str::to_owned),
            release: Some(release(version)),
        };
        let compiled = |command: &Command| {
            compile(
                &mut graph_of(vec![agent("publish", &[])]),
                &Frontier::default(),
                command,
            )
        };
        let landing = "3f9a1c2e5b7d9081f2a3b4c5d6e7f8091a2b3c4d";
        assert_eq!(
            compiled(&settle(Some(landing), "0.2.31")).expect("a stated release compiles"),
            vec![
                Operation::SettledFromEvidence {
                    node: "publish".into(),
                    outcome: crate::channel::SettleOutcome::Done,
                    evidence: "the change merged and 0.2.31 carries it".into(),
                },
                Operation::LandingFromEvidence {
                    node: "publish".into(),
                    landing: landing.into(),
                },
            ],
            "the release moved the record the settle writes"
        );
        let refused = compiled(&settle(None, "0.2.31"))
            .expect_err("a release with no landing is refused")
            .to_string();
        assert!(
            refused.contains("no landing for it to carry") && refused.contains("name that landing"),
            "{refused}"
        );
        for unusable in ["", "0.2.31 or 0.2.32", "0.2.31\n"] {
            let refused = compiled(&settle(Some(landing), unusable))
                .expect_err("an unusable version is refused")
                .to_string();
            assert!(
                refused.contains("which is not one word"),
                "{unusable:?}: {refused}"
            );
        }
    }

    /// A settle records where the work landed, in either spelling of a landing —
    /// and records none where the operator named none.
    ///
    /// Both spellings are one field, because both are references `onevcs`
    /// resolves work by, and neither changes the settlement beside it: that is
    /// what makes the field additive for callers that predate it.
    #[test]
    fn a_settle_records_the_landing_it_was_given_and_none_where_it_was_given_none() {
        let evidence = "the change merged while the dispatch was dying";
        let settled = Operation::SettledFromEvidence {
            node: "publish".into(),
            outcome: crate::channel::SettleOutcome::Done,
            evidence: evidence.into(),
        };
        let settle = |landing: Option<&str>| Command::Settle {
            id: "publish".into(),
            outcome: crate::channel::SettleOutcome::Done,
            evidence: evidence.into(),
            landing: landing.map(str::to_owned),
            release: None,
        };
        let compiled = |landing: Option<&str>| {
            compile(
                &mut graph_of(vec![agent("publish", &[])]),
                &frontier(&[("publish", NodeStatus::Failed)]),
                &settle(landing),
            )
            .expect("a node the run recorded failed settles from evidence")
        };

        // Named none: exactly the settlement this op recorded before the field
        // existed, and nothing beside it.
        assert_eq!(compiled(None), vec![settled.clone()]);

        // Both spellings the contract admits — the commit the change reached its
        // base at, and the change request a person reads it in.
        for landing in [
            "3f9a1c2e5b7d9081f2a3b4c5d6e7f8091a2b3c4d",
            "https://github.com/owner/engine/pull/12",
        ] {
            assert_eq!(
                compiled(Some(landing)),
                vec![
                    settled.clone(),
                    Operation::LandingFromEvidence {
                        node: "publish".into(),
                        landing: landing.into(),
                    }
                ],
                "the settlement or the landing beside it moved for {landing}"
            );
        }

        // A landing nothing could resolve is refused rather than recorded: it is
        // handed straight back to `onevcs` as the reference a release is measured
        // against, and printed into the views beside it.
        // Neither spelling the op admits: nothing at all, something that is not
        // one value, a word that is not an object name, a hexadecimal one too
        // short to be a commit anybody abbreviated, and a URL of no scheme a
        // change request is served over.
        let too_wide = "f".repeat(65);
        for unusable in [
            "",
            "  ",
            "3f9a1c2 and the one before it",
            "one\nline\nper\nlanding",
            "the-change-that-merged",
            "3f9a1c",
            "ftp://example.invalid/pull/12",
            too_wide.as_str(),
        ] {
            let message = compile(
                &mut graph_of(vec![agent("publish", &[])]),
                &frontier(&[("publish", NodeStatus::Failed)]),
                &settle(Some(unusable)),
            )
            .unwrap_err()
            .to_string();
            assert!(
                message.contains("neither the commit the change reached its base at")
                    && message.contains("nor the change request's URL")
                    && message.contains("omit the field"),
                "{unusable:?} was accepted as a landing, or refused without saying what to do: \
                 {message}"
            );
        }

        // And the landing touches the graph no more than the settlement does.
        let mut graph = graph_of(vec![agent("publish", &[]), agent("announce", &["publish"])]);
        let before = graph.clone();
        for operation in compiled(Some("3f9a1c2e5b7d9081f2a3b4c5d6e7f8091a2b3c4d")) {
            apply(&mut graph, &operation);
        }
        assert_eq!(graph, before, "the landing moved the graph");
    }

    /// The four ways a settle is refused, each naming a different next step.
    #[test]
    fn a_settle_is_refused_without_evidence_a_node_or_a_state_left_to_settle() {
        let settle = |id: &str, evidence: &str| Command::Settle {
            id: id.into(),
            outcome: crate::channel::SettleOutcome::Done,
            evidence: evidence.into(),
            landing: None,
            release: None,
        };
        let mut graph = graph_of(vec![agent("publish", &[])]);

        let message = compile(
            &mut graph,
            &Frontier::default(),
            &settle("publish", "  \n "),
        )
        .unwrap_err()
        .to_string();
        assert!(message.contains("no evidence at all"), "{message}");

        let message = compile(
            &mut graph,
            &Frontier::default(),
            &settle("nowhere", "it merged"),
        )
        .unwrap_err()
        .to_string();
        assert!(
            message.contains("no node 'nowhere'") && message.contains("publish"),
            "the refusal does not name the nodes the run does have: {message}"
        );

        // A record that already says what the settle states settles nothing, and
        // is named as having settled that way.
        let message = compile(
            &mut graph,
            &frontier(&[("publish", NodeStatus::Done)]),
            &settle("publish", "it merged"),
        )
        .unwrap_err()
        .to_string();
        assert!(
            message.contains("already settled done")
                && message.contains("settles nothing")
                && message.contains("different"),
            "the refusal does not say that a different outcome is accepted: {message}"
        );

        // At the outcome the record holds, a settle stating where the work landed
        // is a correction rather than a duplicate — and restating the landing that
        // already stands is a duplicate again.
        let url = "https://github.com/owner/engine/pull/12";
        let restating = |landing: &str| Command::Settle {
            id: "publish".into(),
            outcome: crate::channel::SettleOutcome::Done,
            evidence: "it merged in the change request".into(),
            landing: Some(landing.into()),
            release: None,
        };
        let mut stated = frontier(&[("publish", NodeStatus::Done)]);
        stated.stated_landings.insert(
            "publish".into(),
            StatedLanding::parse("3f9a1c2e5b7d9081").expect("a commit"),
        );
        compile(&mut graph, &stated, &restating(url))
            .expect("a settle stating a different landing corrects the record");
        let operations = compile(&mut graph, &stated, &restating(url)).expect("it compiles");
        advance(&mut stated, &operations);
        let message = compile(&mut graph, &stated, &restating(url))
            .unwrap_err()
            .to_string();
        assert!(message.contains("settles nothing"), "{message}");

        // A node that settled **something else** is the case this op exists for:
        // a change that merged while the node read `failed`.
        compile(
            &mut graph,
            &frontier(&[("publish", NodeStatus::Failed)]),
            &settle("publish", "it merged at 3f9a1c2 after the dispatch died"),
        )
        .expect("a node the run recorded failed is exactly what a settle corrects");

        let in_flight = Frontier {
            in_flight: [(
                "publish".to_string(),
                LiveDispatch {
                    graph_run: Some("run-7".into()),
                    running_for_seconds: 90,
                },
            )]
            .into_iter()
            .collect(),
            ..Frontier::default()
        };
        let message = compile(&mut graph, &in_flight, &settle("publish", "it merged"))
            .unwrap_err()
            .to_string();
        assert!(
            message.contains("dispatch in flight") && message.contains("run-7"),
            "{message}"
        );
    }

    /// A settlement from evidence ends the park it was made under, on the graph
    /// replay reconstructs and on the frontier the next command of the same
    /// envelope is judged against.
    ///
    /// The case this exists for: a node one party parked and another settled read
    /// *parked and settled at once*, and the only op that cleared the park was a
    /// `requeue` — which returns the node for a redispatch and refuses across
    /// authorship besides. So an observer that parks a node and a planner that then
    /// settles it must leave a node nobody's decision holds idle; and a `cancel`
    /// of the same node afterwards is judged against its settlement rather than
    /// refused as a second park.
    #[test]
    fn a_settlement_from_evidence_ends_the_park_on_the_graph_and_the_frontier() {
        let mut graph = graph_of(vec![agent("publish", &[])]);
        let mut frontier = Frontier::default();
        let parked = compile(
            &mut graph,
            &frontier,
            &Command::Cancel {
                id: "publish".into(),
                reason: Some("the comment is going up by hand".into()),
            },
        )
        .expect("a pending node parks");
        advance(&mut frontier, &parked);
        assert!(graph.get("publish").expect("publish").parked);
        assert!(frontier.parks.contains_key("publish"));

        let settled = compile(
            &mut graph,
            &frontier,
            &Command::Settle {
                id: "publish".into(),
                outcome: SettleOutcome::Done,
                evidence: "the comment is on the issue".into(),
                landing: None,
                release: None,
            },
        )
        .expect("a parked node settles from evidence");
        advance(&mut frontier, &settled);
        // The reconciler's own graph moved through `apply`, exactly as replay
        // reconstructs it from the record.
        let mut replayed = graph_of(vec![agent("publish", &[])]);
        for operation in parked.iter().chain(&settled) {
            apply(&mut replayed, operation);
        }
        for (which, graph) in [("compiled", &graph), ("replayed", &replayed)] {
            assert!(
                !graph.get("publish").expect("publish").parked,
                "the {which} graph still holds the settled node parked"
            );
        }
        assert!(
            !frontier.parks.contains_key("publish"),
            "the frontier still carries the park the settlement ended"
        );
        assert_eq!(frontier.recorded.get("publish"), Some(&NodeStatus::Done));

        // Judged against the settlement, not the park: a second `cancel` names
        // what the node is rather than a park that is over.
        let message = compile(
            &mut graph,
            &frontier,
            &Command::Cancel {
                id: "publish".into(),
                reason: None,
            },
        )
        .unwrap_err()
        .to_string();
        assert!(
            message.contains("is done") && !message.contains("already parked"),
            "{message}"
        );
    }

    /// A ready node's own fields move through the park-and-requeue path this
    /// build already has, with the node's id, its lineage and its dependents'
    /// edges all surviving — including the field that decides how it waits on a
    /// dependency.
    #[test]
    fn a_ready_nodes_fields_change_in_place_through_park_and_requeue() {
        let mut waiting = agent("consume", &["build"]);
        waiting.adoption = Some(onevcs::releases::Adoption::Published);
        let mut graph = graph_of(vec![
            agent("build", &[]),
            waiting,
            agent("after", &["consume"]),
        ]);
        // Ready: its dependency is done and the journal records nothing about it.
        let ready = frontier(&[("build", NodeStatus::Done)]);

        compile(
            &mut graph,
            &ready,
            &Command::Cancel {
                id: "consume".into(),
                reason: Some("it is waiting on a release nobody is going to cut".into()),
            },
        )
        .expect("a ready node parks");
        let mut amend = Map::new();
        amend.insert("adoption".into(), json!("fast"));
        compile(
            &mut graph,
            &ready,
            &Command::Requeue {
                id: "consume".into(),
                amend: Some(amend),
            },
        )
        .expect("the parked node returns with its field changed");

        let moved = graph.get("consume").expect("consume");
        assert_eq!(moved.adoption, Some(onevcs::releases::Adoption::Fast));
        assert!(!moved.parked, "the node is still parked");
        assert_eq!(moved.id, "consume", "the node was renamed");
        assert_eq!(moved.deps, vec!["build".to_string()], "its lineage moved");
        assert_eq!(
            graph.get("after").map(|node| node.deps.clone()),
            Some(vec!["consume".to_string()]),
            "its dependent was rewired"
        );
    }

    #[test]
    fn requeue_returns_a_parked_node_and_refuses_to_rewrite_id_or_deps() {
        let mut parked = agent("sweep", &[]);
        parked.parked = true;
        let mut graph = graph_of(vec![parked]);

        for key in ["id", "deps"] {
            let mut amend = Map::new();
            amend.insert(key.to_string(), Value::String("other".into()));
            let message = compile(
                &mut graph,
                &Frontier::default(),
                &Command::Requeue {
                    id: "sweep".into(),
                    amend: Some(amend),
                },
            )
            .unwrap_err()
            .to_string();
            assert!(message.contains("cannot amend"), "{message}");
        }

        let mut amend = Map::new();
        amend.insert("max_turns".into(), Value::from(32));
        let operations = compile(
            &mut graph,
            &Frontier::default(),
            &Command::Requeue {
                id: "sweep".into(),
                amend: Some(amend),
            },
        )
        .expect("a parked node requeues");
        let node = graph.get("sweep").expect("sweep");
        assert!(!node.parked);
        assert_eq!(node.max_turns, Some(32));
        assert!(matches!(
            &operations[0],
            Operation::NodeRequeued { amend: Some(_), .. }
        ));
    }

    #[test]
    fn a_bare_requeue_records_no_amendment_at_all() {
        let mut parked = agent("sweep", &[]);
        parked.parked = true;
        let mut graph = graph_of(vec![parked]);
        let operations = compile(
            &mut graph,
            &Frontier::default(),
            &Command::Requeue {
                id: "sweep".into(),
                amend: Some(Map::new()),
            },
        )
        .expect("a bare requeue is legal");
        assert!(matches!(
            &operations[0],
            Operation::NodeRequeued { amend: None, .. }
        ));
    }

    #[test]
    fn requeue_refuses_an_unparked_or_unknown_node_and_a_malformed_amendment() {
        let mut graph = graph_of(vec![agent("live", &[])]);
        assert!(compile(
            &mut graph,
            &Frontier::default(),
            &Command::Requeue {
                id: "live".into(),
                amend: None
            }
        )
        .unwrap_err()
        .to_string()
        .contains("not parked"));
        assert!(compile(
            &mut graph,
            &Frontier::default(),
            &Command::Requeue {
                id: "nowhere".into(),
                amend: None
            }
        )
        .unwrap_err()
        .to_string()
        .contains("no node"));

        let mut parked = agent("sweep", &[]);
        parked.parked = true;
        let mut graph = graph_of(vec![parked]);
        let mut amend = Map::new();
        amend.insert("max_turns".into(), Value::String("lots".into()));
        let message = compile(
            &mut graph,
            &Frontier::default(),
            &Command::Requeue {
                id: "sweep".into(),
                amend: Some(amend),
            },
        )
        .unwrap_err()
        .to_string();
        assert!(message.contains("is invalid"), "{message}");
    }

    /// The retry that carried a corrected review bar is where a planner writes
    /// one, so the amendment gets the same named refusal a project does — not
    /// the schema's bare `unknown field`.
    #[test]
    fn requeue_refuses_a_retired_field_by_name_and_says_where_the_bar_goes() {
        let mut parked = agent("contract", &[]);
        parked.parked = true;
        let mut graph = graph_of(vec![parked]);
        let mut amend = Map::new();
        amend.insert(
            "done_when".into(),
            Value::String("the gate is green".into()),
        );
        let message = compile(
            &mut graph,
            &Frontier::default(),
            &Command::Requeue {
                id: "contract".into(),
                amend: Some(amend),
            },
        )
        .unwrap_err()
        .to_string();
        assert!(message.contains("'contract':"), "{message}");
        assert!(
            message.contains("`done_when` is no longer a plan field"),
            "{message}"
        );
        assert!(
            message.contains("`## Acceptance criteria` section of its own task"),
            "the refusal does not say where the bar goes: {message}"
        );
        assert!(!message.contains("unknown field"), "{message}");
    }

    #[test]
    fn attest_needs_a_ready_waiting_action_that_is_not_already_done() {
        let graph_node = Node {
            id: "approve".into(),
            kind: NodeKind::Human,
            task: Some("approve it".into()),
            ..Node::default()
        };
        let mut graph = graph_of(vec![graph_node]);

        assert!(compile(
            &mut graph,
            &Frontier::default(),
            &Command::Attest {
                reference: "approve".into()
            }
        )
        .unwrap_err()
        .to_string()
        .contains("not a ready, waiting human action"));

        let waiting = frontier(&[("approve", NodeStatus::Waiting)]);
        compile(
            &mut graph,
            &waiting,
            &Command::Attest {
                reference: "approve".into(),
            },
        )
        .expect("a waiting action attests");

        let mut already = waiting.clone();
        already.attestations.insert("approve".into());
        assert!(compile(
            &mut graph,
            &already,
            &Command::Attest {
                reference: "approve".into()
            }
        )
        .unwrap_err()
        .to_string()
        .contains("already attested"));
    }

    /// The second settlement `attest` accepts, and the refusal that names both.
    ///
    /// A failed node gates every dependent that named it for ever — the skip is
    /// re-derived on every pass — so an attestation that the work landed anyway
    /// is the only thing in this vocabulary that can release them.
    #[test]
    fn attest_takes_a_node_that_settled_failed_and_names_both_references_when_it_refuses() {
        let mut graph = graph_of(vec![agent("build", &[]), agent("ship", &["build"])]);

        let failed = frontier(&[("build", NodeStatus::Failed)]);
        assert_eq!(
            compile(
                &mut graph,
                &failed,
                &Command::Attest {
                    reference: "build".into(),
                },
            )
            .expect("a failed node attests"),
            vec![Operation::HumanAttested {
                node: "build".into()
            }]
        );

        let mut again = failed.clone();
        again.attestations.insert("build".into());
        assert!(compile(
            &mut graph,
            &again,
            &Command::Attest {
                reference: "build".into()
            }
        )
        .unwrap_err()
        .to_string()
        .contains("already attested"));

        let message = compile(
            &mut graph,
            &frontier(&[("build", NodeStatus::Running)]),
            &Command::Attest {
                reference: "build".into(),
            },
        )
        .unwrap_err()
        .to_string();
        assert!(
            message.contains("not a ready, waiting human action"),
            "{message}"
        );
        assert!(message.contains("node that settled failed"), "{message}");
    }

    /// The envelope's half of the one reach-nobody rule, and the node id it is
    /// judged against.
    ///
    /// `compile` records nothing for a note — where it landed is the delivery's
    /// answer, not the graph's — so what it decides is exactly the two questions
    /// that need no run: does the graph hold the node, and do the two fields
    /// between them leave the note anywhere to go.
    #[test]
    fn a_note_is_judged_against_the_graph_and_the_two_fields_that_reach_nobody() {
        let mut graph = graph_of(vec![agent("build", &[])]);
        let operations = compile(
            &mut graph,
            &Frontier::default(),
            &note_for("build", "the fixture moved"),
        )
        .expect("a live node takes a note");
        assert!(
            operations.is_empty(),
            "the compile recorded a note the delivery had not answered yet: {operations:?}"
        );
        assert_eq!(
            graph.get("build").expect("build").context,
            None,
            "the compile carried a note forward before any delivery had failed"
        );

        for (frontier_state, command, expected) in [
            (Frontier::default(), note_for("nowhere", "hello"), "no node"),
            (
                Frontier::default(),
                note_with("build", "nowhere to go", Deliver::Next, false),
                "reaches nobody whatever the run does",
            ),
            (
                frontier(&[("build", NodeStatus::Done)]),
                note_with("build", "too late", Deliver::Next, true),
                "it has settled done",
            ),
        ] {
            let message = compile(&mut graph, &frontier_state, &command)
                .unwrap_err()
                .to_string();
            assert!(message.contains(expected), "{message:?} lacks {expected:?}");
        }
    }

    /// A note no turn took is owed to the node's next dispatch, and replay puts
    /// it back exactly where the reconciler did.
    #[test]
    fn a_carried_note_replays_onto_the_node_and_a_taken_one_leaves_nothing() {
        let carried = Operation::NoteDelivered {
            node: "build".into(),
            addressee: crate::note::Addressee::Worker,
            text: "the fixture moved".parse().expect("a usable note"),
            criterion: None,
            reached: crate::note::Reached::Carried { reason: None },
            shown_to: Vec::new(),
            routed_to: Vec::new(),
            envelope: None,
            index: None,
            provenance: crate::provenance::Provenance::Manager,
            offer: None,
            undelivered: None,
        };
        let mut graph = graph_of(vec![agent("build", &[])]);
        apply(&mut graph, &carried);
        assert_eq!(
            graph.get("build").expect("build").context.as_deref(),
            Some("the fixture moved")
        );

        // And the other direction, which is what a one-sided implementation
        // would pass: a note a turn took is owed to no later dispatch.
        let taken = Operation::NoteDelivered {
            node: "build".into(),
            addressee: crate::note::Addressee::Worker,
            text: "the fixture moved".parse().expect("a usable note"),
            criterion: None,
            reached: crate::note::Reached::Worker { turn: None },
            shown_to: Vec::new(),
            routed_to: crate::note::Reached::Worker { turn: None }
                .routed_to()
                .to_vec(),
            envelope: None,
            index: None,
            provenance: crate::provenance::Provenance::Manager,
            offer: None,
            undelivered: None,
        };
        let mut untouched = graph_of(vec![agent("build", &[])]);
        apply(&mut untouched, &taken);
        assert_eq!(
            untouched.get("build").expect("build").context,
            None,
            "a note a running turn read was also queued for the next dispatch"
        );
    }

    /// A run store written by the removed `context` op still folds: the record
    /// says nothing about delivery, and the only thing those records ever did is
    /// what an absent value must mean.
    #[test]
    fn a_context_operation_from_before_this_field_replays_as_deferred() {
        let operation: Operation = serde_json::from_value(serde_json::json!({
            "kind": "context-added",
            "node": "build",
            "note": "the fixture moved",
        }))
        .expect("an operation without a delivery still parses");
        let mut graph = graph_of(vec![agent("build", &[])]);
        apply(&mut graph, &operation);
        assert_eq!(
            graph.get("build").expect("build").context.as_deref(),
            Some("the fixture moved"),
            "an older record stopped attaching its note"
        );
    }

    /// An amendment becomes part of the node's effective task, and a second one
    /// **replaces** the first rather than joining it.
    #[test]
    fn amend_binds_the_node_and_a_second_amendment_replaces_the_first() {
        let mut graph = graph_of(vec![agent("build", &[])]);
        let amend = |text: &str| Command::Amend {
            id: "build".into(),
            text: text.into(),
        };

        let first = compile(
            &mut graph,
            &Frontier::default(),
            &amend("leave the comments"),
        )
        .expect("a live node takes an amendment");
        assert_eq!(
            graph.get("build").expect("build").amendment.as_deref(),
            Some("leave the comments")
        );
        assert!(
            graph
                .get("build")
                .expect("build")
                .rendered_task()
                .contains("leave the comments"),
            "the amendment is not part of the effective task"
        );
        assert!(
            matches!(&first[0], Operation::TaskAmended { node, text, .. }
                if node == "build" && text == "leave the comments"),
            "{first:?}"
        );

        let second = compile(
            &mut graph,
            &frontier(&[("build", NodeStatus::Running)]),
            &amend("restore the comments after all"),
        )
        .expect("a running node takes one too");
        let effective = graph.get("build").expect("build").rendered_task();
        assert!(
            effective.contains("restore the comments after all"),
            "{effective}"
        );
        assert!(
            !effective.contains("leave the comments"),
            "the replaced ruling is still binding the judge beside its own correction: {effective}"
        );

        // Replay reconstructs the amended task without re-judging either one.
        let mut replayed = graph_of(vec![agent("build", &[])]);
        for operation in first.iter().chain(second.iter()) {
            apply(&mut replayed, operation);
        }
        assert_eq!(
            replayed.get("build").expect("build").amendment.as_deref(),
            Some("restore the comments after all")
        );
    }

    /// The three ways an amendment reaches nobody, each refused by the one it
    /// was — and none of them touching the graph.
    #[test]
    fn amend_refuses_an_unknown_node_a_settled_one_and_a_blank_ruling() {
        let mut graph = graph_of(vec![agent("build", &[])]);
        let before = graph.clone();
        for (frontier_state, id, text, expected) in [
            (
                Frontier::default(),
                "nowhere",
                "a ruling",
                "no node 'nowhere'",
            ),
            (
                frontier(&[("build", NodeStatus::Done)]),
                "build",
                "a ruling",
                "settled done",
            ),
            (Frontier::default(), "build", "   \n", "cannot be blank"),
        ] {
            let message = compile(
                &mut graph,
                &frontier_state,
                &Command::Amend {
                    id: id.into(),
                    text: text.into(),
                },
            )
            .unwrap_err()
            .to_string();
            assert!(message.contains(expected), "{message:?} lacks {expected:?}");
        }
        assert_eq!(graph, before, "a refused amendment changed the graph");
    }

    /// A scratch directory of this test process's own, for the validator
    /// programs the journeys below run.
    ///
    /// Gated with the programs it holds: every caller is one of the `cfg(unix)`
    /// journeys below, so on Windows this is dead code and `-D warnings` says so.
    #[cfg(unix)]
    fn scratch(name: &str) -> std::path::PathBuf {
        let dir =
            std::env::temp_dir().join(format!("onepipeline-edits-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("a scratch root");
        dir
    }

    /// One validator program, created runnable — and spawnable the moment this
    /// returns, whatever else this process is spawning.
    ///
    /// A real executable rather than a double: what the hook promises is that a
    /// command the host names is *run*, so a stand-in for running it would prove
    /// nothing. Unix-only because the program is a shell script; the two
    /// platform-independent halves — a launch that names no validator, and one
    /// whose validator cannot be started — are tested without one.
    ///
    /// Made through the suite's one shared [`onepipeline_testfakes::executable`],
    /// which says why a program written in this process would not be.
    #[cfg(unix)]
    fn validator(dir: &std::path::Path, name: &str, body: &str) -> String {
        let path = dir.join(name);
        onepipeline_testfakes::executable(&path, format!("#!/bin/sh\n{body}"));
        path.to_string_lossy().into_owned()
    }

    /// The path [`validator`] returns starts the moment it is returned, while
    /// other threads of this process spawn as fast as they can — held under that
    /// load rather than by inspection. This is the stress test of the shared
    /// helper every test's executable fixture is made by: the in-process write it
    /// replaced failed it with `Text file busy` seventeen programs in.
    #[test]
    #[cfg(unix)]
    fn a_validator_just_written_is_spawnable_under_concurrent_forks() {
        use std::sync::atomic::{AtomicBool, Ordering};
        use std::sync::Arc;

        let dir = scratch("spawnable");
        let stop = Arc::new(AtomicBool::new(false));
        let forking: Vec<_> = (0..4)
            .map(|_| {
                let stop = Arc::clone(&stop);
                std::thread::spawn(move || {
                    let mut forked = 0u64;
                    while !stop.load(Ordering::Relaxed) {
                        let _ = std::process::Command::new("true")
                            .stdin(std::process::Stdio::null())
                            .stdout(std::process::Stdio::null())
                            .stderr(std::process::Stdio::null())
                            .status();
                        forked += 1;
                    }
                    forked
                })
            })
            .collect();

        const PROGRAMS: u64 = 200;
        let node = agent("fresh", &[]);
        let command = Command::Add { node: node.clone() };
        for nth in 0..PROGRAMS {
            let accept = validator(&dir, &format!("accept-{nth}.sh"), "exit 0\n");
            offer_to_validator(Some(&accept), &command, &node).unwrap_or_else(|error| {
                panic!("the validator written {nth} programs in could not be run: {error}")
            });
        }

        stop.store(true, Ordering::Relaxed);
        let forked: u64 = forking
            .into_iter()
            .map(|thread| thread.join().expect("a forking thread ends"))
            .sum();
        assert!(
            forked >= PROGRAMS,
            "only {forked} processes were spawned beside the validators, so they were not \
             written under concurrent forks"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A frontier judging edits under one named validator.
    fn validated_by(command: &str) -> Frontier {
        Frontier {
            node_validator: Some(command.to_string()),
            ..Frontier::default()
        }
    }

    /// The four ops that put unchecked task prose in front of a dispatch are the
    /// four the validator sees, and nothing else is.
    ///
    /// Both directions, because each is a way the guard fails silently: an op
    /// that reaches no validator is the hole this hook exists to close, and an
    /// op that reaches one it has no opinion about — a requeue raising a turn
    /// budget — spends a subprocess to be told nothing.
    #[test]
    #[cfg(unix)]
    fn every_op_that_introduces_or_changes_a_task_is_offered_to_the_validator() {
        let dir = scratch("offered");
        let seen = dir.join("seen.jsonl");
        let accept = validator(
            &dir,
            "accept.sh",
            &format!("cat >> {0}\nprintf '\\n' >> {0}\nexit 0\n", seen.display()),
        );
        let frontier_state = Frontier {
            recorded: [("build".to_string(), NodeStatus::Failed)]
                .into_iter()
                .collect(),
            ..validated_by(&accept)
        };

        let mut graph = graph_of(vec![agent("build", &[]), agent("docs", &[])]);
        for command in [
            Command::Add {
                node: agent("fresh", &[]),
            },
            Command::Retry {
                id: "build".into(),
                node: agent("build-2", &[]),
            },
            Command::Amend {
                id: "docs".into(),
                text: "the ruling".into(),
            },
            Command::Cancel {
                id: "docs".into(),
                reason: None,
            },
            // Offered: this requeue's amendment rewrites the task.
            Command::Requeue {
                id: "docs".into(),
                amend: Some(
                    serde_json::json!({"task": "## What\nsomething else\n\n## Acceptance criteria\n- it is done."})
                        .as_object()
                        .expect("an object")
                        .clone(),
                ),
            },
            Command::Cancel {
                id: "fresh".into(),
                reason: None,
            },
            // Not offered: this one raises a turn budget, which changes nothing
            // a dispatch is asked to do — and neither does a cancel or a note.
            Command::Requeue {
                id: "fresh".into(),
                amend: Some(
                    serde_json::json!({"max_turns": 32})
                        .as_object()
                        .expect("an object")
                        .clone(),
                ),
            },
            note_for("docs", "a note"),
        ] {
            compile(&mut graph, &frontier_state, &command)
                .unwrap_or_else(|e| panic!("the accepting validator refused {command:?}: {e}"));
        }

        let offered: Vec<String> = std::fs::read_to_string(&seen)
            .expect("the validator recorded what it was given")
            .lines()
            .filter(|line| !line.trim().is_empty())
            .map(|line| {
                let node: Node = serde_json::from_str(line)
                    .unwrap_or_else(|e| panic!("the node crossed as a plan node: {e} in {line}"));
                node.id
            })
            .collect();
        assert_eq!(
            offered,
            vec!["fresh", "build-2", "docs", "docs"],
            "the validator was offered the wrong edits"
        );

        // And what crossed is the node the edit *produced*, amendment and all —
        // so a host checking a node's bar is checking the bar it will be judged
        // against.
        let amended: Node = serde_json::from_str(
            std::fs::read_to_string(&seen)
                .expect("readable")
                .lines()
                .filter(|line| !line.trim().is_empty())
                .nth(2)
                .expect("the amend's own offering, third of the four"),
        )
        .expect("it parses");
        assert_eq!(amended.amendment.as_deref(), Some("the ruling"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A validator's stderr is external input: bounded on the way in, and stripped
    /// of the control characters that would otherwise reach a terminal, a
    /// planner's queue, and the journal.
    #[test]
    #[cfg(unix)]
    fn a_validators_stderr_is_bounded_and_stripped_before_it_becomes_a_refusal() {
        let dir = scratch("loud");
        // An escape sequence, then far more output than any payload this crate
        // writes may carry.
        let loud = validator(
            &dir,
            "loud.sh",
            "cat > /dev/null\n\
             printf '\\033[31mrule 3\\033[0m failed\\n' >&2\n\
             head -c 100000 /dev/zero | tr '\\0' 'x' >&2\n\
             exit 1\n",
        );
        let mut graph = graph_of(vec![agent("build", &[])]);
        let refusal = compile(
            &mut graph,
            &validated_by(&loud),
            &Command::Add {
                node: agent("fresh", &[]),
            },
        )
        .expect_err("the validator refused it")
        .to_string();

        assert!(refusal.contains("rule 3"), "the words were lost: {refusal}");
        assert!(
            !refusal.contains('\u{1b}') && !refusal.contains('\n'),
            "a validator wrote control characters into a refusal: {refusal:?}"
        );
        assert!(
            refusal.len() <= MAX_HOOK_STDERR + 200,
            "an unbounded validator wrote {} bytes into a refusal",
            refusal.len()
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A validator that refuses is answered with its own words, and the graph is
    /// left exactly as it was.
    #[test]
    #[cfg(unix)]
    fn an_edit_the_validator_refuses_carries_its_own_words_and_changes_nothing() {
        let dir = scratch("refused");
        let refuse = validator(
            &dir,
            "refuse.sh",
            "cat > /dev/null\n\
             echo \"acceptance criterion 3 names a procedure, not a property\" >&2\n\
             exit 1\n",
        );
        let mut graph = graph_of(vec![agent("build", &[])]);
        let before = graph.clone();
        let refusal = compile(
            &mut graph,
            &validated_by(&refuse),
            &Command::Add {
                node: agent("fresh", &[]),
            },
        )
        .expect_err("the validator refused it")
        .to_string();
        assert!(
            refusal.contains("acceptance criterion 3 names a procedure, not a property"),
            "the refusal does not carry the validator's own words: {refusal}"
        );
        assert!(refusal.contains("fresh"), "{refusal}");
        assert_eq!(graph, before, "a refused edit reached the graph");

        // A validator that refuses without saying anything is still not silent:
        // it exits without reading its input, and the refusal names the status
        // so somebody has something to look at.
        let silent = validator(&dir, "silent.sh", "exit 3\n");
        let said = compile(
            &mut graph,
            &validated_by(&silent),
            &Command::Add {
                node: agent("fresh", &[]),
            },
        )
        .expect_err("it refused")
        .to_string();
        assert!(said.contains("exited 3"), "{said}");
        assert_eq!(graph, before);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A launch that named no validator judges an edit exactly as it did before
    /// the hook existed, and one whose validator cannot be started refuses
    /// rather than letting the node through unchecked.
    #[test]
    fn no_validator_changes_nothing_and_an_unstartable_one_fails_closed() {
        let mut graph = graph_of(vec![agent("build", &[])]);
        compile(
            &mut graph,
            &Frontier::default(),
            &Command::Add {
                node: agent("fresh", &[]),
            },
        )
        .expect("a launch that named no validator adds a node as it always did");
        assert!(graph.contains("fresh"));

        let before = graph.clone();
        let missing = std::env::temp_dir().join("onepipeline-no-such-node-validator");
        let refusal = compile(
            &mut graph,
            &validated_by(&missing.to_string_lossy()),
            &Command::Add {
                node: agent("second", &[]),
            },
        )
        .expect_err("a validator that cannot be started refuses the edit")
        .to_string();
        assert!(
            refusal.contains("could not be run") && refusal.contains("checked by nothing"),
            "{refusal}"
        );
        assert_eq!(graph, before, "an unchecked node reached the graph");
    }

    /// The whole envelope reaches the reviewer as one document: every node it
    /// introduces or changes with the op that produced it, the plan they are
    /// being edited into, and the run's goal.
    ///
    /// The document is what this hook exists for — a per-node check cannot see
    /// two added nodes that duplicate each other, the edges between them, or
    /// whether the edited graph still delivers the goal — so what crosses the
    /// stdin is asserted rather than assumed.
    #[test]
    #[cfg(unix)]
    fn the_reviewer_is_handed_every_changed_node_the_edited_plan_and_the_goal() {
        let dir = scratch("reviewed");
        let seen = dir.join("envelope.json");
        let reviewer = validator(
            &dir,
            "review.sh",
            &format!("tee {}\nexit 0\n", seen.display()),
        );
        let launched_with = Plan {
            schema_version: PLAN_SCHEMA_VERSION,
            goal: Some(crate::plan::Goal {
                text: "ship the coverage floor".into(),
            }),
            name: Some("cover".into()),
            concurrency: 4,
            tasks: vec![agent("build", &[])],
            export_edges: Vec::new(),
        };
        let mut graph = Graph::from_plan(&launched_with);
        let commands = vec![
            Command::Add {
                node: agent("fresh", &["build"]),
            },
            Command::Amend {
                id: "build".into(),
                text: "the ruling".into(),
            },
            // Changes the plan without changing any node's definition, so it is
            // the plan below rather than a change of its own.
            Command::Cancel {
                id: "fresh".into(),
                reason: None,
            },
        ];
        for command in &commands {
            compile(&mut graph, &Frontier::default(), command).expect("each command compiles");
        }
        offer_envelope_to_reviewer(Some(&reviewer), &commands, &graph, Some(&launched_with))
            .expect("the reviewer accepted the envelope");

        let document: Value = serde_json::from_str(
            &std::fs::read_to_string(&seen).expect("the reviewer was handed a document"),
        )
        .expect("it is JSON");
        assert_eq!(
            document["goal"],
            serde_json::json!("ship the coverage floor")
        );
        assert_eq!(
            document["changes"]
                .as_array()
                .expect("the changes are a list")
                .iter()
                .map(|change| (
                    change["op"].as_str().expect("an op").to_string(),
                    change["node"]["id"].as_str().expect("a node").to_string()
                ))
                .collect::<Vec<_>>(),
            vec![
                ("add".to_string(), "fresh".to_string()),
                ("amend".to_string(), "build".to_string())
            ],
            "{document}"
        );
        // The whole node, not a summary of it: the prose is what a plan-quality
        // review reads.
        assert_eq!(
            document["changes"][0]["node"]["deps"],
            serde_json::json!(["build"])
        );
        assert_eq!(
            document["changes"][1]["node"]["amendment"],
            serde_json::json!("the ruling")
        );
        // And the plan as this envelope leaves it, carrying the launch's own
        // fields, so the reviewer sees the graph the run would converge on.
        assert_eq!(document["plan"]["name"], serde_json::json!("cover"));
        assert_eq!(
            document["plan"]["tasks"]
                .as_array()
                .expect("the plan carries its tasks")
                .iter()
                .map(|task| task["id"].as_str().expect("an id").to_string())
                .collect::<Vec<_>>(),
            vec!["build".to_string(), "fresh".to_string()],
            "{document}"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A reviewer that refuses turns the whole envelope away, in its own words,
    /// naming both the node it objected to and everything the envelope carried.
    #[test]
    #[cfg(unix)]
    fn a_refused_envelope_carries_the_reviewers_words_and_names_what_it_objected_to() {
        let dir = scratch("reviewer-refuses");
        let objection = "it repeats the contract seam node 'build' already owns";
        let reviewer = validator(
            &dir,
            "refuse.sh",
            &format!(
                "cat > /dev/null\nprintf '%s\\n%s\\n' \"{OBJECTION_PREFIX} fresh\" \
                 \"{objection}\" >&2\nexit 1\n"
            ),
        );
        let commands = vec![
            Command::Add {
                node: agent("fresh", &[]),
            },
            Command::Drop {
                id: "build".into(),
                dependents: Dependents::Detach,
                reason: None,
                close_change_request: false,
            },
        ];
        let graph = graph_of(vec![agent("fresh", &[])]);
        let refusal = offer_envelope_to_reviewer(Some(&reviewer), &commands, &graph, None)
            .expect_err("the reviewer refused the envelope")
            .to_string();
        assert!(
            refusal.contains(objection),
            "the words were lost: {refusal}"
        );
        assert!(
            refusal.contains("none of its edits were applied"),
            "{refusal}"
        );
        // The node it objected to, told apart from the other node the same
        // envelope carried: an envelope is no longer one command, so a reason
        // nobody can locate is one nobody can act on.
        assert!(
            refusal.contains("refused this envelope over node 'fresh',"),
            "{refusal}"
        );
        // And every op the envelope carried beside it, which is not the same
        // set as the one the reviewer turned down.
        assert!(
            refusal.contains("add 'fresh'") && refusal.contains("drop 'build'"),
            "{refusal}"
        );
        // The declaration is lifted out of the sentence rather than read back
        // into it.
        assert!(!refusal.contains(OBJECTION_PREFIX), "{refusal}");

        // A reviewer that says nothing is still an answer that has to be acted
        // on, so the status is reported rather than a blank reason.
        let silent = validator(&dir, "silent.sh", "cat > /dev/null\nexit 4\n");
        let said = offer_envelope_to_reviewer(Some(&silent), &commands, &graph, None)
            .expect_err("it refused")
            .to_string();
        assert!(said.contains("exited 4"), "{said}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// What a refusal says about the node the reviewer objected to, in every
    /// shape a reviewer can leave that question in.
    ///
    /// The three are different facts and a reader acts differently on each: a
    /// node this envelope changes is one to go and fix, a name it does not carry
    /// is the reviewer pointing somewhere else, and no declaration at all is a
    /// refusal whose target is unstated. Falling back to listing every node the
    /// envelope carried would tell a reader the first when the truth is the
    /// third, which is the failure the declaration exists to end.
    #[test]
    #[cfg(unix)]
    fn a_refusal_tells_a_declared_node_from_a_stray_name_and_from_no_declaration() {
        let dir = scratch("reviewer-objections");
        let commands = vec![
            Command::Add {
                node: agent("fresh", &[]),
            },
            Command::Drop {
                id: "build".into(),
                dependents: Dependents::Detach,
                reason: None,
                close_change_request: false,
            },
        ];
        let graph = graph_of(vec![agent("fresh", &[])]);
        for (which, declares, expected) in [
            (
                "nothing at all",
                vec![],
                "without declaring the node it objected to",
            ),
            (
                "only a blank declaration",
                vec![OBJECTION_PREFIX.to_string()],
                "without declaring the node it objected to",
            ),
            (
                "one node the envelope changes",
                vec![format!("{OBJECTION_PREFIX} fresh")],
                "over node 'fresh',",
            ),
            (
                // Declared as the reviewer wrote it: the prefix is matched
                // case-insensitively and the name is trimmed, because a host's
                // reviewer writes a sentence rather than a wire format.
                "two of them, its own way",
                vec![
                    "  Objection:   build  ".to_string(),
                    format!("{OBJECTION_PREFIX} fresh"),
                ],
                "over nodes 'build', 'fresh',",
            ),
            (
                "a name the envelope does not carry",
                vec![format!("{OBJECTION_PREFIX} ghost")],
                "over the name 'ghost', which no node this envelope changes goes by",
            ),
            (
                "one of each",
                vec![
                    format!("{OBJECTION_PREFIX} fresh"),
                    format!("{OBJECTION_PREFIX} ghost"),
                ],
                "over node 'fresh', and over the name 'ghost', which no node this envelope \
                 changes goes by",
            ),
        ] {
            let lines = declares
                .iter()
                .map(|line| format!("printf '%s\\n' \"{line}\" >&2\n"))
                .collect::<String>();
            let reviewer = validator(
                &dir,
                &format!("refuse-{}.sh", which.replace(' ', "-")),
                &format!("cat > /dev/null\n{lines}printf 'the seam is wrong\\n' >&2\nexit 1\n"),
            );
            let refusal = offer_envelope_to_reviewer(Some(&reviewer), &commands, &graph, None)
                .expect_err("the reviewer refused the envelope")
                .to_string();
            assert!(
                refusal.contains(expected),
                "a reviewer declaring {which} was reported as {refusal}"
            );
            // Its own sentence survives every shape of declaration, and no
            // declaration is read back into it.
            assert!(refusal.contains("the seam is wrong"), "{refusal}");
            assert!(
                !refusal.to_lowercase().contains(OBJECTION_PREFIX),
                "{refusal}"
            );
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A launch that named no reviewer is exactly the launch it was before this
    /// hook existed, and one whose reviewer cannot be started refuses the
    /// envelope rather than letting it through unreviewed.
    #[test]
    fn no_reviewer_changes_nothing_and_an_unstartable_one_fails_closed() {
        let commands = vec![Command::Add {
            node: agent("fresh", &[]),
        }];
        let graph = graph_of(vec![agent("fresh", &[])]);
        for named in [None, Some("   ")] {
            offer_envelope_to_reviewer(named, &commands, &graph, None)
                .expect("a launch that named no reviewer commits the envelope as it always did");
        }

        let missing = std::env::temp_dir().join("onepipeline-no-such-envelope-reviewer");
        let refusal =
            offer_envelope_to_reviewer(Some(&missing.to_string_lossy()), &commands, &graph, None)
                .expect_err("a reviewer that cannot be started refuses the envelope")
                .to_string();
        assert!(
            refusal.contains("could not be run") && refusal.contains("reviewed by nothing"),
            "{refusal}"
        );
    }

    #[test]
    fn complete_journals_a_reason_without_touching_the_graph() {
        let mut graph = graph_of(vec![agent("a", &[])]);
        let before = graph.clone();
        let operations = compile(
            &mut graph,
            &Frontier::default(),
            &Command::Complete {
                reason: "publication verified".into(),
            },
        )
        .expect("complete is always legal");
        assert_eq!(graph, before);
        assert!(matches!(
            &operations[0],
            Operation::CompletionRequested { reason } if reason == "publication verified"
        ));
    }

    #[test]
    fn every_compiled_operation_replays_onto_the_same_graph() {
        let mut live = graph_of(vec![agent("a", &[]), agent("b", &["a"])]);
        let mut replayed = live.clone();
        let frontier_state = frontier(&[("a", NodeStatus::Failed)]);

        for command in [
            Command::Add {
                node: agent("c", &["a"]),
            },
            note_for("b", "a note"),
            Command::Retry {
                id: "a".into(),
                node: agent("a-2", &[]),
            },
            Command::Cancel {
                id: "c".into(),
                reason: None,
            },
            Command::Requeue {
                id: "c".into(),
                amend: None,
            },
            Command::Amend {
                id: "b".into(),
                text: "the ruling".into(),
            },
            Command::Drop {
                id: "c".into(),
                dependents: Dependents::Detach,
                reason: None,
                close_change_request: false,
            },
        ] {
            let operations =
                compile(&mut live, &frontier_state, &command).expect("each command is legal");
            for operation in &operations {
                apply(&mut replayed, operation);
            }
        }
        assert_eq!(replayed, live, "replay did not reconstruct the live graph");
    }

    #[test]
    fn replaying_an_operation_against_a_graph_that_lost_its_node_is_a_no_op() {
        let mut graph = graph_of(vec![agent("a", &[])]);
        for operation in [
            Operation::Reparent {
                consumes: Default::default(),
                node: "gone".into(),
                from: vec![],
                to: vec!["a".into()],
            },
            Operation::EdgeAdded {
                from: "a".into(),
                to: "gone".into(),
                target: None,
            },
            Operation::EdgeRemoved {
                from: "a".into(),
                to: "gone".into(),
            },
            Operation::NodeParked {
                node: "gone".into(),
                by: Author::planner(),
                reason: None,
            },
            Operation::TaskAmended {
                node: "gone".into(),
                text: "the ruling".into(),
                envelope: None,
                index: None,
                provenance: crate::provenance::Provenance::Manager,
            },
            Operation::NodeRequeued {
                node: "gone".into(),
                amend: None,
            },
            Operation::ContextAdded {
                node: "gone".into(),
                note: "n".into(),
                delivery: Delivery::Deferred,
            },
            Operation::HumanAttested {
                node: "gone".into(),
            },
            Operation::CompletionRequested { reason: "r".into() },
        ] {
            apply(&mut graph, &operation);
        }
        assert_eq!(graph.len(), 1);
    }

    /// `consumes` is keyed by **dependency node id**, so an edge a `retry`
    /// rewires takes the target keyed on it along.
    ///
    /// The shape this defect was found in: a lifecycle node whose `published`
    /// dependent consumes it at a named target, lost to a provider failure. Left
    /// behind, the dependent's key names a node its own `deps` no longer carry,
    /// `graph::validate_node` refuses the candidate graph, and the whole retry is
    /// rejected — which is a run nothing can move past, because the replacement's
    /// id necessarily differs from the superseded one.
    #[test]
    fn a_retry_rekeys_a_dependents_consumes_onto_the_replacement() {
        let engine = Node {
            repo: Some("owner/engine".into()),
            ..agent("engine-run-reading", &[])
        };
        let mut adopt = Node {
            adoption: Some(onevcs::Adoption::Published),
            ..agent("ao-adopt", &["engine-run-reading"])
        };
        adopt
            .consumes
            .insert("engine-run-reading".into(), target("crate"));
        // A second dependent that consumes nothing, so "nothing was defaulted"
        // is asserted on the same edit that rekeys.
        let plain = agent("audit", &["engine-run-reading"]);
        let mut graph = graph_of(vec![engine, adopt, plain]);
        let stated = targets_in(&graph);

        compile(
            &mut graph,
            &frontier(&[("engine-run-reading", NodeStatus::Failed)]),
            &Command::Retry {
                id: "engine-run-reading".into(),
                node: Node {
                    repo: Some("owner/engine".into()),
                    ..agent("engine-run-reading-2", &[])
                },
            },
        )
        .expect("a node another node consumes retries");

        let adopt = graph.get("ao-adopt").expect("the dependent survived");
        assert_eq!(adopt.deps, vec!["engine-run-reading-2".to_string()]);
        assert_eq!(
            adopt.consumes,
            BTreeMap::from([("engine-run-reading-2".to_string(), target("crate"))]),
            "the target did not follow the edge onto the replacement"
        );
        assert!(
            graph
                .get("audit")
                .expect("the other dependent")
                .consumes
                .is_empty(),
            "a dependent that stated no target was given one"
        );
        assert_eq!(
            targets_in(&graph)
                .into_iter()
                .map(|(_, _, target)| target)
                .collect::<BTreeSet<_>>(),
            stated
                .into_iter()
                .map(|(_, _, target)| target)
                .collect::<BTreeSet<_>>(),
            "the retry altered a release target, or invented one"
        );
    }

    /// A replacement that states no dependencies of its own inherits the
    /// superseded node's — and inherits its targets on the same condition, since
    /// a target is only meaningful beside the dep it keys on. One that states its
    /// own dependencies is answered with what it stated, targets included.
    #[test]
    fn a_replacement_inherits_the_consumes_it_inherits_deps_with() {
        let stated = |id: &str| {
            let mut node = agent(id, &["engine", "packager"]);
            node.consumes.insert("engine".into(), target("crate"));
            node.consumes.insert("packager".into(), target("wheel"));
            node
        };
        let base = || {
            graph_of(vec![
                agent("engine", &[]),
                agent("packager", &[]),
                stated("build"),
            ])
        };
        let failed = frontier(&[("build", NodeStatus::Failed)]);

        let mut graph = base();
        compile(
            &mut graph,
            &failed,
            &Command::Retry {
                id: "build".into(),
                node: agent("build-2", &[]),
            },
        )
        .expect("a replacement stating no deps inherits them");
        let inherited = graph.get("build-2").expect("the replacement");
        assert_eq!(
            inherited.deps,
            vec!["engine".to_string(), "packager".to_string()]
        );
        assert_eq!(inherited.consumes, stated("build").consumes);

        // And one that states its own is answered with what it stated: the
        // inheritance is a default, never an override.
        let mut graph = base();
        let mut own = agent("build-2", &["packager"]);
        own.consumes.insert("packager".into(), target("crate"));
        compile(
            &mut graph,
            &failed,
            &Command::Retry {
                id: "build".into(),
                node: own,
            },
        )
        .expect("a replacement stating its own deps keeps them");
        let stated_its_own = graph.get("build-2").expect("the replacement");
        assert_eq!(stated_its_own.deps, vec!["packager".to_string()]);
        assert_eq!(
            stated_its_own.consumes,
            BTreeMap::from([("packager".to_string(), target("crate"))]),
            "the replacement was given the superseded node's targets over its own"
        );
    }

    /// A replacement that names no `delivers` of its own inherits the superseded
    /// node's, on a condition of its own: one that restates its dependencies and
    /// says nothing about the tickets still delivers them. One that names its own
    /// tickets is answered with what it named.
    #[test]
    fn a_replacement_inherits_delivers_on_its_own_condition() {
        let delivering = |id: &str, deps: &[&str], tickets: &[&str]| {
            let mut node = agent(id, deps);
            node.delivers = tickets.iter().map(|t| (*t).to_string()).collect();
            node
        };
        let base = || {
            graph_of(vec![
                agent("engine", &[]),
                delivering("build", &["engine"], &["tickets:board/build"]),
            ])
        };
        let failed = frontier(&[("build", NodeStatus::Failed)]);

        // Restating `deps` does not switch the inheritance off.
        let mut graph = base();
        compile(
            &mut graph,
            &failed,
            &Command::Retry {
                id: "build".into(),
                node: agent("build-2", &["engine"]),
            },
        )
        .expect("a replacement stating no delivers inherits them");
        assert_eq!(
            graph.get("build-2").expect("the replacement").delivers,
            vec!["tickets:board/build".to_string()],
            "a replacement restating its deps lost the superseded node's delivers"
        );

        // One that names its own is answered with what it named.
        let mut graph = base();
        compile(
            &mut graph,
            &failed,
            &Command::Retry {
                id: "build".into(),
                node: delivering("build-2", &[], &["tickets:board/other"]),
            },
        )
        .expect("a replacement stating its own delivers keeps them");
        assert_eq!(
            graph.get("build-2").expect("the replacement").delivers,
            vec!["tickets:board/other".to_string()],
            "the replacement was given the superseded node's delivers over its own"
        );
    }

    /// A replacement names the branch it cuts for the same task the node it
    /// supersedes was read out of: it states no task record of its own, since a
    /// planner writes a node rather than reading one out of the store.
    #[test]
    fn a_replacement_inherits_the_task_record_it_does_not_state() {
        let record = crate::plan::TaskRecord {
            id: "tasks/build.md".into(),
            key: Some("ENG-7".into()),
            title: "Build it".into(),
            source: None,
            repositories: Vec::new(),
            priority: None,
        };
        let mut read = agent("build", &[]);
        read.task_record = Some(record.clone());
        let mut graph = graph_of(vec![read]);
        compile(
            &mut graph,
            &frontier(&[("build", NodeStatus::Failed)]),
            &Command::Retry {
                id: "build".into(),
                node: agent("build-2", &[]),
            },
        )
        .expect("a replacement is accepted");
        assert_eq!(
            graph.get("build-2").expect("the replacement").task_record,
            Some(record)
        );
    }

    /// A task record is the store's to fill, so an edit stating one is refused on
    /// every op that submits a node — rather than naming a branch for a task
    /// nobody read — and the graph is left as it was.
    #[test]
    fn an_edit_stating_a_task_record_is_refused_on_every_op_that_submits_a_node() {
        let stated = crate::plan::TaskRecord {
            id: "invented".into(),
            key: Some("ENG-999".into()),
            title: "Not this task".into(),
            source: None,
            repositories: Vec::new(),
            priority: None,
        };
        let claiming = |id: &str| {
            let mut node = agent(id, &[]);
            node.task_record = Some(stated.clone());
            node
        };
        let mut parked = agent("held", &[]);
        parked.parked = true;
        let mut graph = graph_of(vec![agent("build", &[]), parked]);
        let before = graph.clone();
        let mut amend = Map::new();
        amend.insert(
            "task_record".into(),
            serde_json::to_value(&stated).expect("a record serializes"),
        );

        for (op, command) in [
            (
                "add",
                Command::Add {
                    node: claiming("fresh"),
                },
            ),
            (
                "retry",
                Command::Retry {
                    id: "build".into(),
                    node: claiming("build-2"),
                },
            ),
            (
                "requeue",
                Command::Requeue {
                    id: "held".into(),
                    amend: Some(amend.clone()),
                },
            ),
        ] {
            let message = compile(
                &mut graph,
                &frontier(&[("build", NodeStatus::Failed)]),
                &command,
            )
            .expect_err("a stated task record is refused")
            .to_string();
            assert!(
                message.contains(&format!("{op}: node '"))
                    && message.contains("`task_record`")
                    && message.contains("never stated by an edit"),
                "{op}: {message}"
            );
            assert_eq!(graph, before, "{op} changed the graph it refused");
        }
    }

    /// Detaching takes the dependency away, so the target keyed on it names
    /// nothing and goes with it.
    #[test]
    fn dropping_a_consumed_node_takes_its_dependents_target_with_the_edge() {
        let mut consumer = agent("ship", &["engine", "packager"]);
        consumer.consumes.insert("engine".into(), target("crate"));
        consumer.consumes.insert("packager".into(), target("wheel"));
        let mut graph = graph_of(vec![agent("engine", &[]), agent("packager", &[]), consumer]);
        let stated = targets_in(&graph);

        compile(
            &mut graph,
            &Frontier::default(),
            &Command::Drop {
                id: "engine".into(),
                dependents: Dependents::Detach,
                reason: None,
                close_change_request: false,
            },
        )
        .expect("a node another node consumes detaches");

        let ship = graph.get("ship").expect("the dependent survived");
        assert_eq!(ship.deps, vec!["packager".to_string()]);
        assert_eq!(
            ship.consumes,
            BTreeMap::from([("packager".to_string(), target("wheel"))]),
            "the dropped dependency's target outlived the dependency"
        );
        assert!(
            targets_in(&graph).is_subset(&stated),
            "the drop invented or altered a release target"
        );
    }

    /// A reparent replaces `deps` wholesale, so it drops exactly the targets
    /// whose dep the new list no longer carries and leaves every other alone.
    #[test]
    fn reparenting_away_from_a_consumed_dep_drops_only_that_target() {
        let mut consumer = agent("ship", &["engine", "packager"]);
        consumer.consumes.insert("engine".into(), target("crate"));
        consumer.consumes.insert("packager".into(), target("wheel"));
        let mut graph = graph_of(vec![
            agent("engine", &[]),
            agent("packager", &[]),
            agent("docs", &[]),
            consumer,
        ]);
        let stated = targets_in(&graph);

        compile(
            &mut graph,
            &Frontier::default(),
            &Command::Reparent {
                consumes: Default::default(),
                id: "ship".into(),
                deps: vec!["packager".into(), "docs".into()],
            },
        )
        .expect("a node reparents away from a dep it consumes");

        let ship = graph.get("ship").expect("the reparented node");
        assert_eq!(ship.deps, vec!["packager".to_string(), "docs".to_string()]);
        assert_eq!(
            ship.consumes,
            BTreeMap::from([("packager".to_string(), target("wheel"))]),
            "the surviving dep's target moved, or the removed dep's target stayed"
        );
        assert!(
            targets_in(&graph).is_subset(&stated),
            "the reparent invented or altered a release target"
        );
    }

    /// This change removes the *cause* of `validate_node`'s refusal on three
    /// paths; it does not relax the rule, and it does not widen `requeue`.
    ///
    /// Both refusals are what stops a plan silently not applying a target its
    /// author wrote, and what keeps a rewiring recorded as the op that did it.
    #[test]
    fn neither_refusal_this_change_works_around_is_relaxed() {
        let mut orphaned = agent("ship", &["engine"]);
        orphaned.consumes.insert("packager".into(), target("crate"));
        let refusal = graph::validate_node(&orphaned)
            .expect_err("a target keyed on something that is not a dep is refused")
            .to_string();
        assert!(
            refusal.contains("`consumes` names 'packager'")
                && refusal.contains("not one of this node's deps"),
            "{refusal}"
        );

        let mut parked = agent("ship", &["engine"]);
        parked.parked = true;
        let mut graph = graph_of(vec![agent("engine", &[]), parked]);
        for key in ["id", "deps"] {
            let mut amend = Map::new();
            amend.insert(key.to_string(), Value::String("other".into()));
            let message = compile(
                &mut graph,
                &Frontier::default(),
                &Command::Requeue {
                    id: "ship".into(),
                    amend: Some(amend),
                },
            )
            .unwrap_err()
            .to_string();
            assert!(message.contains("cannot amend"), "{message}");
        }
    }

    /// A record written before `edge-added` carried a target replays exactly as
    /// the build that wrote it executed.
    ///
    /// A `reparent` records an `edge-removed` for **every** dep it had and an
    /// `edge-added` for every dep it now has, so a dep that survives is recorded
    /// as removed and re-added. An older build accepted such a reparent whenever
    /// the target it consumed a *surviving* dep at kept naming a dep — and wrote
    /// no target on the edge that brought it back. So the removal a replay
    /// performs cannot hang off `edge-removed`: it would drop a target that
    /// record has no way to restore.
    #[test]
    fn a_record_written_before_an_edge_carried_a_target_replays_unchanged() {
        let mut ship = agent("ship", &["engine", "packager"]);
        ship.consumes.insert("engine".into(), target("crate"));
        ship.consumes.insert("packager".into(), target("wheel"));
        let mut graph = graph_of(vec![
            agent("engine", &[]),
            agent("packager", &[]),
            agent("docs", &[]),
            ship,
        ]);

        // The operations an older build wrote for `reparent ship [packager,
        // docs]`: no `target` anywhere, because the field did not exist.
        for operation in [
            Operation::EdgeRemoved {
                from: "engine".into(),
                to: "ship".into(),
            },
            Operation::EdgeRemoved {
                from: "packager".into(),
                to: "ship".into(),
            },
            Operation::EdgeAdded {
                from: "packager".into(),
                to: "ship".into(),
                target: None,
            },
            Operation::EdgeAdded {
                from: "docs".into(),
                to: "ship".into(),
                target: None,
            },
            Operation::Reparent {
                consumes: Default::default(),
                node: "ship".into(),
                from: vec!["engine".into(), "packager".into()],
                to: vec!["packager".into(), "docs".into()],
            },
        ] {
            apply(&mut graph, &operation);
        }

        let ship = graph.get("ship").expect("the reparented node");
        assert_eq!(ship.deps, vec!["packager".to_string(), "docs".to_string()]);
        assert_eq!(
            ship.consumes,
            BTreeMap::from([("packager".to_string(), target("wheel"))]),
            "replaying an older record lost a target it has no way to restore"
        );

        // The same for the other two ops that move `deps`. An older build
        // accepted these only where no surviving node consumed what left, so a
        // target it did carry is one keyed on a dependency neither edit touched —
        // and it survives both, exactly as it did before this field existed.
        for operation in [
            Operation::EdgeRemoved {
                from: "docs".into(),
                to: "ship".into(),
            },
            Operation::NodeDropped {
                node: "docs".into(),
                dependents: Dependents::Detach,
            },
            Operation::EdgeRemoved {
                from: "packager".into(),
                to: "ship".into(),
            },
            Operation::EdgeAdded {
                from: "packager-2".into(),
                to: "ship".into(),
                target: None,
            },
            Operation::NodeDropped {
                node: "packager".into(),
                dependents: Dependents::Detach,
            },
        ] {
            apply(&mut graph, &operation);
        }
        let ship = graph.get("ship").expect("the node both edits moved");
        assert_eq!(ship.deps, vec!["packager-2".to_string()]);
        assert!(
            ship.consumes.is_empty(),
            "replaying older records left a target keyed on a node that has gone: {:?}",
            ship.consumes
        );
    }

    #[test]
    fn an_added_edge_is_not_duplicated_on_replay() {
        let mut graph = graph_of(vec![agent("a", &[]), agent("b", &["a"])]);
        apply(
            &mut graph,
            &Operation::EdgeAdded {
                from: "a".into(),
                to: "b".into(),
                target: None,
            },
        );
        assert_eq!(graph.get("b").expect("b").deps, vec!["a".to_string()]);
    }

    /// A lifecycle node of the rework journeys: a repository, and a title.
    fn drafted(id: &str, deps: &[&str]) -> Node {
        Node {
            repo: Some("service".into()),
            title: Some(format!("feat({id}): add {id}")),
            ..agent(id, deps)
        }
    }

    /// A run of `a ← b ← c` with `a` and `b` settled `done` and unlanded on their own
    /// branches, as a rework finds one.
    fn reworkable() -> (Graph, Frontier) {
        let graph = graph_of(vec![
            drafted("a", &[]),
            drafted("b", &["a"]),
            drafted("c", &["b"]),
        ]);
        let mut frontier = frontier(&[
            ("a", NodeStatus::Done),
            ("b", NodeStatus::Done),
            ("c", NodeStatus::Done),
        ]);
        for id in ["a", "b", "c"] {
            frontier
                .landings
                .insert(id.into(), crate::graph::Landing::Unlanded);
            frontier.branches.insert(id.into(), format!("me/{id}"));
            frontier
                .change_urls
                .insert(id.into(), format!("https://github.com/o/r/pull/{id}"));
        }
        (graph, frontier)
    }

    const REASON: &str = "the reviewer asked for a retry";
    const INSTRUCTION: &str = "replace the cache with a retry";

    fn rework_of(id: &str) -> Command {
        rework_stating(id, REASON, INSTRUCTION, None, None)
    }

    fn rework_stating(
        id: &str,
        reason: &str,
        instruction: &str,
        title: Option<&str>,
        replacement: Option<&str>,
    ) -> Command {
        Command::Rework {
            id: id.into(),
            reason: reason.into(),
            instruction: instruction.into(),
            comments: vec![crate::channel::ReworkComment {
                id: "c1".into(),
                url: "https://github.com/o/r/pull/1#discussion_r1".into(),
            }],
            title: title.map(str::to_owned),
            replacement: replacement.map(str::to_owned),
        }
    }

    /// The refusal `command` is answered with over the reworkable run, and that
    /// nothing of the graph moved.
    fn refused_over(graph: &Graph, frontier: &Frontier, command: &Command) -> String {
        let mut candidate = graph.clone();
        match compile(&mut candidate, frontier, command) {
            Err(Error::Refused(why)) => {
                assert_eq!(
                    candidate.ids().collect::<Vec<_>>(),
                    graph.ids().collect::<Vec<_>>(),
                    "a refused edit moved the graph"
                );
                why
            }
            other => panic!("{command:?} was not refused: {other:?}"),
        }
    }

    #[test]
    fn a_rework_supersedes_the_node_on_its_branch_and_keeps_its_dependents_done() {
        let (mut graph, frontier) = reworkable();
        {
            let a = graph.get_mut("a").expect("a");
            a.amendment = Some("the manager's ruling".into());
            a.context = Some("a carried note".into());
        }
        let original = graph.get("a").cloned().expect("a");
        let operations = compile(&mut graph, &frontier, &rework_of("a")).expect("accepted");
        assert_eq!(
            operations[0],
            Operation::ReworkRequested {
                node: "a".into(),
                replacement: "a-rework-1".into(),
                reason: "the reviewer asked for a retry".into(),
                instruction: "replace the cache with a retry".into(),
                comments: vec![crate::channel::ReworkComment {
                    id: "c1".into(),
                    url: "https://github.com/o/r/pull/1#discussion_r1".into(),
                }],
                title: None,
            }
        );
        assert!(!graph.contains("a"), "the reworked node left the graph");
        let replacement = graph.get("a-rework-1").expect("the replacement");
        assert_eq!(replacement.branch.as_deref(), Some("me/a"));
        assert_eq!(replacement.title.as_deref(), Some("feat(a): add a"));
        // The replacement keeps the approved task, amendment and note: the rework's
        // section is composed at dispatch, never stored.
        assert_eq!(replacement.task, original.task);
        assert_eq!(replacement.amendment, original.amendment);
        assert_eq!(replacement.context, original.context);
        let section = rework_section(
            "the reviewer asked for a retry",
            "replace the cache with a retry",
            &[crate::channel::ReworkComment {
                id: "c1".into(),
                url: "https://github.com/o/r/pull/1#discussion_r1".into(),
            }],
        );
        assert!(section.starts_with("## Rework\n"), "{section}");
        assert!(
            section.contains("Instruction: replace the cache with a retry"),
            "{section}"
        );
        assert!(
            section.contains("- https://github.com/o/r/pull/1#discussion_r1"),
            "{section}"
        );
        assert_eq!(graph.get("b").expect("b").deps, ["a-rework-1"]);
        // Nothing resets the dependents: no operation names them but their edges.
        assert!(!operations
            .iter()
            .any(|operation| matches!(operation, Operation::RetryRequested { .. })));

        // The next rework of the same lineage is numbered past the first, and a
        // stated title and replacement id are taken as stated.
        let mut frontier = frontier.clone();
        frontier.superseded.insert("a".into(), "a-rework-1".into());
        frontier
            .recorded
            .insert("a-rework-1".into(), NodeStatus::Done);
        frontier.branches.insert("a-rework-1".into(), "me/a".into());
        let again = compile(&mut graph, &frontier, &rework_of("a-rework-1")).expect("accepted");
        assert!(matches!(
            &again[0],
            Operation::ReworkRequested { replacement, .. } if replacement == "a-rework-2"
        ));
        let stated = rework_stating(
            "b",
            REASON,
            INSTRUCTION,
            Some("fix(a): retry instead of caching"),
            Some("a-again"),
        );
        compile(&mut graph, &frontier, &stated).expect("accepted");
        let again = graph.get("a-again").expect("the stated id");
        assert_eq!(
            again.title.as_deref(),
            Some("fix(a): retry instead of caching")
        );
    }

    #[test]
    fn a_rework_of_an_unknown_node_is_refused() {
        let (graph, frontier) = reworkable();
        let why = refused_over(&graph, &frontier, &rework_of("nope"));
        assert!(why.contains("no node 'nope'"), "{why}");
    }

    #[test]
    fn a_rework_of_a_node_that_is_not_done_is_refused() {
        let (graph, mut frontier) = reworkable();
        frontier.recorded.insert("a".into(), NodeStatus::Failed);
        let why = refused_over(&graph, &frontier, &rework_of("a"));
        assert!(why.contains("is failed, not done"), "{why}");
        frontier.recorded.remove("a");
        let why = refused_over(&graph, &frontier, &rework_of("a"));
        assert!(why.contains("is not started, not done"), "{why}");
    }

    #[test]
    fn a_rework_of_a_node_that_is_not_a_lifecycle_node_is_refused() {
        let graph = graph_of(vec![agent("plain", &[])]);
        let frontier = frontier(&[("plain", NodeStatus::Done)]);
        let why = refused_over(&graph, &frontier, &rework_of("plain"));
        assert!(why.contains("is not a lifecycle node"), "{why}");
    }

    #[test]
    fn a_rework_of_a_landed_node_is_refused_naming_add() {
        let (graph, mut frontier) = reworkable();
        frontier
            .landings
            .insert("a".into(), crate::graph::Landing::Landed);
        let why = refused_over(&graph, &frontier, &rework_of("a"));
        assert!(why.contains("landed") && why.contains("`add`"), "{why}");
    }

    #[test]
    fn a_rework_of_a_node_with_no_recorded_branch_is_refused() {
        let (graph, mut frontier) = reworkable();
        frontier.branches.remove("a");
        let why = refused_over(&graph, &frontier, &rework_of("a"));
        assert!(why.contains("has no branch on the run's record"), "{why}");
    }

    #[test]
    fn a_rework_while_its_node_lineage_or_a_draft_above_it_is_in_flight_is_refused() {
        let (graph, frontier) = reworkable();
        let mut dispatched = frontier.clone();
        dispatched
            .in_flight
            .insert("a".into(), LiveDispatch::default());
        let why = refused_over(&graph, &dispatched, &rework_of("a"));
        assert!(why.contains("node 'a' has a dispatch in flight"), "{why}");

        let mut above = frontier.clone();
        above.restacking.insert("c".into());
        let why = refused_over(&graph, &above, &rework_of("a"));
        assert!(
            why.contains("the draft stacked above it 'c' is being restacked"),
            "{why}"
        );

        let mut lineage = frontier.clone();
        lineage.superseded.insert("a-old".into(), "a".into());
        lineage
            .in_flight
            .insert("a-old".into(), LiveDispatch::default());
        let why = refused_over(&graph, &lineage, &rework_of("a"));
        assert!(why.contains("its lineage's node 'a-old'"), "{why}");
    }

    #[test]
    fn a_rework_with_a_blank_reason_or_instruction_is_refused() {
        let (graph, frontier) = reworkable();
        let blank_reason = rework_stating("a", "  ", INSTRUCTION, None, None);
        let why = refused_over(&graph, &frontier, &blank_reason);
        assert!(why.contains("the reason cannot be blank"), "{why}");
        let blank_instruction = rework_stating("a", REASON, "\n", None, None);
        let why = refused_over(&graph, &frontier, &blank_instruction);
        assert!(why.contains("the instruction cannot be blank"), "{why}");
    }

    #[test]
    fn a_rework_stating_a_title_the_title_rule_refuses_is_refused() {
        let (graph, frontier) = reworkable();
        for title in [
            "make the reader retry".to_owned(),
            format!("feat: {}", "x".repeat(130)),
            "Feat(cache): shout".to_owned(),
            "feat(): empty scope".to_owned(),
            "feat(cache): ".to_owned(),
            "fix: one line\nand another".to_owned(),
            "fix(a\tb): tabbed".to_owned(),
        ] {
            let command = rework_stating("a", REASON, INSTRUCTION, Some(&title), None);
            let why = refused_over(&graph, &frontier, &command);
            assert!(why.contains("the title"), "{title}: {why}");
        }
    }

    #[test]
    fn a_rework_naming_an_existing_replacement_id_is_refused() {
        let (graph, frontier) = reworkable();
        for taken in ["b", "a"] {
            let command = rework_stating("a", REASON, INSTRUCTION, None, Some(taken));
            let why = refused_over(&graph, &frontier, &command);
            assert!(
                why.contains(&format!("replacement id '{taken}' must be new")),
                "{why}"
            );
        }
    }

    fn retitle_of(id: &str, title: &str, reason: &str) -> Command {
        Command::Retitle {
            id: id.into(),
            title: title.into(),
            reason: reason.into(),
        }
    }

    #[test]
    fn a_retitle_moves_the_node_s_title_and_leaves_what_it_replaced_to_the_write() {
        let (mut graph, frontier) = reworkable();
        let operations = compile(
            &mut graph,
            &frontier,
            &retitle_of("b", "fix(b): say what b does", "the drafter could not"),
        )
        .expect("accepted");
        assert_eq!(
            operations,
            [Operation::Retitled {
                node: "b".into(),
                from: None,
                to: "fix(b): say what b does".into(),
                reason: "the drafter could not".into(),
            }]
        );
        assert_eq!(
            graph.get("b").and_then(|b| b.title.as_deref()),
            Some("fix(b): say what b does")
        );
    }

    #[test]
    fn a_retitle_is_refused_for_each_case_it_names() {
        let (graph, frontier) = reworkable();
        let why = refused_over(&graph, &frontier, &retitle_of("nope", "fix: x", "why"));
        assert!(why.contains("no node 'nope'"), "{why}");

        let plain = graph_of(vec![agent("plain", &[])]);
        let why = refused_over(&plain, &frontier, &retitle_of("plain", "fix: x", "why"));
        assert!(why.contains("is not a lifecycle node"), "{why}");

        let mut closed = frontier.clone();
        closed.change_urls.remove("a");
        let why = refused_over(&graph, &closed, &retitle_of("a", "fix: x", "why"));
        assert!(why.contains("has no open change request"), "{why}");
        let mut landed = frontier.clone();
        landed
            .landings
            .insert("a".into(), crate::graph::Landing::Landed);
        let why = refused_over(&graph, &landed, &retitle_of("a", "fix: x", "why"));
        assert!(why.contains("has no open change request"), "{why}");

        let why = refused_over(&graph, &frontier, &retitle_of("a", "no type here", "why"));
        assert!(why.contains("Conventional Commit"), "{why}");
        let why = refused_over(&graph, &frontier, &retitle_of("a", "fix: x", " "));
        assert!(why.contains("the reason cannot be blank"), "{why}");
    }

    /// With no change request on the run's record, a node whose publication is still
    /// ahead — not started, running, failed or cancelled — is retitled on the graph, and
    /// one settled `done`, superseded, or landed is refused as one with nothing open.
    #[test]
    fn a_retitle_with_no_change_request_on_record_is_judged_by_the_publication_ahead() {
        let (graph, mut frontier) = reworkable();
        frontier.change_urls.clear();
        frontier.landings.clear();
        for status in [
            None,
            Some(NodeStatus::Running),
            Some(NodeStatus::Failed),
            Some(NodeStatus::Cancelled),
        ] {
            let mut ahead = frontier.clone();
            match status {
                Some(status) => ahead.recorded.insert("a".into(), status),
                None => ahead.recorded.remove("a"),
            };
            let mut retitled = graph.clone();
            compile(
                &mut retitled,
                &ahead,
                &retitle_of("a", "fix(a): say what a does", "its scope narrowed"),
            )
            .unwrap_or_else(|why| panic!("{status:?}: {why:?}"));
            assert_eq!(
                retitled.get("a").and_then(|a| a.title.as_deref()),
                Some("fix(a): say what a does"),
                "{status:?}"
            );
        }

        let why = refused_over(&graph, &frontier, &retitle_of("a", "fix: x", "why"));
        assert!(why.contains("has no open change request"), "{why}");
        let mut superseded = frontier.clone();
        superseded.recorded.insert("a".into(), NodeStatus::Failed);
        superseded.superseded.insert("a".into(), "a-retry-1".into());
        let why = refused_over(&graph, &superseded, &retitle_of("a", "fix: x", "why"));
        assert!(why.contains("has no open change request"), "{why}");
        let mut landed = frontier.clone();
        landed.recorded.insert("a".into(), NodeStatus::Running);
        landed
            .landings
            .insert("a".into(), crate::graph::Landing::Landed);
        let why = refused_over(&graph, &landed, &retitle_of("a", "fix: x", "why"));
        assert!(why.contains("has no open change request"), "{why}");
    }

    /// Entry 121's block, read out of the divergence record.
    fn entry_121() -> serde_json::Value {
        let record = include_str!("../docs/contract-divergences.md");
        let entry = record
            .split("\n## ")
            .find(|entry| entry.starts_with("121."))
            .expect("the record carries entry 121");
        let block = entry
            .split("```json")
            .nth(1)
            .and_then(|rest| rest.split("```").next())
            .expect("entry 121 carries a json block");
        serde_json::from_str(block).expect("entry 121's block is JSON")
    }

    /// The operations entry 121 proposes are kinds the enum serializes, and the
    /// replacement a rework names by default is the shape it states.
    #[test]
    fn the_rework_operations_and_default_replacement_are_entry_121s() {
        let block = entry_121();
        let kinds: Vec<String> =
            serde_json::from_value(block["operation_kinds"].clone()).expect("a list");
        let known = every_operation_kind();
        for kind in &kinds {
            assert!(
                known.contains(kind),
                "{kind} is no operation this build records"
            );
        }
        let (mut graph, frontier) = reworkable();
        let operations = compile(&mut graph, &frontier, &rework_of("a")).expect("accepted");
        let shape = block["default_replacement"]
            .as_str()
            .expect("a shape")
            .replace("{root}", "a")
            .replace("{n}", "1");
        assert!(matches!(
            &operations[0],
            Operation::ReworkRequested { replacement, .. } if *replacement == shape
        ));
        assert_eq!(operations[0].kind(), kinds[0]);
    }
}
