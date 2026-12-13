// SPDX-FileCopyrightText: 2026 Fabio Rovai
// SPDX-FileCopyrightText: 2026 佐々木隆志 (Takashi Sasaki) <takashi316@gmail.com> (https://x.com/TakashiSasaki)
// SPDX-License-Identifier: MIT
// Copyright (c) 2026 佐々木隆志 (Takashi Sasaki) <takashi316@gmail.com> (https://x.com/TakashiSasaki)

use std::sync::Arc;

use open_ontologies::{graph::GraphStore, tptp};

const ONTOLOGY: &str = r#"
@prefix ex: <http://example.org/> .
@prefix owl: <http://www.w3.org/2002/07/owl#> .
ex:Person a owl:Class .
ex:Alice a ex:Person .
ex:Bob a ex:Person .
"#;

const ALICE: &str = "<http://example.org/Alice>\t<http://www.w3.org/1999/02/22-rdf-syntax-ns#type>\t<http://example.org/Person>";
const BOB: &str = "<http://example.org/Bob>\t<http://www.w3.org/1999/02/22-rdf-syntax-ns#type>\t<http://example.org/Person>";

#[test]
fn reusing_an_export_directory_removes_stale_goal_files_only() {
    let graph = Arc::new(GraphStore::new());
    graph.load_turtle(ONTOLOGY, None).expect("fixture parses");
    let temp = tempfile::tempdir().expect("tempdir");
    let out = temp.path().join("export");
    let goals = temp.path().join("goals.tsv");
    let syntax = tptp::Syntax::parse("tptp", None, None, None).expect("TPTP");

    std::fs::write(&goals, format!("{ALICE}\n{BOB}\n")).expect("two goals");
    tptp::export(&graph, &out, syntax, Some(&goals), 0).expect("first export");
    let stale = out.join("goals/goal_00001.p");
    assert!(stale.exists(), "the second goal was written");
    let unrelated = out.join("goals/notes.txt");
    std::fs::write(&unrelated, "keep this user file").expect("unrelated file");

    std::fs::write(&goals, format!("{ALICE}\n")).expect("one goal");
    let report = tptp::export(&graph, &out, syntax, Some(&goals), 0)
        .expect("second export reuses output directory");
    let report: serde_json::Value = serde_json::from_str(&report).expect("JSON report");

    assert_eq!(report["goal_problems"], 1);
    assert!(
        !stale.exists(),
        "the prior run's second goal must not survive"
    );
    assert!(
        out.join("goals/goal_00000.p").exists(),
        "the current goal remains"
    );
    assert_eq!(
        std::fs::read_to_string(&unrelated).unwrap(),
        "keep this user file"
    );
    let manifest: serde_json::Value =
        serde_json::from_slice(&std::fs::read(out.join("goals.json")).expect("current manifest"))
            .expect("manifest JSON");
    assert_eq!(manifest["goals"].as_array().unwrap().len(), 1);

    tptp::export(&graph, &out, syntax, None, 0).expect("export without goals");
    assert!(!out.join("goals/goal_00000.p").exists());
    assert!(!out.join("goals.json").exists());
    assert_eq!(
        std::fs::read_to_string(unrelated).unwrap(),
        "keep this user file"
    );
}

#[cfg(unix)]
#[test]
fn export_refuses_a_symlinked_goals_directory_without_touching_its_target() {
    let graph = Arc::new(GraphStore::new());
    graph.load_turtle(ONTOLOGY, None).expect("fixture parses");
    let temp = tempfile::tempdir().expect("tempdir");
    let out = temp.path().join("export");
    std::fs::create_dir_all(&out).expect("output root");
    let outside = temp.path().join("outside");
    std::fs::create_dir_all(&outside).expect("external target");
    let sentinel = outside.join("goal_00001.p");
    std::fs::write(&sentinel, "user-owned external file").expect("sentinel");
    std::os::unix::fs::symlink(&outside, out.join("goals")).expect("goals symlink");
    let goal_file = temp.path().join("goals.tsv");
    std::fs::write(&goal_file, format!("{ALICE}\n")).expect("one goal");
    let syntax = tptp::Syntax::parse("tptp", None, None, None).expect("TPTP");

    let result = tptp::export(&graph, &out, syntax, Some(&goal_file), 0);

    assert!(
        result.is_err(),
        "an output subdirectory symlink must be refused"
    );
    assert_eq!(
        std::fs::read_to_string(&sentinel).unwrap(),
        "user-owned external file"
    );
    assert!(
        !outside.join("goal_00000.p").exists(),
        "export must not write goal artifacts through the symlink"
    );
}

