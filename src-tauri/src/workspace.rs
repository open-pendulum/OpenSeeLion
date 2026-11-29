use crate::{
    cmake::{self, Marker, Preparation, Snapshot, Target},
    debug,
    language::{Query, Reply, Session},
    process::{self, Output, Phase, Stage},
    Result,
};
use serde::{Deserialize, Serialize};
use std::{
    collections::{hash_map::DefaultHasher, BTreeMap, HashSet},
    fs::{self, OpenOptions},
    hash::{Hash, Hasher},
    io::{ErrorKind, Write},
    path::{Component, Path, PathBuf},
    sync::{
        atomic::{AtomicU64, Ordering},
        Arc, Mutex, MutexGuard,
    },
};

const STATE_DIR: &str = ".openseelion";
const MAX_TEXT_FILE: u64 = 8 * 1024 * 1024;
static FILE_SEQUENCE: AtomicU64 = AtomicU64::new(0);

#[derive(Clone, Copy, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum TemplateLanguage {
    C,
    Cpp,
}

pub fn create_project(parent: &Path, name: &str, language: TemplateLanguage) -> Result<PathBuf> {
    let name = name.trim();
    if name.is_empty()
        || name == "."
        || name == ".."
        || name.contains(['/', '\\', ':'])
        || name.chars().any(char::is_control)
    {
        return Err("Enter a valid name for the new project folder.".into());
    }
    let parent = parent
        .canonicalize()
        .map_err(|error| format!("Could not open the parent folder: {error}"))?;
    let root = parent.join(name);
    fs::create_dir(&root).map_err(|error| {
        if error.kind() == ErrorKind::AlreadyExists {
            format!("A file or folder named {name} already exists.")
        } else {
            format!("Could not create {}: {error}", root.display())
        }
    })?;
    let (language, source, contents) = match language {
        TemplateLanguage::C => ("C", "main.c", "#include <stdio.h>\n\nint main(void) {\n    puts(\"Hello from OpenSeeLion!\");\n    return 0;\n}\n"),
        TemplateLanguage::Cpp => ("CXX", "main.cpp", "#include <iostream>\n\nint main() {\n    std::cout << \"Hello from OpenSeeLion!\\n\";\n}\n"),
    };
    let cmake = format!("cmake_minimum_required(VERSION 3.20)\nproject(app LANGUAGES {language})\nadd_executable(app {source})\n");
    for (name, contents) in [("CMakeLists.txt", cmake.as_str()), (source, contents)] {
        let path = root.join(name);
        OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&path)
            .and_then(|mut file| file.write_all(contents.as_bytes()))
            .map_err(|error| format!("Could not write {}: {error}", path.display()))?;
    }
    Ok(root)
}

#[derive(Default)]
pub struct Backend {
    projects: Mutex<BTreeMap<PathBuf, Arc<Project>>>,
    trusted: Mutex<HashSet<PathBuf>>,
    trust_file: Option<PathBuf>,
}

#[derive(Serialize)]
pub struct ProjectAccess {
    root: PathBuf,
    trusted: bool,
}

impl Backend {
    pub fn new(data_dir: PathBuf) -> Result<Self> {
        fs::create_dir_all(&data_dir).map_err(|error| error.to_string())?;
        let trust_file = data_dir.join("trusted-projects.json");
        let trusted = match fs::read(&trust_file) {
            Ok(bytes) => serde_json::from_slice(&bytes)
                .map_err(|error| format!("Could not read trusted projects: {error}"))?,
            Err(error) if error.kind() == ErrorKind::NotFound => HashSet::new(),
            Err(error) => return Err(error.to_string()),
        };
        Ok(Self {
            trust_file: Some(trust_file),
            trusted: Mutex::new(trusted),
            ..Self::default()
        })
    }

    fn root(path: &str) -> Result<PathBuf> {
        let path = fs::canonicalize(path)
            .map_err(|error| format!("Could not open the folder: {error}"))?;
        if path.is_dir() {
            return Ok(path);
        }
        if path.is_file()
            && path
                .file_name()
                .is_some_and(|name| name == "CMakeLists.txt")
        {
            return Ok(path.parent().unwrap().to_owned());
        }
        Err("Choose a project directory or a CMakeLists.txt file.".into())
    }

    pub fn access(&self, path: &str) -> Result<ProjectAccess> {
        let root = Self::root(path)?;
        let trusted = self.trust_file.is_none() || self.trusted.lock().unwrap().contains(&root);
        Ok(ProjectAccess { root, trusted })
    }

