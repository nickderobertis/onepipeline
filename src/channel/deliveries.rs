//! What a live driver is doing with each claimed envelope whose live note has
//! not been answered: the `deliveries.json` sidecar beside the channel's queues.
//!
//! An envelope carrying a live note is answered as its notes are handed to their
//! receivers' inboxes, each note `queued`, and what the receiver's turn makes of
//! a note is that note's own record, written later. Which notes still wait in
//! which inbox is something only the live driver knows, so it writes it down
//! here — atomically, whenever what it holds changes, and empty when it exits —
//! and `status` reads it together with the driver's liveness. A driver built
//! before that wrote two other states for a claimed envelope with no outcome
//! line, a note it was still delivering and an envelope it held behind another's
//! note, and both are still read.
//!
//! **One declaration.** [`Delivery`] is both the sidecar's entry and the
//! `delivery` object `status --json` carries on each such envelope's reading, so
//! the writer and every reader import this type rather than restating it, and
//! `schemas/run-reading.schema.json` is generated from it.
//!
//! The file is additive: a build that does not know it never reads it, and a
//! missing or unreadable file means the run has no live delivery information,
//! never that a delivery was abandoned.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::views::RunPaths;

/// The sidecar's file name, inside the run's channel directory.
pub(crate) const DELIVERIES_FILE: &str = "deliveries.json";

/// The version of the sidecar document.
pub(crate) const DELIVERIES_SCHEMA_VERSION: u32 = 1;

/// How a note waiting in an inbox reaches its receiver's running turn: the
/// note's `deliver`, as the run's live driver offers it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "kebab-case")]
pub enum NoteMode {
    /// It interrupts the running turn, or reaches it at its end where that turn
    /// cannot be interrupted.
    Live,
    /// It waits for the running turn to end, and never interrupts it.
    TurnEnd,
}

impl NoteMode {
    /// The word the sidecar and `status` carry it under.
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Live => "live",
            Self::TurnEnd => "turn-end",
        }
    }
}

/// Where one claimed, unanswered envelope's live note stands, as the run's live
/// driver last wrote it.
///
/// Envelope ids and instants are carried as numbers and written as the strings
/// the document states — a channel envelope id in decimal, an instant in RFC
/// 3339 — so a value read back that is neither is refused where it is read
/// rather than shown.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "state", rename_all = "lowercase")]
pub enum Delivery {
    /// The driver is waiting on `node`'s conversation to answer the envelope's
    /// live note before it answers the envelope.
    ///
    /// Written by a driver built before envelopes were answered as their notes
    /// are handed off; this build writes [`Queued`](Self::Queued) instead, and
    /// reads this from such a driver's sidecar.
    Delivering {
        /// The node whose conversation the note was offered to.
        // llmlint: ignore[invalid_states_unrepresentable] a node id is the plan's own `String` everywhere this crate carries one — `Command`, `Node`, the journal's labels — and a newtype here alone would be a second spelling of it; what a reader is handed is checked non-blank and free of control characters by `node_id` as it is read.
        #[serde(deserialize_with = "node_id")]
        node: String,
        /// When it was offered, in epoch milliseconds — RFC 3339 on the wire.
        #[serde(with = "instant")]
        #[schemars(with = "String")]
        since: u64,
        /// When the note being offered stops waiting for a turn to take it, in
        /// epoch milliseconds — RFC 3339 on the wire. Present exactly where that
        /// note carries a `delivery_timeout_seconds`, and omitted otherwise.
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            with = "optional_instant"
        )]
        #[schemars(with = "Option<String>")]
        deadline: Option<u64>,
    },
    /// The envelope is answered, and its live note waits in `node`'s inbox for
    /// that node's turn to take it: the state a live driver writes for every
    /// note it has handed off and not yet recorded an answer for.
    Queued {
        /// The node whose inbox holds the note.
        // llmlint: ignore[invalid_states_unrepresentable] the node id, as `Delivering`'s `node` says.
        #[serde(deserialize_with = "node_id")]
        node: String,
        /// When it was handed to that inbox, in epoch milliseconds — RFC 3339 on
        /// the wire.
        #[serde(with = "instant")]
        #[schemars(with = "String")]
        since: u64,
        /// When the note stops waiting for a turn to take it, as `Delivering`'s
        /// `deadline` says: present exactly where the note being offered carries
        /// a `delivery_timeout_seconds`.
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            with = "optional_instant"
        )]
        #[schemars(with = "Option<String>")]
        deadline: Option<u64>,
        /// Which note of the envelope this is, how it reaches the turn, and what
        /// it waits on — see [`NoteStanding`]. Every field is absent from an
        /// entry a driver built before them wrote.
        #[serde(flatten)]
        note: NoteStanding,
    },
    /// The driver holds the envelope unjudged behind `behind_envelope`'s live
    /// note to `node`, so that no later edit to that node overtakes it.
    ///
    /// Written by a driver built before envelopes were answered as their notes
    /// are handed off; this build writes [`Queued`](Self::Queued) instead, and
    /// reads this from such a driver's sidecar.
    Held {
        /// The node whose outstanding note it waits behind.
        // llmlint: ignore[invalid_states_unrepresentable] the node id, as `Delivering`'s `node` says.
        #[serde(deserialize_with = "node_id")]
        node: String,
        /// When it was first held, in epoch milliseconds — RFC 3339 on the wire.
        #[serde(with = "instant")]
        #[schemars(with = "String")]
        since: u64,
        /// The channel envelope id of the envelope whose note it waits behind —
        /// a decimal string on the wire.
        #[serde(with = "envelope_id")]
        #[schemars(with = "String")]
        behind_envelope: u64,
    },
}

