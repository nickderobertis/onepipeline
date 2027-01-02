//! Where a plan comes from: the `onetaskgraph` store, **linked** and called in process.
//!
//! A run is launched by naming a **qualified onetaskgraph project id**, and a
//! plan is one project of that store: the plan-level settings are reserved
//! `onepipeline.<field>` metadata keys on the project, a node is one task in it,
//! and a dependency is a real dependency edge between two of those tasks.
//! `docs/contract.md` fixes that mapping; this module is the only place that
//! performs it.
//!
//! **The store is linked, not driven.** Every read goes through `onetaskgraph-core`'s
//! own [`Engine`], built afresh from configuration for each logical command, and every
//! answer arrives as that library's own values — a [`Qualified`] [`Task`], a
//! [`QualifiedEdge`], a [`SourceFailure`] — so a change in the store's shape is a compile
//! error here rather than a misread at run time. The release is whatever `Cargo.lock`
//! resolves, which the engine's bill of materials records like every other linked
//! library; there is no second artifact on the host whose version could drift from it.
//!
//! What the store's own CLI used to decide for a caller is decided here instead, the
//! same way: the configuration is discovered from a working directory, read with the
//! `ONETASKGRAPH_*` settings and `secrets.env` of this process's own environment (less
//! [`RETIRED_BINARY_ENV`], which names nothing now); a `show` answering nothing and
//! reporting no failure is an item that is not there; and a project selector is
//! qualified only when its source is configured. See [`Store`].
//!
//! What this module produces is a [`Plan`] value, held to the graph module's own
//! rules exactly as one read out of a file was: the shape rules, the reference
//! rules, acyclicity, the required title on a lifecycle node, and the named
//! refusal for each retired field all apply at the point a project is read.
//!
//! Two of the refusals cannot be decided from the document alone, because what
//! decides them belongs to the repository a lifecycle node publishes into — so
//! [`crate::destination`] asks it, here, after the graph's own rules and before
//! anything is dispatched.

use std::collections::{BTreeMap, BTreeSet};
use std::future::Future;
use std::num::NonZeroU32;
use std::path::PathBuf;

use onetaskgraph_core::config::{self, Layer};
use onetaskgraph_core::{
    Completeness, ConfigError, DependencyRequest, Engine, EngineError, Environment, Filters,
    GlobalId, Loaded, PageToken, Paging, ProjectSelector, Qualified, QualifiedEdge, QueryResponse,
    SourceFailure, TaskRequest,
};
use onetaskgraph_plugin_api::{
    DependencyKind, Direction, Document, ItemKind, MetadataKey, MetadataMatch, NativeId, Project,
    SourceName, StatusCategory, Task,
};
use serde_json::{Map, Value};

use crate::error::{Error, Result};
use crate::plan::{Node, Plan};
use crate::refusal::Refusal;

/// The environment variable that named the `onetaskgraph` executable when the engine
/// drove one.
///
/// It names nothing now — the store is linked — but a host that still sets it must not
/// have it reach the store's configuration: that product reads its whole configuration
/// from `ONETASKGRAPH_`-prefixed variables, the suffix a dotted setting path, so it would
/// read this one as a setting called `bin` and refuse every command. [`environment`]
/// leaves it out of what the store is handed, exactly as the engine once took it out of
/// the child's environment. `docs/contract-divergences.md` entry 43 records the collision.
pub(crate) const RETIRED_BINARY_ENV: &str = "ONETASKGRAPH_BIN";

/// The store's name, as every refusal about something it answered names it.
const STORE: &str = "onetaskgraph";

/// The metadata prefix reserved to this consumer.
///
/// `onetaskgraph` reserves it to `onepipeline` by name, which is what lets a
/// node's persona, its turn budget, and its publication policy ride on a task
/// without becoming vocabulary of a general task framework.
pub(crate) const RESERVED: &str = "onepipeline.";

/// The reserved key carrying a node's id.
const ID_KEY: &str = "onepipeline.id";

/// Projection-only metadata carrying the last node settlement.
///
/// It shares the consumer's reserved namespace but is not a plan field: relaunching a
/// project that a previous run updated must read the same node definition it launched.
pub(crate) const SETTLEMENT_KEY: &str = "onepipeline.settlement";

/// Projection-only metadata naming the word the engine last projected onto a settled task's
/// status, beside [`SETTLEMENT_KEY`]: the one record of whether the engine closed the task, a
/// park's `parked` and a stop's `cancelled` both settling `cancelled`. Entry 137 of
/// `docs/contract-divergences.md` names it.
pub(crate) const PROJECTED_STATUS_KEY: &str = "onepipeline.projected_status";

/// Projection-only metadata naming the lineage head a destination item carries — the
/// attempt whose fields it renders — beside [`SUPERSEDES_KEY`]; entry 80 of
/// `docs/contract-divergences.md` names both.
pub(crate) const NODE_KEY: &str = "onepipeline.node";

/// Projection-only metadata listing the ids a lineage's head superseded, root first,
/// written only where the head is not the root.
pub(crate) const SUPERSEDES_KEY: &str = "onepipeline.supersedes";

/// Projection-only metadata on a rework's replacement: the node it replaces, the
/// reason, the instruction and each review comment it answers, so any host knows
/// which comments a rework is answering.
pub(crate) const REWORK_KEY: &str = "onepipeline.rework";
/// Projection-only metadata saying whether the change a node published reached its base.
pub(crate) const LANDING_KEY: &str = "onepipeline.landing";
/// Projection-only metadata naming the commit a landed change reached its base at.
pub(crate) const LANDING_COMMIT_KEY: &str = "onepipeline.landing_commit";
/// Projection-only metadata naming where a person reads the change a node published.
pub(crate) const CHANGE_URL_KEY: &str = "onepipeline.change_url";
/// Projection-only metadata naming the evidence tier a stated landing rests on.
pub(crate) const LANDING_EVIDENCE_KEY: &str = "onepipeline.landing_evidence";

/// Projection-only metadata naming the branch, base and opening time of a node's dispatch
/// whose session is open and which has not settled yet: written when the session opens and
/// removed when the node settles, so a host holding none of the run's state can pin an
/// in-flight node to its branch. Entry 119 of `docs/contract-divergences.md` names it.
pub(crate) const DISPATCH_KEY: &str = "onepipeline.dispatch";

/// Projection-only metadata recording each of a node's dependencies as its last `done`
/// settlement consumed them: by lineage root, the `run` that dependency's standing settlement
/// named then, or `null` for one that named none. Written beside the settlement and kept on the
/// task while the node is redone — when its settlement is not — so a run that ends before the
/// node settles `done` again leaves the next launch the node's last `done` to compare against.
pub(crate) const INPUTS_KEY: &str = "onepipeline.inputs";

/// Projection-only metadata on a withdrawn task whose open change request a continuing launch
/// closed, deleting its head branch: the run that closed it, the change request, and what the
/// close and the deletion found to do. A later launch reads it and closes nothing again; a task
/// put back in the plan while it carries it is run as new work, and loses it once that work
/// settles.
pub(crate) const WITHDRAWAL_KEY: &str = "onepipeline.withdrawal";

/// Projection-only metadata on a task whose body a live edit wrote: the digest of that body as
/// the store holds it, which the rendered-only check accepts beside the rendering's own. A
/// body the plan's author rendered carries none. See contract C7.
pub(crate) const BODY_DIGEST_KEY: &str = "onepipeline.body_digest";

/// Projection-only **project** metadata naming the driver that claims the project: its run,
/// host, launching session, pid and when it claimed. Best effort and not atomic — entry 119
/// of `docs/contract-divergences.md` says what it does and does not prevent. A release
/// writes it `null`, because the store has no removal of a project key, and every reader
/// reads `null` exactly as it reads the key absent.
pub(crate) const DRIVER_KEY: &str = "onepipeline.driver";

/// Projection-only **project** metadata naming the publications a driver has under way: its
/// run and host, the nodes publishing and when it wrote them. Written — and landed — before
/// any publication starts, and cleared once those publications have settled, so a run
/// taking the project over can tell whether one may still be under way. Entry 128 of
/// `docs/contract-divergences.md` names it; `null` reads as absent, as for the claim.
pub(crate) const PUBLISHING_KEY: &str = "onepipeline.publishing";

/// The reserved keys the write-back owns and no node field answers to.
///
/// A project a run projected onto — its own, where the plan's store is the destination —
/// carries them on every task, so a relaunch reads past them the way it reads past a
/// settlement: what it launches is the lineage head's definition under the root's id,
/// which is what the item says. Reading them as node fields refused the relaunch of every
/// project a run had written to, naming `node` as a field nobody authored — and, until
/// entry 119, every project a published node had closed on, naming `landing`.
pub(crate) const PROJECTION_ONLY: &[&str] = &[
    SETTLEMENT_KEY,
    PROJECTED_STATUS_KEY,
    NODE_KEY,
    SUPERSEDES_KEY,
    REWORK_KEY,
    LANDING_KEY,
    LANDING_COMMIT_KEY,
    CHANGE_URL_KEY,
    LANDING_EVIDENCE_KEY,
    DISPATCH_KEY,
    INPUTS_KEY,
    WITHDRAWAL_KEY,
    BODY_DIGEST_KEY,
];

/// The reserved **project** keys the engine owns and no plan setting answers to.
pub(crate) const PROJECT_PROJECTION_ONLY: &[&str] = &[DRIVER_KEY, PUBLISHING_KEY];

/// A reserved key this mapping fills from the task itself, and where it comes
/// from — so a project stating it is told which end to edit rather than having
/// its value silently lose to the task's own.
const FILLED_FROM_THE_TASK: &[(&str, &str)] = &[
    (
        "assets_from",
        "a live edit only; this is not a plan node field",
    ),
    ("title", "the task's own `title`"),
    ("task", "the task's own `content`"),
    ("delivers", "the task's own `delivers`"),
    (
        "task_record",
        "the task itself — its native id, its `key` and its `title`",
    ),
    (
        "classification",
        "the task's own `classification`, never its project's",
    ),
];

/// The reserved key a repository identity the store cannot hold is carried
/// under.
///
/// A node's `repo` is the first entry of its task's `repositories`, and that is
/// the spelling every hosted identity uses. `onetaskgraph`'s own repository type
/// is a **normalized origin** — `host/owner/name`, no scheme, no `.git` — so the
/// other kind of `onevcs` identity, a local checkout named by its absolute path,
/// is not a value that list can hold at all. This key is where that identity
/// goes, and a task stating both is refused rather than one of them quietly
/// losing. `docs/contract-divergences.md` records it as a proposal.
const REPO_KEY: &str = "onepipeline.repo";

/// What a project stating `onepipeline.tasks` is told.
const TASKS_ARE_THE_PROJECTS: &str =
    "`onepipeline.tasks` is not a project field: the plan's nodes are the project's own tasks";

/// What a node naming a dependency that is not a cross-DAG reference under
/// `onepipeline.deps` is told.
///
/// The key carries **only** the references that leave this store — another run's
/// DAG is not an item of any source, so no dependency edge can name it. A
/// dependency on a node of this same plan is a real edge between two tasks, and
/// recording it here instead would leave the backend drawing a graph missing
/// that arrow.
const DEPS_ARE_EDGES: &str =
    "`onepipeline.deps` carries cross-DAG `run:<id>#<node>` references only; a dependency \
     on another node of this plan is a dependency edge between the two tasks";

/// The `onetaskgraph` store one configuration describes: a working directory its
/// `onetaskgraph.yaml` is discovered from, and the environment its settings and
/// credentials are read out of.
///
/// This configuration handle holds no engine. Read commands build their [`Engine`]
/// through [`Store::engine`] and drop it when done. The write-back worker retains its
/// engine across attempts and releases each command's snapshots through `end_command`.
#[derive(Debug, Clone)]
pub struct Store {
    /// Where `onetaskgraph.yaml` is discovered from, exactly as the store's own CLI
    /// discovered it from the directory it was started in.
    dir: PathBuf,
    /// This process's environment, less [`RETIRED_BINARY_ENV`].
    environment: Environment,
}

impl Store {
    /// The store this process's working directory configures, which is where a plan
    /// is read from.
    pub fn discovered() -> Result<Self> {
        let dir = std::env::current_dir().map_err(|error| Error::Sibling {
            tool: STORE,
            message: format!(
                "the working directory the store's configuration is discovered from cannot \
                 be read: {error}"
            ),
        })?;
        Ok(Self::at(dir))
    }

    /// The store a configuration discovered from `dir` describes: the write-back's, which
    /// is the launch record's directory rather than whichever one the driver is in.
    pub(crate) fn at(dir: impl Into<PathBuf>) -> Self {
        Self {
            dir: dir.into(),
            environment: environment(),
        }
    }

    /// The store a configuration discovered from `dir` describes, read with no user layer
    /// but the empty one under `dir`: for a test whose claim is about every source the
    /// store builds, which the host's own `~/.config/onetaskgraph` would otherwise add to.
    #[cfg(test)]
    pub(crate) fn isolated(dir: impl Into<PathBuf>) -> Self {
        let dir = dir.into();
        let home = dir.to_string_lossy().into_owned();
        Self {
            environment: Environment::from_pairs([
                ("HOME", home.clone()),
                ("XDG_CONFIG_HOME", format!("{home}/xdg")),
            ]),
            dir,
        }
    }

    /// Whether this store's configuration declares `source` `visibility: private` — the
    /// declaration the store's own boundary reads. A configuration that cannot be read, and
    /// a source it does not configure, declare nothing private.
    pub(crate) fn source_declared_private(&self, source: &str) -> bool {
        let Ok(name) = onetaskgraph_plugin_api::SourceName::new(source) else {
            return false;
        };
        self.validate(&Layer::default()).is_ok_and(|config| {
            config.sources().get(&name).is_some_and(|configured| {
                configured.visibility() == onetaskgraph_core::config::SourceVisibility::Private
            })
        })
    }

    /// The project `project` was copied from, as its `metadata` records it, or else as the
    /// private folder holding the original links to it: a copy out of a source declared
    /// private records no origin. A lookup that fails is said on standard error and answers
    /// none, so it never costs a launch.
    ///
    /// # Errors
    ///
    /// A recorded origin that is not a qualified project id.
    pub(crate) fn origin_of(
        &self,
        project: &QualifiedId,
        metadata: &BTreeMap<String, Value>,
    ) -> Result<Option<String>> {
        if let Some(recorded) = crate::labels::origin(metadata)? {
            return Ok(Some(recorded));
        }
        Ok(self.linked_original(project).unwrap_or_else(|why| {
            eprintln!(
                "onepipeline: what project '{}' was copied from could not be looked up, so the \
                 run is listed under its own: {why}",
                project.as_str()
            );
            None
        }))
    }

    /// The one project of a private `local-md` source whose copy link names `project`, and
    /// none where several do. No other source is asked, so a hosted board answers no more
    /// requests than it did, and `project` itself is not looked up where its own source is
    /// private: a copy between private sources records its origin.
    fn linked_original(&self, project: &QualifiedId) -> Result<Option<String>> {
        use onetaskgraph_core::config::SourceVisibility;
        let unread = |error: ConfigError| Error::Sibling {
            tool: STORE,
            message: format!(
                "the configuration discovered from {} cannot be read: {error}",
                self.dir.display()
            ),
        };
        if self.source_declared_private(project.source()) {
            return Ok(None);
        }
        let folders: Vec<SourceName> = self
            .validate(&Layer::default())
            .map_err(unread)?
            .sources()
            .iter()
            .filter(|(_, source)| {
                source.plugin() == onetaskgraph_core::PluginKind::LocalMd
                    && source.visibility() == SourceVisibility::Private
            })
            .map(|(name, _)| name.clone())
            .collect();
        if folders.is_empty() {
            return Ok(None);
        }
        let link = MetadataMatch::new(
            MetadataKey::COPIES_KEY,
            vec![project.source().to_owned()],
            project.as_str(),
        )
        .map_err(Error::Invalid)?;
        let reader = Reader::over(self.engine(&Layer::default()).map_err(unread)?)?;
        let originals = crate::storeops::about(crate::storeops::Scope::Launch, || {
            reader.paged(
                crate::storeops::Operation::Projects,
                "project list",
                project.as_str(),
                |token| {
                    let request = onetaskgraph_core::ProjectRequest {
                        sources: folders.clone(),
                        filters: Filters::default(),
                        paging: Paging {
                            limit: reader.page,
                            token,
                        },
                    };
                    let (engine, link) = (&reader.engine, &link);
                    async move {
                        engine
                            .projects_holding(&request, None, std::slice::from_ref(link))
                            .await
                    }
                },
            )
        })?;
        Ok(match originals.as_slice() {
            [original] => Some(original.id.to_string()),
            _ => None,
        })
    }

    /// Load this store's configuration, `flags` layered last, and build the engine it
    /// describes — afresh, every time.
    ///
    /// `flags` is what a command line's `--set` was to the store's CLI: the write-back
    /// declares its shadow source there, beside whatever the operator configured.
    pub(crate) fn engine(&self, flags: &Layer) -> std::result::Result<Built, ConfigError> {
        let Loaded {
            config, secrets, ..
        } = crate::spans::within("configuration:store", || {
            config::load(&self.dir, &self.environment, flags)
        })?;
        Ok(Built {
            // The one construction point, so every store call of this process reports to the
            // same sink; the gate admits every request at once and sends nothing of its own.
            engine: crate::spans::within("onetaskgraph:build", || {
                Engine::build(&config, &secrets).with_request_gate(crate::storerequests::gate())
            }),
            page: config.page_size(),
            config,
        })
    }

    /// Resolve the configuration before deciding whether a write-back store can be reused.
    pub(crate) fn validate(
        &self,
        flags: &Layer,
    ) -> std::result::Result<onetaskgraph_core::Config, ConfigError> {
        config::load(&self.dir, &self.environment, flags).map(|loaded| loaded.config)
    }

    /// Read one qualified project id as the plan it holds, keeping what a checker and the
    /// write-back need beside it.
    ///
    /// The project is external input, so every refusal it earns is made here,
    /// before a run is minted: a reserved key of the wrong JSON type, a key no
    /// plan field answers to, a task carrying no node id, and a dependency edge
    /// whose far end this plan cannot name.
    ///
    /// Beside the loaded plan, each task's own metadata map **verbatim** — including
    /// the keys outside this consumer's reserved namespace, which the mapping
    /// above drops because no plan field answers to them — and each task exactly as
    /// the store answered it. A consumer's check reads keys this engine does not, and
    /// the launch seeds the write-back's landed baseline from the tasks.
    pub(crate) fn read_plan(&self, project: &QualifiedId) -> std::result::Result<Read, Load> {
        self.read_plan_by(project, &mut crate::boundary::Onevcs::default())
    }

