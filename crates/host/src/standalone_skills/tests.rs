use super::*;

fn fixture() -> (tempfile::TempDir, Layout) {
    let temp = tempfile::tempdir().unwrap();
    let home = temp.path().to_owned();
    let layout = Layout {
        state: home.join("ledger"),
        codex: home.join(".codex"),
        claude: home.join("custom-claude"),
        opencode: vec![home.join(".config/opencode")],
        pi: home.join(".pi/agent"),
        home,
    };
    (temp, layout)
}

fn request(action: Action, choice: Option<&str>, key: &str) -> SkillOperationRequest {
    SkillOperationRequest {
        action,
        skill_ids: choice.map_or(SkillSelection::Keyword(SkillSelectionKeyword::All), |id| {
            SkillSelection::List(vec![id.into()])
        }),
        destination_ids: None,
        expected_catalog_revision: bundle::get().unwrap().revision.clone(),
        idempotency_key: key.into(),
    }
}

// Protects AGY discovery of installed global skills and keeps that root runner-scoped.
#[test]
fn agy_installation_and_registry_use_the_same_runner_root() {
    let (_temp, layout) = fixture();
    let project = layout.home.join("project");
    let mut install = request(Action::Install, Some("fixing-metadata"), "agy-skill");
    install.destination_ids = Some(vec![Destination::Agy]);
    let installed = run(&layout, install).unwrap();
    let result = &installed.results[0];
    assert_eq!(result.outcome, Outcome::Installed);
    let installed_root = result.path.parent().unwrap();
    assert_eq!(
        installed_root,
        layout.home.join(".gemini/antigravity-cli/skills")
    );
    let roots = crate::skill_registry::roots_for_home(&project, "agy", &layout.home).unwrap();
    assert!(
        roots
            .iter()
            .any(|(source, path)| source == "runner" && path == installed_root)
    );
    assert!(roots.iter().any(|(source, path)| {
        source == "project-runner" && *path == project.join(".agent/skills")
    }));
}

#[test]
fn complete_bundle_round_trips_files_modes_and_excludes_design_skills() {
    let (_temp, layout) = fixture();
    let bundle = bundle::get().unwrap();
    let installed = run(&layout, request(Action::Install, None, "all")).unwrap();
    assert!(installed.completed);
    assert_eq!(
        installed.results.len(),
        bundle.manifest.skills.len() * DESTINATIONS.len()
    );
    assert!(
        bundle
            .manifest
            .retired_design_skills
            .contains_key("deck-frontend-design")
    );
    assert!(
        bundle
            .manifest
            .retired_design_skills
            .contains_key("frontend-design")
    );
    for skill in catalog(&layout).unwrap().skills {
        assert!(
            !matches!(skill.description.trim(), "" | ">" | ">-" | "|" | "|-"),
            "Invalid description for {}",
            skill.id
        );
        assert!(
            !bundle
                .manifest
                .retired_design_skills
                .contains_key(&skill.id)
        );
        assert!(
            skill
                .observations
                .iter()
                .all(|o| o.state == State::InstalledByDeck)
        );
    }
    for result in installed.results {
        let parent = files::root(result.path.parent().unwrap(), false).unwrap();
        let snapshot = files::Snapshot::read(&parent, result.path.file_name().unwrap()).unwrap();
        assert!(snapshot.matches_bundle(&bundle.manifest.skills[&result.skill_id]));
    }
    let support = layout
        .destination(Destination::Shared)
        .path
        .join("web-quality-audit/scripts/analyze.sh");
    assert_ne!(fs::metadata(support).unwrap().mode() & 0o111, 0);
    let removed = run(&layout, request(Action::Uninstall, None, "remove-all")).unwrap();
    assert_eq!(
        removed.results.len(),
        bundle.manifest.skills.len() * DESTINATIONS.len()
    );
    assert!(
        removed
            .results
            .iter()
            .all(|r| r.outcome == Outcome::Removed && !r.path.exists())
    );
}

