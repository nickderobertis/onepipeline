//! The **branch-name template**: what a branch a lifecycle node's session cuts
//! says.
//!
//! `onevcs` cuts a session's branch at `onevcs/<token>` unless it is handed a
//! name, and a token tells a person reading `git branch` nothing about the work.
//! What a branch should say — the ticket it is for and the piece of the plan it
//! is — is known only here, where a node sits beside the task it was read out
//! of, so this crate **renders** a name and hands it to `onevcs` as
//! `SessionRequest::branch_name`: a name to cut fresh. Everything that makes the
//! proposal a branch — sanitizing it into a ref, putting the host's prefix in
//! front, and taking the first free numeric suffix — is that library's, and none
//! of it is repeated here.
//!
//! One minijinja template, resolved once at the launch — [`FLAG`] beats
//! [`ENVIRONMENT`], which beats the launch config's [`KEY`], which beats
//! [`DEFAULT_TEMPLATE`] — and retained in the launch record, so every driver that
//! adopts the run names branches the way the launch did. A blank value at any of
//! those layers is that launch naming none, and a run naming none proposes no
//! name: its branches are the ones `onevcs` derives.
//!
//! It is external input, refused at its trust boundary. A template that does not
//! parse is refused at the launch naming where it came from, before a run
//! exists. One that fails to render at a node, or renders to nothing, is that
//! node's settlement under `infrastructure-failure`, carrying the template's own
//! error — never a branch cut under some other name.

use serde_json::{json, Value};

use crate::error::{Error, Result};

/// The flag `start` names a template with.
pub const FLAG: &str = "--branch-template";

/// The environment variable naming a template, below the flag.
pub const ENVIRONMENT: &str = "ONEPIPELINE_BRANCH_TEMPLATE";

/// The launch-config key naming a template, below the environment.
pub const KEY: &str = "branch_template";

/// The launch-config schema version [`KEY`] arrived at.
pub const CONFIG_SCHEMA_VERSION: u32 = 11;

/// The template a launch that names none at any layer renders with:
/// `<task key>/<node id>`, falling back to `<plan name>/<node id>` where the
/// node's task has no key — or where its key is withheld, because the branch is
/// for a public repository and the task is in a source declared private.
pub const DEFAULT_TEMPLATE: &str =
    "{% if task.key %}{{ task.key }}{% else %}{{ plan.name }}{% endif %}/{{ node.id }}";

/// One environment, configured the one way both halves need.
///
/// **Semi-strict** about an undefined value: `task.key` is absent where a source
/// has none, so `{% if task.key %}` has to be a question a template may ask —
/// but printing it, or a variable no namespace carries, is an error rather than
/// an empty segment in a branch name nobody asked for.
fn environment() -> minijinja::Environment<'static> {
    let mut environment = minijinja::Environment::new();
    environment.set_undefined_behavior(minijinja::UndefinedBehavior::SemiStrict);
    environment
}

/// A branch-name template that parses: the one way this crate holds one.
///
/// Built only by [`BranchTemplate::parse`], so a template that reaches a render
/// has crossed the parser once — at the launch, naming the layer it came from, and
/// again wherever it is read back off the launch record, which is external input
/// like any other file this process re-reads.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct BranchTemplate(String);

impl BranchTemplate {
    /// Parse `text`, refusing one that does not parse and naming `whence` — the
    /// flag, the variable, or the key and the file that carried it.
    ///
    /// # Errors
    ///
    /// [`Error::Invalid`] naming `whence` and the parser's own error.
    pub(crate) fn parse(text: &str, whence: &str) -> Result<Self> {
        environment().template_from_str(text).map_err(|error| {
            Error::Invalid(format!(
                "{whence}: the branch-name template does not parse: {error}"
            ))
        })?;
        Ok(Self(text.to_owned()))
    }

    /// The template as it was written, which is what the launch record keeps.
    pub(crate) fn as_str(&self) -> &str {
        &self.0
    }
}