    /// [`read_plan`](Self::read_plan), by what `oracle` learns of the repositories it names.
    pub(crate) fn read_plan_by(
        &self,
        project: &QualifiedId,
        oracle: &mut dyn crate::boundary::Oracle,
    ) -> std::result::Result<Read, Load> {
        self.load(project, oracle)
    }

    /// One task, document or project, read by its qualified id.
    ///
    /// # Errors
    ///
    /// [`Error::Sibling`] for a configuration that does not load or a store that
    /// cannot answer, and for an id naming nothing.
    pub(crate) fn item(&self, id: &QualifiedId, kind: StoredKind) -> Result<StoredItem> {
        let built = self
            .engine(&Layer::default())
            .map_err(|error| Error::Sibling {
                tool: STORE,
                message: format!(
                    "the configuration discovered from {} cannot be read: {error}",
                    self.dir.display()
                ),
            })?;
        let reader = Reader::over(built)?;
        let global = id.global();
        let (content, metadata) = match kind {
            StoredKind::Document => {
                // llmlint: ignore[changed_behavior_has_e2e] a document is read here only by `template check --item`, which runs outside any run: nothing attaches it, so its count is held and dropped with the process by design (`storeops`'s module says why), and no run's record could show it. The seam it goes through, `Reader::call`, is the one every run journey's store operations are counted at.
                let read = reader
                    .call(
                        crate::storeops::Operation::Document,
                        reader.engine.document(&global),
                    )
                    .map_err(|error| failed("document show", id.as_str(), &error))?;
                let found = one(&global, "document show", read)?;
                (found.item.content, found.item.metadata)
            }
            StoredKind::Project => {
                let read = reader
                    .call(
                        crate::storeops::Operation::Project,
                        reader.engine.project(&global),
                    )
                    .map_err(|error| failed("project show", id.as_str(), &error))?;
                let found = one(&global, "project show", read)?;
                (found.item.content, found.item.metadata)
            }
            StoredKind::Task => {
                let found = reader.show(&global)?;
                (found.item.content, found.item.metadata)
            }
        };
        Ok(StoredItem {
            content: content.unwrap_or_default(),
            metadata: metadata.into_iter().collect(),
        })
    }

    /// Every document the store files under one project, in the order it lists them: one read
    /// of the project, so a project the store does not hold is refused by name, then the
    /// project's documents walked page by page.
    ///
    /// # Errors
    ///
    /// [`Error::Sibling`] for a configuration that does not load, a store that cannot answer,
    /// and a project the store does not hold.
    pub(crate) fn documents(
        &self,
        project: &QualifiedId,
    ) -> Result<(Qualified<Project>, Vec<Qualified<Document>>)> {
        let built = self
            .engine(&Layer::default())
            .map_err(|error| Error::Sibling {
                tool: STORE,
                message: format!(
                    "the configuration discovered from {} cannot be read: {error}",
                    self.dir.display()
                ),
            })?;
        let reader = Reader::over(built)?;
        let held = reader.project(project)?;
        Ok((held, reader.documents(project)?))
    }

    /// List documents of a plan already read, without reading its project again.
    pub(crate) fn plan_documents(
        &self,
        project: &QualifiedId,
        _read: &Read,
    ) -> Result<Vec<Qualified<Document>>> {
        let built = self
            .engine(&Layer::default())
            .map_err(|error| Error::Sibling {
                tool: STORE,
                message: format!(
                    "the configuration discovered from {} cannot be read: {error}",
                    self.dir.display()
                ),
            })?;
        let reader = Reader::over(built)?;
        reader.documents(project)
    }

    /// Load the plan using the project that its document listing already read.
    pub(crate) fn listed_plan(
        &self,
        project: &QualifiedId,
        held: Qualified<Project>,
    ) -> std::result::Result<Read, Load> {
        let built = self
            .engine(&Layer::default())
            .map_err(|error| Error::Sibling {
                tool: STORE,
                message: format!(
                    "the configuration discovered from {} cannot be read: {error}",
                    self.dir.display()
                ),
            })?;
        crate::storeops::about(crate::storeops::Scope::Launch, || {
            Reader::over(built)?.load_project(
                project,
                held,
                &mut crate::boundary::Onevcs::default(),
            )
        })
    }

    /// Where one plan reaches: the address its project answers at, and every repository its
    /// live tasks — its own and its members' — name, each once, sorted by origin. The
    /// project's own repository is where its source files projects, not work it concerns. What a plan-owned human task is filed with, so the store's human-task routes
    /// classify and place it as they would the plan's own work, and a reader of the filed
    /// task can follow it back to the plan.
    ///
    /// Read as the store holds it, not as a plan: the plan schema is the launch's to hold a
    /// project to, and a human item raised against it is owed whatever that schema says.
    ///
    /// # Errors
    ///
    /// [`Error::Sibling`] for a configuration that does not load, a store that cannot
    /// answer, and a project the store does not hold.
    pub(crate) fn plan_reach(&self, project: &QualifiedId) -> Result<PlanReach> {
        let built = self
            .engine(&Layer::default())
            .map_err(|error| Error::Sibling {
                tool: STORE,
                message: format!(
                    "the configuration discovered from {} cannot be read: {error}",
                    self.dir.display()
                ),
            })?;
        let reader = Reader::over(built)?;
        let held = reader.project(project)?;
        // llmlint: ignore[changed_behavior_has_e2e] a member project's tasks are read by the same `Reader::tasks` call, with the same member list, that every launch of a multi-source plan makes (`tests/e2e/multi_source.rs`); what the reach adds is only the repositories on the tasks that call answers, which `human_board_projection` drives for a home's own.
        let members = members_of(&held.id, &held.item.metadata.clone().into_iter().collect())
            .map_err(|why| Error::Sibling {
                tool: STORE,
                message: why,
            })?;
        let tasks = reader.tasks(project, &members)?;
        Ok(PlanReach::of(
            tracker_url(held.item.url),
            tasks.iter().map(|task| &task.item),
        ))
    }

    /// One project's own metadata, read within `within`: what a driver reads the project's
    /// claim out of, bounded so a store that does not answer cannot hold the reconcile loop.
    ///
    /// # Errors
    ///
    /// [`Error::Sibling`] for a configuration that does not load, a store that cannot answer
    /// or does not answer in time, and a project the store does not hold.
    pub(crate) fn project_metadata_within(
        &self,
        id: &QualifiedId,
        within: std::time::Duration,
    ) -> Result<BTreeMap<String, Value>> {
        self.project_metadata_asking(id, within)
            .map_err(|refused| refused.error)
    }

    /// [`project_metadata_within`](Self::project_metadata_within), answering a read that
    /// failed with the wait its source asked for before it is asked again, where it named one.
    ///
    /// # Errors
    ///
    /// As [`project_metadata_within`](Self::project_metadata_within).
    pub(crate) fn project_metadata_asking(
        &self,
        id: &QualifiedId,
        within: std::time::Duration,
    ) -> std::result::Result<BTreeMap<String, Value>, ReadRefused> {
        let built = self
            .engine(&Layer::default())
            .map_err(|error| Error::Sibling {
                tool: STORE,
                message: format!(
                    "the configuration discovered from {} cannot be read: {error}",
                    self.dir.display()
                ),
            })?;
        let reader = Reader::over(built)?;
        let global = id.global();
        let read = reader
            .call(crate::storeops::Operation::Project, async {
                crate::timescale::within(
                    "deadline:claim-read",
                    within,
                    reader.engine.project(&global),
                )
                .await
            })
            .map_err(|_| Error::Sibling {
                tool: STORE,
                message: format!(
                    "project show of '{}' did not answer within {} seconds",
                    id.as_str(),
                    within.as_secs()
                ),
            })?
            .map_err(|error| ReadRefused {
                error: failed("project show", id.as_str(), &error),
                wait: crate::writeback::engine_wait(&error),
            })?;
        let wait = crate::writeback::failures_wait(&read.errors);
        let found =
            one(&global, "project show", read).map_err(|error| ReadRefused { error, wait })?;
        Ok(found.item.metadata.into_iter().collect())
    }

    /// Set one key of one project's metadata, within `within`: what a driver claims,
    /// acknowledges, fences and releases by outside its write-back.
    ///
    /// A store whose configuration opted into the public boundary has the write checked as
    /// the write-back's are — by the linked `onevcs`, in process, over `term_scope`, the
    /// run's own — rather than by the commands that configuration names.
    ///
    /// # Errors
    ///
    /// As [`project_metadata_within`](Self::project_metadata_within).
    pub(crate) fn set_project_metadata_within(
        &self,
        id: &QualifiedId,
        key: &str,
        value: &Value,
        within: std::time::Duration,
        term_scope: &[String],
    ) -> Result<()> {
        let mut built = self
            .engine(&Layer::default())
            .map_err(|error| Error::Sibling {
                tool: STORE,
                message: format!(
                    "the configuration discovered from {} cannot be read: {error}",
                    self.dir.display()
                ),
            })?;
        // llmlint: ignore[changed_behavior_has_e2e] driven end to end by every `tests/e2e/publication_boundary.rs` journey that publishes — a store whose configuration opts into the boundary, where a driver's fence must land before its publication starts; without this policy each of them waited on a fence the store refused, which is how the gap was found.
        if built.engine.boundary_active() {
            built.engine = built
                .engine
                .with_write_policy(std::sync::Arc::new(crate::boundary::WritePolicy))
                .with_term_scope(Some(term_scope.to_vec()));
        }
        let reader = Reader::over(built)?;
        let named = MetadataKey::new(key.to_owned()).map_err(|why| Error::Sibling {
            tool: STORE,
            message: format!("project key '{key}': {why}"),
        })?;
        let global = id.global();
        reader
            .call(crate::storeops::Operation::ProjectMetadataSet, async {
                crate::timescale::within(
                    "deadline:claim-write",
                    within,
                    reader.engine.set_project_metadata(&global, &named, value),
                )
                .await
            })
            .map_err(|_| Error::Sibling {
                tool: STORE,
                message: format!(
                    "project metadata set of '{}' did not answer within {} seconds",
                    id.as_str(),
                    within.as_secs()
                ),
            })?
            .map_err(|error| failed("project metadata set", id.as_str(), &error))?;
        Ok(())
    }

    /// Set one key of one task's metadata, within `within`: what a continuing launch records
    /// the close of a withdrawn task's change request by, outside its write-back — a withdrawn
    /// task is no node, so no lineage of the run projects it.
    ///
    /// Checked by the public boundary exactly as [`set_project_metadata_within`]
    /// (Self::set_project_metadata_within) is.
    ///
    /// # Errors
    ///
    /// As [`set_project_metadata_within`](Self::set_project_metadata_within).
    pub(crate) fn set_task_metadata_within(
        &self,
        id: &QualifiedId,
        key: &str,
        value: &Value,
        within: std::time::Duration,
        term_scope: &[String],
    ) -> Result<()> {
        let mut built = self
            .engine(&Layer::default())
            .map_err(|error| Error::Sibling {
                tool: STORE,
                message: format!(
                    "the configuration discovered from {} cannot be read: {error}",
                    self.dir.display()
                ),
            })?;
        // llmlint: ignore[changed_behavior_has_e2e] the same policy the project write above carries, for the same reason; a withdrawal on a board opting into the boundary is a store configuration no withdrawal journey adds anything by repeating.
        if built.engine.boundary_active() {
            built.engine = built
                .engine
                .with_write_policy(std::sync::Arc::new(crate::boundary::WritePolicy))
                .with_term_scope(Some(term_scope.to_vec()));
        }
        let reader = Reader::over(built)?;
        let named = MetadataKey::new(key.to_owned()).map_err(|why| Error::Sibling {
            tool: STORE,
            message: format!("task key '{key}': {why}"),
        })?;
        let global = id.global();
        reader
            .call(crate::storeops::Operation::TaskMetadataSet, async {
                crate::timescale::within(
                    "deadline:withdrawal-write",
                    within,
                    reader.engine.set_task_metadata(&global, &named, value),
                )
                .await
            })
            .map_err(|_| Error::Sibling {
                tool: STORE,
                message: format!(
                    "task metadata set of '{}' did not answer within {} seconds",
                    id.as_str(),
                    within.as_secs()
                ),
            })?
            .map_err(|error| failed("task metadata set", id.as_str(), &error))?;
        Ok(())
    }

    /// Read again the dependency edges of each node `asked` names, of the graph `nodes` that
    /// was launched from `project`: what a run holding a node its launch could not read whole
    /// asks, to learn whether every source now answers and what the node's edges then say.
    ///
    /// `asked` names, beside each node, the sources it is held on. Nodes are read in id order,
    /// and once one source refuses a read, no node held on it is read again in this pass: the
    /// pass costs a source that is still refusing one request, however many nodes wait on it.
    /// A node passed over is absent from the answer, and its hold stands.
    ///
    /// A node is found by the task its `task_record` names — in its own `source`, or the
    /// project's where it names none — and an edge's far end is resolved against every node
    /// of `nodes` the same way, so a prerequisite reads back as the node id the run knows it
    /// by. A node carrying no task record is no task of the store and is not read.
    ///
    /// # Errors
    ///
    /// [`Error::Sibling`] for a configuration that does not load or a read the store fails
    /// outright, and a refusal for an edge whose far end this graph cannot name.
    pub(crate) fn reread(
        &self,
        project: &QualifiedId,
        nodes: &[Node],
        asked: &BTreeMap<String, BTreeSet<String>>,
    ) -> Result<BTreeMap<String, Reread>> {
        let built = self
            .engine(&Layer::default())
            .map_err(|error| Error::Sibling {
                tool: STORE,
                message: format!(
                    "the configuration discovered from {} cannot be read: {error}",
                    self.dir.display()
                ),
            })?;
        let reader = Reader::over(built)?;
        let task_of = |node: &Node| -> Option<GlobalId> {
            let record = node.task_record.as_ref()?;
            let source = record
                .source
                .as_ref()
                .map_or(project.source(), SourceName::as_str);
            QualifiedId::try_from(format!("{source}:{}", record.id))
                .ok()
                .map(|id| id.global())
        };
        let ids: Ids = nodes
            .iter()
            .filter_map(|node| Some((task_of(node)?.to_string(), node.id.clone())))
            .collect();
        let mut read = BTreeMap::new();
        let mut refused: BTreeSet<String> = BTreeSet::new();
        let by_id: BTreeMap<&str, &Node> =
            nodes.iter().map(|node| (node.id.as_str(), node)).collect();
        for (id, held_on) in asked {
            let Some(node) = by_id.get(id.as_str()) else {
                continue;
            };
            if !held_on.is_disjoint(&refused) {
                continue;
            }
            let Some(task) = task_of(node) else {
                continue;
            };
            // The graph is the launched one: what it withdrew was settled at its read.
            let (deps, unanswered) = crate::storeops::about(
                crate::storeops::Scope::Reread {
                    node: &node.id,
                    held_on,
                },
                || reader.deps(&task, &ids, &Withdrawn::new()),
            )
            .map_err(Error::from)?;
            refused.extend(unanswered.iter().map(|unasked| unasked.name()));
            read.insert(node.id.clone(), Reread { deps, unanswered });
        }
        Ok(read)
    }

    fn load(
        &self,
        project: &QualifiedId,
        oracle: &mut dyn crate::boundary::Oracle,
    ) -> std::result::Result<Read, Load> {
        let built = self
            .engine(&Layer::default())
            .map_err(|error| Error::Sibling {
                tool: STORE,
                message: format!(
                    "the configuration discovered from {} cannot be read: {error}",
                    self.dir.display()
                ),
            })?;
        crate::storeops::about(crate::storeops::Scope::Launch, || {
            Reader::over(built)?.load(project, oracle)
        })
    }
}

/// One store's attestations of one kind under one bar, asked and recorded through the linked
/// `onetaskgraph` engine's own attestation API — the check `onetaskgraph project attestation
/// check` makes and the record `onetaskgraph task attest` writes — so a record this build
/// attests is one that check answers `valid`, and one a host attested with the same exclusions
/// is one this build reads as valid.
pub(crate) struct Attesting {
    runtime: tokio::runtime::Runtime,
    engine: Engine,
    kind: onetaskgraph_core::attestation::AttestationKind,
    bar: onetaskgraph_core::attestation::AttestationLabel,
}

impl Attesting {
    /// The attestations of `kind` under `bar` the store discovered from `store`'s directory holds.
    ///
    /// # Errors
    ///
    /// [`Error::Sibling`] for a configuration that does not load or a store that cannot be
    /// called.
    pub(crate) fn of(
        store: &Store,
        kind: onetaskgraph_core::attestation::AttestationKind,
        bar: onetaskgraph_core::attestation::AttestationLabel,
    ) -> Result<Self> {
        let built = store
            .engine(&Layer::default())
            .map_err(|error| Error::Sibling {
                tool: STORE,
                message: format!(
                    "the configuration discovered from {} cannot be read: {error}",
                    store.dir.display()
                ),
            })?;
        Ok(Self {
            runtime: runtime().map_err(|error| Error::Sibling {
                tool: STORE,
                message: format!("the store cannot be called: {error}"),
            })?,
            engine: built.engine,
            kind,
            bar,
        })
    }

    /// Whether one task's record of the kind holds under the bar: the check `onetaskgraph
    /// project attestation check --tasks` makes of each task it lists.
    ///
    /// # Errors
    ///
    /// [`Error::Sibling`] for a store that cannot answer.
    pub(crate) fn task_valid(&self, task: &QualifiedId) -> Result<bool> {
        self.valid(onetaskgraph_plugin_api::MetadataRecord::Task, task)
    }

    /// Check the project and its outputs in batches by template, with content judged by the store and
    /// each record held to its own review bar by the caller.
    pub(crate) fn project_checks(
        &self,
        project: &QualifiedId,
        templates: &[String],
    ) -> Result<onetaskgraph_core::attestation::ProjectAttestationBatch> {
        batch_checks(
            &self.runtime,
            &self.engine,
            project,
            std::slice::from_ref(&self.kind),
            templates,
        )
    }

    /// Check only the project when outputs were explicitly left out of the review.
    pub(crate) fn project_valid(&self, project: &QualifiedId) -> Result<bool> {
        self.valid(onetaskgraph_plugin_api::MetadataRecord::Project, project)
    }

    fn valid(
        &self,
        record: onetaskgraph_plugin_api::MetadataRecord,
        id: &QualifiedId,
    ) -> Result<bool> {
        self.runtime
            .block_on(self.engine.check_attestation(
                record,
                &id.global(),
                &self.kind,
                Some(&self.bar),
            ))
            .map(|checked| checked.is_valid())
            .map_err(|error| failed("attestation check", id.as_str(), &error))
    }

