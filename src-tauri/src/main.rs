mod cmake;
mod debug;
mod git;
mod language;
mod process;
mod terminal;
mod workspace;
#[cfg(test)]
mod workspace_tests;

use std::{
    env, fs,
    io::{Read, Write},
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::Arc,
};
use tauri::{AppHandle, Emitter, Manager};
use workspace::{Backend, Project, ProjectView, Settings, TreeEntry};

type Result<T> = std::result::Result<T, String>;

fn project(app: &AppHandle, root: &str) -> Result<Arc<Project>> {
    app.state::<Arc<Backend>>().project(root)
}

async fn blocking<T: Send + 'static>(
    work: impl FnOnce() -> Result<T> + Send + 'static,
) -> Result<T> {
    tauri::async_runtime::spawn_blocking(work)
        .await
        .map_err(|error| error.to_string())?
}

#[tauri::command]
fn launch_path() -> Option<String> {
    env::args_os().nth(1)?.into_string().ok()
}

#[tauri::command]
fn app_version() -> &'static str {
    option_env!("OPENSEELION_BUILD_VERSION").unwrap_or(env!("CARGO_PKG_VERSION"))
}

#[tauri::command]
fn project_access(app: AppHandle, path: String) -> Result<workspace::ProjectAccess> {
    app.state::<Arc<Backend>>().access(&path)
}

#[tauri::command]
async fn open_project(app: AppHandle, path: String, allow: bool) -> Result<ProjectView> {
    let backend = Arc::clone(app.state::<Arc<Backend>>().inner());
    blocking(move || backend.open_project(&path, allow)).await
}

#[tauri::command]
async fn create_project(
    parent: PathBuf,
    name: String,
    language: workspace::TemplateLanguage,
) -> Result<PathBuf> {
    blocking(move || workspace::create_project(&parent, &name, language)).await
}

#[tauri::command]
async fn reveal_project(path: PathBuf) -> Result<()> {
    blocking(move || {
        let folder = path
            .canonicalize()
            .map_err(|error| format!("Could not find the project: {error}"))?;
        if !folder.is_dir() {
            return Err("The project folder is no longer available.".into());
        }
        let output = Command::new("/usr/bin/open")
            .arg("-R")
            .arg(folder)
            .output()
            .map_err(|error| error.to_string())?;
        if output.status.success() {
            Ok(())
        } else {
            Err(format!(
                "Could not show the project in Finder: {}",
                String::from_utf8_lossy(&output.stderr).trim()
            ))
        }
    })
    .await
}

#[tauri::command]
async fn copy_project_path(path: String) -> Result<()> {
    blocking(move || {
        if !Path::new(&path).is_absolute() {
            return Err("The project path is invalid.".into());
        }
        let mut child = Command::new("/usr/bin/pbcopy")
            .stdin(Stdio::piped())
            .spawn()
            .map_err(|error| error.to_string())?;
        let written = child
            .stdin
            .take()
            .ok_or("Clipboard is unavailable.")?
            .write_all(path.as_bytes());
        let status = child.wait().map_err(|error| error.to_string())?;
        written.map_err(|error| error.to_string())?;
        status
            .success()
            .then_some(())
            .ok_or_else(|| "Could not copy the project path.".into())
    })
    .await
}

#[tauri::command]
async fn read_project_icon(path: PathBuf) -> Result<tauri::ipc::Response> {
    blocking(move || {
        let limit = 5 * 1024 * 1024;
        let metadata = fs::metadata(&path).map_err(|error| error.to_string())?;
        if !metadata.is_file() || metadata.len() > limit {
            return Err("Choose a PNG or JPEG icon up to 5 MB.".into());
        }
        let mut bytes = Vec::new();
        fs::File::open(path)
            .and_then(|file| file.take(limit + 1).read_to_end(&mut bytes))
            .map_err(|error| error.to_string())?;
        if bytes.len() as u64 > limit
            || !(bytes.starts_with(b"\x89PNG\r\n\x1a\n") || bytes.starts_with(b"\xff\xd8\xff"))
        {
            return Err("Choose a PNG or JPEG icon up to 5 MB.".into());
        }
        Ok(tauri::ipc::Response::new(bytes))
    })
    .await
}

#[tauri::command]
fn close_project(app: AppHandle, root: String) -> Result<()> {
    app.state::<Arc<Backend>>().close(&root)
}

#[tauri::command]
async fn enable_cmake(app: AppHandle, root: String) -> Result<ProjectView> {
    let project = project(&app, &root)?;
    blocking(move || project.enable_cmake()).await
}

#[tauri::command]
async fn changed_cmake_inputs(app: AppHandle, root: String) -> Result<Option<String>> {
    let project = project(&app, &root)?;
    blocking(move || Ok(project.changed_cmake_inputs())).await
}

#[tauri::command]
async fn find_files(
    app: AppHandle,
    root: String,
    query: String,
) -> Result<Vec<std::path::PathBuf>> {
    let project = project(&app, &root)?;
    blocking(move || Ok(project.find_files(query.trim()))).await
}