#[test]
fn first_export_preserves_unowned_files_that_look_like_goal_outputs() {
    let graph = Arc::new(GraphStore::new());
    graph.load_turtle(ONTOLOGY, None).expect("fixture parses");
    let temp = tempfile::tempdir().expect("tempdir");
    let out = temp.path().join("export");
    let goals_dir = out.join("goals");
    std::fs::create_dir_all(&goals_dir).expect("goals dir");
    let user_file = goals_dir.join("goal_99999.p");
    std::fs::write(&user_file, "user-owned file").expect("user file");
    let goal_file = temp.path().join("goals.tsv");
    std::fs::write(&goal_file, format!("{ALICE}\n")).expect("one goal");
    let syntax = tptp::Syntax::parse("tptp", None, None, None).expect("TPTP");

    tptp::export(&graph, &out, syntax, Some(&goal_file), 0).expect("export");

    assert_eq!(
        std::fs::read_to_string(&user_file).unwrap(),
        "user-owned file"
    );
}

#[test]
fn export_refuses_a_previous_manifest_with_paths_outside_the_goals_directory() {
    let graph = Arc::new(GraphStore::new());
    graph.load_turtle(ONTOLOGY, None).expect("fixture parses");
    let temp = tempfile::tempdir().expect("tempdir");
    let out = temp.path().join("export");
    let goals_dir = out.join("goals");
    std::fs::create_dir_all(&goals_dir).expect("goals dir");
    let outside = temp.path().join("outside");
    std::fs::create_dir_all(&outside).expect("external target");
    let sentinel = outside.join("goal_00001.p");
    std::fs::write(&sentinel, "external user file").expect("sentinel");
    std::fs::write(
        out.join("goals.json"),
        r#"{"goals":[{"file":"../outside/goal_00001.p","checker_problem_file":"../outside/goal_00001.problem.tsv"}]}"#,
    )
    .expect("malformed ownership manifest");
    let goal_file = temp.path().join("goals.tsv");
    std::fs::write(&goal_file, format!("{ALICE}\n")).expect("one goal");
    let syntax = tptp::Syntax::parse("tptp", None, None, None).expect("TPTP");

    let result = tptp::export(&graph, &out, syntax, Some(&goal_file), 0);

    assert!(result.is_err(), "unsafe manifest paths must not be trusted");
    assert_eq!(
        std::fs::read_to_string(&sentinel).unwrap(),
        "external user file"
    );
}

#[cfg(unix)]
#[test]
fn export_refuses_a_symlink_at_the_current_goal_filename() {
    let graph = Arc::new(GraphStore::new());
    graph.load_turtle(ONTOLOGY, None).expect("fixture parses");
    let temp = tempfile::tempdir().expect("tempdir");
    let out = temp.path().join("export");
    let goals_dir = out.join("goals");
    std::fs::create_dir_all(&goals_dir).expect("goals dir");
    let outside = temp.path().join("outside-goal.p");
    std::fs::write(&outside, "do not overwrite").expect("external target");
    std::os::unix::fs::symlink(&outside, goals_dir.join("goal_00000.p"))
        .expect("goal file symlink");
    std::fs::write(
        out.join("goals.json"),
        r#"{"goals":[{"file":"goal_00000.p","checker_problem_file":"goal_00000.problem.tsv"}]}"#,
    )
    .expect("prior ownership manifest");
    let goal_file = temp.path().join("goals.tsv");
    std::fs::write(&goal_file, format!("{ALICE}\n")).expect("one goal");
    let syntax = tptp::Syntax::parse("tptp", None, None, None).expect("TPTP");

    let result = tptp::export(&graph, &out, syntax, Some(&goal_file), 0);

    assert!(
        result.is_err(),
        "a symlink at a current output must be refused"
    );
    assert_eq!(
        std::fs::read_to_string(&outside).unwrap(),
        "do not overwrite"
    );
}