    /// Record the kind on one task, the project or a document, by `by` under `bar`, leaving
    /// `excludes` out of its digest.
    ///
    /// # Errors
    ///
    /// [`Error::Sibling`] for a store that refused or could not take the write.
    pub(crate) fn attest(
        &self,
        record: onetaskgraph_plugin_api::MetadataRecord,
        id: &QualifiedId,
        by: &onetaskgraph_core::attestation::AttestationLabel,
        bar: &onetaskgraph_core::attestation::AttestationLabel,
        excludes: &[String],
    ) -> Result<()> {
        let request = onetaskgraph_core::AttestRequest {
            id: id.global(),
            kind: self.kind.clone(),
            by: by.clone(),
            bar: bar.clone(),
            excludes: excludes
                .iter()
                .map(|key| {
                    MetadataKey::new(key.as_str()).map_err(|why| {
                        Error::Invalid(format!(
                            "`{key}` is no metadata key an attestation can leave out: {why}"
                        ))
                    })
                })
                .collect::<Result<_>>()?,
            note: None,
            if_version: None,
        };
        self.runtime
            .block_on(self.engine.attest(record, &request))
            .map(|_| ())
            .map_err(|error| failed("attest", id.as_str(), &error))
    }
}

/// One store's document attestation checks, of any kind and under no bar, asked through the
/// linked `onetaskgraph` engine's own check — the one `onetaskgraph document attestation check`
/// makes, which reads an approval a hosted document holds as a comment before its metadata.
pub(crate) struct Checking {
    runtime: tokio::runtime::Runtime,
    engine: Engine,
}

impl Checking {
    /// The checks the store discovered from `store`'s directory answers.
    ///
    /// # Errors
    ///
    /// [`Error::Sibling`] for a configuration that does not load or a store that cannot be
    /// called.
    pub(crate) fn of(store: &Store) -> Result<Self> {
        let built = store
            .engine(&Layer::default())
            .map_err(|error| Error::Sibling {
                tool: STORE,
                message: format!(
                    "the configuration discovered from {} cannot be read: {error}",
                    store.dir.display()
                ),
            })?;
        Ok(Self {
            runtime: runtime().map_err(|error| Error::Sibling {
                tool: STORE,
                message: format!("the store cannot be called: {error}"),
            })?,
            engine: built.engine,
        })
    }

    /// Check every requested kind in one store batch per output template.
    pub(crate) fn project(
        &self,
        project: &QualifiedId,
        kinds: &[onetaskgraph_core::attestation::AttestationKind],
        templates: &[String],
    ) -> Result<onetaskgraph_core::attestation::ProjectAttestationBatch> {
        batch_checks(&self.runtime, &self.engine, project, kinds, templates)
    }
}

fn batch_checks(
    runtime: &tokio::runtime::Runtime,
    engine: &Engine,
    project: &QualifiedId,
    kinds: &[onetaskgraph_core::attestation::AttestationKind],
    templates: &[String],
) -> Result<onetaskgraph_core::attestation::ProjectAttestationBatch> {
    let requirements: Vec<_> = kinds
        .iter()
        .map(
            |kind| onetaskgraph_core::attestation::AttestationRequirement {
                kind: kind.clone(),
                bar: None,
            },
        )
        .collect();
    let mut entries = Vec::new();
    // The released batch accepts ANDed metadata predicates, so one call per template
    // keeps unrelated documents (and their possibly ambiguous approvals) out of the check.
    for template in templates {
        let predicate = onetaskgraph_plugin_api::MetadataMatch::new(
            MetadataKey::TEMPLATE_KEY,
            vec!["template".to_owned()],
            format!("onepipeline:{template}"),
        )
        .map_err(Error::Invalid)?;
        let checked = runtime
            .block_on(engine.check_project_attestations_batch(
                &project.global(),
                &requirements,
                &onetaskgraph_core::attestation::TaskCheckFilter::default(),
                &[predicate],
            ))
            .map_err(|error| failed("attestation check", project.as_str(), &error))?;
        entries.extend(checked.entries);
    }
    Ok(onetaskgraph_core::attestation::ProjectAttestationBatch {
        project: project.global(),
        entries,
    })
}

/// One engine, built from configuration for one logical command, and the page size that
/// configuration reads its pages at.
pub(crate) struct Built {
    pub engine: Engine,
    pub page: NonZeroU32,
    pub config: onetaskgraph_core::Config,
}

/// The environment the store is handed: this process's own, less [`RETIRED_BINARY_ENV`].
///
/// Read whole rather than filtered to the store's prefix, because it is also where a
/// source's credential comes from — a `github-projects` source's token is read from the
/// variable its configuration names — and where `secrets.env` is found.
pub(crate) fn environment() -> Environment {
    Environment::from_os_pairs(
        std::env::vars_os().filter(|(name, _)| name.as_os_str() != RETIRED_BINARY_ENV),
    )
}

/// Run one logical command's store calls to completion on a runtime of its own.
///
/// The store's plugin traits are async. Read commands own a current-thread runtime;
/// the write-back worker retains one alongside its engine for the worker's lifetime.
pub(crate) fn runtime() -> std::io::Result<tokio::runtime::Runtime> {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
}

/// How a project selector names a project: qualified only when its source is one this
/// configuration has, and a native id every selected source is asked about otherwise.
///
/// The store's CLI decided this for its `--project` argument, and it is the caller's to
/// decide now: `urn:project:1` is a qualified id only on a host with a source called
/// `urn`, and a native id full of colons on one without.
fn selector(engine: &Engine, project: &QualifiedId) -> ProjectSelector {
    let id = project.global();
    if engine.has(&id.source) {
        ProjectSelector::Qualified(id)
    } else {
        ProjectSelector::Native(NativeId::from(project.as_str()))
    }
}

/// One plan read's engine, and the runtime its calls are driven on.
struct Reader {
    runtime: tokio::runtime::Runtime,
    engine: Engine,
    page: NonZeroU32,
    /// Each edge from a remaining task onto a withdrawn one, as the read met it: collected over
    /// every task, so the refusal names each such dependent rather than the first.
    onto_withdrawn: std::cell::RefCell<Vec<OntoWithdrawn>>,
}

/// One remaining task depending on a withdrawn one.
#[derive(Debug, Clone)]
struct OntoWithdrawn {
    /// The dependent's qualified id.
    dependent: QualifiedId,
    /// The withdrawn task's qualified id.
    withdrawn: QualifiedId,
    /// The status name the store reports its cancellation under.
    status: String,
}

impl Reader {
    fn over(built: Built) -> Result<Self> {
        Ok(Self {
            runtime: runtime().map_err(|error| Error::Sibling {
                tool: STORE,
                message: format!("the store cannot be called: {error}"),
            })?,
            engine: built.engine,
            page: built.page,
            onto_withdrawn: std::cell::RefCell::new(Vec::new()),
        })
    }

    /// Drive one of the engine's futures to its end on this read's runtime, counting it as
    /// the store operation `operation`.
    fn call<T>(&self, operation: crate::storeops::Operation, future: impl Future<Output = T>) -> T {
        crate::storeops::record(operation);
        let _span = crate::spans::library("onetaskgraph", operation.as_str());
        self.runtime.block_on(future)
    }

    fn load(
        &self,
        project: &QualifiedId,
        oracle: &mut dyn crate::boundary::Oracle,
    ) -> std::result::Result<Read, Load> {
        let held = self.project(project)?;
        self.load_project(project, held, oracle)
    }

    fn load_project(
        &self,
        project: &QualifiedId,
        held: Qualified<Project>,
        oracle: &mut dyn crate::boundary::Oracle,
    ) -> std::result::Result<Read, Load> {
        let members = members_of(&held.id, &held.item.metadata.clone().into_iter().collect())
            .map_err(|why| Error::Sibling {
                tool: STORE,
                message: why,
            })?;
        let (tasks, withdrawn) = partition(self.tasks(project, &members)?)?;

        let mut document = Map::new();
        for (key, value) in &held.item.metadata {
            // The plan author's claim to the user's words is no plan field: it is
            // read off `Read::project_metadata` by `user_words::plan_claims`.
            if PROJECT_PROJECTION_ONLY.contains(&key.as_str()) || key == crate::user_words::PLAN_KEY
            {
                continue;
            }
            let Some(field) = key.strip_prefix(RESERVED) else {
                continue;
            };
            if field == "tasks" {
                return Err(
                    refused_plan(project.as_str(), TASKS_ARE_THE_PROJECTS.to_owned())
                        .field("tasks")
                        .into(),
                );
            }
            document.insert(field.to_owned(), value.clone());
        }
        // The project's own title is the plan's name where the reserved key
        // states none: a store's projects are named in the store, and restating
        // that name in metadata to launch one would be the same string twice.
        document
            .entry("name".to_owned())
            .or_insert_with(|| Value::String(held.item.title.clone()));

        // Every node id first, so a dependency edge is resolved against the
        // whole plan rather than against the part of it read so far. A node id
        // is what a dependency names a node by, so two tasks carrying one is a
        // collision the store is where to catch: both ends of it are the
        // author's to fix, and only here are both ends still nameable.
        let mut ids: Ids = BTreeMap::new();
        let mut claimed: BTreeMap<String, String> = BTreeMap::new();
        for task in &tasks {
            let whole = task.id.to_string();
            let id = node_id(&task.item.metadata)
                .map_err(|why| refused(&whole, format!("it {why}")).field("id"))?;
            if let Some(first) = claimed.insert(id.clone(), whole.clone()) {
                return Err(refused(
                    &whole,
                    format!("`{ID_KEY}` '{id}' is already the id of another task, '{first}'"),
                )
                .field("id")
                .into());
            }
            ids.insert(whole, id);
        }

        let mut nodes = Vec::with_capacity(tasks.len());
        let mut unanswered: BTreeMap<String, Vec<Unanswered>> = BTreeMap::new();
        for task in &tasks {
            let (node, unasked) = self.node(task, project, &ids, &withdrawn)?;
            if !unasked.is_empty() {
                unanswered.insert(ids[&task.id.to_string()].clone(), unasked);
            }
            nodes.push(node);
        }
        // Every remaining task still depending on a withdrawn one, named together before
        // anything else is checked: none of them can run without the work it was written to
        // wait for, and each is the author's to withdraw too.
        if let Some(refusal) = onto_withdrawn_refusal(&self.onto_withdrawn.borrow()) {
            return Err(refusal.into());
        }
        document.insert("tasks".to_owned(), Value::Array(nodes));

        let document = Value::Object(document);
        if let Some(retired) = crate::plan::retired_field_refusal(&document) {
            return Err(refused_plan(project.as_str(), retired).into());
        }
        // Each node on its own first, so a refusal names the task it is about;
        // the whole document afterwards, which is what refuses a plan-level key
        // no field answers to.
        for (task, node) in tasks.iter().zip(
            document["tasks"]
                .as_array()
                .expect("the nodes just written"),
        ) {
            let whole = task.id.to_string();
            // The node as its plan names it, beside the task it was read out of: a
            // task id is the store's, and only the node id is what the planner wrote.
            let named = |what: String| match node.get("id").and_then(Value::as_str) {
                Some(id) => format!("node '{id}': {what}"),
                None => what,
            };
            if let Some(version) = document["schema_version"]
                .as_u64()
                .filter(|v| *v < u64::from(crate::plan::PLAN_SCHEMA_VERSION))
            {
                // By the key and whatever it carries: a schema-2 document has no
                // `publish` to state, so even the default spelled out is a field that
                // version never had.
                for field in ["sets", "skills", "publish"] {
                    if node.get(field).is_some() {
                        return Err(refused(
                            &whole,
                            named(crate::plan::node_field_is_newer(field, version as u32)),
                        )
                        .field(field)
                        .into());
                    }
                }
            }
            read::<Node>(node.clone()).map_err(|error| {
                refused(
                    &whole,
                    named(format!(
                        "{error} — a node's fields are the reserved `{RESERVED}<field>` \
                         metadata keys on its task"
                    )),
                )
            })?;
        }
        let plan: Plan = read::<Plan>(document).map_err(|error| {
            refused_plan(
                project.as_str(),
                format!(
                    "{error} — a plan's settings are the reserved `{RESERVED}<field>` \
                     metadata keys on its project"
                ),
            )
        })?;
        // The graph's own rules, and then what each lifecycle node's destination
        // repository says about it — in that order, and the order is the point.
        // A node whose shape is wrong is refused for being wrong rather than for
        // what a repository would have said about a node no dispatch could have
        // run, and `consumes` naming something this node does not depend on is
        // still answered by the sentence that names the key. Both are the same
        // refusals `onepipeline start` and `onepipeline plan check` already make
        // here; running them at the read is what puts the second set of them
        // before anything is dispatched.
        if let Err(refusal) = crate::graph::check(&plan) {
            // A graph rule names the nodes it refuses. Where the plan also carries private
            // work into a public node — a public node landing what a private producer
            // kept, say — that is what the refusal is about, so the boundary's neutral
            // refusal of the same plan answers instead.
            crate::boundary::check(&plan, crate::boundary::Stage::Load, oracle)?;
            return Err(refusal.into());
        }
        crate::destination::check(&plan)?;
        crate::skills::check(&plan, None, &crate::skills::launch_dir(None))?;
        crate::boundary::check(&plan, crate::boundary::Stage::Load, oracle)?;
        // Keyed by node id, which the walk above has already established is
        // unique within the project: a plan that got this far has one task per
        // node and one node per task.
        let metadata = plan
            .tasks
            .iter()
            .map(|node| node.id.clone())
            .zip(
                tasks
                    .iter()
                    .map(|task| task.item.metadata.clone().into_iter().collect()),
            )
            .collect();
        let stored = plan
            .tasks
            .iter()
            .map(|node| node.id.clone())
            .zip(tasks.iter().map(|task| StoredTask {
                qualified: QualifiedId::from(&task.id),
                content: task.item.content.clone().unwrap_or_default(),
            }))
            .collect();
        let tasks = plan
            .tasks
            .iter()
            .map(|node| node.id.clone())
            .zip(tasks)
            .collect();
        let project_metadata = held.item.metadata.clone().into_iter().collect();
        let project_title = held.item.title.clone();
        let project_content = held.item.content.clone().unwrap_or_default();
        let project_repositories = held.item.repositories.clone();
        let project_url = tracker_url(held.item.url.clone());
        let mut withdrawn: Vec<WithdrawnTask> = withdrawn
            .into_values()
            .map(|withdrawn| withdrawn.task)
            .collect();
        withdrawn.sort_by_key(|task| task.position);
        Ok(Read {
            plan,
            metadata,
            stored,
            tasks,
            project_metadata,
            project_title,
            project_content,
            project_repositories,
            project_url,
            unanswered,
            withdrawn,
        })
    }

    /// One node, assembled out of its task — a task of the home project `home`, or of one of
    /// its members — beside each source its dependency read could not ask.
    fn node(
        &self,
        task: &Qualified<Task>,
        home: &QualifiedId,
        ids: &Ids,
        withdrawn: &Withdrawn,
    ) -> std::result::Result<(Value, Vec<Unanswered>), Load> {
        let whole = task.id.to_string();
        let mut node = Map::new();
        for (key, value) in &task.item.metadata {
            // As on the project: the author's claim, read off `Read::metadata`.
            if PROJECTION_ONLY.contains(&key.as_str()) || key == crate::user_words::PLAN_KEY {
                continue;
            }
            let Some(field) = key.strip_prefix(RESERVED) else {
                continue;
            };
            if let Some((_, whence)) = FILLED_FROM_THE_TASK
                .iter()
                .find(|(filled, _)| *filled == field)
            {
                return Err(refused(
                    &whole,
                    format!(
                        "`{RESERVED}{field}` is not a node field: a node's `{field}` is {whence}"
                    ),
                )
                .field(field)
                .into());
            }
            node.insert(field.to_owned(), value.clone());
        }
        // The task's own fields, which the mapping takes from the item rather
        // than from its metadata: a store shows a person a title, a body, and
        // the repositories the work concerns, and a plan reads those.
        if !task.item.title.trim().is_empty() {
            node.insert("title".to_owned(), Value::String(task.item.title.clone()));
        }
        // Trimmed here because `local-md` stopped trimming a body at 0.2.45: whitespace a
        // file ends its body with is the file's layout, not part of what a step is handed.
        if let Some(content) = task
            .item
            .content
            .as_deref()
            .map(str::trim)
            .filter(|c| !c.is_empty())
        {
            node.insert("task".to_owned(), Value::String(content.to_owned()));
        }
        // An entry that arrives bare names this task's own source, which is the store's
        // own rule for a bare id, applied by the store's own type. Anything still not a
        // qualified id is refused by the graph's node check, naming the node and the entry.
        if !task.item.delivers.is_empty() {
            let qualified = task
                .item
                .delivers
                .iter()
                .map(|entry| Value::String(entry.in_source(&task.id.source).to_string()))
                .collect();
            node.insert("delivers".to_owned(), Value::Array(qualified));
        }
        // The task's human-facing record, which is what a branch this node's session
        // cuts is named from. A blank key is the store's way of carrying none, as a
        // blank title is. A member's task names its own source, which is what the
        // write-back finds its item by; a home task's is the launched project's, and
        // is left unsaid so a plan read from one source records what it always did.
        let mut record = Map::new();
        record.insert(
            "id".to_owned(),
            Value::String(task.id.native.as_str().to_owned()),
        );
        if task.id.source.as_str() != home.source() {
            record.insert(
                "source".to_owned(),
                Value::String(task.id.source.as_str().to_owned()),
            );
        }
        if let Some(key) = task.item.key.as_ref().filter(|key| !key.trim().is_empty()) {
            record.insert("key".to_owned(), Value::String(key.clone()));
        }
        record.insert("title".to_owned(), Value::String(task.item.title.clone()));
        // Every repository the task names, where it names more than the one the node's
        // `repo` carries: each is one the work concerns, so each decides its clearance.
        if task.item.repositories.len() > 1 {
            record.insert(
                "repositories".to_owned(),
                Value::Array(
                    task.item
                        .repositories
                        .iter()
                        .map(|repository| Value::String(repository.as_str().to_owned()))
                        .collect(),
                ),
            );
        }
        // A human action's own store priority, which the item raised for it carries:
        // recorded only for a `kind: human` node with one, so every other record is
        // written exactly as before.
        if node.get("kind").and_then(Value::as_str) == Some("human")
            && task.item.priority != onetaskgraph_plugin_api::Priority::None
        {
            record.insert(
                "priority".to_owned(),
                Value::String(task.item.priority.as_str().to_owned()),
            );
        }
        node.insert("task_record".to_owned(), Value::Object(record));
        // The task's own visibility, as the store answers it: a task is classified by its
        // own declaration and its own repositories, never by the project it is filed under,
        // so a public task of a private coordinating project stays public. Its repositories
        // still decide its clearance (`crate::boundary`).
        let classification = task.item.classification;
        if !classification.is_public() {
            node.insert(
                "classification".to_owned(),
                Value::String(classification.as_str().to_owned()),
            );
        }
        match (task.item.repositories.first(), node.get("repo")) {
            (Some(_), Some(_)) => {
                return Err(refused(
                    &whole,
                    format!(
                        "it names a repository in both `repositories` and `{REPO_KEY}`; a node \
                         lands in one repository, and `{REPO_KEY}` is only for an identity a \
                         normalized origin cannot hold"
                    ),
                )
                .field("repo")
                .into())
            }
            (Some(repository), None) => {
                node.insert(
                    "repo".to_owned(),
                    Value::String(repository.as_str().to_owned()),
                );
            }
            (None, _) => {}
        }

        let (mut deps, unanswered) = self.deps(&task.id, ids, withdrawn)?;
        // A cross-DAG reference names another run's DAG, which is an item of no
        // source at all, so it is the one dependency that cannot be an edge.
        if let Some(carried) = node.remove("deps") {
            let listed: Vec<String> = serde_json::from_value(carried).map_err(|error| {
                refused(&whole, format!("`{RESERVED}deps` {error}")).field("deps")
            })?;
            for reference in listed {
                // Anything spelled as a cross-DAG reference is carried, well
                // formed or not: a malformed one is answered by the graph
                // module, which says what the shape has to be. What is refused
                // here is a dependency that never meant to leave this run.
                if !reference.starts_with(crate::crossdag::PREFIX) {
                    return Err(refused(
                        &whole,
                        format!("`{RESERVED}deps` names '{reference}': {DEPS_ARE_EDGES}"),
                    )
                    .field("deps")
                    .into());
                }
                deps.push(reference);
            }
        }
        if !deps.is_empty() {
            node.insert(
                "deps".to_owned(),
                Value::Array(deps.into_iter().map(Value::String).collect()),
            );
        }
        Ok((Value::Object(node), unanswered))
    }