/// The template a launch renders its branches with, off the first layer that
/// is there: the flag, then [`ENVIRONMENT`], then the launch config's [`KEY`],
/// then [`DEFAULT_TEMPLATE`].
///
/// A layer that is there and blank is this launch naming none — `None` — and
/// stops the search rather than falling through to the layer under it, exactly
/// as every other launch-config field reads. Whatever wins is parsed here, before
/// a run is minted, and refused naming the layer it came from: the flag, the
/// variable, or the key and the file that carried it.
///
/// # Errors
///
/// [`Error::Invalid`] for a template that does not parse, and for a variable
/// this build cannot read as text.
pub(crate) fn resolve(
    flag: Option<&str>,
    configured: Option<&str>,
    config: Option<&std::path::Path>,
) -> Result<Option<BranchTemplate>> {
    let (template, whence) = match flag {
        Some(flag) => (flag.to_owned(), FLAG.to_owned()),
        None => match std::env::var(ENVIRONMENT) {
            Ok(variable) => (variable, ENVIRONMENT.to_owned()),
            Err(std::env::VarError::NotUnicode(_)) => {
                return Err(Error::Invalid(format!(
                    "{ENVIRONMENT} holds something this build cannot read as text — set it \
                     to a template, or unset it"
                )))
            }
            Err(std::env::VarError::NotPresent) => match configured {
                Some(configured) => (
                    configured.to_owned(),
                    match config {
                        Some(path) => format!("`{KEY}` in {}", path.display()),
                        None => format!("`{KEY}`"),
                    },
                ),
                None => (
                    DEFAULT_TEMPLATE.to_owned(),
                    "the shipped default".to_owned(),
                ),
            },
        },
    };
    if template.trim().is_empty() {
        return Ok(None);
    }
    BranchTemplate::parse(&template, &whence).map(Some)
}

/// Render a template over the variables a node's branch is named from.
///
/// `variables` is the whole namespace — `task`, `plan`, `node` and `run` — as
/// `docs/contract.md` states it. A name that is blank once rendered is refused
/// here too, since a branch cannot be named nothing.
///
/// # Errors
///
/// The renderer's own error, as text, for a template that does not parse or
/// does not render over these variables, and a sentence of its own for one that
/// renders empty.
pub fn render(template: &str, variables: &Value) -> std::result::Result<String, String> {
    let rendered = environment()
        .render_str(template, variables)
        .map_err(|error| error.to_string())?;
    if rendered.trim().is_empty() {
        return Err("it rendered an empty name".to_owned());
    }
    Ok(rendered)
}

/// What one run names its branches with: the template the launch resolved and
/// the plan and run it renders over.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Naming {
    /// The template the launch record retains.
    pub template: BranchTemplate,
    /// `plan.name`: `onepipeline.name`, else the project's own title.
    pub plan_name: String,
    /// `plan.id`: the qualified project id the run was launched with.
    pub plan_id: String,
    /// `run`: the run id.
    pub run: String,
    /// What `plan.name` renders as on a branch of a public repository: the run's public id
    /// where the launch found the plan's name fails the public-output check, and `None`
    /// where it may be named there as it is.
    pub public_name: Option<crate::publicid::PublicId>,
    /// Where a task's source is asked whether it is declared private.
    pub sources: Sources,
}

/// Where a node's task is asked whether its source is one the run's plan store declares
/// `visibility: private`: the store's own configuration, and the source the launch's home
/// project is in, which a task record naming no source of its own is in too.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct Sources {
    /// The directory the run's plan store is discovered from; `None` declares nothing private.
    pub store: Option<std::path::PathBuf>,
    /// The source of the launch's home project, where the launch names a qualified one.
    pub home: Option<onetaskgraph_plugin_api::SourceName>,
}

impl Sources {
    /// What `launch`'s run asks its sources of: the store it was launched against and the
    /// source of the project it launched.
    fn of_launch(launch: &crate::ledger::LaunchRecord) -> Self {
        Self {
            store: Some(launch.dir.clone()),
            home: launch
                .project
                .parse::<crate::taskgraph::QualifiedId>()
                .ok()
                .and_then(|project| {
                    onetaskgraph_plugin_api::SourceName::new(project.source()).ok()
                }),
        }
    }