/// A note waiting in its receiver's inbox: [`Delivery`]'s `queued` state and no
/// other, so a reading of the inbox cannot name a delivery that is not waiting
/// there. Its wire shape is that state's, `state` included.
//
// `an_inbox_delivery_is_the_queued_delivery_and_no_other_state` holds the two
// to one value and one schema.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, JsonSchema)]
#[serde(tag = "state", rename_all = "lowercase")]
pub enum InboxDelivery {
    /// The envelope is answered, and its live note waits in `node`'s inbox for
    /// that node's turn to take it.
    Queued {
        /// The node whose inbox holds the note.
        // llmlint: ignore[invalid_states_unrepresentable] the node id, as `Delivery::Delivering`'s `node` says; it is copied from a `Delivery` already checked by `node_id` as it was read.
        node: String,
        /// When it was handed to that inbox, in epoch milliseconds — RFC 3339 on
        /// the wire.
        #[serde(with = "instant")]
        #[schemars(with = "String")]
        since: u64,
        /// When the note stops waiting for a turn to take it, as
        /// `Delivery::Queued`'s `deadline` says.
        #[serde(skip_serializing_if = "Option::is_none", with = "optional_instant")]
        #[schemars(with = "Option<String>")]
        deadline: Option<u64>,
        /// As `Delivery::Queued`'s `note` says.
        #[serde(flatten)]
        note: NoteStanding,
    },
}

/// One note waiting in its receiver's inbox, as a driver that writes one entry
/// per note states it: which note it is, how it reaches the running turn, and
/// whether it is offered to that turn or held in onepipeline behind another note.
///
/// Every field is optional on the wire and absent from an entry a driver built
/// before them wrote, which named one entry per envelope and receiver and said
/// nothing of a note's mode or stage. On the wire a held note's blocker is the
/// flat `behind_envelope` beside `stage: held`; read back, the two are one
/// [`NoteStage`], so an entry naming a blocker without being held, or held without
/// one, is refused where it is read.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(try_from = "WrittenStanding", into = "WrittenStanding")]
pub struct NoteStanding {
    /// The note's 0-based position among its envelope's commands — what a
    /// `withdraw-note` names it by.
    pub index: Option<u32>,
    /// How it reaches the running turn.
    pub mode: Option<NoteMode>,
    /// Whether it is offered to the receiver's turn or held in onepipeline, and
    /// behind what.
    pub stage: Option<NoteStage>,
    /// Why the receiver's running turn cannot be interrupted, in the words
    /// `oneagentgraph` recorded for it (its turn control `unavailable`): present on
    /// an offered `live` note whose turn was opened without interrupt control,
    /// which then waits for that turn's end and is delivered there.
    // llmlint: ignore[invalid_states_unrepresentable] the sibling's own free-text reason, carried through untouched as `oneagentgraph::control::Turn::Unavailable` carries it.
    pub cannot_interrupt: Option<String>,
}