    /// The node ids this task's own dependency edges point at, and each source declared
    /// private the read could not ask what it records of the task.
    ///
    /// Such a source may record a prerequisite of this task that no other source holds, so
    /// the ids are every edge this reader can be shown and not necessarily every edge there
    /// is: what the run does with a node read that way is [`crate::unanswered`]'s to decide.
    fn deps(
        &self,
        task: &GlobalId,
        ids: &Ids,
        withdrawn: &Withdrawn,
    ) -> std::result::Result<(Vec<String>, Vec<Unanswered>), Load> {
        let whole = task.to_string();
        let mut deps = Vec::new();
        let (edges, unasked) = self.edges(task)?;
        // A far end outside the plan in a source that could not be asked is the store's to
        // name and not this read's to resolve: asking that source for it would be refused the
        // same way, and the node is held on that source until a read finds it answering.
        let unasked_sources: BTreeSet<&str> = unasked
            .iter()
            .filter_map(|entry| entry.source())
            .map(|failure| failure.source.as_str())
            .collect();
        for edge in edges {
            if edge.from.kind != ItemKind::Task {
                return Err(Error::Sibling {
                    tool: STORE,
                    message: format!(
                        "asked for the dependencies of task '{}' and answered with an edge from \
                         a {}",
                        task,
                        kind(edge.from.kind)
                    ),
                }
                .into());
            }
            // The near end is the task whose dependencies were asked for. An
            // edge answering about a different one would put another task's
            // prerequisites on this node, which is a graph nobody wrote and a
            // run nothing could explain afterwards.
            if edge.from.id != *task {
                return Err(Error::Sibling {
                    tool: STORE,
                    message: format!(
                        "asked for the dependencies of '{}' and answered with an edge from \
                         '{}'",
                        task, edge.from.id
                    ),
                }
                .into());
            }
            // A plan's `deps` are the blocking ones; a `related` edge is a link the store
            // draws and not an ordering, so it is passed over rather than refused.
            if edge.kind != DependencyKind::Blocks {
                continue;
            }
            if unasked_sources.contains(edge.to.id.source.as_str())
                && !ids.contains_key(&edge.to.id.to_string())
            {
                continue;
            }
            let far = &edge.to;
            let both = format!("'{}' depends on '{}'", task, far.id);
            // A plan node is a task, so a `project` end — which the store's edges may
            // carry, at either level — is refused rather than read as a node.
            if far.kind != ItemKind::Task {
                return Err(refused(
                    &whole,
                    format!(
                        "{both}, which is a {} and not a node of a plan",
                        kind(far.kind)
                    ),
                )
                .field("deps")
                .into());
            }
            // A withdrawn prerequisite is refused rather than released: dropping the edge
            // would start this task without the work it was written to wait for.
            if let Some(status) = withdrawn.get(&far.id.to_string()) {
                self.onto_withdrawn.borrow_mut().push(OntoWithdrawn {
                    dependent: QualifiedId::from(task),
                    withdrawn: QualifiedId::from(&far.id),
                    status: status.name.clone(),
                });
                continue;
            }
            let resolved = match ids.get(&far.id.to_string()) {
                Some(id) => id.clone(),
                // A far end outside this project is still resolved through its
                // own `onepipeline.id`, because that is what a node id is: the
                // one name that survives a copy between two sources. What it
                // resolves to is then this plan's business, and a node id no
                // node of this plan carries is a dangling dependency.
                None => {
                    let far_task = self.show(&far.id).map_err(|error| {
                        refused(&whole, format!("{both}, which could not be read: {error}"))
                            .field("deps")
                    })?;
                    node_id(&far_task.item.metadata).map_err(|why| {
                        refused(&whole, format!("{both}, and the far task {why}")).field("deps")
                    })?
                }
            };
            deps.push(resolved);
        }
        Ok((deps, Unanswered::of(&unasked, crate::sys::now_millis())))
    }

    fn documents(&self, project: &QualifiedId) -> Result<Vec<Qualified<Document>>> {
        let selector = selector(&self.engine, project);
        // llmlint: ignore[changed_behavior_has_e2e] the `documents` line is written only by a process attached to a run (`storeops` holds it otherwise), and neither `plan outputs` nor `plan review` attaches to one, so no journey can observe it; the single walk itself is held by `tests/e2e/plan_outputs.rs`'s hosted journey, which counts the listing requests the Linear loopback was sent.
        self.paged(
            crate::storeops::Operation::Documents,
            "document list",
            project.as_str(),
            |token| {
                let request = onetaskgraph_core::DocumentRequest {
                    sources: match &selector {
                        ProjectSelector::Qualified(id) => vec![id.source.clone()],
                        _ => Vec::new(),
                    },
                    filters: onetaskgraph_core::DocumentFilters::default(),
                    project: selector.clone(),
                    paging: Paging {
                        limit: self.page,
                        token,
                    },
                };
                let engine = &self.engine;
                async move { engine.documents(&request).await }
            },
        )
    }

    fn project(&self, project: &QualifiedId) -> Result<Qualified<Project>> {
        let id = project.global();
        let read = self
            .call(
                crate::storeops::Operation::Project,
                self.engine.project(&id),
            )
            .map_err(|error| failed("project show", project.as_str(), &error))?;
        one(&id, "project show", read)
    }

    fn show(&self, task: &GlobalId) -> Result<Qualified<Task>> {
        let read = self
            .call(crate::storeops::Operation::Task, self.engine.task(task))
            .map_err(|error| failed("task show", &task.to_string(), &error))?;
        one(task, "task show", read)
    }

    /// Every task of one home project and of the member projects it names, each one
    /// that home's own or one of those members' own.
    ///
    /// A plan is a home project plus the member projects its `onetaskgraph.members`
    /// names, each in a source of its own, so the read asks the store for the home
    /// with its members and every task comes back qualified by its own source.
    ///
    /// A qualified home is read from the source it names, whatever the defaults are:
    /// the store keeps only the home's source out of the sources it is asked, so a read
    /// asking the defaults dropped a home they leave out, and the plan read as its
    /// members' tasks alone.
    ///
    /// Checked rather than assumed: the project selector is a filter this build asked a
    /// **third party**'s sources to apply, and a plan assembled out of an item from
    /// somewhere else would carry a node nobody put in this plan. Both halves
    /// of "somewhere else" are refused — a source holding neither the home nor a
    /// member, and another project of a source that does — because the two are
    /// different mistakes and neither is one a launch could report afterwards.
    /// Refused here, where the project asked for and the item answered with can both
    /// still be named.
    fn tasks(&self, project: &QualifiedId, members: &[GlobalId]) -> Result<Vec<Qualified<Task>>> {
        let selector = selector(&self.engine, project);
        let tasks = self.paged(
            crate::storeops::Operation::Tasks,
            "task list",
            project.as_str(),
            |token| {
                let request = TaskRequest {
                    sources: match &selector {
                        ProjectSelector::Qualified(id) => vec![id.source.clone()],
                        _ => Vec::new(),
                    },
                    filters: Filters::default(),
                    priorities: Vec::new(),
                    metadata: Vec::new(),
                    origin: None,
                    projected: Vec::new(),
                    project: selector.clone(),
                    commented_since: None,
                    // Asked only of a home that names members: the store learns them by reading the
                    // home again, and a plan of one source needs no second read of it.
                    include_members: !members.is_empty(),
                    paging: Paging {
                        limit: self.page,
                        token,
                    },
                };
                async move { self.engine.tasks(&request).await }
            },
        )?;
        for task in &tasks {
            if let Some(elsewhere) = stranger(task, project, members) {
                return Err(Error::Sibling {
                    tool: STORE,
                    message: format!(
                        "asked for the tasks of '{project}' and answered with '{}', which is \
                         {elsewhere}",
                        task.id
                    ),
                });
            }
        }
        Ok(tasks)
    }

    /// One task's dependency edges, and the sources declared private that could not be asked
    /// what they record of it.
    fn edges(
        &self,
        task: &GlobalId,
    ) -> Result<(Vec<QualifiedEdge>, Vec<onetaskgraph_core::Unanswered>)> {
        self.walk(
            crate::storeops::Operation::Dependencies,
            "task deps",
            &task.to_string(),
            |token| {
                let request = DependencyRequest {
                    id: task.clone(),
                    direction: Direction::DependsOn,
                    completeness: Completeness::NamingUnasked,
                    paging: Paging {
                        limit: self.page,
                        token,
                    },
                };
                async move { self.engine.task_dependencies(&request).await }
            },
        )
    }

    /// Every page of one query, walked to its end.
    ///
    /// A store pages, and a plan is the whole graph or it is not a plan: a
    /// launch that read the first page alone would execute a prefix of the
    /// project and never say which nodes it left out.
    ///
    /// A partial answer is not accepted: a source that could not answer is a plan this
    /// process cannot read, and a launch that proceeded on the sources that did answer
    /// would execute a graph missing whatever the absent one held.
    fn paged<T, F, Fut>(
        &self,
        operation: crate::storeops::Operation,
        query: &str,
        about: &str,
        page: F,
    ) -> Result<Vec<T>>
    where
        F: Fn(Option<PageToken>) -> Fut,
        Fut: Future<Output = std::result::Result<QueryResponse<T>, EngineError>>,
    {
        let (all, unasked) = self.walk(operation, query, about, page)?;
        // Only a dependency read fills `unanswered`, so a query answering one anyway is
        // answering in part, and refused as one.
        if !unasked.is_empty() {
            let named: Vec<String> = unasked
                .iter()
                .map(|entry| format!("{entry} could not be asked"))
                .collect();
            return Err(Error::Sibling {
                tool: STORE,
                message: format!(
                    "`{query}` of '{about}' answered in part: {}",
                    named.join("; ")
                ),
            });
        }
        Ok(all)
    }

    /// [`paged`](Self::paged), keeping each source the store reports in `unanswered` — a
    /// source declared private a dependency read could not ask — beside the items rather
    /// than refusing them. A failure in `errors` is refused as it is there.
    fn walk<T, F, Fut>(
        &self,
        operation: crate::storeops::Operation,
        query: &str,
        about: &str,
        page: F,
    ) -> Result<(Vec<T>, Vec<onetaskgraph_core::Unanswered>)>
    where
        F: Fn(Option<PageToken>) -> Fut,
        Fut: Future<Output = std::result::Result<QueryResponse<T>, EngineError>>,
    {
        let mut all = Vec::new();
        let mut unasked = Vec::new();
        let mut token: Option<PageToken> = None;
        let mut walked: std::collections::HashSet<PageToken> = std::collections::HashSet::new();
        loop {
            let response = self
                .call(operation, page(token.clone()))
                .map_err(|error| failed(query, about, &error))?;
            partial(query, about, &response.errors)?;
            all.extend(response.items);
            unasked.extend(response.unanswered);
            let Some(next) = response.next else {
                return Ok((all, unasked));
            };
            // A walk ends because a page says it is the last one. A token this walk
            // has already been handed ends nothing: it revisits a page, for ever, and a
            // launch that hung there would never say what it was waiting for. Every
            // token this walk has seen rather than only the last, because a response
            // cycling through two of them repeats just as endlessly and looks like
            // progress.
            if !walked.insert(next.clone()) {
                return Err(Error::Sibling {
                    tool: STORE,
                    message: format!(
                        "`{query}` of '{about}' answered with a continuation token that does \
                         not advance the walk, so the whole project can never be read"
                    ),
                });
            }
            token = Some(next);
        }
    }
}

/// A store read that was not answered, with how long its source asked to be left alone
/// first: `None` where it named no wait.
#[derive(Debug)]
pub(crate) struct ReadRefused {
    pub(crate) error: Error,
    pub(crate) wait: Option<std::time::Duration>,
}

impl From<Error> for ReadRefused {
    fn from(error: Error) -> Self {
        Self { error, wait: None }
    }
}

/// An engine's refusal to run one query, as the refusal a launch reports.
fn failed(query: &str, about: &str, error: &EngineError) -> Error {
    Error::Sibling {
        tool: STORE,
        message: format!("`{query}` of '{about}' failed: {error}"),
    }
}

/// A partial answer, refused naming each source that could not contribute.
fn partial(query: &str, about: &str, errors: &[SourceFailure]) -> Result<()> {
    if errors.is_empty() {
        return Ok(());
    }
    let named: Vec<String> = errors
        .iter()
        .map(|failure| {
            format!(
                "source {} could not answer: {}",
                failure.source, failure.error
            )
        })
        .collect();
    Err(Error::Sibling {
        tool: STORE,
        message: format!(
            "`{query}` of '{about}' answered in part: {}",
            named.join("; ")
        ),
    })
}

/// Why `task` is no task of the plan whose home is `home` and whose members are `members`, or
/// `None` where it is one: a task of the home's project in the home's source, or of a member's
/// project in that member's source.
fn stranger(
    task: &Qualified<Task>,
    home: &QualifiedId,
    members: &[GlobalId],
) -> Option<&'static str> {
    let expected = if task.id.source.as_str() == home.source() {
        Some(home.native())
    } else {
        members
            .iter()
            .find(|member| member.source == task.id.source)
            .map(|member| member.native.as_str())
    };
    match (&task.item.project, expected) {
        // llmlint: ignore[changed_behavior_has_e2e] the linked store answers a members read with the home's own project in its source and each member's in theirs, by construction, so no configuration a journey can write reaches this arm through the CLI; it defends a third party's source, and `taskgraph::tests::a_task_of_neither_the_home_nor_a_member_is_named_for_what_it_is` holds every arm.
        (_, None) => Some("an item of a source holding neither the home nor a member"),
        (Some(named), Some(expected)) if named.as_str() != expected => {
            Some("a task of another project")
        }
        (None, Some(_)) => Some("a task of no project at all"),
        (Some(_), Some(_)) => None,
    }
}

/// The member projects the home `home` names at `onetaskgraph.members`: none where it names
/// no such key.
///
/// External input, held to the store's own rule for the list rather than trimmed to what
/// parses: a list of qualified project ids, none in the home's source and at most one per
/// source. A list that breaks it is refused naming the home and why, because a plan read as
/// though it had fewer members than it does would leave a member's tasks out silently.
pub(crate) fn members_of(
    home: &GlobalId,
    metadata: &BTreeMap<String, Value>,
) -> std::result::Result<Vec<GlobalId>, String> {
    let key = MetadataKey::MEMBERS_KEY;
    let Some(value) = metadata.get(key) else {
        return Ok(Vec::new());
    };
    let refuse = |why: String| {
        format!(
            "{home} records {key} as {value}, which {why}; a home's member list is a list of \
             qualified project ids, at most one per source and none in the home's own"
        )
    };
    let Value::Array(entries) = value else {
        return Err(refuse("is not a list".to_owned()));
    };
    let mut members: Vec<GlobalId> = Vec::new();
    for entry in entries {
        let member = entry
            .as_str()
            .and_then(|entry| entry.parse::<GlobalId>().ok())
            .ok_or_else(|| refuse(format!("holds {entry}, which is not a qualified id")))?;
        if member.source == home.source || members.iter().any(|kept| kept.source == member.source) {
            return Err(refuse(format!(
                "names {member}, a second project in {}",
                member.source
            )));
        }
        members.push(member);
    }
    Ok(members)
}

/// What one end of a dependency edge names, as a refusal says it.
fn kind(kind: ItemKind) -> &'static str {
    match kind {
        ItemKind::Task => "task",
        ItemKind::Project => "project",
    }
}

/// The node ids of one project, by the **whole** qualified id of the task
/// carrying each.
///
/// The whole id and not its native half: a lookup that matched on the half would
/// have to establish separately that the source agreed, and the pair of checks
/// is one thing said twice — with only one of them in the type.
type Ids = BTreeMap<String, String>;

/// The tasks of one project a person withdrew, by the **whole** qualified id of each, with
/// the status name the store reports its cancellation under.
type Withdrawn = BTreeMap<String, WithdrawnStatus>;

/// One withdrawn task as the partition met it.
#[derive(Debug, Clone)]
struct WithdrawnStatus {
    /// The status name the store reports its cancellation under.
    name: String,
    /// What a continuing launch reads of it.
    task: WithdrawnTask,
}

