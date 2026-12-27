// SPDX-License-Identifier: MIT
// See LICENSE and NOTICE for copyright notices and Reformed Agent attribution.

//! The output limit of a startup probe.

use std::sync::Arc;
use std::sync::Mutex;
use std::sync::mpsc::channel;

use tempfile::TempDir;

use super::*;
use crate::engine::launch;
use crate::engine::launch_tests::CHILD_WAIT;
use crate::engine::launch_tests::fake_engine_config;

#[test]
fn output_is_kept_up_to_the_limit_and_refused_past_it() {
    let (_send, inbox) = channel();
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("runtime");
    let reply = |text: &str| {
        // A filter that matches no test: the child does nothing and exits with success.
        let mut child = Command::new(std::env::current_exe().expect("test binary"))
            .args(["--exact", "no test has this name"])
            .stdout(Stdio::null())
            .spawn()
            .expect("spawn child");
        let read = collect(&mut child, text.as_bytes(), &inbox, 4, CHILD_WAIT);
        let reply = runtime.block_on(read).expect("reply");
        let _ = child.kill();
        let _ = child.wait();
        reply
    };
    assert!(
        matches!(reply("1234"), Reply::Output(kept) if kept == b"1234"),
        "output of exactly the limit"
    );
    assert!(
        matches!(reply("12345"), Reply::Refused(kept) if kept.is_empty()),
        "output one byte over the limit"
    );
}

#[test]
fn a_failed_probe_drains_its_pipe_only_up_to_the_limit() {
    let dir = TempDir::new().expect("tempdir");
    let config = fake_engine_config(
        dir.path(),
        "starting",
        43211,
        env!("CARGO_PKG_VERSION"),
        &[],
        Arc::new(Mutex::new(Vec::new())),
    );
    let (_send, inbox) = channel();
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("runtime");
    let read = |limit| {
        let (reader, writer) = runtime.block_on(pipe()).expect("probe pipe");
        let mut command = launch::command(&config, &["gateway", "ensure", "--json"]);
        let mut child = command.stdout(writer).spawn().expect("probe");
        assert!(!child.wait().expect("exit status").success());
        // The command holds the write end open, just as a descendant can after the probe exits.
        let reply = runtime.block_on(collect(&mut child, reader, &inbox, limit, CHILD_WAIT));
        drop(command);
        let Reply::Refused(bytes) = reply.expect("reply") else {
            panic!("a failed probe must return its refusal");
        };
        bytes
    };
    let bytes = read(256);
    let verdict: serde_json::Value = serde_json::from_slice(&bytes).expect("gateway verdict");
    assert_eq!(verdict["state"], "starting");
    let limit = bytes.len() as u64;
    assert_eq!(read(limit), bytes);
    assert!(read(limit - 1).is_empty());
}