    #[cfg(test)]
    pub fn open(&self, path: &str) -> Result<ProjectView> {
        self.open_project(path, false)
    }

    pub fn open_project(&self, path: &str, allow: bool) -> Result<ProjectView> {
        let ProjectAccess { root, trusted } = self.access(path)?;
        if !trusted {
            let file = self.trust_file.as_ref().unwrap();
            if !allow {
                return Err("Confirm project trust before opening this directory.".into());
            }
            let mut trust = self.trusted.lock().unwrap();
            let mut updated = trust.clone();
            updated.insert(root.clone());
            let bytes = serde_json::to_vec_pretty(&updated).map_err(|error| error.to_string())?;
            atomic_write(file, &bytes)?;
            *trust = updated;
        }
        let mut projects = self.projects.lock().unwrap();
        if let Some(project) = projects.get(&root) {
            return Ok(project.view());
        }
        let project = Arc::new(Project::open(root)?);
        let view = project.view();
        projects.insert(project.root.clone(), project);
        Ok(view)
    }

    pub fn project(&self, root: &str) -> Result<Arc<Project>> {
        self.projects
            .lock()
            .unwrap()
            .get(Path::new(root))
            .cloned()
            .ok_or_else(|| "The project is no longer open.".into())
    }

    pub fn close(&self, root: &str) -> Result<()> {
        let mut projects = self.projects.lock().unwrap();
        let project = projects
            .get(Path::new(root))
            .cloned()
            .ok_or("The project is no longer open.")?;
        let _idle = project.try_operation()?;
        projects.remove(Path::new(root));
        Ok(())
    }

    pub fn stop(&self) {
        for project in self.projects.lock().unwrap().values() {
            let _ = project.stop_configure();
            let _ = project.stop_run();
            project.terminals.stop();
            project.debugger.lock().unwrap().take();
        }
    }
}

#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
pub enum BuildType {
    #[default]
    Debug,
    Release,
    RelWithDebInfo,
    MinSizeRel,
}

impl BuildType {
    pub fn name(self) -> &'static str {
        match self {
            Self::Debug => "Debug",
            Self::Release => "Release",
            Self::RelWithDebInfo => "RelWithDebInfo",
            Self::MinSizeRel => "MinSizeRel",
        }
    }
}

#[derive(Clone, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(default)]
pub struct ToolPaths {
    pub cmake: String,
    pub ninja: String,
    pub cc: String,
    pub cxx: String,
    pub clangd: String,
    pub lldb: String,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Settings {
    pub build_type: BuildType,
    pub build_dir: String,
    pub cmake_args: Vec<String>,
    pub build_args: Vec<String>,
    pub auto_configure: bool,
    pub auto_reload: bool,
    pub tools: ToolPaths,
    pub run_working_dir: String,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            build_type: BuildType::Debug,
            build_dir: "cmake-build".into(),
            cmake_args: Vec::new(),
            build_args: Vec::new(),
            auto_configure: true,
            auto_reload: true,
            tools: ToolPaths::default(),
            run_working_dir: String::new(),
        }
    }
}

impl Settings {
    pub fn build_path(&self, root: &Path) -> PathBuf {
        let base = root.join(&self.build_dir);
        let basename = base.file_name().unwrap_or_default().to_string_lossy();
        let suffix = self.build_type.name().to_ascii_lowercase();
        base.with_file_name(format!("{basename}-{suffix}"))
    }

    fn validate(&self, root: &Path) -> Result<()> {
        let directory = Path::new(&self.build_dir);
        if !matches!(
            directory.components().next_back(),
            Some(Component::Normal(_))
        ) || directory.components().any(|part| {
            part == Component::ParentDir
                || part.as_os_str() == STATE_DIR
                || part.as_os_str() == ".git"
        }) {
            return Err("Enter a build directory base, such as cmake-build or out/build.".into());
        }
        let build = self.build_path(root);
        if fs::canonicalize(&build)
            .is_ok_and(|path| path == root || root.starts_with(&path) || hidden(&path, root))
        {
            return Err(
                "The build directory must be separate from the source root and project metadata."
                    .into(),
            );
        }
        cmake::validate_args(&self.cmake_args)
    }

