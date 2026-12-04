use clap::Parser;
use crossterm::event::{
    self, Event, KeyCode, KeyEvent, KeyEventKind, KeyModifiers, MouseButton, MouseEventKind,
};
use rustsize_cli::{
    elevation_step, repair_shell_argument, validate,
    worker::{to_core_id, IndexWorker},
    Args, ElevationStep, Engine, Metric, ELEVATION_RELAUNCH_FLAG,
};
use rustsize_scan::{EventKind, MftEngine, Phase, ScanEngine, ScanHandle, TraversalEngine};
use rustsize_tui::model::{row_at, ViewMode};
use rustsize_tui::{
    action_for_key, render_browser, render_picker, Action, BrowserState, MenuAction, MenuOutcome,
    PickerChoice, PickerState, PromptOutcome, SearchOutcome, Theme, Tui, Volume,
};
use rustsize_win::shell::{FileActions, SystemShell};
use std::{ffi::OsString, io, path::PathBuf, time::Duration};

fn main() {
    // Repair Explorer quoting before parsing, so clap and the elevated relaunch
    // both see the real path (see `repair_shell_argument`).
    let argv: Vec<OsString> = std::env::args_os().map(repair_shell_argument).collect();
    // Raw arguments are relayed verbatim to an elevated relaunch.
    let raw_args: Vec<OsString> = argv.iter().skip(1).cloned().collect();
    let args = Args::parse_from(argv);
    if let Err(error) = validate(&args) {
        eprintln!("{error}");
        std::process::exit(2);
    }
    if args.elevated {
        if let Err(message) = require_elevation(&args, &raw_args) {
            eprintln!("{message}");
            std::process::exit(1);
        }
    }
    if args.benchmark {
        std::process::exit(benchmark(&args));
    }
    if let Err(error) = run(args) {
        eprintln!("{error}");
        std::process::exit(1);
    }
}

/// Ensures `--elevated` runs as Administrator. On success the relaunched copy
/// takes over and this process exits; `Ok` means the current process is elevated.
fn require_elevation(args: &Args, raw_args: &[OsString]) -> Result<(), String> {
    match elevation_step(args, elevated_now()?) {
        ElevationStep::Proceed => Ok(()),
        ElevationStep::RelaunchFailed => Err(
            "Administrator elevation did not take effect: the relaunched process is not elevated. \
             Check that this account can approve UAC prompts, or run from an elevated terminal."
                .into(),
        ),
        ElevationStep::Relaunch => {
            let mut relaunch_args = raw_args.to_vec();
            relaunch_args.push(OsString::from(ELEVATION_RELAUNCH_FLAG));
            relaunch_elevated(&relaunch_args)
        }
    }
}

#[cfg(windows)]
fn elevated_now() -> Result<bool, String> {
    rustsize_win::elevation::is_elevated()
        .map_err(|error| format!("Could not check administrator privileges: {error}"))
}

#[cfg(not(windows))]
fn elevated_now() -> Result<bool, String> {
    Err("--elevated requires Windows".into())
}

#[cfg(windows)]
fn relaunch_elevated(arguments: &[OsString]) -> Result<(), String> {
    use rustsize_win::elevation;
    match elevation::relaunch_elevated(arguments) {
        Ok(()) => std::process::exit(0),
        Err(error) if elevation::is_cancelled(&error) => Err(
            "Administrator elevation was cancelled at the UAC prompt. Run again and approve the \
             prompt, or omit --elevated to continue without administrator rights."
                .into(),
        ),
        Err(error) => Err(format!(
            "Failed to request administrator elevation: {error}"
        )),
    }
}

#[cfg(not(windows))]
fn relaunch_elevated(_: &[OsString]) -> Result<(), String> {
    Err("--elevated requires Windows".into())
}