/// A task a person withdrew from the plan, as a continuing launch reads it to close the change
/// request its settlement records: see `continuation::withdrawing_of`.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct WithdrawnTask {
    /// Its qualified id.
    pub(crate) id: QualifiedId,
    /// The node id it carries, where it carries one.
    // llmlint: ignore[invalid_states_unrepresentable] a node id is the plain `String` every map of `Read` keys by, read here through the same `node_id` the plan's own tasks are.
    pub(crate) node: Option<String>,
    /// Its first repository, the one its node's `repo` would be.
    // llmlint: ignore[invalid_states_unrepresentable] a repository is the plain `String` the plan's own `Node::repo` is — an identity, alias or path `onevcs` resolves — read here through the same mapping and handed to `onevcs::CloseRequest::repo`, a `String` too.
    pub(crate) repo: Option<String>,
    /// Its metadata, verbatim.
    pub(crate) metadata: Map<String, Value>,
    /// Where the store answered it among the project's tasks.
    pub(crate) position: usize,
}

/// Split a project's tasks into the ones that become nodes and the ones a person withdrew.
///
/// Partition before claiming IDs or reading edges: excluded items must never enter the
/// write-back baseline. Entry 137 of `docs/contract-divergences.md` defines membership.
fn partition(
    tasks: Vec<Qualified<Task>>,
) -> std::result::Result<(Vec<Qualified<Task>>, Withdrawn), Load> {
    let mut kept = Vec::with_capacity(tasks.len());
    let mut withdrawn = Withdrawn::new();
    for (position, task) in tasks.into_iter().enumerate() {
        if task.item.status.category != StatusCategory::Cancelled {
            kept.push(task);
            continue;
        }
        let whole = task.id.to_string();
        let metadata: Map<String, Value> = task.item.metadata.clone().into_iter().collect();
        let projected = match metadata.get(PROJECTED_STATUS_KEY) {
            None => None,
            Some(value) => Some(
                serde_json::from_value::<crate::writeback::ProjectedStatus>(value.clone())
                    .map_err(|why| {
                        refused(
                            &whole,
                            format!("`{PROJECTED_STATUS_KEY}` is not a projected status: {why}"),
                        )
                    })?,
            ),
        };
        let closed_by_the_engine = projected
            .is_none_or(|word| word == crate::writeback::ProjectedStatus::Cancelled)
            && crate::continuation::cancelled_by_the_engine(&whole, &metadata)?;
        if closed_by_the_engine {
            kept.push(task);
        } else {
            let read = WithdrawnTask {
                id: QualifiedId::from(&task.id),
                node: node_id(&task.item.metadata).ok(),
                repo: task
                    .item
                    .repositories
                    .first()
                    .map(|repository| repository.as_str().to_owned())
                    .or_else(|| {
                        metadata
                            .get(&format!("{RESERVED}repo"))
                            .and_then(Value::as_str)
                            .map(str::to_owned)
                    }),
                metadata,
                position,
            };
            withdrawn.insert(
                whole,
                WithdrawnStatus {
                    name: task.item.status.name.clone(),
                    task: read,
                },
            );
        }
    }
    Ok((kept, withdrawn))
}

/// The reserved id one task carries, or why it has none.
///
/// The reason alone, phrased to follow a subject, because both callers name a
/// different one: the task itself where a plan is being assembled, and the far
/// end of a dependency edge where one is being resolved.
fn node_id(metadata: &BTreeMap<String, Value>) -> std::result::Result<String, String> {
    match metadata.get(ID_KEY) {
        Some(Value::String(id)) if !id.trim().is_empty() => Ok(id.clone()),
        Some(Value::String(_)) | None => Err(format!(
            "carries no `{ID_KEY}`, which is the node id this plan's dependencies name it by"
        )),
        Some(other) => Err(format!(
            "carries `{ID_KEY}` as {other}, and a node id is a string"
        )),
    }
}

/// Read one assembled document through the schema, naming the field that
/// refused it.
///
/// `serde_json`'s own error says the type it wanted and not where it wanted it,
/// and a project's fields are metadata keys a person wrote by hand — so the path
/// is the whole of what makes the refusal actionable, and a nested one (a step's
/// own budget, say) is unreachable without it. A graph document read once its
/// overrides are applied is read through it for the same reason: it no longer
/// carries the line a key was written on.
pub(crate) fn read<T: serde::de::DeserializeOwned>(
    document: Value,
) -> std::result::Result<T, String> {
    serde_path_to_error::deserialize(document).map_err(|error| match error.path().to_string() {
        path if path == "." => error.into_inner().to_string(),
        path => format!("{path}: {}", error.into_inner()),
    })
}

/// A refusal about one **task** of the project, named by the store id it has.
///
/// The store id and not the node id: a task carrying no `onepipeline.id` has no
/// node id to be named by, and the two halves of that mistake are both in the
/// store.
fn refused(id: &str, what: String) -> Refusal {
    Refusal::about(id, format!("{id}: {what}"))
}

/// The one refusal every remaining task still depending on a withdrawn one earns, naming each
/// such dependent and how to proceed — or `None` where there is none.
fn onto_withdrawn_refusal(edges: &[OntoWithdrawn]) -> Option<Refusal> {
    let first = edges.first()?;
    let said: Vec<String> = edges
        .iter()
        .map(|edge| {
            format!(
                "'{}' depends on '{}', which is withdrawn — the store reports it cancelled, as \
                 '{}' — so no node is made of it",
                edge.dependent.as_str(),
                edge.withdrawn.as_str(),
                edge.status
            )
        })
        .collect();
    let mut dependents: Vec<&str> = edges.iter().map(|edge| edge.dependent.as_str()).collect();
    dependents.dedup();
    let mut parents: Vec<&str> = edges.iter().map(|edge| edge.withdrawn.as_str()).collect();
    parents.sort_unstable();
    parents.dedup();
    let quoted = |ids: &[&str]| {
        ids.iter()
            .map(|id| format!("'{id}'"))
            .collect::<Vec<_>>()
            .join(", ")
    };
    Some(
        refused(
            first.dependent.as_str(),
            format!(
                "{}. To proceed, withdraw {} too, or keep {}: moving a stacked draft off a \
                 removed parent is not supported",
                said.join("; "),
                quoted(&dependents),
                quoted(&parents)
            ),
        )
        .field("deps"),
    )
}

/// A refusal about the **project**, which is no node of the plan it holds.
fn refused_plan(id: &str, what: String) -> Refusal {
    Refusal::plain(format!("{id}: {what}"))
}

/// The digest of each node's stored body the engine itself wrote, by node id: each whose
/// [`BODY_DIGEST_KEY`] is the digest of the body it stands beside. A key left over from a body
/// since replaced by hand or rendered again vouches for nothing and is left out, so the run's
/// first write of that task takes it off.
pub(crate) fn engine_bodies(read: &Read) -> BTreeMap<String, onetaskgraph_core::Sha256Digest> {
    read.stored
        .iter()
        .filter_map(|(node, stored)| {
            let recorded = read.metadata.get(node)?.get(BODY_DIGEST_KEY);
            let digest = crate::templates::engine_body_digest(recorded, &stored.content)?;
            Some((node.clone(), digest))
        })
        .collect()
}

/// The content digest of each node's task as `read` holds it, by node id: what a launch records
/// for every settlement its run writes as `task_digest`, and compares a stored one against.
///
/// Computed by the linked `onetaskgraph`'s own public digest,
/// [`onetaskgraph_core::attestation::content_digest`] — the one an attestation's
/// `content_digest` is taken with — over the task's title, body, repositories and metadata, and
/// its dependency edges onto the plan's other tasks, leaving out every task key `plan
/// writeback-keys` lists. So what the write-back writes, an attestation and a copy link — the
/// last two in the store's reserved namespace, which that digest never reads — change nothing.
/// A far end is named by its own qualified id: the lineage root of a task copied from nowhere,
/// which is what an attestation names it by too. A blank title is read as the node's id, which
/// is what the write-back writes in its place. A node the read holds no stored task for has no
/// digest.
pub(crate) fn task_digests(read: &Read) -> BTreeMap<String, onetaskgraph_core::Sha256Digest> {
    use onetaskgraph_core::attestation::{content_digest, Authored, AuthoredEdge, FarEnd};
    use onetaskgraph_plugin_api::{DependencyKind, ItemKind, MetadataKey};
    let excludes: Vec<MetadataKey> = crate::writeback::writeback_keys()
        .task
        .iter()
        .filter_map(|key| MetadataKey::new(key.as_str()).ok())
        .collect();
    read.plan
        .tasks
        .iter()
        .filter_map(|node| {
            let task = read.tasks.get(&node.id)?;
            let depends_on = node
                .deps
                .iter()
                .filter_map(|dep| read.tasks.get(dep))
                .map(|far| AuthoredEdge {
                    kind: DependencyKind::Blocks,
                    far: ItemKind::Task,
                    end: FarEnd::Lineage(far.id.clone()),
                })
                .collect();
            // The title as the write-back writes it: a blank one is projected as the node's
            // id, so a task nobody titled reads the same before its first run and after it.
            let title = match task.item.title.trim() {
                "" => node.id.as_str(),
                _ => task.item.title.as_str(),
            };
            let authored = Authored {
                title,
                content: task.item.content.as_deref(),
                repositories: &task.item.repositories,
                metadata: &task.item.metadata,
                depends_on,
            };
            Some((node.id.clone(), content_digest(&authored, &excludes)))
        })
        .collect()
}

/// One project, read.
pub(crate) struct Read {
    /// The plan the engine loaded, every default resolved.
    pub plan: Plan,
    /// Each task's own metadata map, verbatim, by node id.
    pub metadata: BTreeMap<String, Map<String, Value>>,
    /// Each task exactly as the store answered it, by node id: what the write-back's landed
    /// baseline is seeded from, so its first projection re-reads nothing the launch just read.
    pub tasks: BTreeMap<String, Qualified<Task>>,
    /// The project's own metadata, verbatim.
    pub project_metadata: BTreeMap<String, Value>,
    /// The project's own title, as the store answered it.
    pub project_title: String,
    /// The project's own content, as the store answered it; empty where it has none.
    pub project_content: String,
    /// The repositories the project's own record names, as the store answered them.
    pub project_repositories: Vec<onetaskgraph_plugin_api::Repository>,
    /// The address the project answers at, where its source gives one that is an HTTPS
    /// address with no credentials in it.
    pub project_url: Option<onetaskgraph_core::task_projection::TrackerUrl>,
    /// Each task's qualified id and its content exactly as stored, by node id: what a
    /// rendered-only check digests, before the mapping trims it into a node's `task`.
    pub stored: BTreeMap<String, StoredTask>,
    /// Each node whose dependency read could not ask a source declared private what it
    /// records of the node's task, by node id, with those sources. Absent for every node
    /// read whole.
    pub unanswered: BTreeMap<String, Vec<Unanswered>>,
    /// Each task a person withdrew, in the order the store answered them: no node of the plan,
    /// read for the change request a continuing launch closes.
    pub withdrawn: Vec<WithdrawnTask>,
}

/// What a dependency read could not ask, and why: a source declared private, or a tracker an
/// opaque edge names that no source configured here is.
///
/// The store's own [`onetaskgraph_core::Unanswered`], kept structured rather than reduced to
/// text: the hold record's `cause` and, for a rate limit naming its reset, the instant the
/// source may be asked again are what the run decides when to read it again by.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Unanswered {
    /// Who could not be asked, and what kind of not answering it was.
    pub who: Unasked,
    /// Why it did not answer, in the store's own words.
    pub reason: String,
}

/// Who a dependency read could not ask, each with only the account its kind can carry.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Unasked {
    /// A configured source, and why it could not be asked.
    Source {
        source: SourceName,
        cause: SourceCause,
    },
    /// The tracker an opaque edge names, which no source configured here is.
    Tracker(onetaskgraph_plugin_api::Designator),
    /// A source a hold a build before the cause was recorded names: read and said as it was
    /// written, with no cause and no reset.
    Recorded(SourceName),
}

/// Why a configured source could not be asked.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum SourceCause {
    /// It asked the reader to slow down, naming — where it did — the epoch milliseconds it may
    /// be asked again at: the read's instant plus its `retry_after_seconds`.
    RateLimited { retry_at_ms: Option<u64> },
    /// Its credential was absent, malformed or refused.
    Auth,
    /// It could not be reached, or answered in a way no wait or credential is known to fix.
    Unavailable,
}

/// Why something could not be asked, as a `node-held` record's `cause` spells it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub(crate) enum Cause {
    /// It asked the reader to slow down.
    RateLimited,
    /// Its credential was absent, malformed or refused.
    Auth,
    /// It could not be reached, or answered in a way no wait or credential is known to fix.
    Unavailable,
    /// The tracker an edge names is no source configured here.
    Unconfigured,
}

impl Cause {
    /// Every cause, in the order the record's vocabulary lists them.
    pub(crate) const ALL: [Self; 4] = [
        Self::RateLimited,
        Self::Auth,
        Self::Unavailable,
        Self::Unconfigured,
    ];

    /// The word the record carries.
    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Self::RateLimited => "rate-limited",
            Self::Auth => "auth",
            Self::Unavailable => "unavailable",
            Self::Unconfigured => "unconfigured",
        }
    }

    /// The cause a recorded word names, or `None` for a word this build does not know.
    pub(crate) fn of_word(word: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|cause| cause.as_str() == word)
    }
}

impl SourceCause {
    /// The cause of one source failure, and a rate limit's reset counted from `now_ms`. A
    /// configuration the source refused, or an answer it could not give, is `unavailable`: no
    /// wait and no credential is known to change it.
    fn of_error(error: &onetaskgraph_plugin_api::SourceError, now_ms: u64) -> Self {
        use onetaskgraph_plugin_api::SourceError;
        match error {
            SourceError::RateLimited {
                retry_after_seconds,
                ..
            } => Self::RateLimited {
                retry_at_ms: retry_after_seconds
                    .map(|seconds| now_ms.saturating_add(seconds.saturating_mul(1_000))),
            },
            SourceError::Auth { .. } => Self::Auth,
            // The store names in `unanswered` only a source that could not answer — refused
            // its credential, unreachable, rate limited — and fails the read on any other
            // error, so these three arms are the match's exhaustiveness, which
            // `taskgraph::tests::an_unanswered_source_keeps_its_cause_and_a_rate_limit_its_reset`
            // holds.
            SourceError::Unavailable { .. }
            | SourceError::Refused { .. }
            | SourceError::Malformed { .. }
            | SourceError::Config { .. } => Self::Unavailable,
        }
    }
}

impl Unanswered {
    /// Each source or tracker the store's answer names, once, in name order: a read that
    /// walked several pages meets the same source on each, and the first account of it
    /// stands. A rate limit naming how long to wait is stamped with the instant that ends,
    /// counted from `now_ms`.
    pub(crate) fn of(unanswered: &[onetaskgraph_core::Unanswered], now_ms: u64) -> Vec<Self> {
        let mut named: BTreeMap<String, Self> = BTreeMap::new();
        for entry in unanswered {
            let read = match entry {
                onetaskgraph_core::Unanswered::Source(failure) => Self {
                    who: Unasked::Source {
                        source: failure.source.clone(),
                        cause: SourceCause::of_error(&failure.error, now_ms),
                    },
                    reason: failure.error.to_string(),
                },
                onetaskgraph_core::Unanswered::Designator(unresolved) => Self {
                    who: Unasked::Tracker(unresolved.designator.clone()),
                    reason: unresolved.reason.as_str().to_owned(),
                },
            };
            named.entry(read.name()).or_insert(read);
        }
        named.into_values().collect()
    }

    /// What the record's `source` names it by: the source's configured name, or the
    /// designator of a tracker no configured source is.
    pub(crate) fn name(&self) -> String {
        match &self.who {
            Unasked::Source { source, .. } | Unasked::Recorded(source) => source.to_string(),
            Unasked::Tracker(designator) => designator.to_string(),
        }
    }

    /// The record's `cause`, or `None` for a hold journalled before it was recorded.
    pub(crate) fn cause(&self) -> Option<Cause> {
        match &self.who {
            Unasked::Source { cause, .. } => Some(match cause {
                SourceCause::RateLimited { .. } => Cause::RateLimited,
                SourceCause::Auth => Cause::Auth,
                SourceCause::Unavailable => Cause::Unavailable,
            }),
            Unasked::Tracker(_) => Some(Cause::Unconfigured),
            Unasked::Recorded(_) => None,
        }
    }

    /// The reset a rate-limited source named, as the epoch milliseconds it falls at.
    pub(crate) fn retry_at_ms(&self) -> Option<u64> {
        match &self.who {
            Unasked::Source {
                cause: SourceCause::RateLimited { retry_at_ms },
                ..
            } => *retry_at_ms,
            _ => None,
        }
    }
}

/// One node's dependency edges, read again: the node ids they point at, and the sources
/// declared private that still could not be asked.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Reread {
    /// The node ids this read resolved the task's edges to.
    pub deps: Vec<String>,
    /// The sources it could not ask; empty for a read that asked every one.
    pub unanswered: Vec<Unanswered>,
}

pub(crate) struct StoredTask {
    pub qualified: QualifiedId,
    /// Byte for byte; empty where the task has none.
    pub content: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum StoredKind {
    Task,
    Document,
    Project,
}

/// Where a plan reaches, as [`Store::plan_reach`] reads it.
pub(crate) struct PlanReach {
    /// The address the plan's project answers at, where its source gives one an absolute
    /// HTTPS address with no credentials in it — the only kind a reader is handed as a link.
    pub url: Option<onetaskgraph_core::task_projection::TrackerUrl>,
    /// Every repository the plan's live tasks name, each once, sorted by origin.
    pub repositories: Vec<onetaskgraph_plugin_api::Repository>,
}

/// The address a store answered a project at, where it is one a reader may be handed as a link:
/// an HTTPS address with no credentials in it.
fn tracker_url(url: Option<String>) -> Option<onetaskgraph_core::task_projection::TrackerUrl> {
    url.and_then(|url| onetaskgraph_core::task_projection::TrackerUrl::new(url).ok())
}

impl PlanReach {
    /// The reach of a project answering at `url` whose tasks — its own and its members' —
    /// are `tasks`: every repository a task not cancelled names, each once, sorted by origin.
    pub(crate) fn of<'a>(
        url: Option<onetaskgraph_core::task_projection::TrackerUrl>,
        tasks: impl Iterator<Item = &'a Task>,
    ) -> Self {
        let mut repositories: Vec<onetaskgraph_plugin_api::Repository> = Vec::new();
        let live = tasks
            .filter(|task| task.status.category != StatusCategory::Cancelled)
            .flat_map(|task| task.repositories.iter());
        for repository in live {
            if !repositories.contains(repository) {
                repositories.push(repository.clone());
            }
        }
        repositories.sort_by(|a, b| a.as_str().cmp(b.as_str()));
        Self { url, repositories }
    }