#[test]
fn single_operation_preserves_edits_and_has_durable_idempotency() {
    let (_temp, layout) = fixture();
    let skill_id = "idea-refine";
    let mut install = request(Action::Install, Some(skill_id), "install-one");
    install.destination_ids = Some(vec![Destination::Claude]);
    let installed = run(&layout, install.clone()).unwrap();
    assert_eq!(installed.results.len(), 1);
    assert_eq!(installed.results[0].outcome, Outcome::Installed);
    assert_eq!(
        installed.results[0].path,
        layout.claude.join("skills/idea-refine")
    );
    assert!(!layout.destination(Destination::Shared).path.exists());
    let edited = installed.results[0].path.join("frameworks.md");
    fs::write(&edited, "my change").unwrap();
    let retried = run(&layout, install.clone()).unwrap();
    assert_eq!(retried.results[0].outcome, Outcome::Installed);
    assert_eq!(
        lookup(&layout, &installed.id).unwrap().unwrap().id,
        retried.id
    );
    install.action = Action::Uninstall;
    assert!(matches!(
        run(&layout, install),
        Err(Error::Conflict("skills-idempotency-conflict"))
    ));
    let removed = run(
        &layout,
        request(Action::Uninstall, Some(skill_id), "preserve"),
    )
    .unwrap();
    let result = removed
        .results
        .iter()
        .find(|r| r.destination_id == Destination::Claude)
        .unwrap();
    assert_eq!(
        (result.outcome, result.state),
        (Outcome::Preserved, State::Modified)
    );
    assert_eq!(fs::read_to_string(&edited).unwrap(), "my change");
}

#[test]
fn deck1_uninstall_uses_full_payload_or_receipt_and_preserves_external_skills() {
    let (_temp, layout) = fixture();
    // Use a multi-file skill whose packaged bytes still match the Deck 1 payload.
    let id = "cognitive-doc-design";
    let bundle = bundle::get().unwrap();
    let shared = layout.destination(Destination::Shared).path;
    let opencode_root = &layout.opencode[0];
    let opencode = opencode_root.join("skills");
    let claude_skill = layout.destination(Destination::Claude).path.join(id);
    fs::create_dir_all(&claude_skill).unwrap();
    fs::write(claude_skill.join("SKILL.md"), "user-authored").unwrap();
    let exact = shared.join(id);
    fs::create_dir_all(&exact).unwrap();
    files::write_skill(&exact, id, bundle).unwrap();
    let old = opencode.join(id);
    fs::create_dir_all(&old).unwrap();
    let old_file = old.join("SKILL.md");
    let old_body = b"Earlier Deck 1 version with configured fragments";
    fs::write(&old_file, old_body).unwrap();
    let manifest = serde_json::json!({
        "schema": "deck-runner-contributions-v1",
        "runnerId": "opencode",
        "root": opencode_root,
        "contributions": [{
            "path": old_file,
            "id": crate::tasks::digest(format!("{}\0{{\"kind\":\"file\"}}", old_file.display()).as_bytes()),
            "hash": crate::tasks::digest(old_body),
            "selector": {"kind": "file"},
            "encoding": "bytes"
        }]
    });
    fs::create_dir_all(opencode_root.join("deck")).unwrap();
    fs::write(
        opencode_root.join("deck/manifest.json"),
        manifest.to_string(),
    )
    .unwrap();
    let installed = catalog(&layout).unwrap();
    let observations = &installed
        .skills
        .iter()
        .find(|s| s.id == id)
        .unwrap()
        .observations;
    assert_eq!(
        observations
            .iter()
            .filter(|view| view.state == State::InstalledByDeck1)
            .count(),
        2
    );
    assert!(
        observations
            .iter()
            .any(|view| view.state == State::External)
    );
    let removal = run(
        &layout,
        request(Action::Uninstall, Some(id), "remove-legacy"),
    )
    .unwrap();
    assert_eq!(
        removal
            .results
            .iter()
            .filter(|r| r.outcome == Outcome::Removed)
            .count(),
        2
    );
    assert!(!old.exists() && !exact.exists());
    assert_eq!(
        fs::read_to_string(claude_skill.join("SKILL.md")).unwrap(),
        "user-authored"
    );
}