fn choose_engine(path: &std::path::Path, engine: Engine) -> io::Result<(Engine, Option<String>)> {
    if engine == Engine::Traversal {
        return Ok((engine, None));
    }
    #[cfg(windows)]
    {
        let text = path.to_string_lossy();
        let bytes = text.as_bytes();
        if bytes.len() < 3 || bytes[1] != b':' || !bytes[0].is_ascii_alphabetic() {
            if engine == Engine::Mft {
                return Err(io::Error::other(
                    "MFT requires an absolute drive-letter path",
                ));
            }
            return Ok((
                Engine::Traversal,
                Some("MFT unavailable for this path; using traversal".to_string()),
            ));
        }
        let letter = char::from(bytes[0].to_ascii_uppercase());
        match rustsize_win::Volume::open_drive(letter) {
            Ok(_) => Ok((Engine::Mft, None)),
            Err(error)
                if engine == Engine::Auto
                    && matches!(error, rustsize_win::VolumeError::AccessDenied(_)) =>
            {
                Ok((Engine::Traversal, Some(format!("{error}; using traversal"))))
            }
            Err(error) if engine == Engine::Auto => Ok((
                Engine::Traversal,
                Some(format!("MFT unavailable ({error}); using traversal")),
            )),
            Err(error) => Err(io::Error::other(error)),
        }
    }
    #[cfg(not(windows))]
    {
        let _ = path;
        if engine == Engine::Mft {
            Err(io::Error::other("MFT scanning requires Windows"))
        } else {
            Ok((
                Engine::Traversal,
                Some("MFT unavailable on this platform; using traversal".to_string()),
            ))
        }
    }
}

fn start_scan(path: &std::path::Path, engine: Engine, generation: u64) -> ScanHandle {
    match engine {
        Engine::Mft => MftEngine::new(path).start(generation),
        Engine::Traversal => TraversalEngine::new(path).start(generation),
        Engine::Auto => unreachable!(),
    }
}

fn benchmark(args: &Args) -> i32 {
    let path = args.path.as_ref().expect("validated benchmark path");
    let engine = match choose_engine(path, args.engine) {
        Ok((engine, note)) => {
            if let Some(note) = note {
                eprintln!("{note}");
            }
            engine
        }
        Err(error) => {
            eprintln!("{error}");
            println!("{{\"status\":\"error\",\"message\":\"engine unavailable\"}}");
            return 1;
        }
    };
    if engine == Engine::Mft {
        eprintln!("MFT benchmark is not yet supported");
        println!("{{\"status\":\"incomplete\",\"message\":\"MFT benchmark not yet supported\"}}");
        return 3;
    }
    let start = std::time::Instant::now();
    let scan = start_scan(path, engine, 1);
    let mut index = rustsize_cli::core::TreeIndex::new();
    let mut root = None;
    let mut skipped = 0u64;
    let mut complete = false;
    while let Ok(event) = scan.receiver.recv() {
        match event.kind {
            EventKind::Batch(entries) => {
                for entry in entries {
                    if entry.parent.is_none() {
                        root = Some(entry.id);
                    }
                    index.insert(entry);
                }
            }
            EventKind::Diagnostics {
                message, rejected, ..
            } => {
                eprintln!("{message}");
                skipped = rejected;
            }
            EventKind::Phase(Phase::Complete) => {
                complete = true;
                break;
            }
            EventKind::Phase(Phase::PartialError | Phase::Cancelled) => break,
            _ => {}
        }
    }
    let total = root.map(|id| index.aggregate(id)).unwrap_or_default();
    println!("{{\"status\":\"{}\",\"engine\":\"traversal\",\"logical_bytes\":{},\"allocated_bytes\":{},\"files\":{},\"skipped\":{},\"elapsed_ms\":{}}}",
        if complete { "complete" } else { "incomplete" }, total.logical_size, total.allocated_size, total.files, skipped, start.elapsed().as_millis());
    if complete {
        0
    } else {
        3
    }
}