/// Where one note waiting in an inbox is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NoteStage {
    /// In the receiver's conversation inbox, for its running turn to take.
    Offered,
    /// Held by the driver, unoffered, behind the note of channel envelope
    /// `behind_envelope` to the same receiver: of the same delivery mode in an
    /// earlier envelope, or earlier in its own envelope.
    Held {
        /// The envelope whose note it waits behind.
        behind_envelope: u64,
    },
}

/// Where one note waiting in an inbox is, as the sidecar writes it: offered to
/// its receiver's running turn, or held in onepipeline, unoffered, behind an
/// earlier note — the wire word of a [`NoteStage`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "kebab-case")]
#[schemars(rename = "NoteStage")]
enum StageWord {
    /// In the receiver's conversation inbox, for its running turn to take.
    Offered,
    /// Held by the driver behind an earlier note to the same receiver: of the
    /// same delivery mode in an earlier envelope, or earlier in its own
    /// envelope.
    Held,
}

/// [`NoteStanding`] as the sidecar writes it.
// llmlint: ignore[invalid_states_unrepresentable] the wire shape the contract states, flat as it is written; `NoteStanding`'s `try_from` is what refuses a blocker without `held` or `held` without one, so no value of this type outlives the read.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[schemars(rename = "NoteStanding")]
struct WrittenStanding {
    /// The note's 0-based position among its envelope's commands — what a
    /// `withdraw-note` names it by.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    index: Option<u32>,
    /// How it reaches the running turn.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    mode: Option<NoteMode>,
    /// Whether it is offered to the receiver's turn or held in onepipeline.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    stage: Option<StageWord>,
    /// The channel envelope id of the note a `held` note waits behind — a
    /// decimal string on the wire, present exactly where `stage` is `held`.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        with = "optional_envelope_id"
    )]
    #[schemars(with = "Option<String>")]
    behind_envelope: Option<u64>,
    /// Why the receiver's running turn cannot be interrupted, in the words
    /// `oneagentgraph` recorded for it (its turn control `unavailable`): present on
    /// an offered `live` note whose turn was opened without interrupt control,
    /// which then waits for that turn's end and is delivered there.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    cannot_interrupt: Option<String>,
}

impl TryFrom<WrittenStanding> for NoteStanding {
    type Error = String;

    fn try_from(written: WrittenStanding) -> Result<Self, Self::Error> {
        let stage = match (written.stage, written.behind_envelope) {
            (None, None) => None,
            (Some(StageWord::Offered), None) => Some(NoteStage::Offered),
            (Some(StageWord::Held), Some(behind_envelope)) => {
                Some(NoteStage::Held { behind_envelope })
            }
            (Some(StageWord::Held), None) => {
                return Err("a `held` note names no `behind_envelope`".to_owned())
            }
            (_, Some(_)) => return Err("only a `held` note names a `behind_envelope`".to_owned()),
        };
        // Only a live note offered to a turn waits on that turn's control.
        if written.cannot_interrupt.is_some()
            && (written.mode != Some(NoteMode::Live) || stage != Some(NoteStage::Offered))
        {
            return Err(
                "only an offered `live` note names why its turn cannot be interrupted".to_owned(),
            );
        }
        Ok(Self {
            index: written.index,
            mode: written.mode,
            stage,
            cannot_interrupt: written.cannot_interrupt,
        })
    }
}