#[cfg(unix)]
#[test]
fn export_refuses_a_symlinked_goals_manifest_without_touching_its_target() {
    let graph = Arc::new(GraphStore::new());
    graph.load_turtle(ONTOLOGY, None).expect("fixture parses");
    let temp = tempfile::tempdir().expect("tempdir");
    let out = temp.path().join("export");
    std::fs::create_dir_all(&out).expect("output root");
    let external_manifest = temp.path().join("external-goals.json");
    let original = r#"{"goals":[],"not_asked":[]}"#;
    std::fs::write(&external_manifest, original).expect("external manifest");
    std::os::unix::fs::symlink(&external_manifest, out.join("goals.json"))
        .expect("manifest symlink");
    let goal_file = temp.path().join("goals.tsv");
    std::fs::write(&goal_file, format!("{ALICE}\n")).expect("one goal");
    let syntax = tptp::Syntax::parse("tptp", None, None, None).expect("TPTP");

    let result = tptp::export(&graph, &out, syntax, Some(&goal_file), 0);

    assert!(
        result.is_err(),
        "a symlinked ownership manifest must be refused"
    );
    assert_eq!(
        std::fs::read_to_string(&external_manifest).unwrap(),
        original
    );
    assert!(
        !out.join("ontology.p").exists(),
        "the manifest must be checked before exporter outputs are written"
    );
}

#[cfg(unix)]
#[test]
fn replacing_owned_goal_output_does_not_modify_external_hard_links() {
    let graph = Arc::new(GraphStore::new());
    graph.load_turtle(ONTOLOGY, None).expect("fixture parses");
    let temp = tempfile::tempdir().expect("tempdir");
    let out = temp.path().join("export");
    let goal_file = temp.path().join("goals.tsv");
    std::fs::write(&goal_file, format!("{ALICE}\n")).expect("one goal");
    let syntax = tptp::Syntax::parse("tptp", None, None, None).expect("TPTP");
    tptp::export(&graph, &out, syntax, Some(&goal_file), 0).expect("first export");

    let owned_goal = out.join("goals/goal_00000.p");
    let original_linked_contents = "external hardlink must retain this content";
    std::fs::write(&owned_goal, original_linked_contents).expect("seed generated file");
    let external_link = temp.path().join("external-goal.p");
    std::fs::hard_link(&owned_goal, &external_link).expect("external hard link");

    tptp::export(&graph, &out, syntax, Some(&goal_file), 0).expect("second export");

    assert_eq!(
        std::fs::read_to_string(&external_link).unwrap(),
        original_linked_contents
    );
    assert_ne!(
        std::fs::read_to_string(&owned_goal).unwrap(),
        original_linked_contents
    );
}

#[test]
fn export_rejects_manifest_artifacts_with_different_goal_stems() {
    let graph = Arc::new(GraphStore::new());
    graph.load_turtle(ONTOLOGY, None).expect("fixture parses");
    let temp = tempfile::tempdir().expect("tempdir");
    let out = temp.path().join("export");
    let goals_dir = out.join("goals");
    std::fs::create_dir_all(&goals_dir).expect("goals dir");
    let file_contents = "listed goal output";
    let checker_contents = "user-owned mismatched checker output";
    std::fs::write(goals_dir.join("goal_00000.p"), file_contents).expect("goal output");
    std::fs::write(goals_dir.join("goal_00001.problem.tsv"), checker_contents)
        .expect("mismatched checker output");
    let manifest =
        r#"{"goals":[{"file":"goal_00000.p","checker_problem_file":"goal_00001.problem.tsv"}]}"#;
    std::fs::write(out.join("goals.json"), manifest).expect("malformed ownership manifest");
    let goal_file = temp.path().join("goals.tsv");
    std::fs::write(&goal_file, format!("{ALICE}\n")).expect("one goal");
    let syntax = tptp::Syntax::parse("tptp", None, None, None).expect("TPTP");

    let result = tptp::export(&graph, &out, syntax, Some(&goal_file), 0);

    assert!(result.is_err(), "manifest artifact stems must match");
    assert_eq!(
        std::fs::read_to_string(out.join("goals/goal_00000.p")).unwrap(),
        file_contents
    );
    assert_eq!(
        std::fs::read_to_string(out.join("goals/goal_00001.problem.tsv")).unwrap(),
        checker_contents
    );
    assert_eq!(
        std::fs::read_to_string(out.join("goals.json")).unwrap(),
        manifest
    );
    assert!(!out.join("ontology.p").exists());
}