    fn same_config(&self, other: &Self) -> bool {
        self.build_type == other.build_type
            && self.build_dir == other.build_dir
            && self.cmake_args == other.cmake_args
            && self.tools.cmake == other.tools.cmake
            && self.tools.ninja == other.tools.ninja
            && self.tools.cc == other.tools.cc
            && self.tools.cxx == other.tools.cxx
    }
}

#[derive(Clone, Default, Deserialize, Serialize)]
#[serde(default, rename_all = "camelCase")]
struct SavedProject {
    settings: Settings,
    selected_target: Option<String>,
    generations: BTreeMap<PathBuf, Marker>,
}

struct ProjectState {
    saved: SavedProject,
    snapshot: Option<Snapshot>,
}

pub struct Project {
    root: PathBuf,
    detected: ToolPaths,
    state: Mutex<ProjectState>,
    operation: Mutex<()>,
    writes: Mutex<()>,
    language: Mutex<Option<Session>>,
    external: Mutex<HashSet<PathBuf>>,
    configure_process: process::Control,
    run_process: process::Control,
    cmake_enabled: std::sync::atomic::AtomicBool,
    pub terminals: crate::terminal::Terminals,
    debugger: Mutex<Option<debug::Session>>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ProjectView {
    pub root: PathBuf,
    pub name: String,
    pub settings: Settings,
    pub detected: ToolPaths,
    pub build_dir: PathBuf,
    pub configured: bool,
    pub targets: Vec<Target>,
    pub selected_target: Option<String>,
    pub target_missing: bool,
    pub has_cmake: bool,
    pub cmake_enabled: bool,
}

#[derive(Serialize)]
pub struct TreeEntry {
    pub path: PathBuf,
    pub name: String,
    pub directory: bool,
    pub generated: bool,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FileContents {
    pub path: PathBuf,
    pub contents: String,
    pub revision: String,
    pub read_only: bool,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SaveResult {
    pub revision: String,
    pub needs_reload: bool,
}

#[derive(Clone, Copy, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Action {
    Load,
    Refresh,
    Reload,
    Build,
    BuildTarget,
    Run,
}

impl Project {
    fn read_settings(root: &Path) -> Result<SavedProject> {
        let metadata_dir = root.join(STATE_DIR);
        if fs::symlink_metadata(&metadata_dir).is_ok_and(|metadata| metadata.is_symlink()) {
            return Err("The project metadata directory is a symbolic link.".into());
        }
        fs::create_dir_all(&metadata_dir)
            .map_err(|error| format!("Could not create the project metadata directory: {error}"))?;
        let ignore = metadata_dir.join(".gitignore");
        match OpenOptions::new().write(true).create_new(true).open(ignore) {
            Ok(mut file) => file.write_all(b"*\n").map_err(|error| error.to_string())?,
            Err(error) if error.kind() == ErrorKind::AlreadyExists => {}
            Err(error) => return Err(format!("Could not initialize project metadata: {error}")),
        }
        let file = metadata_dir.join("project.json");
        let saved: SavedProject = match fs::read(&file) {
            Ok(bytes) => serde_json::from_slice(&bytes)
                .map_err(|error| format!("Could not read project settings: {error}"))?,
            Err(error) if error.kind() == ErrorKind::NotFound => {
                let saved = SavedProject::default();
                persist(&file, &saved)?;
                saved
            }
            Err(error) => return Err(format!("Could not open project settings: {error}")),
        };
        saved.settings.validate(root)?;
        Ok(saved)
    }

    fn open(root: PathBuf) -> Result<Self> {
        let has_cmake = root.join("CMakeLists.txt").is_file();
        let saved = if has_cmake {
            Self::read_settings(&root)?
        } else {
            SavedProject::default()
        };
        Ok(Self {
            root,
            detected: cmake::detected(),
            state: Mutex::new(ProjectState {
                saved,
                snapshot: None,
            }),
            operation: Mutex::new(()),
            writes: Mutex::new(()),
            language: Mutex::new(None),
            external: Mutex::new(HashSet::new()),
            configure_process: process::Control::default(),
            run_process: process::Control::default(),
            cmake_enabled: std::sync::atomic::AtomicBool::new(has_cmake),
            terminals: crate::terminal::Terminals::default(),
            debugger: Mutex::new(None),
        })
    }

