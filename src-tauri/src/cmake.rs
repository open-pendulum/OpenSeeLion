use crate::{
    process::{self, Phase},
    workspace::{BuildType, Settings, ToolPaths},
    Result,
};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{
    collections::BTreeMap,
    env, fs,
    hash::{DefaultHasher, Hash, Hasher},
    io::ErrorKind,
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
    time::UNIX_EPOCH,
};

const CLIENT: &str = "client-openseelion";

#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct InputStamp {
    path: PathBuf,
    state: Option<(u64, u64, u32)>,
}

impl InputStamp {
    fn new(path: PathBuf) -> Self {
        let state = fs::metadata(&path).ok().and_then(|metadata| {
            let modified = metadata.modified().ok()?.duration_since(UNIX_EPOCH).ok()?;
            Some((metadata.len(), modified.as_secs(), modified.subsec_nanos()))
        });
        Self { path, state }
    }

    fn current(&self) -> bool {
        *self == Self::new(self.path.clone())
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Marker {
    key: String,
    index: String,
    inputs: Vec<InputStamp>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Target {
    pub name: String,
    pub artifact: PathBuf,
}

#[derive(Clone, Debug)]
pub struct Snapshot {
    pub build_dir: PathBuf,
    pub marker: Marker,
    pub targets: Vec<Target>,
}

impl Snapshot {
    pub fn watches(&self, path: &Path) -> bool {
        self.marker.inputs.iter().any(|input| input.path == path)
    }

    pub fn changed_inputs(&self) -> Option<String> {
        let mut hasher = DefaultHasher::new();
        let mut changed = false;
        for previous in &self.marker.inputs {
            let current = InputStamp::new(previous.path.clone());
            if &current != previous {
                changed = true;
                current.hash(&mut hasher);
            }
        }
        changed.then(|| format!("{:016x}", hasher.finish()))
    }

    pub fn same_generation(&self, other: &Self) -> bool {
        self.build_dir == other.build_dir && self.marker.index == other.marker.index
    }
}

fn executable(path: &Path) -> bool {
    fs::metadata(path)
        .is_ok_and(|metadata| metadata.is_file() && metadata.permissions().mode() & 0o111 != 0)
}

fn locate(name: &str) -> Option<PathBuf> {
    env::split_paths(&process::search_path())
        .filter(|directory| directory.is_absolute())
        .map(|directory| directory.join(name))
        .find(|path| executable(path))
}

pub fn detected() -> ToolPaths {
    let path = |name| locate(name).map_or_else(String::new, |value| value.display().to_string());
    ToolPaths {
        cmake: path("cmake"),
        ninja: path("ninja"),
        cc: path("cc"),
        cxx: path("c++"),
        clangd: path("clangd"),
        lldb: locate("lldb-dap")
            .or_else(xcode_lldb)
            .map_or_else(String::new, |path| path.display().to_string()),
    }
}

fn configured_tool(root: &Path, value: &str) -> Option<PathBuf> {
    if value.contains('/') {
        let path = root.join(value);
        executable(&path).then_some(path)
    } else {
        locate(value)
    }
}

fn choose_tool(root: &Path, value: &str, cached: Option<&str>, name: &str) -> Result<PathBuf> {
    let requested = (!value.is_empty()).then_some(value);
    if let Some(value) = requested.or(cached.filter(|path| !path.is_empty())) {
        let selected = configured_tool(root, value).ok_or_else(|| {
            format!("{name} is unavailable at {value}. Check the tool path or use a new build directory.")
        })?;
        if let (Some(_), Some(old)) = (requested, cached) {
            let same = configured_tool(root, old).is_some_and(|old| {
                old == selected || fs::canonicalize(&old).ok() == fs::canonicalize(&selected).ok()
            });
            if !same {
                return Err(format!(
                    "This build directory already uses {name} at {old}. Choose a new build directory to change it."
                ));
            }
        }
        Ok(selected)
    } else {
        locate(name).ok_or_else(|| format!("{name} was not found. Set its path in Settings."))
    }
}

pub fn clangd(root: &Path, settings: &Settings) -> Result<PathBuf> {
    choose_tool(root, &settings.tools.clangd, None, "clangd")
}

fn xcode_lldb() -> Option<PathBuf> {
    let output = std::process::Command::new("/usr/bin/xcrun")
        .args(["--find", "lldb-dap"])
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    let path = PathBuf::from(String::from_utf8(output.stdout).ok()?.trim());
    executable(&path).then_some(path)
}

pub fn lldb(root: &Path, settings: &Settings) -> Result<PathBuf> {
    if settings.tools.lldb.is_empty() {
        locate("lldb-dap")
            .or_else(xcode_lldb)
            .ok_or("lldb-dap was not found. Set its path in Settings.".into())
    } else {
        choose_tool(root, &settings.tools.lldb, None, "lldb-dap")
    }
}

struct Configuration {
    build_dir: PathBuf,
    cmake: PathBuf,
    ninja: PathBuf,
    cc: Option<PathBuf>,
    cxx: Option<PathBuf>,
    key: String,
    has_cache: bool,
    exports_database: bool,
}

fn read_cache(build_dir: &Path) -> Result<Option<BTreeMap<String, String>>> {
    match fs::read_to_string(build_dir.join("CMakeCache.txt")) {
        Ok(cache) => Ok(Some(
            cache
                .lines()
                .filter(|line| !line.starts_with(['#', '/']))
                .filter_map(|line| {
                    let (declaration, value) = line.split_once('=')?;
                    let (name, _) = declaration.split_once(':')?;
                    Some((name.to_owned(), value.to_owned()))
                })
                .collect(),
        )),
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(None),
        Err(error) => Err(format!("Could not read CMakeCache.txt: {error}")),
    }
}

impl Configuration {
    fn from_settings(root: &Path, settings: &Settings) -> Result<Self> {
        let build_dir = settings.build_path(root);
        let cache = read_cache(&build_dir)?;
        let get = |key| cache.as_ref()?.get(key).map(String::as_str);
        if cache.is_some() {
            if get("CMAKE_HOME_DIRECTORY")
                .and_then(|path| fs::canonicalize(path).ok())
                .as_deref()
                != Some(root)
            {
                return Err(format!(
                    "{} belongs to a different source directory.",
                    build_dir.display()
                ));
            }
            if get("CMAKE_GENERATOR") != Some("Ninja") {
                return Err(format!(
                    "{} uses a different CMake generator. Choose a new build directory for Ninja.",
                    build_dir.display()
                ));
            }
        }

        let cmake = choose_tool(root, &settings.tools.cmake, None, "cmake")?;
        let ninja = choose_tool(
            root,
            &settings.tools.ninja,
            get("CMAKE_MAKE_PROGRAM"),
            "ninja",
        )?;
        let cc = (!settings.tools.cc.is_empty())
            .then(|| choose_tool(root, &settings.tools.cc, get("CMAKE_C_COMPILER"), "cc"))
            .transpose()?;
        let cxx = (!settings.tools.cxx.is_empty())
            .then(|| choose_tool(root, &settings.tools.cxx, get("CMAKE_CXX_COMPILER"), "c++"))
            .transpose()?;
        let key = serde_json::to_string(&(
            &build_dir,
            &cmake,
            &ninja,
            &cc,
            &cxx,
            settings.build_type,
            &settings.cmake_args,
        ))
        .map_err(|error| error.to_string())?;
        Ok(Self {
            build_dir,
            cmake,
            ninja,
            cc,
            cxx,
            key,
            has_cache: cache.is_some(),
            exports_database: get("CMAKE_EXPORT_COMPILE_COMMANDS").is_some_and(|value| {
                matches!(
                    value.to_ascii_uppercase().as_str(),
                    "ON" | "TRUE" | "YES" | "Y" | "1"
                )
            }),
        })
    }
}

pub fn validate_args(args: &[String]) -> Result<()> {
    const MANAGED: &[&str] = &[
        "CMAKE_BUILD_TYPE",
        "CMAKE_EXPORT_COMPILE_COMMANDS",
        "CMAKE_MAKE_PROGRAM",
        "CMAKE_C_COMPILER",
        "CMAKE_CXX_COMPILER",
    ];
    let mut expects_value = false;
    for arg in args {
        if expects_value {
            if arg.starts_with('-') {
                return Err("A CMake initial cache option is missing its path.".into());
            }
            expects_value = false;
            continue;
        }
        if arg == "-C" {
            expects_value = true;
            continue;
        }
        if let Some(definition) = arg.strip_prefix("-D") {
            let name = definition.split([':', '=']).next().unwrap_or("");
            if !definition.contains('=') || name.is_empty() || MANAGED.contains(&name) {
                return Err("Enter custom cache values as -DNAME=VALUE. Set the build type and tools in their own fields.".into());
            }
            continue;
        }
        if let Some(pattern) = arg.strip_prefix("-U") {
            if !pattern.is_empty() && !pattern.contains(['*', '?']) && !MANAGED.contains(&pattern) {
                continue;
            }
        }
        if matches!(
            arg.as_str(),
            "--warn-uninitialized"
                | "--warn-unused-vars"
                | "--no-warn-unused-cli"
                | "--debug-find"
                | "--trace"
                | "--trace-expand"
        ) || arg.starts_with("-W")
            || arg.starts_with("--log-level=")
        {
            continue;
        }
        return Err("Unsupported CMake argument. Use -DNAME=VALUE, -UNAME, -C and its path, or a supported logging flag.".into());
    }
    if expects_value {
        return Err("A CMake initial cache option is missing its path.".into());
    }
    Ok(())
}

pub enum Preparation {
    Ready(Snapshot),
    Configure,
}

pub fn prepare(root: &Path, settings: &Settings, marker: Option<&Marker>) -> Preparation {
    let snapshot = (|| {
        let marker = marker?;
        let config = Configuration::from_settings(root, settings).ok()?;
        if marker.key != config.key || !marker.inputs.iter().all(InputStamp::current) {
            return None;
        }
        let snapshot = read_snapshot(root, settings, &config).ok()?;
        (snapshot.marker.index == marker.index).then_some(snapshot)
    })();
    snapshot.map_or(Preparation::Configure, Preparation::Ready)
}

pub fn configure(
    root: &Path,
    settings: &Settings,
    phase: &Phase<'_>,
    control: &process::Control,
) -> Result<Snapshot> {
    let config = Configuration::from_settings(root, settings)?;
    let query = config.build_dir.join(".cmake/api/v1/query").join(CLIENT);
    fs::create_dir_all(&query)
        .map_err(|error| format!("Could not create the CMake query: {error}"))?;
    for kind in ["codemodel-v2", "cmakeFiles-v1"] {
        fs::write(query.join(kind), [])
            .map_err(|error| format!("Could not write the CMake query: {error}"))?;
    }

    phase.line(&format!(
        "Configuring {} in {}",
        settings.build_type.name(),
        config.build_dir.display()
    ));
    let mut command = process::command(&config.cmake, root);
    command
        .args(&settings.cmake_args)
        .arg("-S")
        .arg(root)
        .arg("-B")
        .arg(&config.build_dir)
        .args(["-G", "Ninja"])
        .arg(format!("-DCMAKE_BUILD_TYPE={}", settings.build_type.name()))
        .arg("-DCMAKE_EXPORT_COMPILE_COMMANDS=ON");
    if !config.has_cache {
        command.arg(format!("-DCMAKE_MAKE_PROGRAM={}", config.ninja.display()));
    }
    if let Some(cc) = &config.cc {
        command.arg(format!("-DCMAKE_C_COMPILER={}", cc.display()));
    }
    if let Some(cxx) = &config.cxx {
        command.arg(format!("-DCMAKE_CXX_COMPILER={}", cxx.display()));
    }
    let status = phase.execute(&mut command, Some(control))?;
    if control.cancelled() {
        return Err("CMake configuration stopped.".into());
    }
    process::require_success(status, "CMake configure")?;
    let config = Configuration::from_settings(root, settings)?;
    read_snapshot(root, settings, &config)
}

pub fn build(
    root: &Path,
    settings: &Settings,
    target: Option<&str>,
    phase: &Phase<'_>,
) -> Result<Snapshot> {
    let config = Configuration::from_settings(root, settings)?;
    let mut command = process::command(&config.cmake, root);
    command.arg("--build").arg(&config.build_dir);
    if let Some(target) = target {
        command.arg("--target").arg(target);
    }
    if !settings.build_args.is_empty() {
        command.arg("--").args(&settings.build_args);
    }
    process::require_success(phase.execute(&mut command, None)?, "Build")?;
    read_snapshot(root, settings, &config)
}

fn read_json<T: for<'de> Deserialize<'de>>(path: &Path) -> Result<T> {
    let content =
        fs::read(path).map_err(|error| format!("Could not read {}: {error}", path.display()))?;
    serde_json::from_slice(&content)
        .map_err(|error| format!("Invalid CMake data in {}: {error}", path.display()))
}

fn index_name(reply: &Path) -> Result<String> {
    let entries = fs::read_dir(reply)
        .map_err(|error| format!("CMake File API replies are unavailable: {error}"))?;
    entries
        .filter_map(|entry| entry.ok()?.file_name().into_string().ok())
        .filter(|name| name.starts_with("index-") && name.ends_with(".json"))
        .max()
        .ok_or_else(|| "CMake did not produce a File API index.".into())
}

fn reply_file(reply: &Path, name: &str) -> Result<PathBuf> {
    let path = Path::new(name);
    if path.components().count() != 1 || path.extension().is_none_or(|ext| ext != "json") {
        return Err("Invalid filename in the CMake File API reply.".into());
    }
    Ok(reply.join(path))
}

fn read_snapshot(root: &Path, settings: &Settings, config: &Configuration) -> Result<Snapshot> {
    if !config.exports_database {
        return Err("The project disabled CMAKE_EXPORT_COMPILE_COMMANDS.".into());
    }
    let reply = config.build_dir.join(".cmake/api/v1/reply");
    let index = index_name(&reply)?;
    let data: Value = read_json(&reply.join(&index))?;
    let build_type = settings.build_type;
    let client = &data["reply"][CLIENT];
    let requested = |name: &str| {
        let filename = client[name]["jsonFile"]
            .as_str()
            .ok_or_else(|| format!("CMake did not answer the {name} query."))?;
        reply_file(&reply, filename)
    };

    let model: CodeModel = read_json(&requested("codemodel-v2")?)?;
    if fs::canonicalize(&model.paths.source).ok().as_deref() != Some(root)
        || fs::canonicalize(&model.paths.build).ok() != fs::canonicalize(&config.build_dir).ok()
    {
        return Err("The CMake model does not match this source and build directory.".into());
    }
    let targets = read_targets(&reply, model, build_type, &config.build_dir)?;
    if !config.build_dir.join("build.ninja").is_file() {
        return Err("CMake did not generate build.ninja.".into());
    }
    let _: Vec<CompilationEntry> = read_json(&config.build_dir.join("compile_commands.json"))?;

    let files: CMakeFiles = read_json(&requested("cmakeFiles-v1")?)?;
    let mut inputs: Vec<_> = files
        .inputs
        .into_iter()
        .filter(|input| !input.is_generated)
        .map(|input| root.join(input.path))
        .collect();
    inputs.push(root.join("CMakeLists.txt"));
    inputs.push(config.build_dir.join("compile_commands.json"));
    inputs.sort();
    inputs.dedup();
    Ok(Snapshot {
        build_dir: config.build_dir.clone(),
        marker: Marker {
            key: config.key.clone(),
            index,
            inputs: inputs.into_iter().map(InputStamp::new).collect(),
        },
        targets,
    })
}

fn read_targets(
    reply: &Path,
    model: CodeModel,
    build_type: BuildType,
    build_dir: &Path,
) -> Result<Vec<Target>> {
    let config = model
        .configurations
        .into_iter()
        .find(|config| config.name == build_type.name())
        .ok_or_else(|| {
            format!(
                "The CMake model has no {} configuration.",
                build_type.name()
            )
        })?;
    let mut targets = Vec::new();
    for target in config.targets {
        let target: TargetReply = read_json(&reply_file(reply, &target.json_file)?)?;
        if target.kind == "EXECUTABLE" {
            if let Some(artifact) = target.artifacts.into_iter().next() {
                targets.push(Target {
                    name: target.name,
                    artifact: build_dir.join(artifact.path),
                });
            }
        }
    }
    targets.sort_by(|a, b| a.name.cmp(&b.name));
    Ok(targets)
}

#[derive(Deserialize)]
struct CodeModel {
    paths: ModelPaths,
    configurations: Vec<ModelConfiguration>,
}

#[derive(Deserialize)]
struct ModelPaths {
    source: PathBuf,
    build: PathBuf,
}

#[derive(Deserialize)]
struct ModelConfiguration {
    name: String,
    targets: Vec<TargetReference>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct TargetReference {
    json_file: String,
}

#[derive(Deserialize)]
struct TargetReply {
    name: String,
    #[serde(rename = "type")]
    kind: String,
    #[serde(default)]
    artifacts: Vec<Artifact>,
}

#[derive(Deserialize)]
struct Artifact {
    path: PathBuf,
}

#[derive(Deserialize)]
struct CMakeFiles {
    inputs: Vec<CMakeInput>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct CMakeInput {
    path: PathBuf,
    #[serde(default)]
    is_generated: bool,
}

#[derive(Deserialize)]
struct CompilationEntry {
    #[serde(rename = "file")]
    _file: PathBuf,
    #[serde(rename = "directory")]
    _directory: PathBuf,
    #[serde(rename = "command")]
    _command: String,
}