impl From<NoteStanding> for WrittenStanding {
    fn from(standing: NoteStanding) -> Self {
        let (stage, behind_envelope) = match standing.stage {
            None => (None, None),
            Some(NoteStage::Offered) => (Some(StageWord::Offered), None),
            Some(NoteStage::Held { behind_envelope }) => {
                (Some(StageWord::Held), Some(behind_envelope))
            }
        };
        Self {
            index: standing.index,
            mode: standing.mode,
            stage,
            behind_envelope,
            cannot_interrupt: standing.cannot_interrupt,
        }
    }
}

impl Delivery {
    /// The note this delivery holds in an inbox, or `None` where it is not
    /// `queued` there.
    pub(crate) fn into_inbox(self) -> Option<InboxDelivery> {
        match self {
            Self::Queued {
                node,
                since,
                deadline,
                note,
            } => Some(InboxDelivery::Queued {
                node,
                since,
                deadline,
                note,
            }),
            Self::Delivering { .. } | Self::Held { .. } => None,
        }
    }
}

/// One entry of the sidecar: an envelope, by its channel id, and where its
/// delivery stands. An envelope with notes to several receivers has one entry
/// per receiver still outstanding.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub(crate) struct LiveDelivery {
    /// The channel envelope id — a decimal string on the wire.
    #[serde(with = "envelope_id")]
    #[schemars(with = "String")]
    pub(crate) envelope: u64,
    /// Where it stands.
    #[serde(flatten)]
    pub(crate) delivery: Delivery,
}

/// The whole sidecar document.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub(crate) struct LiveDeliveries {
    /// [`DELIVERIES_SCHEMA_VERSION`].
    pub(crate) schema_version: u32,
    /// Every outstanding and held delivery, outstanding ones first.
    pub(crate) deliveries: Vec<LiveDelivery>,
}

/// A channel envelope id, written as the decimal string the document states.
pub(crate) mod envelope_id {
    use serde::{Deserialize, Deserializer, Serializer};

    pub(crate) fn serialize<S: Serializer>(id: &u64, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&id.to_string())
    }

    pub(crate) fn deserialize<'de, D: Deserializer<'de>>(deserializer: D) -> Result<u64, D::Error> {
        let text = String::deserialize(deserializer)?;
        text.parse()
            .map_err(|_| serde::de::Error::custom(format!("{text:?} is not a channel envelope id")))
    }
}

/// A channel envelope id that may be absent, as [`envelope_id`] writes one that
/// is present.
mod optional_envelope_id {
    use serde::{Deserialize, Deserializer, Serializer};

    // serde hands a `skip_serializing_if` field to its serializer only when it
    // is present.
    #[allow(clippy::ref_option, reason = "the signature serde's `with` requires")]
    pub(crate) fn serialize<S: Serializer>(
        id: &Option<u64>,
        serializer: S,
    ) -> Result<S::Ok, S::Error> {
        match id {
            Some(id) => super::envelope_id::serialize(id, serializer),
            None => serializer.serialize_none(),
        }
    }

    pub(crate) fn deserialize<'de, D: Deserializer<'de>>(
        deserializer: D,
    ) -> Result<Option<u64>, D::Error> {
        match Option::<String>::deserialize(deserializer)? {
            None => Ok(None),
            Some(text) => text.parse().map(Some).map_err(|_| {
                serde::de::Error::custom(format!("{text:?} is not a channel envelope id"))
            }),
        }
    }
}

/// An instant, in epoch milliseconds, written as RFC 3339.
mod instant {
    use serde::{Deserialize, Deserializer, Serializer};

    pub(crate) fn serialize<S: Serializer>(at: &u64, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&crate::sys::rfc3339_from_millis(*at))
    }

    pub(crate) fn deserialize<'de, D: Deserializer<'de>>(deserializer: D) -> Result<u64, D::Error> {
        let text = String::deserialize(deserializer)?;
        crate::projection::millis_of(&text)
            .ok_or_else(|| serde::de::Error::custom(format!("{text:?} is not an RFC 3339 instant")))
    }
}

/// An instant that may be absent, as [`instant`] writes one that is present.
mod optional_instant {
    use serde::{Deserialize, Deserializer, Serializer};