    pub fn enable_cmake(&self) -> Result<ProjectView> {
        let _idle = self.try_operation()?;
        if !self.root.join("CMakeLists.txt").is_file() {
            return Err("Add a root CMakeLists.txt to enable CMake.".into());
        }
        if !self.cmake_enabled.load(Ordering::Acquire) {
            let mut saved = Self::read_settings(&self.root)?;
            saved.settings = self.state.lock().unwrap().saved.settings.clone();
            persist(&self.root.join(STATE_DIR).join("project.json"), &saved)?;
            self.state.lock().unwrap().saved = saved;
            self.cmake_enabled.store(true, Ordering::Release);
        }
        Ok(self.view())
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    fn try_operation(&self) -> Result<MutexGuard<'_, ()>> {
        self.operation
            .try_lock()
            .map_err(|_| "Wait for the current operation to finish.".into())
    }

    pub fn view(&self) -> ProjectView {
        let state = self.state.lock().unwrap();
        let settings = &state.saved.settings;
        ProjectView {
            root: self.root.clone(),
            name: self
                .root
                .file_name()
                .unwrap_or_default()
                .to_string_lossy()
                .into(),
            settings: settings.clone(),
            detected: self.detected.clone(),
            build_dir: settings.build_path(&self.root),
            configured: state.snapshot.is_some(),
            targets: state
                .snapshot
                .as_ref()
                .map_or_else(Vec::new, |snapshot| snapshot.targets.clone()),
            selected_target: state
                .snapshot
                .as_ref()
                .and(state.saved.selected_target.clone()),
            target_missing: state.snapshot.as_ref().is_some_and(|snapshot| {
                state
                    .saved
                    .selected_target
                    .as_ref()
                    .is_some_and(|name| !snapshot.targets.iter().any(|target| &target.name == name))
            }),
            has_cmake: self.root.join("CMakeLists.txt").is_file(),
            cmake_enabled: self.cmake_enabled.load(Ordering::Acquire),
        }
    }

    pub fn list(&self, path: &str) -> Result<Vec<TreeEntry>> {
        let directory = self.inside(path)?;
        let build_dir = self.view().build_dir;
        let entries = fs::read_dir(&directory)
            .map_err(|error| format!("Could not list {}: {error}", directory.display()))?;
        let mut list = Vec::new();
        for entry in entries {
            let entry = entry.map_err(|error| error.to_string())?;
            if matches!(entry.file_name().to_str(), Some(".git" | STATE_DIR)) {
                continue;
            }
            let path = entry.path();
            let kind = entry.file_type().map_err(|error| error.to_string())?;
            let directory = if kind.is_symlink() {
                let Ok(resolved) = self.inside(&path.to_string_lossy()) else {
                    continue;
                };
                if directory.starts_with(&resolved) {
                    continue;
                }
                resolved.is_dir()
            } else if kind.is_dir() || kind.is_file() {
                kind.is_dir()
            } else {
                continue;
            };
            let name = entry.file_name().to_string_lossy().into_owned();
            let generated = directory
                && (path == build_dir
                    || name.starts_with("cmake-build-")
                    || path.join("CMakeCache.txt").is_file());
            list.push(TreeEntry {
                path,
                name,
                directory,
                generated,
            });
        }
        list.sort_by(|a, b| {
            b.directory
                .cmp(&a.directory)
                .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
                .then_with(|| a.name.cmp(&b.name))
        });
        Ok(list)
    }

    fn inside(&self, path: &str) -> Result<PathBuf> {
        let resolved = self.resolve(path)?;
        if !resolved.starts_with(&self.root) || hidden(&resolved, &self.root) {
            return Err("This path is outside the editable project.".into());
        }
        Ok(resolved)
    }

    fn resolve(&self, path: &str) -> Result<PathBuf> {
        fs::canonicalize(self.root.join(path))
            .map_err(|error| format!("Could not open {path}: {error}"))
    }

    #[cfg(target_os = "macos")]
    pub fn trash_directory(&self, path: &str) -> Result<()> {
        use objc2_foundation::{NSFileManager, NSString, NSURL};

        let _gate = self.try_operation()?;
        let directory = self.inside(path)?;
        if directory == self.root || directory != self.root.join(path) || !directory.is_dir() {
            return Err("Choose a regular subdirectory of the open project.".into());
        }
        let mut subdirectories = vec![directory.clone()];
        while let Some(path) = subdirectories.pop() {
            for entry in fs::read_dir(path).map_err(|error| error.to_string())? {
                let entry = entry.map_err(|error| error.to_string())?;
                if entry.file_name() == ".git" || entry.file_name() == STATE_DIR {
                    return Err("This directory contains Git or project metadata.".into());
                }
                if entry
                    .file_type()
                    .map_err(|error| error.to_string())?
                    .is_dir()
                {
                    subdirectories.push(entry.path());
                }
            }
        }
        let url = NSURL::fileURLWithPath(&NSString::from_str(
            directory.to_str().ok_or("Invalid directory name.")?,
        ));
        NSFileManager::defaultManager()
            .trashItemAtURL_resultingItemURL_error(&url, None)
            .map_err(|error| error.to_string())
    }