#[cfg(unix)]
#[test]
fn export_preserves_a_replacement_of_a_stale_manifested_goal_artifact() {
    let graph = Arc::new(GraphStore::new());
    graph.load_turtle(ONTOLOGY, None).expect("fixture parses");
    let temp = tempfile::tempdir().expect("tempdir");
    let out = temp.path().join("export");
    let goal_file = temp.path().join("goals.tsv");
    std::fs::write(&goal_file, format!("{ALICE}\n{BOB}\n")).expect("two goals");
    let syntax = tptp::Syntax::parse("tptp", None, None, None).expect("TPTP");
    tptp::export(&graph, &out, syntax, Some(&goal_file), 0).expect("first export");

    let stale = out.join("goals/goal_00001.p");
    let replacement = temp.path().join("replacement.p");
    let user_contents = "replacement regular file is not exporter-owned";
    std::fs::write(&replacement, user_contents).expect("replacement file");
    std::fs::rename(&replacement, &stale).expect("replace stale artifact");
    std::fs::write(&goal_file, format!("{ALICE}\n")).expect("one goal");

    tptp::export(&graph, &out, syntax, Some(&goal_file), 0).expect("shorter export");

    assert_eq!(std::fs::read_to_string(stale).unwrap(), user_contents);
}

#[cfg(unix)]
#[test]
fn export_refuses_to_overwrite_a_replaced_current_goal_file() {
    let graph = Arc::new(GraphStore::new());
    graph.load_turtle(ONTOLOGY, None).expect("fixture parses");
    let temp = tempfile::tempdir().expect("tempdir");
    let out = temp.path().join("export");
    let goal_file = temp.path().join("goals.tsv");
    std::fs::write(&goal_file, format!("{ALICE}\n")).expect("one goal");
    let syntax = tptp::Syntax::parse("tptp", None, None, None).expect("TPTP");
    tptp::export(&graph, &out, syntax, Some(&goal_file), 0).expect("first export");

    let owned_goal = out.join("goals/goal_00000.p");
    let replacement = temp.path().join("replacement.p");
    let user_contents = "replacement at an exporter-owned name";
    std::fs::write(&replacement, user_contents).expect("replacement file");
    std::fs::rename(&replacement, &owned_goal).expect("replace current artifact");

    let result = tptp::export(&graph, &out, syntax, Some(&goal_file), 0);

    assert!(
        result.is_err(),
        "replacement output must not be overwritten"
    );
    assert_eq!(std::fs::read_to_string(owned_goal).unwrap(), user_contents);
}