#[tauri::command]
async fn terminal_open(app: AppHandle, root: String, id: u64, cols: u16, rows: u16) -> Result<()> {
    let project = project(&app, &root)?;
    blocking(move || {
        project
            .terminals
            .open(project.root(), id, cols, rows, move |event| {
                let _ = app.emit("terminal-data", event);
            })
    })
    .await
}

#[tauri::command]
async fn terminal_write(app: AppHandle, root: String, id: u64, input: String) -> Result<()> {
    let project = project(&app, &root)?;
    blocking(move || project.terminals.write(id, &input)).await
}

#[tauri::command]
fn terminal_resize(app: AppHandle, root: String, id: u64, cols: u16, rows: u16) -> Result<()> {
    project(&app, &root)?.terminals.resize(id, cols, rows)
}

#[tauri::command]
fn terminal_close(app: AppHandle, root: String, id: u64) -> Result<()> {
    project(&app, &root)?.terminals.close(id);
    Ok(())
}

#[tauri::command]
async fn list_directory(app: AppHandle, root: String, path: String) -> Result<Vec<TreeEntry>> {
    let project = project(&app, &root)?;
    blocking(move || project.list(&path)).await
}

#[tauri::command]
async fn trash_directory(app: AppHandle, root: String, path: String) -> Result<()> {
    let project = project(&app, &root)?;
    blocking(move || project.trash_directory(&path)).await
}

#[tauri::command]
async fn git_branch(app: AppHandle, root: String) -> Result<Option<String>> {
    project(&app, &root)?;
    blocking(move || Ok(git::branch(std::path::Path::new(&root)))).await
}

#[tauri::command]
async fn git_changes(app: AppHandle, root: String) -> Result<Option<Vec<git::Change>>> {
    project(&app, &root)?;
    blocking(move || git::changes(std::path::Path::new(&root))).await
}

#[tauri::command]
async fn git_apply_changes(
    app: AppHandle,
    root: String,
    action: git::ChangeAction,
    changes: Vec<git::Change>,
) -> Result<()> {
    let project = project(&app, &root)?;
    blocking(move || project.apply_git_changes(action, &changes)).await
}

#[tauri::command]
fn project_actions_enabled(app: AppHandle, build: bool, run: bool) -> Result<()> {
    let menu = app.menu().and_then(|menu| menu.get("project-actions"));
    let menu = menu
        .as_ref()
        .and_then(|item| item.as_submenu())
        .ok_or("The build menu is unavailable.")?;
    for (id, enabled) in [
        ("project-build", build),
        ("project-build-target", run),
        ("project-run", run),
    ] {
        let item = menu.get(id);
        let item = item
            .as_ref()
            .and_then(|item| item.as_menuitem())
            .ok_or("The build action is unavailable.")?;
        item.set_enabled(enabled).map_err(|error| error.to_string())?;
    }
    Ok(())
}

#[tauri::command]
async fn git_stage_hunk(
    app: AppHandle,
    root: String,
    path: String,
    hunk: git::Hunk,
) -> Result<()> {
    let project = project(&app, &root)?;
    blocking(move || project.stage_git_hunk(&path, &hunk)).await
}

#[tauri::command]
async fn git_sides(
    app: AppHandle,
    root: String,
    path: String,
    mode: git::Comparison,
    commit: Option<String>,
) -> Result<git::Sides> {
    project(&app, &root)?;
    blocking(move || git::sides(std::path::Path::new(&root), &path, mode, commit.as_deref())).await
}

#[tauri::command]
async fn git_history(app: AppHandle, root: String) -> Result<Option<Vec<git::Commit>>> {
    project(&app, &root)?;
    blocking(move || git::history(std::path::Path::new(&root))).await
}

#[tauri::command]
async fn git_commit_files(app: AppHandle, root: String, commit: String) -> Result<Vec<String>> {
    project(&app, &root)?;
    blocking(move || git::commit_files(std::path::Path::new(&root), &commit)).await
}

#[tauri::command]
async fn git_blame(
    app: AppHandle,
    root: String,
    path: String,
    contents: String,
) -> Result<Vec<git::Attribution>> {
    project(&app, &root)?;
    blocking(move || git::blame(std::path::Path::new(&root), &path, contents)).await
}

#[tauri::command]
async fn read_file(app: AppHandle, root: String, path: String) -> Result<workspace::FileContents> {
    let project = project(&app, &root)?;
    blocking(move || project.read(&path)).await
}

#[tauri::command]
async fn save_file(
    app: AppHandle,
    root: String,
    path: String,
    contents: String,
    revision: String,
) -> Result<workspace::SaveResult> {
    let project = project(&app, &root)?;
    blocking(move || project.save(&path, &contents, &revision)).await
}

#[tauri::command]
fn project_view(app: AppHandle, root: String) -> Result<ProjectView> {
    Ok(project(&app, &root)?.view())
}

#[tauri::command]
async fn apply_settings(app: AppHandle, root: String, settings: Settings) -> Result<ProjectView> {
    let project = project(&app, &root)?;
    blocking(move || {
        project.apply(settings, &|event| {
            let _ = app.emit("operation", event);
        })
    })
    .await
}