    fn readable(&self, path: &str) -> Result<PathBuf> {
        let path = self.resolve(path)?;
        if hidden(&path, &self.root)
            || (!path.starts_with(&self.root) && !self.external.lock().unwrap().contains(&path))
        {
            return Err("This path is outside the open project.".into());
        }
        Ok(path)
    }

    pub fn read(&self, path: &str) -> Result<FileContents> {
        let path = self.readable(path)?;
        let bytes = read_text(&path)?;
        let revision = revision(&bytes);
        let contents =
            String::from_utf8(bytes).map_err(|_| "This file is not UTF-8 text.".to_string())?;
        let read_only = !path.starts_with(&self.root)
            || fs::metadata(&path).is_ok_and(|metadata| metadata.permissions().readonly());
        Ok(FileContents {
            path,
            contents,
            revision,
            read_only,
        })
    }

    pub fn save(&self, path: &str, contents: &str, expected: &str) -> Result<SaveResult> {
        let _write = self.writes.lock().unwrap();
        let path = self.inside(path)?;
        if contents.len() as u64 > MAX_TEXT_FILE {
            return Err("This file is too large for the editor.".into());
        }
        let before = read_text(&path)?;
        let updated = contents.as_bytes();
        if before == updated {
            return Ok(SaveResult {
                revision: revision(updated),
                needs_reload: false,
            });
        }
        if revision(&before) != expected {
            return Err("This file changed on disk. Copy any local edits you want to keep, then reload the file.".into());
        }
        if fs::metadata(&path).is_ok_and(|metadata| metadata.permissions().readonly()) {
            return Err("This file is read-only.".into());
        }
        atomic_write(&path, updated)?;
        let needs_reload = path
            .file_name()
            .is_some_and(|name| name == "CMakeLists.txt")
            || path
                .extension()
                .is_some_and(|extension| extension == "cmake")
            || self
                .state
                .lock()
                .unwrap()
                .snapshot
                .as_ref()
                .is_some_and(|snapshot| snapshot.watches(&path));
        Ok(SaveResult {
            revision: revision(updated),
            needs_reload,
        })
    }

    pub fn apply_git_changes(
        &self,
        action: crate::git::ChangeAction,
        selected: &[crate::git::Change],
    ) -> Result<()> {
        let _operation = self.try_operation()?;
        let _write = self.writes.lock().unwrap();
        crate::git::apply_changes(&self.root, action, selected)
    }

    pub fn stage_git_hunk(&self, path: &str, hunk: &crate::git::Hunk) -> Result<()> {
        let _operation = self.try_operation()?;
        let _write = self.writes.lock().unwrap();
        crate::git::stage_hunk(&self.root, path, hunk)
    }

    pub fn apply(&self, settings: Settings, output: &Output<'_>) -> Result<ProjectView> {
        let _operation = self.try_operation()?;
        settings.validate(&self.root)?;
        let changed = !self
            .state
            .lock()
            .unwrap()
            .saved
            .settings
            .same_config(&settings);
        if changed && self.cmake_enabled.load(Ordering::Acquire) {
            let snapshot = self
                .prepare(&settings, Action::Reload, false, output)?
                .unwrap();
            self.activate(snapshot, &settings)?;
            return Ok(self.view());
        }
        let mut state = self.state.lock().unwrap();
        let mut saved = state.saved.clone();
        saved.settings = settings;
        self.store(&saved)?;
        state.saved = saved;
        drop(state);
        Ok(self.view())
    }

    pub fn select(&self, name: &str) -> Result<ProjectView> {
        let _operation = self.try_operation()?;
        let mut state = self.state.lock().unwrap();
        if !state
            .snapshot
            .as_ref()
            .is_some_and(|snapshot| snapshot.targets.iter().any(|target| target.name == name))
        {
            return Err("The selected target is unavailable.".into());
        }
        let mut saved = state.saved.clone();
        saved.selected_target = Some(name.into());
        self.store(&saved)?;
        state.saved = saved;
        drop(state);
        Ok(self.view())
    }