#[test]
fn failed_goal_export_rolls_back_before_retrying() {
    let initial_graph = Arc::new(GraphStore::new());
    initial_graph
        .load_turtle(ONTOLOGY, None)
        .expect("initial fixture parses");
    let updated_graph = Arc::new(GraphStore::new());
    let updated_ontology =
        format!("{ONTOLOGY}\n<http://example.org/Carol> a <http://example.org/Person> .\n");
    updated_graph
        .load_turtle(&updated_ontology, None)
        .expect("updated fixture parses");
    let temp = tempfile::tempdir().expect("tempdir");
    let out = temp.path().join("export");
    let goal_file = temp.path().join("goals.tsv");
    std::fs::write(&goal_file, format!("{ALICE}\n")).expect("one goal");
    let tptp_syntax = tptp::Syntax::parse("tptp", None, None, None).expect("TPTP");
    tptp::export(&initial_graph, &out, tptp_syntax, Some(&goal_file), 0).expect("initial export");
    let old_ontology = std::fs::read(out.join("ontology.p")).expect("prior ontology output");
    let old_problem = std::fs::read(out.join("problem.tsv")).expect("prior problem output");
    let old_goal = std::fs::read(out.join("goals/goal_00000.p")).expect("prior goal output");
    let old_checker =
        std::fs::read(out.join("goals/goal_00000.problem.tsv")).expect("prior checker output");
    let old_manifest = std::fs::read(out.join("goals.json")).expect("prior manifest");

    std::fs::write(&goal_file, format!("{ALICE}\n{BOB}\n")).expect("two goals");
    let blocker = out.join("goals/goal_00001.problem.tsv");
    std::fs::write(&blocker, "user-owned collision").expect("unowned output collision");
    let ladr_syntax = tptp::Syntax::parse("ladr", None, None, None).expect("LADR");
    let failed = tptp::export(&updated_graph, &out, ladr_syntax, Some(&goal_file), 0);

    assert!(failed.is_err(), "an unowned output collision must fail");
    assert_eq!(
        std::fs::read(out.join("ontology.p")).unwrap(),
        old_ontology,
        "prior ontology.p must keep its old bytes on a failed export"
    );
    assert_eq!(
        std::fs::read(out.join("problem.tsv")).unwrap(),
        old_problem,
        "prior problem.tsv must keep its old bytes on a failed export"
    );
    assert!(
        !out.join("ontology.in").exists(),
        "a failed LADR export must not create ontology.in"
    );
    assert!(
        !out.join("symbols.tsv").exists(),
        "a failed LADR export must not create root symbols.tsv"
    );
    assert!(
        !out.join("goals/goal_00000.in").exists(),
        "a failed export must not leave a new unmanifested goal file"
    );
    assert!(
        !out.join("goals/goal_00000.symbols.tsv").exists(),
        "a failed export must not leave a new unmanifested goal symbol table"
    );
    assert_eq!(
        std::fs::read(out.join("goals/goal_00000.p")).unwrap(),
        old_goal,
        "prior owned solver output must survive a failed export"
    );
    assert_eq!(
        std::fs::read(out.join("goals/goal_00000.problem.tsv")).unwrap(),
        old_checker,
        "prior owned checker output must survive a failed export"
    );
    assert_eq!(std::fs::read(out.join("goals.json")).unwrap(), old_manifest);
    assert_eq!(
        std::fs::read_to_string(&blocker).unwrap(),
        "user-owned collision"
    );

    std::fs::remove_file(&blocker).expect("remove unowned collision");
    tptp::export(&updated_graph, &out, ladr_syntax, Some(&goal_file), 0)
        .expect("retry after clearing collision");
    assert!(
        out.join("ontology.in").exists(),
        "successful retry publishes ontology.in"
    );
    assert!(
        out.join("symbols.tsv").exists(),
        "successful retry publishes root symbols.tsv"
    );
    assert_ne!(
        std::fs::read(out.join("problem.tsv")).unwrap(),
        old_problem,
        "successful retry updates problem.tsv for the new graph"
    );
    assert!(
        out.join("goals/goal_00000.in").exists(),
        "successful retry publishes first LADR goal"
    );
    assert!(
        out.join("goals/goal_00001.in").exists(),
        "successful retry publishes second LADR goal"
    );
    assert!(
        !out.join("goals/goal_00000.p").exists(),
        "successful retry removes stale TPTP goal"
    );
}