fn run_menu_action(
    browser: &mut BrowserState,
    action: MenuAction,
    path: &std::path::Path,
    shell: &dyn FileActions,
) {
    let result = match action {
        MenuAction::Details => {
            browser.show_details = true;
            Ok(())
        }
        MenuAction::Reveal => shell.reveal(path),
        MenuAction::Open => shell.open(path),
        MenuAction::CopyPath => shell.copy_path(path),
    };
    if let Err(error) = result {
        browser.notice = Some(format!("{error}"));
    }
}

fn run(args: Args) -> io::Result<()> {
    let mut tui = Tui::new()?;
    let theme = Theme::default();
    let volumes = rustsize_win::discover_volumes()?
        .into_iter()
        .map(|v| Volume::new(v.root.to_string_lossy().as_ref(), "", &v.filesystem, 0, 0))
        .collect();
    let mut picker = PickerState::new(volumes);
    let mut path = args.path;
    let mut worker = None;
    let mut browser = BrowserState::new();
    browser.metric = match args.metric {
        Metric::Logical => rustsize_tui::Metric::Logical,
        Metric::Allocated => rustsize_tui::Metric::Allocated,
    };
    let mut stack = Vec::new();
    let mut generation = 0;
    let shell = SystemShell;
    loop {
        if let Some(selected) = path.take() {
            browser.root_path = selected.clone();
            browser.notice = None;
            generation += 1;
            stack.clear();
            browser.entries.clear();
            browser.selected = None;
            browser.reset_search();
            let (engine, engine_note) = choose_engine(&selected, args.engine)?;
            browser.engine_note = engine_note;
            let scan = start_scan(&selected, engine, generation);
            let scope = if engine == Engine::Mft {
                selected
                    .to_string_lossy()
                    .get(2..)
                    .unwrap_or("")
                    .split(['\\', '/'])
                    .filter(|s| !s.is_empty())
                    .map(str::to_owned)
                    .collect()
            } else {
                Vec::new()
            };
            let note = if args.engine == Engine::Auto && engine == Engine::Traversal {
                "MFT unavailable; using traversal".to_string()
            } else if engine == Engine::Mft && !scope.is_empty() {
                let text = selected.to_string_lossy();
                format!(
                    "MFT indexes {}\\ entirely; scope: {}",
                    text.get(..2).unwrap_or("volume"),
                    selected.display()
                )
            } else {
                String::new()
            };
            worker = Some(IndexWorker::start_scoped(
                scan,
                generation,
                selected.display().to_string(),
                scope,
                note,
            ));
        }
        if let Some(source) = worker.as_mut() {
            browser.poll_source(source);
            tui.draw(|f| render_browser(f, &mut browser, &theme))?;
        } else {
            tui.draw(|f| render_picker(f, &picker, &theme))?;
        }
        if !event::poll(Duration::from_millis(50))? {
            continue;
        }
        let event = event::read()?;
        if picker.prompt_active() && worker.is_none() {
            let outcome = picker.handle_prompt_event(event);
            if outcome == PromptOutcome::Quit {
                break;
            }
            if let PromptOutcome::Accepted(selected) = outcome {
                path = Some(selected);
            }
            continue;
        }
        if worker.is_some() && browser.menu_active() {
            let event = match event {
                Event::Mouse(mouse) => {
                    let code = match mouse.kind {
                        MouseEventKind::Down(MouseButton::Left) => {
                            let menu = browser.menu.as_mut().expect("active menu");
                            let Some(index) = menu.row_at(mouse.column, mouse.row) else {
                                continue;
                            };
                            if index != menu.selected {
                                menu.select_index(index);
                                continue;
                            }
                            KeyCode::Enter
                        }
                        MouseEventKind::Down(MouseButton::Right) => KeyCode::Esc,
                        MouseEventKind::ScrollUp => KeyCode::Up,
                        MouseEventKind::ScrollDown => KeyCode::Down,
                        _ => continue,
                    };
                    Event::Key(KeyEvent::new(code, KeyModifiers::NONE))
                }
                event => event,
            };
            if matches!(&event, Event::Key(key) if key.kind != KeyEventKind::Release && action_for_key(*key) == Some(Action::Quit))
            {
                break;
            }
            // Capture the menu target: the popup must act on the row it was
            // opened for, even if a live snapshot re-sorts underneath it.
            let target = browser.menu.as_ref().map(|menu| menu.path.clone());
            if let MenuOutcome::Run(action) = browser.handle_menu_event(event) {
                if let Some(path) = target {
                    run_menu_action(&mut browser, action, &path, &shell);
                }
            }
            continue;
        }
        if worker.is_some() && browser.search_editing() {
            match browser.handle_search_event(event) {
                SearchOutcome::Quit => break,
                SearchOutcome::Exit => browser.end_search(),
                SearchOutcome::CycleView => {
                    browser.apply(Action::CycleView);
                }
                SearchOutcome::Submitted(query) => {
                    if let Some(source) = worker.as_mut() {
                        source.request_search(query);
                    }
                }
                SearchOutcome::Changed | SearchOutcome::Ignored => {}
            }
            continue;
        }
        let action = match event {
            Event::Key(key) => match action_for_key(key) {
                Some(action) => action,
                None => continue,
            },
            Event::Mouse(mouse)
                if worker.is_some()
                    && !browser.show_help
                    && !browser.show_details
                    && !browser.show_diagnostics
                    && browser.view == ViewMode::List =>
            {
                match mouse.kind {
                    MouseEventKind::Down(MouseButton::Left) => {
                        let rows = browser.rows_area;
                        if mouse.column < rows.x
                            || mouse.column.saturating_sub(rows.x) >= rows.width
                        {
                            continue;
                        }
                        let Some(index) =
                            row_at(rows, browser.offset, mouse.row, browser.entries.len())
                        else {
                            continue;
                        };
                        if browser.selected_index() != Some(index) {
                            browser.select_index(index);
                            continue;
                        }
                        Action::Enter
                    }
                    MouseEventKind::ScrollUp => Action::Up,
                    MouseEventKind::ScrollDown => Action::Down,
                    MouseEventKind::Down(MouseButton::Right) => Action::Back,
                    _ => continue,
                }
            }
            Event::Mouse(mouse) if worker.is_none() => match mouse.kind {
                MouseEventKind::Down(MouseButton::Left) => {
                    let Some(index) = picker.row_at(mouse.column, mouse.row) else {
                        continue;
                    };
                    if picker.selected != index {
                        picker.select_index(index);
                        continue;
                    }
                    Action::Enter
                }
                MouseEventKind::ScrollUp => Action::Up,
                MouseEventKind::ScrollDown => Action::Down,
                _ => continue,
            },
            _ => continue,
        };
        if action == Action::Quit {
            break;
        }
        if let Some(source) = worker.as_mut() {
            if browser.apply(action) {
                continue;
            }
            match action {
                Action::Enter => {
                    if let Some((id, name, is_dir)) = browser
                        .selected_entry()
                        .map(|entry| (to_core_id(entry.id), entry.name.clone(), entry.is_dir))
                    {
                        if is_dir {
                            stack.push((id, name));
                            let mut crumbs =
                                vec![browser.breadcrumb.first().cloned().unwrap_or_default()];
                            crumbs.extend(stack.iter().map(|(_, name)| name.clone()));
                            source.navigate(stack.last().map(|(id, _)| *id), crumbs);
                            browser.entries.clear();
                            browser.selected = None;
                        } else {
                            browser.open_menu();
                        }
                    }
                }
                Action::Back => {
                    if stack.pop().is_some() {
                        let mut crumbs =
                            vec![browser.breadcrumb.first().cloned().unwrap_or_default()];
                        crumbs.extend(stack.iter().map(|(_, name)| name.clone()));
                        source.navigate(stack.last().map(|(id, _)| *id), crumbs);
                        browser.entries.clear();
                        browser.selected = None;
                    }
                }
                Action::Rescan => {
                    // Restart the scan at the original scope. Dropping the
                    // worker cancels it before the next loop starts a fresh one.
                    let root = browser.root_path.clone();
                    worker = None;
                    stack.clear();
                    browser.entries.clear();
                    browser.selected = None;
                    browser.breadcrumb = vec![root.display().to_string()];
                    browser.reset_search();
                    path = Some(root);
                }
                Action::VolumePicker => {
                    worker = None;
                }
                _ => {}
            }
        } else {
            match action {
                Action::Escape => break,
                Action::Enter => match picker.choice() {
                    PickerChoice::Volume(i) => path = Some(PathBuf::from(&picker.volumes[i].mount)),
                    PickerChoice::CustomDirectory => picker.open_custom_prompt(),
                },
                _ => {
                    picker.apply(action);
                }
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustsize_tui::{EntryId, ViewEntry};
    use std::{cell::RefCell, path::Path};

    #[derive(Default)]
    struct FakeShell {
        calls: RefCell<Vec<(&'static str, PathBuf)>>,
        fail: bool,
    }

    impl FakeShell {
        fn record(&self, method: &'static str, path: &Path) -> io::Result<()> {
            self.calls.borrow_mut().push((method, path.to_path_buf()));
            if self.fail {
                Err(io::Error::other("shell failed"))
            } else {
                Ok(())
            }
        }
    }

    impl FileActions for FakeShell {
        fn reveal(&self, path: &Path) -> io::Result<()> {
            self.record("reveal", path)
        }
        fn open(&self, path: &Path) -> io::Result<()> {
            self.record("open", path)
        }
        fn copy_path(&self, path: &Path) -> io::Result<()> {
            self.record("copy_path", path)
        }
    }

    fn browser_with_file() -> BrowserState {
        let mut browser = BrowserState::new();
        browser.root_path = PathBuf::from(r"C:\dev");
        browser.breadcrumb = vec![r"C:\dev (best-effort live scan)".into(), "study".into()];
        let entry = ViewEntry::new(EntryId::new(1, 1, 1), "file.txt", false, 0, 0, 0);
        browser.selected = Some(entry.id);
        browser.entries.push(entry);
        browser
    }

    #[test]
    fn details_does_not_call_shell() {
        let mut browser = browser_with_file();
        let shell = FakeShell::default();
        let target = browser.selected_path().unwrap();
        run_menu_action(&mut browser, MenuAction::Details, &target, &shell);
        assert!(browser.show_details);
        assert!(shell.calls.borrow().is_empty());
    }

    #[test]
    fn reveal_uses_root_and_nested_breadcrumb() {
        let mut browser = browser_with_file();
        let shell = FakeShell::default();
        let target = browser.selected_path().unwrap();
        run_menu_action(&mut browser, MenuAction::Reveal, &target, &shell);
        assert_eq!(
            *shell.calls.borrow(),
            vec![(
                "reveal",
                PathBuf::from(r"C:\dev").join("study").join("file.txt")
            )]
        );
    }

    #[test]
    fn shell_error_sets_notice() {
        let mut browser = browser_with_file();
        let shell = FakeShell {
            fail: true,
            ..FakeShell::default()
        };
        let target = browser.selected_path().unwrap();
        assert!(browser.notice.is_none());
        run_menu_action(&mut browser, MenuAction::Open, &target, &shell);
        assert!(browser.notice.as_deref().unwrap().contains("shell failed"));
    }

    #[test]
    fn forced_traversal_does_not_probe_raw_volume() {
        assert_eq!(
            choose_engine(std::path::Path::new("not-a-volume"), Engine::Traversal)
                .unwrap()
                .0,
            Engine::Traversal
        );
    }
}