    pub fn perform(&self, action: Action, output: &Output<'_>) -> Result<ProjectView> {
        let _operation = self.try_operation()?;
        if !self.cmake_enabled.load(Ordering::Acquire) {
            return if matches!(action, Action::Load | Action::Refresh) {
                Ok(self.view())
            } else {
                Err("Enable CMake before configuring or building this project.".into())
            };
        }
        let settings = self.state.lock().unwrap().saved.settings.clone();
        let Some(snapshot) =
            self.prepare(&settings, action, matches!(action, Action::Reload), output)?
        else {
            return Ok(self.view());
        };
        self.activate(snapshot, &settings)?;
        if matches!(action, Action::Build | Action::BuildTarget | Action::Run) {
            let selected = self.view();
            if !matches!(action, Action::Build) && selected.target_missing {
                return Err(format!(
                    "Target {} is no longer available. Choose another target.",
                    selected.selected_target.as_deref().unwrap_or_default()
                ));
            }
            let target = if matches!(action, Action::Build) {
                None
            } else {
                Some(
                    selected
                        .selected_target
                        .ok_or("This project has no executable target.")?,
                )
            };
            let snapshot = Phase::run(&self.root, Stage::Build, output, |phase| {
                cmake::build(&self.root, &settings, target.as_deref(), phase)
            })?;
            self.activate(snapshot, &settings)?;
            if matches!(action, Action::Run) {
                let (artifact, cwd) = self.run_target(target.as_deref().unwrap_or_default())?;
                self.run_process.reset();
                Phase::run(&self.root, Stage::Run, output, |phase| {
                    let mut command = process::command(&artifact, &cwd);
                    phase.line(&format!("Working directory: {}", cwd.display()));
                    phase.execute(&mut command, Some(&self.run_process))?;
                    Ok(())
                })?;
            }
        }
        Ok(self.view())
    }

    fn run_target(&self, name: &str) -> Result<(PathBuf, PathBuf)> {
        let view = self.view();
        let target = view
            .targets
            .into_iter()
            .find(|candidate| candidate.name == name)
            .ok_or("The selected executable disappeared after the build.")?;
        let cwd = if view.settings.run_working_dir.is_empty() {
            view.build_dir
        } else {
            self.root.join(&view.settings.run_working_dir)
        };
        if !cwd.is_dir() {
            return Err(format!(
                "Run working directory does not exist: {}",
                cwd.display()
            ));
        }
        Ok((target.artifact, cwd))
    }

    pub fn start_debug(
        &self,
        breakpoints: BTreeMap<PathBuf, Vec<u64>>,
        output: &Output<'_>,
        events: impl Fn(debug::Event) + Send + Sync + 'static,
    ) -> Result<debug::Snapshot> {
        let _operation = self.try_operation()?;
        if !self.cmake_enabled.load(Ordering::Acquire) {
            return Err("Enable CMake before debugging this project.".into());
        }
        if self
            .debugger
            .lock()
            .unwrap()
            .as_ref()
            .is_some_and(debug::Session::alive)
        {
            return Err("Stop the current debug session before starting another.".into());
        }
        let settings = self.state.lock().unwrap().saved.settings.clone();
        let adapter = cmake::lldb(&self.root, &settings)?;
        let selected = self
            .prepare(&settings, Action::Run, false, output)?
            .ok_or("Load CMake before debugging.")?;
        self.activate(selected, &settings)?;
        let view = self.view();
        let name = view
            .selected_target
            .ok_or("This project has no executable target.")?;
        if view.target_missing {
            return Err(format!(
                "Target {name} is no longer available. Choose another target."
            ));
        }
        let mut checked = BTreeMap::new();
        for (path, lines) in breakpoints {
            if !lines.is_empty() {
                let path = self.inside(&path.to_string_lossy())?;
                if path.is_file() {
                    checked.insert(path, lines);
                }
            }
        }
        let compiled = Phase::run(&self.root, Stage::Build, output, |phase| {
            cmake::build(&self.root, &settings, Some(&name), phase)
        })?;
        self.activate(compiled, &settings)?;
        let (artifact, cwd) = self.run_target(&name)?;
        let session = Phase::run(&self.root, Stage::Run, output, |phase| {
            phase.line(&format!("Debugging {}", artifact.display()));
            debug::Session::start(&adapter, &self.root, &artifact, &cwd, checked, events)
        })?;
        let paused = session.snapshot()?;
        *self.debugger.lock().unwrap() = Some(session);
        Ok(paused)
    }