    /// Whether the store declares `source` private. Read afresh at each ask, as every other
    /// reader of the declaration reads it; a store that cannot be read declares nothing.
    fn declared_private(&self, source: &str) -> bool {
        self.store
            .as_ref()
            .is_some_and(|store| crate::taskgraph::Store::at(store).source_declared_private(source))
    }
}

/// The `task.*` variables a branch of a public repository is rendered without where they
/// come from a source declared private, in the order a refusal names them.
const TASK_IDENTITIES: [&str; 4] = ["key", "id", "title", "delivers"];

/// What a run names its branches with, or why it cannot name one: the sentence a
/// node that would cut a branch settles on.
pub(crate) type RunNaming = std::result::Result<Naming, String>;

impl Naming {
    /// What `launch`'s run names its branches with, or `None` for a run whose
    /// launch named no template — including every run launched before there was
    /// one — which proposes no name, so `onevcs` derives each as it always has.
    ///
    /// Both halves are read off the run's own records, which are external input
    /// by the time a driver reads them back: the template off the launch record,
    /// parsed again, and `plan.name` off the plan the launch recorded — which the
    /// store's mapping has already given the project's own title where
    /// `onepipeline.name` states none. A record that does not parse or cannot be
    /// read is `Err`, carrying why: a node that would cut a branch settles on it,
    /// and no branch is named out of a record this build could not read.
    pub fn of_run(
        paths: &crate::ledger::RunPaths,
        launch: &crate::ledger::LaunchRecord,
    ) -> Option<RunNaming> {
        let recorded = launch.branch_template()?;
        Some(Self::read(paths, launch, recorded))
    }

    fn read(
        paths: &crate::ledger::RunPaths,
        launch: &crate::ledger::LaunchRecord,
        recorded: &str,
    ) -> RunNaming {
        let template = BranchTemplate::parse(recorded, &format!("the launch record's `{KEY}`"))
            .map_err(|refused| refused.to_string())?;
        let plan = crate::ledger::read_json::<crate::plan::Plan>(&paths.plan()).map_err(|why| {
            format!(
                "the run's recorded plan, which `plan.name` is read from, could not be read: {why}"
            )
        })?;
        Ok(Self {
            template,
            plan_name: plan.name.unwrap_or_default(),
            plan_id: launch.project.clone(),
            run: paths.run.clone(),
            public_name: launch
                .name_withheld
                .then(|| crate::publicid::of_record(launch)),
            sources: Sources::of_launch(launch),
        })
    }

    /// The namespace a node's branch is rendered over, `public` answering whether a
    /// repository is one the linked `onevcs` reports public and `private` whether a task
    /// source is one the run's store declares private — and the `task.*` variables left out
    /// of it because they would carry a private source's identity onto a public branch.
    ///
    /// `task.key` is left out rather than written null where the node's task has
    /// none, so a template asks for it with `{% if task.key %}`. `plan.name` is the
    /// run's public id on a public repository's branch where the plan's own name may
    /// not be named there.
    ///
    /// On a public repository's branch, a task whose record names a source declared private
    /// — or, naming none, whose home project's source is — has its key, id, title and
    /// delivered tasks left out; so does `task.delivers` wherever a task it names is in a
    /// source declared private. A private repository's branch, and a task of a source not
    /// declared private, are rendered over everything, as they always were.
    fn variables(
        &self,
        node: &crate::plan::Node,
        public: impl FnOnce(&str) -> bool,
        private: impl Fn(&str) -> bool,
    ) -> (Value, Vec<&'static str>) {
        let record = node.task_record.as_ref();
        let public = node.repo.as_deref().is_some_and(public);
        let task_private = public
            && record.is_some_and(|record| {
                record
                    .source
                    .as_ref()
                    .or(self.sources.home.as_ref())
                    .is_some_and(|source| private(source.as_str()))
            });
        let delivers_private = task_private
            || (public
                && node.delivers.iter().any(|delivered| {
                    delivered
                        .parse::<crate::taskgraph::QualifiedId>()
                        .is_ok_and(|id| private(id.source()))
                }));
        let mut task = serde_json::Map::new();
        if let Some(key) = record.and_then(|record| record.key.as_deref()) {
            task.insert("key".to_owned(), json!(key));
        }
        task.insert(
            "id".to_owned(),
            json!(record.map_or("", |record| record.id.as_str())),
        );
        task.insert(
            "title".to_owned(),
            json!(record.map_or("", |record| record.title.as_str())),
        );
        task.insert("delivers".to_owned(), json!(node.delivers));
        let mut withheld = Vec::new();
        for variable in TASK_IDENTITIES {
            let leaves = if variable == "delivers" {
                delivers_private
            } else {
                task_private
            };
            if leaves && task.remove(variable).is_some() {
                withheld.push(variable);
            }
        }
        let plan_name = match (&self.public_name, public) {
            (Some(public_name), true) => public_name.as_str(),
            _ => self.plan_name.as_str(),
        };
        (
            json!({
                "task": task,
                "plan": {"name": plan_name, "id": self.plan_id},
                "node": {"id": node.id},
                "run": self.run,
            }),
            withheld,
        )
    }