#[tauri::command]
async fn select_target(app: AppHandle, root: String, name: String) -> Result<ProjectView> {
    let project = project(&app, &root)?;
    blocking(move || project.select(&name)).await
}

#[tauri::command]
async fn perform(app: AppHandle, root: String, action: workspace::Action) -> Result<ProjectView> {
    let project = project(&app, &root)?;
    blocking(move || {
        project.perform(action, &|event| {
            let _ = app.emit("operation", event);
        })
    })
    .await
}

#[tauri::command]
async fn stop_run(app: AppHandle, root: String) -> Result<()> {
    project(&app, &root)?.stop_run()
}

#[tauri::command]
fn stop_configure(app: AppHandle, root: String) -> Result<()> {
    project(&app, &root)?.stop_configure()
}

#[tauri::command]
async fn start_debug(
    app: AppHandle,
    root: String,
    breakpoints: std::collections::BTreeMap<std::path::PathBuf, Vec<u64>>,
) -> Result<debug::Snapshot> {
    let project = project(&app, &root)?;
    blocking(move || {
        let debug_app = app.clone();
        project.start_debug(
            breakpoints,
            &|event| {
                let _ = app.emit("operation", event);
            },
            move |event| {
                let _ = debug_app.emit("debug-event", event);
            },
        )
    })
    .await
}

#[tauri::command]
async fn debug_state(app: AppHandle, root: String) -> Result<debug::Snapshot> {
    let project = project(&app, &root)?;
    blocking(move || project.debug_state()).await
}

#[tauri::command]
async fn debug_control(app: AppHandle, root: String, action: debug::Control) -> Result<()> {
    let project = project(&app, &root)?;
    blocking(move || project.debug_control(action)).await
}

#[tauri::command]
async fn debug_breakpoints(
    app: AppHandle,
    root: String,
    path: String,
    lines: Vec<u64>,
) -> Result<()> {
    let project = project(&app, &root)?;
    blocking(move || project.debug_breakpoints(&path, &lines)).await
}

#[tauri::command]
async fn language_request(
    app: AppHandle,
    root: String,
    query: language::Query,
) -> Result<language::Reply> {
    let project = project(&app, &root)?;
    blocking(move || project.language(query)).await
}

fn main() {
    tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .menu(|app| {
            use tauri::menu::{AboutMetadata, Menu, MenuItem, PredefinedMenuItem, Submenu};
            let menu = Menu::default(app)?;
            if let Some(application) = menu
                .items()?
                .into_iter()
                .next()
                .and_then(|item| item.as_submenu().cloned())
            {
                application.remove_at(0)?;
                application.insert(
                    &PredefinedMenuItem::about(
                        app,
                        Some("About OpenSeeLion"),
                        Some(AboutMetadata {
                            name: Some("OpenSeeLion".into()),
                            version: Some(app_version().into()),
                            ..Default::default()
                        }),
                    )?,
                    0,
                )?;
                application.insert(
                    &MenuItem::with_id(
                        app,
                        "app-settings",
                        "Settings…",
                        true,
                        Some("CmdOrCtrl+,"),
                    )?,
                    1,
                )?;
            }
            let build = MenuItem::with_id(app, "project-build", "Build Project", false, None::<&str>)?;
            let target = MenuItem::with_id(
                app, "project-build-target", "Build Target", false, None::<&str>,
            )?;
            let run = MenuItem::with_id(app, "project-run", "Run Target", false, None::<&str>)?;
            menu.append(&Submenu::with_id_and_items(
                app, "project-actions", "Build and Run", true, &[&build, &target, &run],
            )?)?;
            Ok(menu)
        })
        .on_menu_event(|app, event| {
            if event.id() == "app-settings" {
                let _ = app.emit("app-settings", ());
            }
            if matches!(event.id().as_ref(), "project-build" | "project-build-target" | "project-run") {
                let _ = app.emit("project-action", event.id().as_ref());
            }
        })
        .setup(|app| {
            app.manage(Arc::new(Backend::new(app.path().app_local_data_dir()?)?));
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            launch_path,
            app_version,
            project_actions_enabled,
            project_access,
            open_project,
            create_project,
            reveal_project,
            copy_project_path,
            read_project_icon,
            close_project,
            enable_cmake,
            changed_cmake_inputs,
            find_files,
            terminal_open,
            terminal_write,
            terminal_resize,
            terminal_close,
            list_directory,
            trash_directory,
            git_branch,
            git_changes,
            git_apply_changes,
            git_stage_hunk,
            git_sides,
            git_history,
            git_commit_files,
            git_blame,
            read_file,
            save_file,
            project_view,
            apply_settings,
            select_target,
            perform,
            stop_run,
            stop_configure,
            start_debug,
            debug_state,
            debug_control,
            debug_breakpoints,
            language_request,
        ])
        .build(tauri::generate_context!())
        .expect("failed to start OpenSeeLion")
        .run(|app, event| {
            if matches!(event, tauri::RunEvent::ExitRequested { .. }) {
                app.state::<Arc<Backend>>().stop();
            }
        });
}