    pub fn debug_state(&self) -> Result<debug::Snapshot> {
        self.debugger
            .lock()
            .unwrap()
            .as_ref()
            .ok_or("No debug session is running.")?
            .snapshot()
    }

    pub fn debug_control(&self, action: debug::Control) -> Result<()> {
        let mut session = self.debugger.lock().unwrap();
        if matches!(action, debug::Control::Disconnect) {
            return session
                .take()
                .map_or(Ok(()), |debugger| debugger.control(action));
        }
        session
            .as_ref()
            .ok_or("No debug session is running.")?
            .control(action)
    }

    pub fn debug_breakpoints(&self, path: &str, lines: &[u64]) -> Result<()> {
        let path = self.inside(path)?;
        let session = self.debugger.lock().unwrap();
        if let Some(session) = session.as_ref().filter(|session| session.alive()) {
            session.set_breakpoints(&path, lines)?;
        }
        Ok(())
    }

    fn prepare(
        &self,
        settings: &Settings,
        action: Action,
        force: bool,
        output: &Output<'_>,
    ) -> Result<Option<Snapshot>> {
        let (marker, active) = {
            let state = self.state.lock().unwrap();
            let marker = state
                .saved
                .generations
                .get(&settings.build_path(&self.root))
                .cloned();
            (marker, state.snapshot.is_some())
        };
        if !force {
            if let Preparation::Ready(snapshot) =
                cmake::prepare(&self.root, settings, marker.as_ref())
            {
                return Ok(Some(snapshot));
            }
        }
        if matches!(action, Action::Load) && !settings.auto_configure
            || matches!(action, Action::Refresh) && !settings.auto_reload
        {
            return Ok(None);
        }
        if matches!(action, Action::Build | Action::BuildTarget | Action::Run)
            && !(if active || marker.is_some() {
                settings.auto_reload
            } else {
                settings.auto_configure
            })
        {
            return Err(
                "CMake configuration needs to be refreshed. Reload CMake to continue.".into(),
            );
        }
        self.configure_process.reset();
        Phase::run(&self.root, Stage::CMake, output, |phase| {
            cmake::configure(&self.root, settings, phase, &self.configure_process)
        })
        .map(Some)
    }

    pub fn stop_run(&self) -> Result<()> {
        self.run_process.stop()
    }

    pub fn stop_configure(&self) -> Result<()> {
        self.configure_process.stop()
    }

    pub fn changed_cmake_inputs(&self) -> Option<String> {
        let snapshot = self.state.lock().unwrap().snapshot.clone()?;
        snapshot.changed_inputs()
    }

    pub fn find_files(&self, query: &str) -> Vec<PathBuf> {
        let query = query.to_lowercase();
        let build = self.view().build_dir;
        let mut directories = vec![self.root.clone()];
        let mut matches = Vec::new();
        let mut visited = 0;
        while let Some(directory) = directories.pop() {
            let Ok(entries) = fs::read_dir(directory) else {
                continue;
            };
            for entry in entries.flatten() {
                visited += 1;
                if visited > 60_000 {
                    return sort_matches(matches);
                }
                let path = entry.path();
                let Ok(kind) = entry.file_type() else {
                    continue;
                };
                if kind.is_dir() {
                    let name = entry.file_name();
                    if path != build
                        && !path.join("CMakeCache.txt").is_file()
                        && !name.to_string_lossy().starts_with('.')
                        && !matches!(name.to_str(), Some("node_modules" | "target" | "dist"))
                    {
                        directories.push(path);
                    }
                } else if kind.is_file() {
                    let name = entry.file_name().to_string_lossy().to_lowercase();
                    let relative = path
                        .strip_prefix(&self.root)
                        .unwrap_or(&path)
                        .to_string_lossy()
                        .to_lowercase();
                    if let Some(index) = name.find(&query) {
                        matches.push((index, path));
                    } else if let Some(index) = relative.find(&query) {
                        matches.push((index + 100, path));
                    }
                }
            }
        }
        sort_matches(matches)
    }