    /// The name `node`'s session proposes its branch at.
    ///
    /// # Errors
    ///
    /// A sentence naming the node and the template, carrying the renderer's own
    /// error — the settlement's detail as it stands — or, where the template prints a
    /// task identity withheld from this branch, naming that variable and never its value.
    pub fn render(&self, node: &crate::plan::Node) -> std::result::Result<String, String> {
        self.render_with(
            node,
            |repo| {
                use crate::boundary::Oracle;
                crate::boundary::Onevcs::default()
                    .repository(repo)
                    .clearance
                    == crate::boundary::Clearance::Public
            },
            |source| self.sources.declared_private(source),
        )
    }

    fn render_with(
        &self,
        node: &crate::plan::Node,
        public: impl FnOnce(&str) -> bool,
        private: impl Fn(&str) -> bool,
    ) -> std::result::Result<String, String> {
        let (variables, withheld) = self.variables(node, public, private);
        render(self.template.as_str(), &variables).map_err(|error| {
            let named = withheld_named(self.template.as_str(), &withheld);
            let why = if named.is_empty() {
                error
            } else {
                format!(
                    "it names {}, which a branch of a public repository does not carry for a \
                     task whose source is declared private",
                    named
                        .iter()
                        .map(|variable| format!("`task.{variable}`"))
                        .collect::<Vec<_>>()
                        .join(", ")
                )
            };
            unnamed(
                node,
                &format!("{why} (template: {})", self.template.as_str()),
            )
        })
    }
}