#[cfg(target_os = "linux")]
#[test]
fn collisions_and_partial_failures_leave_other_destinations_usable() {
    let (_temp, layout) = fixture();
    let id = "idea-refine";
    let conflict = layout.destination(Destination::Shared).path.join(id);
    fs::create_dir_all(conflict.parent().unwrap()).unwrap();
    fs::write(&conflict, "ordinary file").unwrap();
    fs::create_dir_all(&layout.claude).unwrap();
    // Procfs provides a read-only fake destination for this failure case.
    let mut layout = layout;
    layout.claude = "/proc".into();

    let results = run(&layout, request(Action::Install, Some(id), "partial"))
        .unwrap()
        .results;
    assert_eq!(results.len(), 3);
    assert_eq!(results[0].outcome, Outcome::Preserved);
    assert_eq!(results[1].outcome, Outcome::Error);
    assert_eq!(results[2].outcome, Outcome::Installed);
    assert_eq!(fs::read_to_string(conflict).unwrap(), "ordinary file");
}

#[test]
fn agy_snapshot_exposes_only_verified_deck_owned_resources() {
    let (_temp, layout) = fixture();
    let root = LegacyRoot::new(layout.destination(Destination::Agy).path);
    let mut install = request(Action::Install, None, "agy");
    install.destination_ids = Some(vec![Destination::Agy]);
    run(&layout, install).unwrap();
    fs::write(root.path.join("idea-refine/SKILL.md"), "local change").unwrap();
    let external = root.path.join("external");
    fs::create_dir(&external).unwrap();
    fs::write(external.join("SKILL.md"), "outside Deck").unwrap();
    let target = layout.home.join("private-snapshot");
    assert!(snapshot_for_agy_in(&layout, &root, &target).unwrap());
    assert!(!target.join("external").exists());
    assert!(!target.join("idea-refine").exists());
    let script = "web-quality-audit/scripts/analyze.sh";
    assert_eq!(
        fs::read(target.join(script)).unwrap(),
        fs::read(root.path.join(script)).unwrap()
    );
    assert_ne!(fs::metadata(target.join(script)).unwrap().mode() & 0o111, 0);
}

#[test]
fn overlapping_operations_replay_the_same_durable_result() {
    let (_temp, layout) = fixture();
    let mut install = request(Action::Install, Some("idea-refine"), "concurrent");
    install.destination_ids = Some(vec![Destination::Shared]);
    let mut stale = install.clone();
    stale.expected_catalog_revision = "obsolete".into();
    assert!(matches!(
        run(&layout, stale),
        Err(Error::Conflict("skills-stale-catalog"))
    ));
    let (first, second) = std::thread::scope(|scope| {
        let first = scope.spawn(|| run(&layout, install.clone()).unwrap());
        let second = scope.spawn(|| run(&layout, install.clone()).unwrap());
        (first.join().unwrap(), second.join().unwrap())
    });
    assert_eq!(first.id, second.id);
    assert_eq!(first.results[0].outcome, Outcome::Installed);
    assert_eq!(second.results[0].outcome, Outcome::Installed);
    assert_eq!(first.results[0].path, second.results[0].path);
}

// Session tools must expose exactly the installable catalog, even after repackaging.
#[test]
fn session_catalog_matches_visible_skills_and_excludes_retired_ids() {
    use crate::session_skills::call;
    use serde_json::json;

    let manifest = &bundle::get().unwrap().manifest;
    assert_eq!(crate::session_skills::catalog_size(), manifest.skills.len());
    for id in manifest.retired_design_skills.keys() {
        let result = call("deck_skill_search", &json!({"query":id})).unwrap();
        assert!(
            result["candidates"]
                .as_array()
                .unwrap()
                .iter()
                .all(|s| s["name"] != *id),
            "{id}"
        );
        assert!(
            call("deck_skill_load", &json!({"skill":id})).is_err(),
            "{id}"
        );
    }
    for (id, skill) in &manifest.skills {
        let result = call("deck_skill_search", &json!({"query":id,"limit":1})).unwrap();
        assert_eq!(result["candidates"][0]["name"], *id);
        for (path, file) in &skill.files {
            if !path.ends_with(".md") && !path.ends_with(".json") && !path.ends_with(".txt") {
                continue;
            }
            let loaded = call("deck_skill_load", &json!({"skill":id,"resource":path})).unwrap();
            assert_eq!(loaded["sha256"], file.sha256);
        }
    }
}