    /// The reach a launch's read of its plan already holds: what [`Store::plan_reach`] would
    /// read again, taken from the project and the tasks that read answered.
    pub(crate) fn of_read(read: &Read) -> Self {
        Self::of(
            read.project_url.clone(),
            read.tasks.values().map(|task| &task.item),
        )
    }
}

pub(crate) struct StoredItem {
    pub content: String,
    pub metadata: BTreeMap<String, Value>,
}

/// Why a project did not become a plan.
///
/// The two are different answers and are kept apart: the schema **refused** what
/// the project says, or the project could not be **read** at all — a
/// configuration that does not load, a source that could not answer, a project
/// that names nothing. A caller
/// that collapsed them would report a store outage as a plan its author has to
/// fix.
pub(crate) enum Load {
    /// The schema refused it, and this is what about.
    Refused(Refusal),
    /// It could not be read.
    Unreadable(Error),
}

impl From<Refusal> for Load {
    fn from(refusal: Refusal) -> Self {
        Self::Refused(refusal)
    }
}

impl From<Error> for Load {
    fn from(error: Error) -> Self {
        Self::Unreadable(error)
    }
}

impl From<Load> for Error {
    fn from(load: Load) -> Self {
        match load {
            Load::Refused(refusal) => refusal.into(),
            Load::Unreadable(error) => error,
        }
    }
}

/// Every id in this module: a `<source>:<native>` pair, parsed once where it
/// arrives and never re-split afterwards.
///
/// A bare id names nothing — a store may hold several sources and a native id is
/// only unique within one — so an unqualified one is refused at the boundary
/// rather than carried inwards for some later layer to notice. The boundary is the
/// id a person types and the ids a run records; every id the store answers with
/// arrives as the store's own [`GlobalId`], which that library has already
/// qualified.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct QualifiedId {
    whole: String,
    /// Where the colon is, so both halves are slices of `whole`.
    colon: usize,
}

impl QualifiedId {
    pub fn source(&self) -> &str {
        &self.whole[..self.colon]
    }

    /// May contain colons freely: the split is on the first.
    pub fn native(&self) -> &str {
        &self.whole[self.colon + 1..]
    }

    pub fn as_str(&self) -> &str {
        &self.whole
    }

    /// The same id as the store's own type, which is what every call into it names.
    ///
    /// Infallible, because the two agree on what a qualified id is: a source name the
    /// store's own [`SourceName`] parser accepted where this id was parsed, and a native id
    /// that is not empty.
    pub(crate) fn global(&self) -> GlobalId {
        GlobalId::new(
            SourceName::new(self.source())
                .expect("a qualified id's source is a source name the store accepts"),
            NativeId::from(self.native()),
        )
    }
}

impl From<&GlobalId> for QualifiedId {
    /// An id the store answered with, which that library has already qualified: its
    /// source name holds no colon, so the first one is where the two halves meet.
    fn from(id: &GlobalId) -> Self {
        let whole = id.to_string();
        let colon = whole
            .find(':')
            .expect("a store id is written `<source>:<native>`");
        Self { whole, colon }
    }
}

impl TryFrom<String> for QualifiedId {
    type Error = String;

    /// The source half is held to the store's own [`SourceName`] parser, whose words say
    /// what a source name is when one is not; the native half is the upstream system's
    /// opaque value, and only has to be there.
    fn try_from(whole: String) -> std::result::Result<Self, String> {
        let refused = |why: &str| {
            format!(
                "'{whole}' is not a qualified onetaskgraph id{why}; write it as \
                 <source>:<native>, for example plan-store:ship-the-widget"
            )
        };
        let Some(colon) = whole.find(':').filter(|colon| colon + 1 < whole.len()) else {
            return Err(refused(""));
        };
        match SourceName::new(&whole[..colon]) {
            Ok(_) => Ok(Self { whole, colon }),
            Err(error) => Err(refused(&format!(": {error}"))),
        }
    }
}

impl std::str::FromStr for QualifiedId {
    type Err = Error;

    fn from_str(id: &str) -> Result<Self> {
        Self::try_from(id.to_owned()).map_err(Error::Invalid)
    }
}

/// Written as the one string it was parsed from, as every document this crate writes names a
/// record.
impl serde::Serialize for QualifiedId {
    fn serialize<S: serde::Serializer>(
        &self,
        serializer: S,
    ) -> std::result::Result<S::Ok, S::Error> {
        serializer.serialize_str(&self.whole)
    }
}

/// Read back from the one string it was written as, held to the same parser a typed one is.
impl<'de> serde::Deserialize<'de> for QualifiedId {
    fn deserialize<D: serde::Deserializer<'de>>(
        deserializer: D,
    ) -> std::result::Result<Self, D::Error> {
        Self::try_from(String::deserialize(deserializer)?).map_err(serde::de::Error::custom)
    }
}

impl std::fmt::Display for QualifiedId {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.whole.fmt(formatter)
    }
}

/// The one item a `show` of one id answered with.
///
/// Exactly one, and that one's own id: a `show` addresses a single item, so a
/// response carrying several — or carrying one that is not the item asked for —
/// is a store this build cannot read a plan out of rather than a set to pick the
/// first of. Taking the first would mean a plan assembled out of items nobody
/// named, which is the one failure a launch cannot report afterwards.
///
/// An answer holding nothing and reporting no failure is an item that is **not
/// there**, which is the store's own reading of an empty `show` — its CLI decided
/// it, and a caller of the library decides it the same way. An answer holding
/// nothing because a source failed is a store that could not be read, which is a
/// different thing to tell a person.
fn one<T>(
    id: &GlobalId,
    query: &str,
    response: QueryResponse<Qualified<T>>,
) -> Result<Qualified<T>> {
    partial(query, &id.to_string(), &response.errors)?;
    if response.next.is_some() {
        return Err(Error::Sibling {
            tool: STORE,
            message: format!("asked to show '{id}' and the answer claims another page"),
        });
    }
    let mut items = response.items.into_iter();
    let Some(found) = items.next() else {
        return Err(Error::Invalid(format!(
            "'{id}' names nothing in the configured sources"
        )));
    };
    if items.next().is_some() {
        return Err(Error::Sibling {
            tool: STORE,
            message: format!("asked for '{id}' and answered with more than one item"),
        });
    }
    if found.id != *id {
        return Err(Error::Sibling {
            tool: STORE,
            message: format!("asked for '{id}' and answered with '{}'", found.id),
        });
    }
    Ok(found)
}

#[cfg(test)]
mod tests {
    use onetaskgraph_core::Config;
    use onetaskgraph_plugin_api::Classification;
    use serde_json::json;

    use super::*;

    #[test]
    fn a_qualified_id_is_split_on_its_first_colon_and_a_bare_one_is_refused() {
        let id: QualifiedId = "plan-store:ship".parse().expect("a qualified id");
        assert_eq!(id.source(), "plan-store");
        assert_eq!(id.native(), "ship");
        assert_eq!(id.as_str(), "plan-store:ship");
        // A native id may contain colons freely; the split is on the first.
        let nested: QualifiedId = "plan-store:a:b".parse().expect("a qualified id");
        assert_eq!(nested.native(), "a:b");
        // And it names the same item as the store's own id type.
        assert_eq!(nested.global().to_string(), "plan-store:a:b");
        assert_eq!(nested.global().native.as_str(), "a:b");

        let message = "ship".parse::<QualifiedId>().unwrap_err().to_string();
        assert!(message.contains("<source>:<native>"), "{message}");
        assert!(":ship".parse::<QualifiedId>().is_err());
        assert!("plan-store:".parse::<QualifiedId>().is_err());
        assert!("Plan Store:ship".parse::<QualifiedId>().is_err());
        assert!("plan_store:ship".parse::<QualifiedId>().is_err());
        // A native id is the upstream system's opaque value.
        assert!("plan-store:ship it".parse::<QualifiedId>().is_ok());
    }

    #[test]
    fn a_task_carrying_no_node_id_is_refused_by_the_key_it_is_missing() {
        let mut metadata = BTreeMap::new();
        let message = node_id(&metadata).unwrap_err();
        assert!(message.contains(ID_KEY), "{message}");
        assert!(message.starts_with("carries no"), "{message}");

        metadata.insert(ID_KEY.to_owned(), Value::from(7));
        let message = node_id(&metadata).unwrap_err();
        assert!(message.contains("a node id is a string"), "{message}");
    }

    // What follows reads plans through the **linked** store: `onetaskgraph-core`'s own
    // engine over its own `in-memory` plugin, configured the way an operator's
    // `onetaskgraph.yaml` configures one. Nothing here stands in for the store; the
    // fixture is the store's data.

    /// A status every fixture task carries: the store requires one on every item.
    fn todo() -> Value {
        json!({"category": "todo", "name": "Todo"})
    }

    /// One task of the `ship` project, carrying `metadata` and whatever `rest` adds.
    fn task(id: &str, metadata: Value, rest: Value) -> Value {
        let mut task = json!({
            "id": id,
            "title": format!("Do {id}"),
            "content": format!("## What\nDo {id}.\n\n## Why\nSo it is done.\n\n## Acceptance criteria\n- {id} is done."),
            "status": todo(),
            "labels": [],
            "project": "ship",
            "metadata": metadata,
        });
        if let (Value::Object(task), Value::Object(rest)) = (&mut task, rest) {
            task.extend(rest);
        }
        task
    }

    /// A node's reserved metadata: its id and a persona.
    fn node(id: &str) -> Value {
        json!({"onepipeline.id": id, "onepipeline.persona": "engineer"})
    }

    /// A store of one `in-memory` source called `plans`, holding the `ship` project with
    /// `project_metadata`, these tasks, and these task-level edges.
    fn store(project_metadata: Value, tasks: Vec<Value>, edges: Vec<Value>) -> Built {
        store_paged(project_metadata, tasks, edges, 50)
    }

    fn store_paged(
        project_metadata: Value,
        tasks: Vec<Value>,
        edges: Vec<Value>,
        page: u32,
    ) -> Built {
        let mut project_metadata = project_metadata;
        project_metadata
            .as_object_mut()
            .expect("project metadata is a mapping")
            .entry("onepipeline.schema_version")
            .or_insert(json!(crate::plan::PLAN_SCHEMA_VERSION));
        let config = Config::from_document(json!({
            "page_size": page,
            "sources": {"plans": {"plugin": "in-memory", "config": {
                "projects": [{
                    "id": "ship",
                    "title": "Ship the widget",
                    "status": todo(),
                    "labels": [],
                    "metadata": project_metadata,
                }],
                "tasks": tasks,
                "task_dependencies": edges,
            }}},
        }))
        .expect("the fixture configuration is one the store accepts");
        Built {
            engine: Engine::build(
                &config,
                &onetaskgraph_core::Secrets::load(Environment::default()).expect("no secrets"),
            ),
            page: config.page_size(),
            config,
        }
    }

    fn load(built: Built) -> std::result::Result<Read, Load> {
        Reader::over(built)
            .expect("a runtime")
            .load(&"plans:ship".parse().expect("a qualified id"), &mut Hosted)
    }

    /// The boundary as a fixture host answers it, without reading this host's registry: a
    /// repository under `acme/widget` is public and every other one private, and every term
    /// check passes.
    struct Hosted;

    impl crate::boundary::Oracle for Hosted {
        fn repository(&mut self, repo: &str) -> crate::boundary::Repository {
            crate::boundary::Repository {
                clearance: if repo.ends_with("acme/widget") {
                    crate::boundary::Clearance::Public
                } else {
                    crate::boundary::Clearance::Private
                },
                identity: crate::boundary::Identity::Registered(repo.to_owned()),
            }
        }

        fn check(&mut self, _input: onevcs::BoundaryInput) -> onevcs::BoundaryVerdict {
            onevcs::BoundaryVerdict::Pass
        }
    }

    fn refusal(load: std::result::Result<Read, Load>) -> String {
        match load {
            Err(Load::Refused(refusal)) => Error::from(refusal).to_string(),
            Err(Load::Unreadable(error)) => panic!("the project was unreadable: {error}"),
            Ok(read) => panic!("the project was read: {:?}", read.plan.tasks),
        }
    }

    /// A status a person closes a task with, under the name the store gives it.
    fn not_planned() -> Value {
        json!({"category": "cancelled", "name": "Not planned"})
    }

    /// A cancelled task the engine closed — settled `cancelled` and projected `cancelled`, as a
    /// stopped dispatch is — is a node still, and so is one settled `cancelled` before the
    /// projected word was recorded. One a person closed is left out: carrying no settlement,
    /// one the engine never projects as cancelled, or the `parked` a park projected, which the
    /// person's close came after. A task in any other status is a node whatever it carries.
    #[test]
    fn a_project_read_leaves_out_every_task_a_person_withdrew() {
        let settled = |id: &str, status: &str, projected: Option<&str>, category: Value| {
            let mut metadata = node(id);
            metadata[SETTLEMENT_KEY] = json!({"status": status, "branch": "me/b"});
            if let Some(word) = projected {
                metadata[PROJECTED_STATUS_KEY] = json!(word);
            }
            task(&format!("t-{id}"), metadata, json!({"status": category}))
        };
        let read = load(store(
            json!({}),
            vec![
                task("t-build", node("build"), json!({})),
                // Withdrawn before it ever ran, and carrying no node id: it claims none.
                task(
                    "t-withdrawn",
                    json!({"onepipeline.persona": "engineer"}),
                    json!({"status": not_planned()}),
                ),
                settled("stopped", "cancelled", Some("cancelled"), not_planned()),
                settled("older", "cancelled", None, not_planned()),
                settled("parked-closed", "cancelled", Some("parked"), not_planned()),
                settled("failed-closed", "failed", Some("failed"), not_planned()),
                settled(
                    "parked",
                    "cancelled",
                    Some("parked"),
                    json!({"category": "unknown", "name": "parked"}),
                ),
            ],
            vec![],
        ))
        .unwrap_or_else(|_| panic!("the project reads as a plan"));
        let kept = ["build", "stopped", "older", "parked"];
        let ids: BTreeSet<&str> = read
            .plan
            .tasks
            .iter()
            .map(|node| node.id.as_str())
            .collect();
        assert_eq!(ids, BTreeSet::from(kept));
        assert_eq!(
            read.tasks
                .keys()
                .map(String::as_str)
                .collect::<BTreeSet<_>>(),
            BTreeSet::from(kept),
            "a withdrawn task is in the write-back's baseline"
        );
    }

    /// A task depending on a withdrawn one refuses the read, naming both tasks and the
    /// status the store reports the cancellation under, rather than releasing it.
    #[test]
    fn a_task_depending_on_a_withdrawn_task_refuses_the_read() {
        let message = refusal(load(store(
            json!({}),
            vec![
                task("t-design", node("design"), json!({"status": not_planned()})),
                task("t-build", node("build"), json!({})),
            ],
            vec![json!({"from": "t-build", "to": "t-design", "kind": "blocks"})],
        )));
        assert!(
            message.contains("'plans:t-build' depends on 'plans:t-design', which is withdrawn"),
            "{message}"
        );
        assert!(message.contains("'Not planned'"), "{message}");
    }

    /// Project = plan, task = node, dependency edge = dependency: the mapping read off the
    /// store's own values, reserved metadata included and everything else carried beside it.
    #[test]
    fn a_project_of_the_linked_store_reads_as_the_plan_it_holds() {
        let read = load(store(
            json!({"onepipeline.concurrency": 2, "onepipeline.goal": {"text": "Ship it"}}),
            vec![
                task(
                    "t-build",
                    node("build"),
                    json!({"repositories": ["github.com/acme/widget"]}),
                ),
                task(
                    "t-test",
                    json!({
                        "onepipeline.id": "test",
                        "onepipeline.persona": "engineer",
                        "onepipeline.repo": "/srv/checkouts/widget",
                        "team.owner": "qa",
                    }),
                    json!({}),
                ),
                task(
                    "t-ship",
                    node("ship"),
                    json!({"delivers": ["t-ticket", "tickets:T-9"]}),
                ),
            ],
            vec![
                json!({"from": "t-test", "to": "t-build", "kind": "blocks"}),
                json!({"from": "t-ship", "to": "t-test", "kind": "blocks"}),
                // A link the store draws and not an ordering.
                json!({"from": "t-ship", "to": "t-build", "kind": "related"}),
            ],
        ))
        .unwrap_or_else(|_| panic!("the project reads as a plan"));
        let plan = &read.plan;
        assert_eq!(
            plan.name.as_deref(),
            Some("Ship the widget"),
            "the title names the plan"
        );
        assert_eq!(plan.concurrency, 2);
        let nodes: BTreeMap<&str, &Node> = plan
            .tasks
            .iter()
            .map(|node| (node.id.as_str(), node))
            .collect();
        assert_eq!(nodes.len(), 3);
        assert_eq!(nodes["build"].title.as_deref(), Some("Do t-build"));
        assert!(nodes["build"]
            .task
            .as_deref()
            .is_some_and(|task| task.contains("Do t-build.")));
        assert_eq!(
            nodes["build"].repo.as_deref(),
            Some("github.com/acme/widget")
        );
        assert_eq!(nodes["test"].repo.as_deref(), Some("/srv/checkouts/widget"));
        assert_eq!(nodes["test"].deps, vec!["build".to_owned()]);
        assert_eq!(
            nodes["ship"].deps,
            vec!["test".to_owned()],
            "a related link is no dependency"
        );
        assert_eq!(
            nodes["ship"].delivers,
            vec!["plans:t-ticket".to_owned(), "tickets:T-9".to_owned()],
            "a bare entry names the task's own source"
        );
        // Each task's own metadata, verbatim, keys this engine does not read included.
        assert_eq!(read.metadata["test"]["team.owner"], json!("qa"));
    }

    /// A task a run projected a rework onto carries `onepipeline.rework` beside the
    /// lineage keys, and reads back as the node it was launched as: the key is the
    /// write-back's, and no node field answers to it.
    #[test]
    fn a_projected_rework_reads_past_as_the_lineage_keys_do() {
        let mut metadata = node("reader");
        metadata["onepipeline.node"] = json!("reader-rework-1");
        metadata["onepipeline.supersedes"] = json!(["reader"]);
        metadata[REWORK_KEY] = json!({
            "replaces": "reader",
            "reason": "the reviewer asked for a retry",
            "instruction": "retry a failed read",
            "comments": [{"id": "1", "url": "https://github.com/o/r/pull/1#discussion_r1"}],
        });
        let read = load(store(
            json!({}),
            vec![task("t-reader", metadata, json!({}))],
            vec![],
        ))
        .unwrap_or_else(|_| panic!("the project reads as a plan"));
        assert_eq!(read.plan.tasks.len(), 1);
        assert_eq!(read.plan.tasks[0].id, "reader");
    }