    // serde hands a `skip_serializing_if` field to its serializer only when it
    // is present.
    #[allow(clippy::ref_option, reason = "the signature serde's `with` requires")]
    pub(crate) fn serialize<S: Serializer>(
        at: &Option<u64>,
        serializer: S,
    ) -> Result<S::Ok, S::Error> {
        match at {
            Some(at) => super::instant::serialize(at, serializer),
            None => serializer.serialize_none(),
        }
    }

    pub(crate) fn deserialize<'de, D: Deserializer<'de>>(
        deserializer: D,
    ) -> Result<Option<u64>, D::Error> {
        match Option::<String>::deserialize(deserializer)? {
            None => Ok(None),
            Some(text) => crate::projection::millis_of(&text)
                .map(Some)
                .ok_or_else(|| {
                    serde::de::Error::custom(format!("{text:?} is not an RFC 3339 instant"))
                }),
        }
    }
}

/// A node id as a reader is handed it: not blank, and with no control character.
fn node_id<'de, D: serde::Deserializer<'de>>(deserializer: D) -> Result<String, D::Error> {
    let node = String::deserialize(deserializer)?;
    if node.trim().is_empty() || node.chars().any(char::is_control) {
        return Err(serde::de::Error::custom(format!(
            "{node:?} is not a node id"
        )));
    }
    Ok(node)
}

impl LiveDeliveries {
    pub(crate) fn of(deliveries: Vec<LiveDelivery>) -> Self {
        Self {
            schema_version: DELIVERIES_SCHEMA_VERSION,
            deliveries,
        }
    }

    /// Write it, atomically, into the run's channel directory.
    pub(crate) fn write(&self, paths: &RunPaths) -> crate::Result<()> {
        crate::ledger::write_json(&paths.channel(DELIVERIES_FILE), self)
    }

    /// What the run's channel directory holds, or nothing where the file is
    /// absent, unreadable, of a version this build does not read, or carrying an
    /// entry that is not an envelope id, a node id and an RFC 3339 instant — each
    /// of which is no live delivery information.
    pub(crate) fn read(paths: &RunPaths) -> Option<Self> {
        let text = std::fs::read_to_string(paths.channel(DELIVERIES_FILE)).ok()?;
        serde_json::from_str::<Self>(&text)
            .ok()
            .filter(|read| read.schema_version == DELIVERIES_SCHEMA_VERSION)
    }