    fn activate(&self, snapshot: Snapshot, settings: &Settings) -> Result<()> {
        let mut state = self.state.lock().unwrap();
        if state
            .snapshot
            .as_ref()
            .is_some_and(|active| active.same_generation(&snapshot))
            && state.saved.generations.contains_key(&snapshot.build_dir)
            && state.saved.settings == *settings
        {
            return Ok(());
        }
        let mut saved = state.saved.clone();
        saved.settings = settings.clone();
        if saved.selected_target.is_none() {
            saved.selected_target = snapshot.targets.first().map(|target| target.name.clone());
        }
        saved
            .generations
            .insert(snapshot.build_dir.clone(), snapshot.marker.clone());
        self.store(&saved)?;
        state.saved = saved;
        state.snapshot = Some(snapshot);
        Ok(())
    }

    fn store(&self, saved: &SavedProject) -> Result<()> {
        if self.cmake_enabled.load(Ordering::Acquire) {
            persist(&self.root.join(STATE_DIR).join("project.json"), saved)?;
        }
        Ok(())
    }

    pub fn language(&self, mut query: Query) -> Result<Reply> {
        query.path = self.readable(&query.path)?.display().to_string();
        let (snapshot, settings) = {
            let state = self.state.lock().unwrap();
            let snapshot = state
                .snapshot
                .clone()
                .ok_or_else(|| "Load CMake before using code navigation.".to_string())?;
            (snapshot, state.saved.settings.clone())
        };
        let clangd = cmake::clangd(&self.root, &settings)?;
        let mut language = self.language.lock().unwrap();
        if !language
            .as_mut()
            .is_some_and(|session| session.matches(&clangd, &snapshot))
        {
            *language = Some(Session::new(&self.root, &clangd, snapshot.clone())?);
        }
        let mut reply = language.as_mut().unwrap().query(query)?;
        let state = self.state.lock().unwrap();
        if !state
            .snapshot
            .as_ref()
            .is_some_and(|current| current.same_generation(&snapshot))
            || state.saved.settings.tools.clangd != settings.tools.clangd
        {
            return Err("CMake configuration changed during the language request.".into());
        }
        drop(state);
        if let Reply::Locations(locations) = &mut reply {
            locations.retain_mut(|location| {
                let Ok(path) = fs::canonicalize(&location.path) else {
                    return false;
                };
                if hidden(&path, &self.root) || !path.is_file() {
                    return false;
                }
                if !path.starts_with(&self.root) {
                    if !location.external_allowed {
                        return false;
                    }
                    self.external.lock().unwrap().insert(path.clone());
                }
                location.path = path;
                true
            });
        }
        Ok(reply)
    }
}

fn sort_matches(mut matches: Vec<(usize, PathBuf)>) -> Vec<PathBuf> {
    matches.sort_unstable();
    matches
        .into_iter()
        .take(120)
        .map(|(_, path)| path)
        .collect()
}

fn hidden(path: &Path, root: &Path) -> bool {
    path.strip_prefix(root).is_ok_and(|relative| {
        relative
            .components()
            .any(|part| matches!(part.as_os_str().to_str(), Some(".git" | STATE_DIR)))
    })
}

fn read_text(path: &Path) -> Result<Vec<u8>> {
    let metadata = fs::metadata(path).map_err(|error| error.to_string())?;
    if !metadata.is_file() || metadata.len() > MAX_TEXT_FILE {
        return Err("Choose a text file under 8 MiB.".into());
    }
    let bytes =
        fs::read(path).map_err(|error| format!("Could not read {}: {error}", path.display()))?;
    if bytes.contains(&0) {
        return Err("This file contains binary data.".into());
    }
    Ok(bytes)
}

fn revision(bytes: &[u8]) -> String {
    let mut hash = DefaultHasher::new();
    bytes.hash(&mut hash);
    format!("{:016x}", hash.finish())
}

fn persist(path: &Path, saved: &SavedProject) -> Result<()> {
    let mut json = serde_json::to_vec_pretty(saved).map_err(|error| error.to_string())?;
    json.push(b'\n');
    atomic_write(path, &json)
}

fn atomic_write(path: &Path, bytes: &[u8]) -> Result<()> {
    let sequence = FILE_SEQUENCE.fetch_add(1, Ordering::Relaxed);
    let temp = path.with_file_name(format!(
        ".openseelion-{}-{sequence}.tmp",
        std::process::id()
    ));
    let write = || -> std::io::Result<()> {
        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&temp)?;
        if let Ok(metadata) = fs::metadata(path) {
            file.set_permissions(metadata.permissions())?;
        }
        file.write_all(bytes)?;
        file.sync_all()?;
        fs::rename(&temp, path)?;
        Ok(())
    };
    write().map_err(|error| format!("Could not save {}: {error}", path.display()))
}