    /// Everything a run projects onto a project it launched from — the settlement, the
    /// lineage keys, the landing keys, an open dispatch, and the project's driver claim — is
    /// the engine's record of the run and no plan field, so a relaunch reads the plan the
    /// project held before any of it was written, and the raw metadata still carries each one
    /// for the continuation to read.
    #[test]
    fn what_a_run_projected_is_read_past_as_no_plan_field() {
        let mut projected = node("build");
        let written = json!({
            SETTLEMENT_KEY: {"status": "done", "outcome": "change-review-draft",
                             "branch": "me/build", "landing": "unlanded"},
            NODE_KEY: "build",
            SUPERSEDES_KEY: ["build-0"],
            LANDING_KEY: "unlanded",
            LANDING_COMMIT_KEY: "d3adb33f",
            CHANGE_URL_KEY: "https://github.com/acme/widget/pull/4",
            LANDING_EVIDENCE_KEY: "stated",
            DISPATCH_KEY: {"branch": "me/build", "base": "main",
                           "opened_at": "2026-10-11T00:00:00Z"},
        });
        projected
            .as_object_mut()
            .expect("a mapping")
            .extend(written.as_object().expect("a mapping").clone());
        let claim = json!({"run": "ship", "host": "builder", "session": null, "pid": 7,
                           "claimed_at": "2026-10-11T00:00:00Z"});
        let read = load(store(
            json!({DRIVER_KEY: claim}),
            vec![task(
                "t-build",
                projected,
                json!({"repositories": ["github.com/acme/widget"]}),
            )],
            vec![],
        ))
        .unwrap_or_else(|load| panic!("the projected project was refused: {}", refusal(Err(load))));
        let plain = load(store(
            json!({}),
            vec![task(
                "t-build",
                node("build"),
                json!({"repositories": ["github.com/acme/widget"]}),
            )],
            vec![],
        ))
        .unwrap_or_else(|_| panic!("the plain project reads"));
        assert_eq!(read.plan, plain.plan, "a projected key reached the plan");
        for (key, value) in written.as_object().expect("a mapping") {
            assert_eq!(
                &read.metadata["build"][key], value,
                "{key} was not kept verbatim"
            );
        }
        assert_eq!(read.project_metadata[DRIVER_KEY], claim);
    }

    /// The boundary's three record fields reach the plan from where the store keeps them:
    /// the export edges from the project's reserved key, a node's classification from its
    /// task's own field — never its project's — and every repository a task
    /// names beyond its `repo` onto its record.
    #[test]
    fn the_boundary_fields_reconcile_with_the_records_they_are_read_from() {
        let edge = json!({
            "from": "generalize",
            "to": "consume",
            "source_directory": "examples/generic",
            "target_directory": "examples",
        });
        let read = load(store(
            json!({"onepipeline.export_edges": [edge]}),
            vec![
                task(
                    "t-generalize",
                    json!({
                        "onepipeline.id": "generalize",
                        "onepipeline.persona": "engineer",
                        "onepipeline.publish": "preserve",
                    }),
                    json!({
                        "classification": "private",
                        "repositories": ["github.com/acme/inner", "github.com/acme/notes"],
                    }),
                ),
                task(
                    "t-consume",
                    node("consume"),
                    json!({"repositories": ["github.com/acme/widget"]}),
                ),
            ],
            vec![json!({"from": "t-consume", "to": "t-generalize", "kind": "blocks"})],
        ))
        .unwrap_or_else(|_| panic!("the project reads as a plan"));
        let plan = &read.plan;
        assert_eq!(
            serde_json::to_value(&plan.export_edges).expect("edges serialize"),
            json!([edge]),
            "the edge is the record's own, field for field"
        );
        let nodes: BTreeMap<&str, &Node> = plan
            .tasks
            .iter()
            .map(|node| (node.id.as_str(), node))
            .collect();
        assert_eq!(nodes["generalize"].classification, Classification::Private);
        assert_eq!(nodes["consume"].classification, Classification::Public);
        assert_eq!(
            nodes["generalize"]
                .task_record
                .as_ref()
                .map(|record| record.repositories.clone()),
            Some(vec![
                "github.com/acme/inner".to_owned(),
                "github.com/acme/notes".to_owned()
            ])
        );
        assert!(
            nodes["consume"]
                .task_record
                .as_ref()
                .is_some_and(|record| record.repositories.is_empty()),
            "one repository is the node's `repo` and nothing more"
        );
        // A public node writes no classification, so a plan with none round-trips as it did.
        let written = serde_json::to_value(nodes["consume"]).expect("a node serializes");
        assert!(written.get("classification").is_none(), "{written}");

        // A private coordinating project classifies none of its tasks: each keeps its own
        // visibility, so a public task under it stays public and a private one private.
        let tasks = vec![
            task("t-a", node("a"), json!({})),
            task("t-b", node("b"), json!({"classification": "private"})),
        ];
        let mut private = store(json!({}), tasks.clone(), vec![]);
        private.config = Config::from_document(json!({
            "sources": {"plans": {"plugin": "in-memory", "config": {
                "projects": [{
                    "id": "ship",
                    "title": "Ship the widget",
                    "status": todo(),
                    "labels": [],
                    "classification": "private",
                    "metadata": {"onepipeline.schema_version": crate::plan::PLAN_SCHEMA_VERSION},
                }],
                "tasks": tasks,
                "task_dependencies": [],
            }}},
        }))
        .expect("the fixture configuration is one the store accepts");
        private.engine = Engine::build(
            &private.config,
            &onetaskgraph_core::Secrets::load(Environment::default()).expect("no secrets"),
        );
        let read = load(private).unwrap_or_else(|_| panic!("the project reads as a plan"));
        let classes: BTreeMap<&str, Classification> = read
            .plan
            .tasks
            .iter()
            .map(|node| (node.id.as_str(), node.classification))
            .collect();
        assert_eq!(
            classes,
            BTreeMap::from([
                ("a", Classification::Public),
                ("b", Classification::Private)
            ])
        );

        // And the field is the task's, never a reserved key.
        let refused = load(store(
            json!({}),
            vec![task(
                "t-a",
                json!({"onepipeline.id": "a", "onepipeline.classification": "public"}),
                json!({}),
            )],
            vec![],
        ));
        let Err(Load::Refused(refusal)) = refused else {
            panic!("a reserved classification key is refused");
        };
        assert!(
            refusal
                .message
                .contains("`onepipeline.classification` is not a node field"),
            "{refusal:?}"
        );
    }

    /// A body's surrounding whitespace is the store's layout, so a step is handed the body
    /// without it, and a body that is only whitespace is no task prose at all.
    #[test]
    fn a_task_body_is_handed_over_without_the_whitespace_around_it() {
        let read = load(store(
            json!({}),
            vec![task(
                "t-padded",
                node("padded"),
                json!({"content": "\n## What\nDo padded.\n\n## Acceptance criteria\n- padded is done.\n\n"}),
            )],
            vec![],
        ))
        .unwrap_or_else(|_| panic!("the project reads as a plan"));
        assert_eq!(
            read.plan.tasks[0].task.as_deref(),
            Some("## What\nDo padded.\n\n## Acceptance criteria\n- padded is done.")
        );

        let message = refusal(load(store(
            json!({}),
            vec![task("t-blank", node("blank"), json!({"content": " \n\n"}))],
            vec![],
        )));
        assert!(
            message.contains("'blank'") && message.contains("task prose"),
            "{message}"
        );
    }

    /// A store too large for one page is read to its end, so a plan is never a prefix.
    #[test]
    fn a_project_larger_than_one_page_is_read_to_its_end() {
        let tasks = (0..7)
            .map(|n| task(&format!("t-{n}"), node(&format!("n{n}")), json!({})))
            .collect();
        let edges = (1..7)
            .map(|n| json!({"from": format!("t-{n}"), "to": format!("t-{}", n - 1), "kind": "blocks"}))
            .collect();
        let read = load(store_paged(json!({}), tasks, edges, 2))
            .unwrap_or_else(|_| panic!("the project reads as a plan"));
        assert_eq!(read.plan.tasks.len(), 7);
        let last = read
            .plan
            .tasks
            .iter()
            .find(|node| node.id == "n6")
            .expect("the last node");
        assert_eq!(last.deps, vec!["n5".to_owned()]);
    }

    /// Every input the contract refuses is refused before anything is dispatched, naming
    /// the field or node and what to change.
    #[test]
    fn every_input_the_contract_refuses_is_refused_naming_what_to_change() {
        let one = |metadata: Value| vec![task("t-a", metadata, json!({}))];
        let cases: Vec<(&str, Built, &[&str])> = vec![
            (
                "the project's tasks",
                store(json!({"onepipeline.tasks": []}), one(node("a")), vec![]),
                &["onepipeline.tasks", "the project's own tasks"],
            ),
            (
                "a non-cross-DAG dep",
                store(
                    json!({}),
                    one(
                        json!({"onepipeline.id": "a", "onepipeline.persona": "engineer", "onepipeline.deps": ["b"]}),
                    ),
                    vec![],
                ),
                &["plans:t-a", "onepipeline.deps", "dependency edge"],
            ),
            (
                "a reserved key filled from the task",
                store(
                    json!({}),
                    one(
                        json!({"onepipeline.id": "a", "onepipeline.persona": "engineer", "onepipeline.title": "x"}),
                    ),
                    vec![],
                ),
                &["plans:t-a", "onepipeline.title", "the task's own `title`"],
            ),
            (
                "a repo named both ways",
                store(
                    json!({}),
                    vec![task(
                        "t-a",
                        json!({"onepipeline.id": "a", "onepipeline.persona": "engineer", "onepipeline.repo": "/srv/a"}),
                        json!({"repositories": ["github.com/acme/a"]}),
                    )],
                    vec![],
                ),
                &["plans:t-a", "both `repositories` and `onepipeline.repo`"],
            ),
            (
                "a task with no node id",
                store(
                    json!({}),
                    one(json!({"onepipeline.persona": "engineer"})),
                    vec![],
                ),
                &["plans:t-a", "carries no `onepipeline.id`"],
            ),
            (
                "a retired field",
                store(
                    json!({"onepipeline.max_parallel": 2}),
                    one(node("a")),
                    vec![],
                ),
                &["max_parallel"],
            ),
            (
                "a cycle",
                store(
                    json!({}),
                    vec![
                        task("t-a", node("a"), json!({})),
                        task("t-b", node("b"), json!({})),
                    ],
                    vec![
                        json!({"from": "t-a", "to": "t-b", "kind": "blocks"}),
                        json!({"from": "t-b", "to": "t-a", "kind": "blocks"}),
                    ],
                ),
                &["cycle"],
            ),
        ];
        for (case, built, said) in cases {
            let message = refusal(load(built));
            for words in said {
                assert!(
                    message.contains(words),
                    "{case}: {message:?} does not say {words:?}"
                );
            }
        }
    }