    /// Every entry for channel envelope `id`, in the order written.
    pub(crate) fn of_envelope(&self, id: u64) -> impl Iterator<Item = &Delivery> {
        self.deliveries
            .iter()
            .filter(move |entry| entry.envelope == id)
            .map(|entry| &entry.delivery)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    /// The sidecar's wire shape is the one the run reading states: `state`
    /// beside the fields of its variant, and `behind_envelope` only when held.
    #[test]
    fn the_sidecar_round_trips_its_documented_shape() {
        let wire = json!({
            "schema_version": 1,
            "deliveries": [
                {"envelope": "1", "state": "delivering", "node": "build",
                 "since": "2026-10-18T09:00:00.000Z"},
                {"envelope": "4", "state": "delivering", "node": "docs",
                 "since": "2026-10-18T09:00:00.000Z", "deadline": "2026-10-18T09:00:02.000Z"},
                {"envelope": "2", "state": "held", "node": "build",
                 "since": "2026-10-18T09:00:01.000Z", "behind_envelope": "1"},
                {"envelope": "5", "state": "queued", "node": "build",
                 "since": "2026-10-18T09:00:03.000Z"},
                {"envelope": "6", "state": "queued", "node": "docs",
                 "since": "2026-10-18T09:00:03.000Z", "deadline": "2026-10-18T09:00:05.000Z"},
                {"envelope": "7", "state": "queued", "node": "build",
                 "since": "2026-10-18T09:00:04.000Z", "index": 1, "mode": "live",
                 "stage": "offered",
                 "cannot_interrupt": "this harness offers no out-of-band control"},
                {"envelope": "8", "state": "queued", "node": "build",
                 "since": "2026-10-18T09:00:05.000Z", "index": 0, "mode": "turn-end",
                 "stage": "held", "behind_envelope": "6"},
            ],
        });
        let read: LiveDeliveries = serde_json::from_value(wire.clone()).expect("it reads");
        let at = |ts: &str| crate::projection::millis_of(ts).expect("an instant");
        assert_eq!(
            read,
            LiveDeliveries::of(vec![
                LiveDelivery {
                    envelope: 1,
                    delivery: Delivery::Delivering {
                        node: "build".into(),
                        since: at("2026-10-18T09:00:00.000Z"),
                        deadline: None,
                    },
                },
                LiveDelivery {
                    envelope: 4,
                    delivery: Delivery::Delivering {
                        node: "docs".into(),
                        since: at("2026-10-18T09:00:00.000Z"),
                        deadline: Some(at("2026-10-18T09:00:02.000Z")),
                    },
                },
                LiveDelivery {
                    envelope: 2,
                    delivery: Delivery::Held {
                        node: "build".into(),
                        since: at("2026-10-18T09:00:01.000Z"),
                        behind_envelope: 1,
                    },
                },
                LiveDelivery {
                    envelope: 5,
                    delivery: Delivery::Queued {
                        node: "build".into(),
                        since: at("2026-10-18T09:00:03.000Z"),
                        deadline: None,
                        note: NoteStanding::default(),
                    },
                },
                LiveDelivery {
                    envelope: 6,
                    delivery: Delivery::Queued {
                        node: "docs".into(),
                        since: at("2026-10-18T09:00:03.000Z"),
                        deadline: Some(at("2026-10-18T09:00:05.000Z")),
                        note: NoteStanding::default(),
                    },
                },
                LiveDelivery {
                    envelope: 7,
                    delivery: Delivery::Queued {
                        node: "build".into(),
                        since: at("2026-10-18T09:00:04.000Z"),
                        deadline: None,
                        note: NoteStanding {
                            index: Some(1),
                            mode: Some(NoteMode::Live),
                            stage: Some(NoteStage::Offered),
                            cannot_interrupt: Some(
                                "this harness offers no out-of-band control".into(),
                            ),
                        },
                    },
                },
                LiveDelivery {
                    envelope: 8,
                    delivery: Delivery::Queued {
                        node: "build".into(),
                        since: at("2026-10-18T09:00:05.000Z"),
                        deadline: None,
                        note: NoteStanding {
                            index: Some(0),
                            mode: Some(NoteMode::TurnEnd),
                            stage: Some(NoteStage::Held { behind_envelope: 6 }),
                            cannot_interrupt: None,
                        },
                    },
                },
            ])
        );
        assert_eq!(serde_json::to_value(&read).expect("it writes"), wire);
        assert_eq!(read.of_envelope(2).count(), 1);
        assert_eq!(read.of_envelope(3).count(), 0);
    }

    /// The sidecar's entry is the `delivery` object the run reading states:
    /// `schemas/run-reading.schema.json`'s `Delivery` is this type's schema,
    /// and every entry the sidecar carries is an envelope id beside exactly that
    /// object — so the file the driver writes and the document `status --json`
    /// prints cannot come to state two shapes.
    #[test]
    fn the_sidecar_entry_is_the_delivery_the_run_reading_schema_states() {
        let generated = schemars::generate::SchemaSettings::draft2020_12()
            .for_serialize()
            .into_generator()
            .into_root_schema_for::<Delivery>()
            .to_value();
        let committed: serde_json::Value = serde_json::from_str(
            &std::fs::read_to_string(
                std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                    .join("schemas/run-reading.schema.json"),
            )
            .expect("schemas/run-reading.schema.json ships"),
        )
        .expect("the committed schema is JSON");
        let body = |schema: &serde_json::Value| {
            let mut schema = schema.clone();
            if let Some(schema) = schema.as_object_mut() {
                schema.remove("$schema");
                schema.remove("title");
                schema.remove("$defs");
            }
            schema
        };
        assert_eq!(
            body(&committed["$defs"]["Delivery"]),
            body(&generated),
            "the run reading's `delivery` object is not the sidecar's `Delivery`"
        );
        // What it refers to — a note's mode and stage — is the reading's too.
        for (name, definition) in generated["$defs"].as_object().into_iter().flatten() {
            assert_eq!(
                &committed["$defs"][name], definition,
                "the run reading's `{name}` is not the sidecar's"
            );
        }
        // Each variant the reading states, as the sidecar writes it, is the
        // envelope id beside that variant's own fields.
        for variant in generated["oneOf"].as_array().expect("one schema per state") {
            let state = variant["properties"]["state"]["const"]
                .as_str()
                .expect("each variant names its state");
            let mut fields: Vec<String> = variant["properties"]
                .as_object()
                .expect("each variant has properties")
                .keys()
                .cloned()
                .collect();
            let delivery = match state {
                "delivering" => Delivery::Delivering {
                    node: "n".into(),
                    since: 0,
                    deadline: Some(2_000),
                },
                "held" => Delivery::Held {
                    node: "n".into(),
                    since: 0,
                    behind_envelope: 1,
                },
                "queued" => Delivery::Queued {
                    node: "n".into(),
                    since: 0,
                    deadline: Some(2_000),
                    note: NoteStanding {
                        index: Some(0),
                        mode: Some(NoteMode::TurnEnd),
                        stage: Some(NoteStage::Held { behind_envelope: 1 }),
                        cannot_interrupt: Some("no lever".into()),
                    },
                },
                other => panic!("the reading states a state this type has not: {other}"),
            };
            let written = serde_json::to_value(LiveDelivery {
                envelope: 2,
                delivery,
            })
            .expect("an entry writes");
            fields.push("envelope".into());
            fields.sort();
            let mut keys: Vec<String> = written
                .as_object()
                .expect("an entry is an object")
                .keys()
                .cloned()
                .collect();
            keys.sort();
            assert_eq!(
                keys, fields,
                "the sidecar's `{state}` entry is not the reading's"
            );
        }
    }

    /// An absent file, an unreadable one, and one of another version all read
    /// as no live delivery information.
    #[test]
    fn a_sidecar_this_build_cannot_read_is_no_information() {
        let root =
            std::env::temp_dir().join(format!("onepipeline-deliveries-{}", crate::sys::pid()));
        let _ = std::fs::remove_dir_all(&root);
        let paths = RunPaths::under(&root, "demo");
        paths.create().expect("the run directory");
        assert_eq!(LiveDeliveries::read(&paths), None);
        std::fs::write(paths.channel(DELIVERIES_FILE), "not json").expect("written");
        assert_eq!(LiveDeliveries::read(&paths), None);
        std::fs::write(
            paths.channel(DELIVERIES_FILE),
            json!({"schema_version": 2, "deliveries": []}).to_string(),
        )
        .expect("written");
        assert_eq!(LiveDeliveries::read(&paths), None);
        // A document whose every field is the right kind, and whose values are
        // not what they say, reads as nothing too.
        for entry in [
            json!({"envelope": "one", "state": "delivering", "node": "build",
                   "since": "2026-10-18T09:00:00.000Z"}),
            json!({"envelope": "1", "state": "delivering", "node": "build",
                   "since": "yesterday"}),
            json!({"envelope": "1", "state": "delivering", "node": " ",
                   "since": "2026-10-18T09:00:00.000Z"}),
            json!({"envelope": "1", "state": "held", "node": "build\u{7}",
                   "since": "2026-10-18T09:00:00.000Z", "behind_envelope": "0"}),
            json!({"envelope": "1", "state": "held", "node": "build",
                   "since": "2026-10-18T09:00:00.000Z", "behind_envelope": "-1"}),
            json!({"envelope": "1", "state": "queued", "node": "",
                   "since": "2026-10-18T09:00:00.000Z"}),
            json!({"envelope": "1", "state": "queued", "node": "build",
                   "since": "2026-10-18T09:00:00.000Z", "mode": "sometime"}),
            json!({"envelope": "1", "state": "queued", "node": "build",
                   "since": "2026-10-18T09:00:00.000Z", "stage": "held",
                   "behind_envelope": "first"}),
            json!({"envelope": "1", "state": "queued", "node": "build",
                   "since": "2026-10-18T09:00:00.000Z", "stage": "held"}),
            json!({"envelope": "1", "state": "queued", "node": "build",
                   "since": "2026-10-18T09:00:00.000Z", "stage": "offered",
                   "behind_envelope": "1"}),
            json!({"envelope": "1", "state": "queued", "node": "build",
                   "since": "2026-10-18T09:00:00.000Z", "mode": "turn-end",
                   "stage": "offered", "cannot_interrupt": "no lever"}),
            json!({"envelope": "1", "state": "queued", "node": "build",
                   "since": "2026-10-18T09:00:00.000Z", "mode": "live", "stage": "held",
                   "behind_envelope": "0", "cannot_interrupt": "no lever"}),
        ] {
            std::fs::write(
                paths.channel(DELIVERIES_FILE),
                json!({"schema_version": 1, "deliveries": [entry.clone()]}).to_string(),
            )
            .expect("written");
            assert_eq!(LiveDeliveries::read(&paths), None, "{entry} was read");
        }
        LiveDeliveries::of(Vec::new())
            .write(&paths)
            .expect("the sidecar is written");
        assert_eq!(
            LiveDeliveries::read(&paths),
            Some(LiveDeliveries::of(Vec::new()))
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    /// `InboxDelivery` is `Delivery::Queued` and nothing else: each writes the
    /// other's value, with and without a deadline, their `queued` schemas are one
    /// shape apart from their prose, and no other state reaches the inbox — so
    /// the inbox reading and the sidecar cannot come to state two shapes of one
    /// queued note.
    #[test]
    fn an_inbox_delivery_is_the_queued_delivery_and_no_other_state() {
        let since = 1_792_400_403_000;
        let standing = NoteStanding {
            index: Some(2),
            mode: Some(NoteMode::Live),
            stage: Some(NoteStage::Offered),
            cannot_interrupt: Some("no lever".into()),
        };
        for (deadline, note) in [
            (None, NoteStanding::default()),
            (Some(since + 2_000), standing),
        ] {
            let queued = Delivery::Queued {
                node: "build".into(),
                since,
                deadline,
                note,
            };
            let inbox = queued
                .clone()
                .into_inbox()
                .expect("a queued note is in the inbox");
            assert_eq!(
                serde_json::to_value(&inbox).expect("it writes"),
                serde_json::to_value(&queued).expect("it writes"),
                "the inbox writes a queued note other than the sidecar does"
            );
        }
        for other in [
            Delivery::Delivering {
                node: "build".into(),
                since,
                deadline: None,
            },
            Delivery::Held {
                node: "build".into(),
                since,
                behind_envelope: 2,
            },
        ] {
            assert_eq!(other.into_inbox(), None);
        }

        fn shape(mut schema: serde_json::Value) -> serde_json::Value {
            match &mut schema {
                serde_json::Value::Object(object) => {
                    object.remove("description");
                    for value in object.values_mut() {
                        *value = shape(value.take());
                    }
                }
                serde_json::Value::Array(items) => {
                    for item in items.iter_mut() {
                        *item = shape(item.take());
                    }
                }
                _ => {}
            }
            schema
        }
        let schema_of = |schema: schemars::Schema| {
            shape(schema.to_value())["oneOf"]
                .as_array()
                .expect("a tagged enum is a oneOf")
                .iter()
                .filter(|variant| variant["properties"]["state"]["const"] == "queued")
                .cloned()
                .collect::<Vec<_>>()
        };
        let generator = || {
            schemars::generate::SchemaSettings::draft2020_12()
                .for_serialize()
                .into_generator()
        };
        let inbox = schema_of(generator().into_root_schema_for::<InboxDelivery>());
        assert_eq!(inbox.len(), 1, "the inbox states a state other than queued");
        assert_eq!(
            inbox,
            schema_of(generator().into_root_schema_for::<Delivery>()),
            "the inbox's queued schema is not the sidecar's"
        );
    }
}