#[test]
fn missing_goal_input_preserves_prior_root_and_goal_outputs() {
    let initial_graph = Arc::new(GraphStore::new());
    initial_graph
        .load_turtle(ONTOLOGY, None)
        .expect("initial fixture parses");
    let updated_graph = Arc::new(GraphStore::new());
    let updated_ontology =
        format!("{ONTOLOGY}\n<http://example.org/Carol> a <http://example.org/Person> .\n");
    updated_graph
        .load_turtle(&updated_ontology, None)
        .expect("updated fixture parses");
    let temp = tempfile::tempdir().expect("tempdir");
    let out = temp.path().join("export");
    let goal_file = temp.path().join("goals.tsv");
    std::fs::write(&goal_file, format!("{ALICE}\n")).expect("one goal");
    let tptp_syntax = tptp::Syntax::parse("tptp", None, None, None).expect("TPTP");
    tptp::export(&initial_graph, &out, tptp_syntax, Some(&goal_file), 0).expect("initial export");
    let old_ontology = std::fs::read(out.join("ontology.p")).expect("prior ontology output");
    let old_problem = std::fs::read(out.join("problem.tsv")).expect("prior problem output");
    let old_goal = std::fs::read(out.join("goals/goal_00000.p")).expect("prior goal output");
    let old_checker =
        std::fs::read(out.join("goals/goal_00000.problem.tsv")).expect("prior checker output");
    let old_manifest = std::fs::read(out.join("goals.json")).expect("prior manifest");

    let missing_goals = temp.path().join("missing-goals.tsv");
    let ladr_syntax = tptp::Syntax::parse("ladr", None, None, None).expect("LADR");
    let failed = tptp::export(&updated_graph, &out, ladr_syntax, Some(&missing_goals), 0);

    assert!(failed.is_err(), "missing goal input must fail");
    assert_eq!(
        std::fs::read(out.join("ontology.p")).unwrap(),
        old_ontology,
        "prior ontology.p must keep its old bytes when goal input is missing"
    );
    assert_eq!(
        std::fs::read(out.join("problem.tsv")).unwrap(),
        old_problem,
        "prior problem.tsv must keep its old bytes when goal input is missing"
    );
    assert!(
        !out.join("ontology.in").exists(),
        "missing goal input must not create ontology.in"
    );
    assert!(
        !out.join("symbols.tsv").exists(),
        "missing goal input must not create root symbols.tsv"
    );
    assert!(
        !out.join("goals/goal_00000.in").exists(),
        "missing goal input must not create new goal artifacts"
    );
    assert_eq!(
        std::fs::read(out.join("goals/goal_00000.p")).unwrap(),
        old_goal
    );
    assert_eq!(
        std::fs::read(out.join("goals/goal_00000.problem.tsv")).unwrap(),
        old_checker
    );
    assert_eq!(std::fs::read(out.join("goals.json")).unwrap(), old_manifest);
}

#[test]
fn export_refuses_legacy_manifest_without_owned_outputs() {
    let graph = Arc::new(GraphStore::new());
    graph.load_turtle(ONTOLOGY, None).expect("fixture parses");
    let temp = tempfile::tempdir().expect("tempdir");
    let out = temp.path().join("export");
    let goals_dir = out.join("goals");
    std::fs::create_dir_all(&goals_dir).expect("goals dir");
    let prior_ontology = "prior ontology content";
    let prior_problem = "prior problem content";
    let legacy_goal = "legacy goal content";
    let legacy_checker = "legacy checker content";
    let legacy_manifest = r#"{"goals":[{"file":"goal_00000.p","checker_problem_file":"goal_00000.problem.tsv"}],"not_asked":[]}"#;
    std::fs::write(out.join("ontology.p"), prior_ontology).expect("prior ontology");
    std::fs::write(out.join("problem.tsv"), prior_problem).expect("prior problem");
    std::fs::write(goals_dir.join("goal_00000.p"), legacy_goal).expect("legacy goal");
    std::fs::write(goals_dir.join("goal_00000.problem.tsv"), legacy_checker)
        .expect("legacy checker");
    std::fs::write(out.join("goals.json"), legacy_manifest).expect("legacy manifest");

    let syntax = tptp::Syntax::parse("tptp", None, None, None).expect("TPTP");
    let failed = tptp::export(&graph, &out, syntax, None, 0);

    assert!(
        failed.is_err(),
        "legacy manifest without owned_outputs identities must fail closed"
    );
    assert_eq!(
        std::fs::read_to_string(out.join("ontology.p")).unwrap(),
        prior_ontology
    );
    assert_eq!(
        std::fs::read_to_string(out.join("problem.tsv")).unwrap(),
        prior_problem
    );
    assert_eq!(
        std::fs::read_to_string(goals_dir.join("goal_00000.p")).unwrap(),
        legacy_goal
    );
    assert_eq!(
        std::fs::read_to_string(goals_dir.join("goal_00000.problem.tsv")).unwrap(),
        legacy_checker
    );
    assert_eq!(
        std::fs::read_to_string(out.join("goals.json")).unwrap(),
        legacy_manifest
    );
}