    /// A store of three `local-md` sources under a scratch directory of its own: `plans`,
    /// holding the home `ship`, whose `onetaskgraph.members` names `linear:ship-linear`;
    /// `linear`, holding that member; and `other`, holding a project that is no part of the
    /// plan. `tasks` are `(source, project, file, node id, edges)`, each edge a qualified task.
    fn spanning(name: &str, tasks: &[(&str, &str, &str, &str, &[&str])]) -> Built {
        let dir = std::env::temp_dir().join(format!(
            "onepipeline-spanning-{name}-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        let write = |path: PathBuf, front: Value| {
            std::fs::create_dir_all(path.parent().expect("a folder")).expect("a store folder");
            let yaml = crate::yaml::to_string(&front).expect("front matter");
            std::fs::write(
                path,
                format!(
                    "---\n{yaml}---\n## What\nDo it.\n\n## Acceptance criteria\n- It is done.\n"
                ),
            )
            .expect("a document");
        };
        for (source, project, metadata) in [
            (
                "plans",
                "ship",
                json!({"onepipeline.schema_version": crate::plan::PLAN_SCHEMA_VERSION,
                       "onetaskgraph.members": ["linear:ship-linear"]}),
            ),
            (
                "linear",
                "ship-linear",
                json!({"onetaskgraph.member_of": "plans:ship"}),
            ),
            ("other", "elsewhere", json!({})),
        ] {
            write(
                dir.join(source)
                    .join("projects")
                    .join(format!("{project}.md")),
                json!({"title": project, "metadata": metadata}),
            );
        }
        for (source, project, file, id, edges) in tasks {
            let depends_on: Vec<Value> = edges
                .iter()
                .map(|to| json!({"id": to, "kind": "blocks", "item": "task"}))
                .collect();
            write(
                dir.join(source)
                    .join("tasks")
                    .join(project)
                    .join(format!("{file}.md")),
                json!({"title": format!("Do {id}"), "project": project, "depends_on": depends_on,
                       "metadata": node(id)}),
            );
        }
        let source = |name: &str| json!({"plugin": "local-md", "config": {"root": dir.join(name).to_string_lossy()}});
        let config = Config::from_document(json!({
            "sources": {"plans": source("plans"), "linear": source("linear"), "other": source("other")},
        }))
        .expect("the fixture configuration is one the store accepts");
        Built {
            engine: Engine::build(
                &config,
                &onetaskgraph_core::Secrets::load(Environment::default()).expect("no secrets"),
            ),
            page: config.page_size(),
            config,
        }
    }

    /// A plan is a home project plus the member projects it names: one read answers the
    /// tasks of both sources, an edge between two of them resolves to a dependency in either
    /// direction, and a member's task records the source its item is in.
    #[test]
    fn a_home_and_its_member_read_as_one_plan_with_edges_both_ways() {
        let read = load(spanning(
            "both-ways",
            &[
                ("plans", "ship", "core", "core", &[]),
                (
                    "linear",
                    "ship-linear",
                    "adopt",
                    "adopt",
                    &["plans:ship/core"],
                ),
                (
                    "plans",
                    "ship",
                    "ship",
                    "ship",
                    &["linear:ship-linear/adopt"],
                ),
            ],
        ))
        .unwrap_or_else(|load| panic!("the plan reads: {}", Error::from(load)));
        let nodes: BTreeMap<&str, &Node> = read
            .plan
            .tasks
            .iter()
            .map(|node| (node.id.as_str(), node))
            .collect();
        assert_eq!(nodes.len(), 3, "{:?}", read.plan.tasks);
        assert_eq!(nodes["adopt"].deps, vec!["core".to_owned()]);
        assert_eq!(nodes["ship"].deps, vec!["adopt".to_owned()]);
        let record = |id: &str| nodes[id].task_record.clone().expect("a task record");
        assert_eq!(
            record("adopt").source.as_ref().map(SourceName::as_str),
            Some("linear")
        );
        assert_eq!(record("adopt").id, "ship-linear/adopt");
        assert_eq!(
            record("core").source,
            None,
            "a home task's record names no source"
        );
        assert_eq!(
            read.stored["adopt"].qualified.as_str(),
            "linear:ship-linear/adopt"
        );
    }

    /// An edge onto a task of a source and project that is neither the home nor a member is
    /// outside the plan, and is refused as it always was, naming the task it leaves.
    #[test]
    fn an_edge_onto_a_task_outside_the_home_and_its_members_is_refused() {
        let refused = refusal(load(spanning(
            "outside",
            &[
                ("plans", "ship", "core", "core", &["other:elsewhere/stray"]),
                ("other", "elsewhere", "stray", "stray", &[]),
            ],
        )));
        assert!(
            refused.contains("node 'core' depends on 'stray', which is not in the plan"),
            "{refused}"
        );
    }

    /// A home's member list is held to the store's own rule: a list of qualified ids, none in
    /// the home's source and at most one per source. Anything else is refused naming the home,
    /// and a plan read over it is unreadable rather than a plan with fewer members.
    #[test]
    fn a_member_list_breaking_the_stores_rule_is_refused() {
        let home: GlobalId = "plans:ship".parse().expect("an id");
        let listing = |value: Value| BTreeMap::from([(MetadataKey::MEMBERS_KEY.to_owned(), value)]);
        assert_eq!(members_of(&home, &BTreeMap::new()), Ok(Vec::new()));
        assert_eq!(
            members_of(&home, &listing(json!(["linear:ship-linear"]))),
            Ok(vec!["linear:ship-linear"
                .parse::<GlobalId>()
                .expect("an id")])
        );
        for (value, why) in [
            (json!("linear:ship-linear"), "is not a list"),
            (json!(["bare"]), "which is not a qualified id"),
            (json!([7]), "which is not a qualified id"),
            (json!(["plans:other"]), "a second project in plans"),
            (
                json!(["linear:a", "linear:b"]),
                "a second project in linear",
            ),
        ] {
            let refused = members_of(&home, &listing(value.clone()))
                .expect_err(&format!("{value} was read as a member list"));
            assert!(
                refused.contains(why) && refused.contains("plans:ship"),
                "{refused}"
            );
        }

        let unreadable = load(store(
            json!({MetadataKey::MEMBERS_KEY: "linear:ship-linear"}),
            vec![task("t-a", node("a"), json!({}))],
            vec![],
        ));
        match unreadable {
            Err(Load::Unreadable(error)) => {
                assert!(error.to_string().contains("is not a list"), "{error}");
            }
            Err(Load::Refused(refusal)) => panic!("refused: {}", Error::from(refusal)),
            Ok(_) => panic!("a plan was read over a member list the store's rule refuses"),
        }
    }

    /// A task the store answers with is the plan's only where it is a task of the home's
    /// project in the home's source or of a member's project in that member's source; any
    /// other is named for what it is.
    #[test]
    fn a_task_of_neither_the_home_nor_a_member_is_named_for_what_it_is() {
        let home: QualifiedId = "plans:ship".parse().expect("a qualified id");
        let members = ["linear:ship-linear".parse::<GlobalId>().expect("an id")];
        let answered = |id: &str, project: Option<&str>| {
            let mut task: Task =
                serde_json::from_value(task("t", node("n"), json!({"project": project})))
                    .expect("a task");
            task.project = project.map(NativeId::from);
            Qualified {
                id: id.parse::<GlobalId>().expect("an id"),
                item: task,
                projected: None,
            }
        };
        assert_eq!(
            stranger(&answered("plans:t", Some("ship")), &home, &members),
            None
        );
        assert_eq!(
            stranger(&answered("linear:t", Some("ship-linear")), &home, &members),
            None
        );
        assert_eq!(
            stranger(&answered("other:t", Some("ship")), &home, &members),
            Some("an item of a source holding neither the home nor a member")
        );
        assert_eq!(
            stranger(&answered("linear:t", Some("ship")), &home, &members),
            Some("a task of another project")
        );
        assert_eq!(
            stranger(&answered("plans:t", Some("ship-linear")), &home, &members),
            Some("a task of another project")
        );
        assert_eq!(
            stranger(&answered("plans:t", None), &home, &members),
            Some("a task of no project at all")
        );
    }

    /// A store that cannot be read is reported as unreadable — a store outage — and never
    /// as a plan its author has to fix.
    #[test]
    fn a_store_that_cannot_be_read_is_unreadable_rather_than_refused() {
        let gone =
            std::env::temp_dir().join(format!("onepipeline-no-store-{}", std::process::id()));
        let config = Config::from_document(json!({
            "sources": {"plans": {"plugin": "local-md", "config": {"root": gone}}},
        }))
        .expect("a configuration the store accepts");
        let built = Built {
            engine: Engine::build(
                &config,
                &onetaskgraph_core::Secrets::load(Environment::default()).expect("no secrets"),
            ),
            page: config.page_size(),
            config,
        };
        match load(built) {
            Err(Load::Unreadable(error)) => {
                let message = error.to_string();
                assert!(message.contains("plans:ship"), "{message}");
            }
            Err(Load::Refused(refusal)) => {
                panic!("a store outage read as a refusal: {}", refusal.message)
            }
            Ok(_) => panic!("a store that is not there was read"),
        }
        // And a project the store answers nothing for is one that is not there.
        let missing = Reader::over(store(json!({}), vec![], vec![]))
            .expect("a runtime")
            .load(
                &"plans:elsewhere".parse().expect("a qualified id"),
                &mut Hosted,
            );
        match missing {
            Err(Load::Unreadable(Error::Invalid(message))) => {
                assert!(message.contains("names nothing"), "{message}");
            }
            Err(Load::Unreadable(other)) => panic!("an absent project read as {other}"),
            Err(Load::Refused(refusal)) => {
                panic!("an absent project was refused: {}", refusal.message)
            }
            Ok(_) => panic!("an absent project was read"),
        }
    }

    /// The retired `ONETASKGRAPH_BIN` never reaches the store's configuration: it names
    /// nothing now, and a host that still sets it reads its plans exactly as one that does
    /// not.
    #[test]
    fn the_retired_binary_variable_never_reaches_the_stores_configuration() {
        // Each test binary's environment is its own process's; this test owns this key.
        std::env::set_var(RETIRED_BINARY_ENV, "/nowhere/onetaskgraph");
        let handed = environment();
        std::env::remove_var(RETIRED_BINARY_ENV);
        assert_eq!(handed.get(RETIRED_BINARY_ENV), None);
        let dir = std::env::temp_dir().join(format!("onepipeline-bin-env-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("a scratch directory");
        std::fs::write(
            dir.join("onetaskgraph.yaml"),
            "sources:\n  plans:\n    plugin: in-memory\n",
        )
        .expect("a store configuration");
        let loaded = Store {
            dir: dir.clone(),
            environment: handed,
        }
        .engine(&Layer::default());
        let _ = std::fs::remove_dir_all(&dir);
        let built = loaded.unwrap_or_else(|error| panic!("the store was not configured: {error}"));
        assert!(
            built
                .engine
                .has(&SourceName::new("plans").expect("a source name")),
            "the store discovered from the directory does not hold its source"
        );
    }

    /// A scratch directory of this test's own, holding `onetaskgraph.yaml` as given.
    fn configured(name: &str, document: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("onepipeline-store-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("a scratch directory");
        std::fs::write(dir.join("onetaskgraph.yaml"), document).expect("a store configuration");
        dir
    }

    /// Whether the store the configuration describes built its `board` source, or why not.
    fn board(store: &Store) -> std::result::Result<(), String> {
        let built = store
            .engine(&Layer::default())
            .unwrap_or_else(|error| panic!("the configuration loads: {error}"));
        let listed = built
            .engine
            .listing()
            .into_iter()
            .find(|listing| listing.source.as_str() == "board")
            .expect("the configuration's board source is listed");
        match listed.state {
            onetaskgraph_core::SourceState::Available { .. } => Ok(()),
            onetaskgraph_core::SourceState::Unavailable { error } => Err(error.to_string()),
        }
    }

    /// A source's token is read from the variable its own configuration names — out of the
    /// engine's own environment, or out of the `secrets.env` that environment names — and an
    /// `ONETASKGRAPH_*` setting in that environment is layered over the discovered document,
    /// exactly as the store's own CLI read each of them.
    #[test]
    fn a_sources_token_and_settings_come_from_the_engines_own_environment() {
        const TOKEN: &str = "ONEPIPELINE_TASKGRAPH_TEST_BOARD_TOKEN";
        let dir = configured(
            "credentials",
            &format!(
                "sources:\n  board:\n    plugin: github-projects\n    config:\n      owner: acme\n      \
                 project_number: 1\n      token_env: {TOKEN}\n      endpoint: http://127.0.0.1:9/graphql\n"
            ),
        );
        let bare = Store {
            dir: dir.clone(),
            environment: Environment::default(),
        };
        let refused = board(&bare).expect_err("a source with no token is not built");
        assert!(
            refused.contains(TOKEN),
            "the refusal does not name the variable: {refused}"
        );

        // The engine's own environment, read through the constructor the write-back uses.
        std::env::set_var(TOKEN, "a-token");
        let exported = Store::at(&dir);
        std::env::remove_var(TOKEN);
        assert_eq!(board(&exported), Ok(()), "the exported token was not read");

        // The `secrets.env` the environment names.
        let secrets = dir.join("secrets.env");
        std::fs::write(&secrets, format!("{TOKEN}=a-token\n")).expect("a secrets file");
        let filed = Store {
            dir: dir.clone(),
            environment: Environment::from_pairs([(
                "ONETASKGRAPH_SECRETS_FILE",
                secrets.to_string_lossy().into_owned(),
            )]),
        };
        assert_eq!(
            board(&filed),
            Ok(()),
            "the token in secrets.env was not read"
        );

        // And a setting in the environment, layered over the document it discovered.
        let layered = Store {
            dir: dir.clone(),
            environment: Environment::from_pairs([(
                "ONETASKGRAPH_SOURCES__PLANS__PLUGIN",
                "in-memory",
            )]),
        };
        let built = layered
            .engine(&Layer::default())
            .expect("the layered configuration loads");
        assert!(
            built
                .engine
                .has(&SourceName::new("plans").expect("a source name")),
            "a source declared in the environment was not layered over the document"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The `status_mapping` an ai-orchestrator launch's tracked `onetaskgraph.yaml` carries for
    /// its Linear source, indented as it sits under that source's `config`: a name per kind
    /// where a Linear workspace's project statuses are a different vocabulary from its team's
    /// issue states, and one bare name where both say the same.
    const PER_KIND_MAPPING: &str = "      status_mapping:
        backlog:     { task: Proposed,        project: Proposal }
        draft:       { task: Backlog,         project: Idea }
        todo:        { task: Todo,            project: Planned }
        queued:      { task: Queued,          project: Accepted }
        in-progress: In Progress
        unknown:     { task: Needs Attention, project: Blocked }
        done:        { task: Done,            project: Completed }
        cancelled:   Canceled
";

    /// Each named source the configuration discovered from `dir` describes, built or refused —
    /// or, where the configuration itself does not load, why not. Read through [`Store::engine`],
    /// which builds a launch's plan-read store and the write-back worker's retained store.
    fn sources(
        dir: &std::path::Path,
        environment: Environment,
    ) -> std::result::Result<BTreeMap<String, std::result::Result<(), String>>, String> {
        let store = Store {
            dir: dir.to_path_buf(),
            environment,
        };
        let built = store
            .engine(&Layer::default())
            .map_err(|error| error.to_string())?;
        Ok(built
            .engine
            .listing()
            .into_iter()
            .map(|listing| {
                let state = match listing.state {
                    onetaskgraph_core::SourceState::Available { .. } => Ok(()),
                    onetaskgraph_core::SourceState::Unavailable { error } => Err(error.to_string()),
                };
                (listing.source.as_str().to_owned(), state)
            })
            .collect())
    }

    /// One `status_mapping` grammar across both hosted plugins this crate links: a `linear`
    /// source mapping each category to a name per item kind, or to one name for both, and a
    /// `github-projects` source mapping each to one bare name, both build from the
    /// `onetaskgraph.yaml` a launch discovers. A per-kind object naming a kind the grammar does
    /// not have refuses the configuration, naming the source it was written under.
    #[test]
    fn a_status_mapping_scoped_by_item_kind_builds_and_an_unknown_kind_is_refused_by_source() {
        const LINEAR_KEY: &str = "ONEPIPELINE_TASKGRAPH_TEST_LINEAR_KEY";
        const BOARD_TOKEN: &str = "ONEPIPELINE_TASKGRAPH_TEST_BOARD_TOKEN";
        let environment =
            || Environment::from_pairs([(LINEAR_KEY, "a-linear-key"), (BOARD_TOKEN, "a-token")]);
        let document = |linear_mapping: &str| {
            format!(
                "sources:\n  tracker:\n    plugin: linear\n    config:\n      \
                 api_key_env: {LINEAR_KEY}\n      team: TEAM\n      \
                 endpoint: http://127.0.0.1:9/graphql\n{linear_mapping}  board:\n    \
                 plugin: github-projects\n    config:\n      owner: acme\n      \
                 project_number: 1\n      token_env: {BOARD_TOKEN}\n      \
                 endpoint: http://127.0.0.1:9/graphql\n      status_mapping:\n        \
                 todo: Todo\n        queued: Queued\n        in-progress: In Progress\n        \
                 unknown: Needs Attention\n        done: Done\n        cancelled: Canceled\n"
            )
        };
        let mapped = configured("status-by-kind", &document(PER_KIND_MAPPING));
        let built = sources(&mapped, environment()).expect("the configuration loads");
        assert_eq!(
            built.get("tracker"),
            Some(&Ok(())),
            "the per-kind Linear mapping did not build: {built:?}"
        );
        assert_eq!(
            built.get("board"),
            Some(&Ok(())),
            "the bare-name GitHub Projects mapping did not build: {built:?}"
        );

        let misspelt = PER_KIND_MAPPING.replace(
            "{ task: Todo,            project: Planned }",
            "{ task: Todo,            projects: Planned }",
        );
        assert_ne!(
            misspelt, PER_KIND_MAPPING,
            "the fixture names the kind it misspells"
        );
        let refused = configured("status-by-kind-refused", &document(&misspelt));
        // Refused as the configuration is read, before any source is built: the whole store is
        // one an operator has to correct, and the message says where.
        let why = sources(&refused, environment())
            .expect_err("a per-kind object naming no item kind was accepted");
        assert!(
            why.contains("sources.tracker") && why.contains("\"projects\""),
            "the refusal names neither the source nor the key it refused: {why}"
        );
        let _ = std::fs::remove_dir_all(&mapped);
        let _ = std::fs::remove_dir_all(&refused);
    }

    /// Each plan read builds its engine from the configuration as it stands, so a store
    /// reconfigured between two reads is read as it now is rather than as the first read
    /// found it.
    #[test]
    fn each_read_builds_its_store_from_the_configuration_afresh() {
        let dir = configured("afresh", "sources:\n  plans:\n    plugin: in-memory\n");
        let store = Store {
            dir: dir.clone(),
            environment: Environment::default(),
        };
        let first = store.engine(&Layer::default()).expect("a configuration");
        assert!(first
            .engine
            .has(&SourceName::new("plans").expect("a source name")));
        std::fs::write(
            dir.join("onetaskgraph.yaml"),
            "sources:\n  work:\n    plugin: in-memory\n",
        )
        .expect("the configuration changes");
        let second = store.engine(&Layer::default()).expect("a configuration");
        assert!(
            second
                .engine
                .has(&SourceName::new("work").expect("a source name"))
                && !second
                    .engine
                    .has(&SourceName::new("plans").expect("a source name")),
            "a later read answered from the store an earlier read built"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A source the store names more than once across a walk's pages is one source of the
    /// hold, with the reason it was first given. Asserted here and not end to end: the
    /// linked store stops asking a source on the page it refuses, so no journey through it
    /// meets one twice, and nothing in its contract promises it never will.
    #[test]
    fn a_source_named_on_several_pages_is_one_unanswered_source() {
        let failure = |source: &str, message: &str| {
            onetaskgraph_core::Unanswered::Source(SourceFailure {
                source: SourceName::new(source).expect("a source name"),
                error: onetaskgraph_plugin_api::SourceError::Auth {
                    message: message.to_owned(),
                },
            })
        };
        let named: Vec<(String, String)> = Unanswered::of(
            &[
                failure("vault", "first page"),
                failure("archive", "first page"),
                failure("vault", "second page"),
            ],
            0,
        )
        .into_iter()
        .map(|unanswered| (unanswered.name(), unanswered.reason))
        .collect();
        assert_eq!(
            named,
            [
                (
                    "archive".to_owned(),
                    "authentication for this source failed: first page".to_owned()
                ),
                (
                    "vault".to_owned(),
                    "authentication for this source failed: first page".to_owned()
                ),
            ]
        );
    }

    /// The store's structured answer is kept: each source's cause, a rate limit's reset as the
    /// instant it falls at, and a designator no configured source is as `unconfigured`.
    #[test]
    fn an_unanswered_source_keeps_its_cause_and_a_rate_limit_its_reset() {
        use onetaskgraph_plugin_api::SourceError;
        let source = |name: &str, error: SourceError| {
            onetaskgraph_core::Unanswered::Source(SourceFailure {
                source: SourceName::new(name).expect("a source name"),
                error,
            })
        };
        let designator =
            onetaskgraph_plugin_api::Designator::of_alias("an-alias-of-sixteen").expect("an alias");
        let read = Unanswered::of(
            &[
                source(
                    "limited",
                    SourceError::RateLimited {
                        retry_after_seconds: Some(1_800),
                        message: None,
                    },
                ),
                source(
                    "unreset",
                    SourceError::RateLimited {
                        retry_after_seconds: None,
                        message: None,
                    },
                ),
                source(
                    "down",
                    SourceError::Unavailable {
                        message: "no route".to_owned(),
                    },
                ),
                source(
                    "refusing",
                    SourceError::Refused {
                        message: "no".to_owned(),
                    },
                ),
                source(
                    "garbled",
                    SourceError::Malformed {
                        message: "not JSON".to_owned(),
                    },
                ),
                source(
                    "misconfigured",
                    SourceError::Config {
                        message: "no root".to_owned(),
                    },
                ),
                onetaskgraph_core::Unanswered::Designator(
                    onetaskgraph_core::UnresolvedDesignator {
                        designator: designator.clone(),
                        reason: onetaskgraph_core::UnresolvedReason::NotConfigured,
                    },
                ),
            ],
            1_000,
        );
        let said: Vec<(String, Option<Cause>, Option<u64>)> = read
            .iter()
            .map(|unasked| (unasked.name(), unasked.cause(), unasked.retry_at_ms()))
            .collect();
        assert_eq!(
            said,
            [
                (
                    "alias/an-alias-of-sixteen".to_owned(),
                    Some(Cause::Unconfigured),
                    None
                ),
                ("down".to_owned(), Some(Cause::Unavailable), None),
                ("garbled".to_owned(), Some(Cause::Unavailable), None),
                (
                    "limited".to_owned(),
                    Some(Cause::RateLimited),
                    Some(1_801_000)
                ),
                ("misconfigured".to_owned(), Some(Cause::Unavailable), None),
                ("refusing".to_owned(), Some(Cause::Unavailable), None),
                ("unreset".to_owned(), Some(Cause::RateLimited), None),
            ]
        );
    }
    #[test]
    fn human_item_metadata_loads_and_legacy_nodes_retain_store_priority() {
        use crate::human_items::{HumanItemKind, Priority};
        let read_one = |metadata, rest| {
            load(store(
                json!({}),
                vec![task("t-human", metadata, rest)],
                vec![],
            ))
        };
        let legacy = json!({"onepipeline.id":"human", "onepipeline.kind":"human"});
        for priority in ["urgent", "high", "medium", "low", "none"] {
            let read = read_one(legacy.clone(), json!({"title":"Review the release", "content":"Confirm the release.", "priority":priority}))
                .unwrap_or_else(|_| panic!("legacy human node loads"));
            let loaded = &read.plan.tasks[0];
            assert!(
                loaded.human_item.is_none(),
                "legacy load must leave metadata absent"
            );
            let derived = crate::human_items::derive_legacy(
                &loaded.id,
                &loaded.task_record.as_ref().unwrap().title,
                loaded.task.as_deref().unwrap(),
                Some(priority.parse().unwrap()),
            );
            assert_eq!(derived.kind, HumanItemKind::Task);
            assert_eq!(derived.title, "Review the release");
            assert_eq!(derived.body, "Confirm the release.");
            assert_eq!(
                derived.priority.as_str(),
                if priority == "none" { "low" } else { priority }
            );
        }
        let read = read_one(
            legacy.clone(),
            json!({"title":"", "content":"Confirm the release."}),
        )
        .unwrap_or_else(|_| panic!("legacy blank title remains loadable"));
        let loaded = &read.plan.tasks[0];
        assert!(loaded.human_item.is_none());
        let derived = crate::human_items::derive_legacy(
            &loaded.id,
            &loaded.task_record.as_ref().unwrap().title,
            loaded.task.as_deref().unwrap(),
            None,
        );
        assert_eq!(derived.title, "Confirm the release.");
        assert_eq!(derived.priority, Priority::Low);
        assert_eq!(
            crate::human_items::derive_legacy("fallback-node", " ", " ", None).title,
            "fallback-node"
        );
        let metadata = json!({"kind":"question", "priority":"high", "title":"Which release?", "body":"Choose stable or preview."});
        let explicit = |human_item| {
            let mut node = legacy.clone();
            node["onepipeline.human_item"] = human_item;
            read_one(node, json!({}))
        };
        let read = explicit(metadata.clone()).unwrap_or_else(|_| panic!("explicit metadata loads"));
        assert_eq!(
            serde_json::to_value(read.plan.tasks[0].human_item.as_ref().unwrap()).unwrap(),
            metadata
        );
        for field in ["kind", "priority", "title", "body"] {
            let mut invalid = metadata.clone();
            invalid.as_object_mut().unwrap().remove(field);
            assert!(explicit(invalid).is_err(), "missing {field}");
        }
        for (field, value) in [
            ("title", json!(" ")),
            ("body", json!("")),
            ("priority", json!("none")),
            ("extra", json!(true)),
        ] {
            let mut invalid = metadata.clone();
            invalid[field] = value;
            assert!(explicit(invalid).is_err(), "invalid {field}");
        }
        let read =
            read_one(node("agent"), json!({})).unwrap_or_else(|_| panic!("agent loads unchanged"));
        assert!(read.plan.tasks[0].human_item.is_none());
    }
}