/// Which of `withheld` `template` looks up — `task.<variable>`, or anything under it — read
/// off the template itself, so a refusal names a variable without rendering a value.
fn withheld_named(template: &str, withheld: &[&'static str]) -> Vec<&'static str> {
    if withheld.is_empty() {
        return Vec::new();
    }
    let environment = environment();
    let Ok(parsed) = environment.template_from_str(template) else {
        return Vec::new();
    };
    let looked_up = parsed.undeclared_variables(true);
    withheld
        .iter()
        .copied()
        .filter(|variable| {
            let path = format!("task.{variable}");
            looked_up
                .iter()
                .any(|name| *name == path || name.starts_with(&format!("{path}.")))
        })
        .collect()
}

/// The name `node`'s session proposes its branch at, under what `naming` says.
///
/// # Errors
///
/// A sentence naming the node, carrying why no name could be rendered — the
/// settlement's detail as it stands.
pub(crate) fn name_for(
    naming: &RunNaming,
    node: &crate::plan::Node,
) -> std::result::Result<String, String> {
    match naming {
        Ok(naming) => naming.render(node),
        Err(why) => Err(unnamed(node, why)),
    }
}

fn unnamed(node: &crate::plan::Node, why: &str) -> String {
    format!(
        "the branch-name template could not name the branch of node '{}', so no branch was \
         cut: {why}",
        node.id
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::plan::{Node, TaskRecord};

    fn naming(template: &str) -> Naming {
        Naming {
            template: BranchTemplate(template.to_owned()),
            plan_name: "demo".to_owned(),
            plan_id: "plans:demo".to_owned(),
            run: "demo-1".to_owned(),
            public_name: None,
            sources: Sources::default(),
        }
    }

    fn node(key: Option<&str>) -> Node {
        Node {
            id: "build".into(),
            delivers: vec!["tickets:ENG-1".into()],
            task_record: Some(TaskRecord {
                id: "tasks/build.md".into(),
                key: key.map(str::to_owned),
                title: "Build it".into(),
                source: None,
                repositories: Vec::new(),
                priority: None,
            }),
            ..Node::default()
        }
    }

    #[test]
    fn the_default_names_a_keyed_task_by_its_key_and_any_other_by_its_plan() {
        let naming = naming(DEFAULT_TEMPLATE);
        assert_eq!(
            naming.render(&node(Some("ENG-123"))).as_deref(),
            Ok("ENG-123/build")
        );
        assert_eq!(naming.render(&node(None)).as_deref(), Ok("demo/build"));
        let bare = Node {
            id: "added".into(),
            ..Node::default()
        };
        assert_eq!(naming.render(&bare).as_deref(), Ok("demo/added"));
    }

    #[test]
    fn a_withheld_plan_name_renders_as_the_public_id_on_a_public_repositorys_branch_only() {
        let mut withheld = naming(DEFAULT_TEMPLATE);
        withheld.public_name = Some(crate::publicid::hashed("secret-plan"));
        let on = |repo: &str| Node {
            id: "build".into(),
            repo: Some(repo.to_owned()),
            ..Node::default()
        };
        let public = |repo: &str| repo == "library";
        assert_eq!(
            withheld.render_with(&on("library"), public, |_| false),
            Ok(format!(
                "{}/build",
                crate::publicid::hashed("secret-plan").as_str()
            ))
        );
        assert_eq!(
            withheld
                .render_with(&on("service"), public, |_| false)
                .as_deref(),
            Ok("demo/build"),
            "a private repository's branch was renamed"
        );
        // A name the check passes renders as it is, whatever the repository.
        assert_eq!(
            naming(DEFAULT_TEMPLATE)
                .render_with(&on("library"), public, |_| false)
                .as_deref(),
            Ok("demo/build")
        );
    }

    /// `node(key)` on `repo`, its record naming `source` as its own where one is given.
    fn on_repo(key: Option<&str>, repo: &str, source: Option<&str>) -> Node {
        let mut node = node(key);
        node.repo = Some(repo.to_owned());
        if let Some(record) = node.task_record.as_mut() {
            record.source = source.map(|source| {
                onetaskgraph_plugin_api::SourceName::new(source).expect("a source name")
            });
        }
        node
    }

    fn homed_in(template: &str, home: &str) -> Naming {
        Naming {
            sources: Sources {
                store: None,
                home: Some(onetaskgraph_plugin_api::SourceName::new(home).expect("a source name")),
            },
            ..naming(template)
        }
    }

    #[test]
    fn a_public_branch_of_a_private_sources_task_falls_back_to_the_plan_and_node() {
        let public = |repo: &str| repo == "library";
        let private = |source: &str| source == "secret";
        let homed = homed_in(DEFAULT_TEMPLATE, "secret");
        // The home's source, for a record naming none.
        assert_eq!(
            homed
                .render_with(&on_repo(Some("SYN-7"), "library", None), public, private)
                .as_deref(),
            Ok("demo/build")
        );
        // The record's own source, over a home not declared private.
        assert_eq!(
            homed_in(DEFAULT_TEMPLATE, "open")
                .render_with(
                    &on_repo(Some("SYN-7"), "library", Some("secret")),
                    public,
                    private
                )
                .as_deref(),
            Ok("demo/build")
        );
        // A private repository's branch, and a task of a source not declared private.
        assert_eq!(
            homed
                .render_with(&on_repo(Some("SYN-7"), "service", None), public, private)
                .as_deref(),
            Ok("SYN-7/build")
        );
        assert_eq!(
            homed
                .render_with(
                    &on_repo(Some("SYN-7"), "library", Some("open")),
                    public,
                    private
                )
                .as_deref(),
            Ok("SYN-7/build")
        );
    }

    #[test]
    fn a_template_printing_a_withheld_identity_is_refused_naming_it_and_not_its_value() {
        let public = |repo: &str| repo == "library";
        let private = |source: &str| source == "secret";
        let mut keyed = on_repo(Some("SYN-7"), "library", None);
        keyed.delivers = vec!["secret:delivered-ticket".into()];
        for (variable, value) in [
            ("key", "SYN-7"),
            ("id", "tasks/build.md"),
            ("title", "Build it"),
            ("delivers", "delivered-ticket"),
        ] {
            let template = format!("{{{{ task.{variable} }}}}/{{{{ node.id }}}}");
            let why = homed_in(&template, "secret")
                .render_with(&keyed, public, private)
                .expect_err("a withheld identity is refused");
            assert!(why.contains(&format!("`task.{variable}`")), "{why}");
            assert!(why.contains("node 'build'"), "{why}");
            assert!(!why.contains(value), "{why} carries {value:?}");
        }
        // A delivered task of a private source is withheld even where the task's own is not.
        let why = homed_in("{{ task.delivers }}", "open")
            .render_with(&keyed, public, private)
            .expect_err("a private delivered task is withheld");
        assert!(why.contains("`task.delivers`"), "{why}");
        assert!(!why.contains("delivered-ticket"), "{why}");
    }

    #[test]
    fn a_template_printing_a_key_the_task_does_not_have_fails_naming_the_node() {
        let why = naming("{{ task.key }}/x")
            .render(&node(None))
            .expect_err("an undefined key is not an empty segment");
        assert!(why.contains("node 'build'"), "{why}");
        assert!(why.contains("{{ task.key }}/x"), "{why}");
        assert!(why.contains("undefined"), "{why}");
    }

    #[test]
    fn a_template_rendering_nothing_fails() {
        let why = naming("{% if false %}x{% endif %}  ")
            .render(&node(None))
            .expect_err("an empty name");
        assert!(why.contains("empty name"), "{why}");
    }

    #[test]
    fn a_template_that_does_not_parse_is_refused_naming_where_it_came_from() {
        let refused = BranchTemplate::parse("{{ task.key", FLAG).expect_err("unterminated");
        let message = refused.to_string();
        assert!(message.contains(&format!("{FLAG}: ")), "{message}");
        assert!(message.contains("does not parse"), "{message}");
        BranchTemplate::parse(DEFAULT_TEMPLATE, KEY).expect("the default parses");
    }

    #[test]
    fn a_run_whose_records_cannot_be_read_names_no_branch_and_says_why() {
        let root =
            std::env::temp_dir().join(format!("onepipeline-branchname-{}", std::process::id()));
        let paths = crate::ledger::RunPaths::under(&root, "demo-1");
        paths.create().expect("a run root");
        let launch: crate::ledger::LaunchRecord = serde_json::from_value(json!({
            "run_id": "demo-1",
            "project": "plans:demo",
            KEY: DEFAULT_TEMPLATE,
        }))
        .expect("a launch record");
        // No recorded plan, so no `plan.name` to render with.
        let naming = Naming::of_run(&paths, &launch).expect("the launch named a template");
        let why = name_for(&naming, &node(None)).expect_err("no plan was recorded");
        assert!(why.contains("node 'build'"), "{why}");
        assert!(why.contains("recorded plan"), "{why}");
        // A recorded template that no longer parses is read back as the refusal.
        std::fs::write(
            paths.plan(),
            r#"{"schema_version": 3, "name": "demo", "tasks": []}"#,
        )
        .expect("a recorded plan");
        let edited = crate::ledger::LaunchRecord {
            branch_template: "{{ node.id".into(),
            ..launch.clone()
        };
        let why = name_for(
            &Naming::of_run(&paths, &edited).expect("the launch named a template"),
            &node(None),
        )
        .expect_err("the record does not parse");
        assert!(
            why.contains("the launch record's `branch_template`"),
            "{why}"
        );
        let naming = Naming::of_run(&paths, &launch).expect("the launch named a template");
        assert_eq!(name_for(&naming, &node(None)).as_deref(), Ok("demo/build"));
        let none = crate::ledger::LaunchRecord {
            branch_template: String::new(),
            ..launch
        };
        assert!(Naming::of_run(&paths, &none).is_none());
        let _ = std::fs::remove_dir_all(&root);
    }
}
