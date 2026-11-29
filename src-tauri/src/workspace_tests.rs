use crate::{
    language::Reply,
    process::{self, Event, Stage},
    workspace::{Action, Backend, BuildType, Project},
};
use serde_json::json;
use std::{
    fs,
    path::{Path, PathBuf},
    sync::Mutex,
    thread,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

fn copy_dir(from: &Path, to: &Path) {
    fs::create_dir(to).unwrap();
    for entry in fs::read_dir(from).unwrap() {
        let entry = entry.unwrap();
        let target = to.join(entry.file_name());
        if entry.path().is_dir() {
            copy_dir(&entry.path(), &target);
        } else {
            fs::copy(entry.path(), target).unwrap();
        }
    }
}

fn fixture() -> PathBuf {
    let source = Path::new(env!("CARGO_MANIFEST_DIR")).join("../tests/fixtures/two-targets");
    let nonce = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let destination = std::env::temp_dir().join(format!("openseelion-two-targets-{nonce}"));
    copy_dir(&source, &destination);
    fs::canonicalize(destination).unwrap()
}

#[derive(Default)]
struct Events(Mutex<Vec<(String, String, String)>>);

impl Events {
    fn record(&self, event: Event<'_>) {
        let stage = match event.stage {
            Stage::CMake => "cmake",
            Stage::Build => "build",
            Stage::Run => "run",
        };
        self.0
            .lock()
            .unwrap()
            .push((stage.into(), event.kind.into(), event.message.into()));
    }

    fn stages(&self) -> Vec<String> {
        self.0
            .lock()
            .unwrap()
            .iter()
            .filter(|entry| entry.1 == "start")
            .map(|entry| entry.0.clone())
            .collect()
    }

    fn has(&self, text: &str) -> bool {
        self.0
            .lock()
            .unwrap()
            .iter()
            .any(|entry| entry.2.contains(text))
    }
}

fn save(project: &Project, path: &str, text: &str) -> bool {
    let file = project.read(path).unwrap();
    project
        .save(path, text, &file.revision)
        .unwrap()
        .needs_reload
}

#[test]
fn two_target_workspace_keeps_configuration_and_launch_in_sync() {
    let root = fixture();
    let build = root.join("cmake-build-debug");
    let existing = process::command(Path::new("cmake"), &root)
        .arg("-S")
        .arg(&root)
        .arg("-B")
        .arg(&build)
        .args(["-G", "Ninja", "-DCMAKE_BUILD_TYPE=Debug"])
        .output()
        .unwrap();
    assert!(
        existing.status.success(),
        "{}",
        String::from_utf8_lossy(&existing.stderr)
    );
    assert!(!build.join("compile_commands.json").exists());
    fs::write(build.join("keep.txt"), "existing directory").unwrap();

    let root_text = root.to_str().unwrap();
    let backend = Backend::default();
    let opened = backend.open(root_text).unwrap();
    assert_eq!(opened.settings.build_type, BuildType::Debug);
    assert!(opened.settings.cmake_args.is_empty());
    let project = backend.project(root_text).unwrap();
    let entries = project.list(root_text).unwrap();
    assert!(entries.iter().any(|entry| entry.name == ".gitignore"));
    assert!(entries.iter().any(|entry| entry.name == ".clang-format"));
    assert!(entries
        .iter()
        .any(|entry| entry.name == "cmake-build-debug" && entry.generated));
    assert!(!entries.iter().any(|entry| entry.name == ".openseelion"));
    assert_eq!(
        fs::read_to_string(root.join(".openseelion/.gitignore")).unwrap(),
        "*\n"
    );

    let first = Events::default();
    let loaded = project
        .perform(Action::Load, &|event| first.record(event))
        .unwrap();
    assert_eq!(first.stages(), ["cmake"]);
    assert_eq!(
        loaded
            .targets
            .iter()
            .map(|target| target.name.as_str())
            .collect::<Vec<_>>(),
        ["alpha", "beta"]
    );
    assert_eq!(loaded.selected_target.as_deref(), Some("alpha"));
    assert!(build.join("compile_commands.json").is_file() && build.join("keep.txt").is_file());
    project.select("beta").unwrap();

    let restarted = Backend::default();
    restarted.open(root_text).unwrap();
    let project = restarted.project(root_text).unwrap();
    let restored = Events::default();
    let loaded = project
        .perform(Action::Load, &|event| restored.record(event))
        .unwrap();
    assert!(restored.stages().is_empty());
    assert_eq!(loaded.selected_target.as_deref(), Some("beta"));

    let first_run = Events::default();
    project
        .perform(Action::Run, &|event| first_run.record(event))
        .unwrap();
    assert_eq!(first_run.stages(), ["build", "run"]);
    assert!(first_run.has("beta ready 9"));
    assert!(first_run.has(build.to_str().unwrap()));

    let incremental = Events::default();
    project
        .perform(Action::Run, &|event| incremental.record(event))
        .unwrap();
    assert!(incremental.has("no work to do"));

    let cmake = project.read("cmake/Message.cmake").unwrap();
    assert!(save(
        &project,
        "cmake/Message.cmake",
        "set(MESSAGE_TEXT \"reloaded\")\n"
    ));
    let reconfigured = Events::default();
    project
        .perform(Action::Run, &|event| reconfigured.record(event))
        .unwrap();
    assert_eq!(reconfigured.stages(), ["cmake", "build", "run"]);
    assert!(reconfigured.has("beta reloaded 9"));

    let beta = project.read("src/beta.cpp").unwrap();
    assert!(!save(
        &project,
        "src/beta.cpp",
        "#error intentional failure\n"
    ));
    let failed_compile = Events::default();
    assert!(project
        .perform(Action::Run, &|event| failed_compile.record(event))
        .is_err());
    assert_eq!(failed_compile.stages(), ["build"]);
    assert!(failed_compile.has("intentional failure"));
    save(&project, "src/beta.cpp", &beta.contents);

    assert!(save(
        &project,
        "cmake/Message.cmake",
        "message(FATAL_ERROR \"fixture error\")\n"
    ));
    let failed_configure = Events::default();
    assert!(project
        .perform(Action::Run, &|event| failed_configure.record(event))
        .is_err());
    assert_eq!(failed_configure.stages(), ["cmake"]);
    assert!(failed_configure.has("fixture error"));
    save(&project, "cmake/Message.cmake", &cmake.contents);

    let mut settings = loaded.settings;
    settings.build_dir = "out/build".into();
    settings.build_type = BuildType::Release;
    settings.cmake_args = vec!["-DMESSAGE_TEXT=custom value".into()];
    settings.run_working_dir = ".".into();
    project.apply(settings, &|_| {}).unwrap();
    let custom = Events::default();
    let view = project
        .perform(Action::Run, &|event| custom.record(event))
        .unwrap();
    assert_eq!(view.build_dir, root.join("out/build-release"));
    assert!(custom.has("beta custom value 9"));
    assert!(custom
        .0
        .lock()
        .unwrap()
        .iter()
        .any(|entry| entry.0 == "run" && entry.2 == root_text));

    let alpha = project.read("src/alpha.cpp").unwrap();
    fs::write(&alpha.path, "\n// changed by another editor\n").unwrap();
    assert!(project
        .save(
            alpha.path.to_str().unwrap(),
            &alpha.contents,
            &alpha.revision
        )
        .is_err());
    assert!(fs::read_to_string(alpha.path)
        .unwrap()
        .contains("another editor"));
}

#[test]
fn clangd_uses_the_generated_database_for_tokens_definitions_and_references() {
    let root = fixture();
    let root = root.to_str().unwrap();
    let backend = Backend::default();
    backend.open(root).unwrap();
    let project = backend.project(root).unwrap();
    project.perform(Action::Load, &|_| {}).unwrap();
    let source = project.read("src/alpha.cpp").unwrap();
    let query = |file: &crate::workspace::FileContents, kind| {
        let (line, column) = file
            .contents
            .lines()
            .enumerate()
            .find_map(|(number, line)| line.find("project_response").map(|column| (number, column)))
            .unwrap();
        project.language(serde_json::from_value(json!({
            "kind": kind, "path": file.path, "contents": file.contents, "line": line, "column": column
        })).unwrap()).unwrap()
    };
    let semantic = project
        .language(
            serde_json::from_value(json!({
                "kind": "semantic", "path": source.path,
                "contents": format!("{}\n#if 0\nint inactive;\n#endif\n", source.contents)
            }))
            .unwrap(),
        )
        .unwrap();
    assert!(
        matches!(serde_json::to_value(semantic).unwrap()["items"].as_array(), Some(tokens)
        if tokens.iter().any(|token| token["kind"] == "inactiveCode") &&
           tokens.iter().any(|token| token["kind"] == "function" && token["definition"] == true))
    );
    let deadline = Instant::now() + Duration::from_secs(12);
    let mut definition = query(&source, "definition");
    while !matches!(&definition, Reply::Locations(items)
        if items.iter().any(|item| item.path.ends_with("src/response.cpp")))
    {
        assert!(
            Instant::now() < deadline,
            "clangd definition was {definition:?}"
        );
        thread::sleep(Duration::from_millis(250));
        definition = query(&source, "definition");
    }
    loop {
        if matches!(query(&source, "references"), Reply::Locations(items)
            if items.iter().any(|item| item.path.ends_with("src/beta.cpp")))
        {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "clangd did not index the reference in beta.cpp"
        );
        thread::sleep(Duration::from_millis(250));
    }

    let header = project.read("src/response.hpp").unwrap();
    let implementation = project.read("src/response.cpp").unwrap();
    let from_header = query(&header, "definition");
    assert!(
        matches!(&from_header, Reply::Locations(items)
        if items.iter().any(|item| item.path == implementation.path)),
        "{from_header:?}"
    );
    let from_implementation = query(&implementation, "declaration");
    assert!(
        matches!(&from_implementation, Reply::Locations(items)
        if items.iter().any(|item| item.path == header.path)),
        "{from_implementation:?}"
    );
}

#[test]
fn a_missing_target_never_runs_and_failed_configuration_keeps_the_active_profile() {
    let root = fixture();
    let root_text = root.to_str().unwrap();
    let backend = Backend::default();
    backend.open(root_text).unwrap();
    let project = backend.project(root_text).unwrap();
    let original = project.perform(Action::Load, &|_| {}).unwrap();
    project.select("beta").unwrap();

    let mut invalid = original.settings.clone();
    invalid.build_type = BuildType::RelWithDebInfo;
    invalid.cmake_args.push("-D".into());
    assert!(project.apply(invalid, &|_| {}).is_err());
    let unchanged = project.view();
    assert_eq!(unchanged.settings.build_type, BuildType::Debug);
    assert_eq!(unchanged.build_dir, original.build_dir);
    assert_eq!(unchanged.selected_target.as_deref(), Some("beta"));
    assert!(unchanged.configured);

    let lists = project.read("CMakeLists.txt").unwrap();
    save(
        &project,
        "CMakeLists.txt",
        &lists.contents.replace("alpha beta", "alpha"),
    );
    assert!(project.changed_cmake_inputs().is_some());
    let events = Events::default();
    assert!(project
        .perform(Action::Run, &|event| events.record(event))
        .is_err_and(|error| error.contains("beta")));
    assert_eq!(events.stages(), ["cmake"]);
    let missing = project.view();
    assert!(missing.target_missing);
    assert_eq!(missing.selected_target.as_deref(), Some("beta"));
    assert!(project.changed_cmake_inputs().is_none());
    project.select("alpha").unwrap();
    assert!(!project.view().target_missing);
}

#[test]
fn opening_a_trusted_folder_and_enabling_cmake_keep_the_same_project() {
    let root = fixture();
    let other = root.join("notes");
    fs::create_dir(&other).unwrap();
    fs::write(other.join("notes.txt"), "OpenSeeLion\n").unwrap();
    let backend = Backend::new(root.join("test-app-state")).unwrap();
    let root_text = root.to_str().unwrap();
    let other_text = other.to_str().unwrap();

    assert!(backend.open_project(other_text, false).is_err());
    assert!(!other.join(".openseelion").exists());
    let opened = backend.open_project(other_text, true).unwrap();
    assert!(!opened.cmake_enabled);
    let notes = backend.project(other_text).unwrap();
    assert_eq!(notes.read("notes.txt").unwrap().contents, "OpenSeeLion\n");
    assert_eq!(notes.find_files("notes.txt"), [other.join("notes.txt")]);

    backend.open_project(root_text, true).unwrap();
    let build = backend.project(root_text).unwrap();
    assert!(!std::sync::Arc::ptr_eq(&notes, &build));
    fs::write(
        other.join("CMakeLists.txt"),
        "cmake_minimum_required(VERSION 3.20)\nproject(Notes LANGUAGES NONE)\n",
    )
    .unwrap();
    assert!(notes.enable_cmake().unwrap().cmake_enabled);
    let file = other.join("CMakeLists.txt");
    assert_eq!(
        backend
            .open_project(file.to_str().unwrap(), false)
            .unwrap()
            .root,
        other
    );
    assert!(std::sync::Arc::ptr_eq(
        &notes,
        &backend.project(other_text).unwrap()
    ));

    let reopened = Backend::new(root.join("test-app-state")).unwrap();
    assert!(
        reopened
            .open_project(other_text, false)
            .unwrap()
            .cmake_enabled
    );
}

#[test]
fn new_cmake_projects_build_and_existing_folders_are_preserved() {
    use crate::workspace::{create_project, TemplateLanguage};

    let parent = fixture();
    let backend = Backend::default();
    assert!(create_project(&parent, "../outside", TemplateLanguage::C).is_err());
    for (name, language, source) in [
        ("Starter C", TemplateLanguage::C, "main.c"),
        ("Starter C++", TemplateLanguage::Cpp, "main.cpp"),
    ] {
        let root = create_project(&parent, name, language).unwrap();
        let contents = fs::read_to_string(root.join(source)).unwrap();
        assert!(create_project(&parent, name, language).is_err());
        assert_eq!(fs::read_to_string(root.join(source)).unwrap(), contents);

        let root = root.to_str().unwrap();
        backend.open(root).unwrap();
        let events = Events::default();
        backend
            .project(root)
            .unwrap()
            .perform(Action::Run, &|event| events.record(event))
            .unwrap();
        assert_eq!(events.stages(), ["cmake", "build", "run"]);
        assert!(events.has("Hello from OpenSeeLion!"));
    }
}

#[test]
#[ignore = "requires Xcode and macOS permission to launch a process under LLDB"]
fn lldb_stops_at_a_breakpoint_and_continues() {
    let root = fixture();
    let root_text = root.to_str().unwrap();
    let backend = Backend::default();
    backend.open(root_text).unwrap();
    let project = backend.project(root_text).unwrap();
    let source = root.join("src/alpha.cpp");
    let (sender, events) = std::sync::mpsc::channel();
    project
        .start_debug([(source.clone(), vec![5])].into(), &|_| {}, move |event| {
            let _ = sender.send(event.kind);
        })
        .unwrap();
    let wait = |kind| {
        let deadline = Instant::now() + Duration::from_secs(8);
        loop {
            if events
                .recv_timeout(deadline.saturating_duration_since(Instant::now()))
                .unwrap()
                == kind
            {
                break;
            }
        }
    };
    wait("stopped");
    let frame = serde_json::to_value(project.debug_state().unwrap()).unwrap();
    assert_eq!(frame["status"], "paused");
    assert_eq!(frame["frame"]["path"].as_str(), source.to_str());
    assert_eq!(frame["frame"]["line"], 5);
    project.debug_control(crate::debug::Control::Next).unwrap();
    wait("stopped");
    let frame = serde_json::to_value(project.debug_state().unwrap()).unwrap();
    assert_eq!(frame["frame"]["line"], 6);
    project
        .debug_control(crate::debug::Control::Continue)
        .unwrap();
    wait("exited");
}
