//! A host hook that records that it ran, under the name it was installed as.
//!
//! **Not a double for anything in this stack**: every launch-recorded hook is a
//! command the *host* names, run with no shell, so what stands here is a real
//! program at that seam. One build serves as every hook a journey names — a node
//! validator, an envelope reviewer, a run-end hook, a dispatch-env hook, a
//! plan-edit hook — copied under a name per role, because which command a run
//! invoked is the question `onepipeline hook migrate` journeys ask, and the only
//! honest witness to it is the process that actually ran.
//!
//! Every invocation reads its stdin to the end, as a hook handed a document does,
//! and appends one line to `hook-recorder.jsonl` in the script directory: the
//! name it was invoked as (its file stem) and the `ONEPIPELINE_HOOK` it was given.
//! It accepts whatever it is offered — exit `0` — and answers in the shape its
//! seam reads: run as the dispatch-env hook it prints the empty environment
//! document that hook answers with, and otherwise it prints back, byte for byte,
//! the document it was handed, which is how an envelope reviewer passes the
//! envelope it judges (a validator's, a plan-edit hook's and a run-end hook's
//! stdout decide nothing).

use std::io::{Read, Write};

use onepipeline_testfakes as fake;

fn main() {
    let dir = fake::script_dir();
    let mut stdin = Vec::new();
    // A hook handed no stdin at all reads none; what matters is that a document
    // offered is taken, so the writer never meets a closed pipe.
    let _ = std::io::stdin().read_to_end(&mut stdin);
    let name = std::env::current_exe()
        .ok()
        .and_then(|path| {
            path.file_stem()
                .map(|stem| stem.to_string_lossy().into_owned())
        })
        .unwrap_or_else(|| fake::fail("the hook cannot name itself"));
    let hook = std::env::var("ONEPIPELINE_HOOK").unwrap_or_default();
    fake::append(
        &dir.join("hook-recorder.jsonl"),
        &serde_json::json!({"as": name, "hook": hook}).to_string(),
    );
    if hook == "dispatch-env" {
        println!("{{\"version\":1,\"env\":{{}}}}");
    } else {
        let mut stdout = std::io::stdout();
        if stdout
            .write_all(&stdin)
            .and_then(|()| stdout.flush())
            .is_err()
        {
            fake::fail("the hook cannot hand back the document it was offered");
        }
    }
}
