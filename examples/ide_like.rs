//! Editor layout with a file list, tabs and a menu bar. "Move to New Window" detaches the
//! current file into its own window. Run with `cargo run --example ide_like`.

use aurea::elements::{
    Axis, Button, Container, Element, Label, NativeElement, Shared, SidebarList, SplitView, Stack,
    TabBar, TextEditor, TextView,
};
use aurea::logger;
use aurea::window::{WindowManager, WindowType};
use aurea::{AureaResult, Window, WindowEvent};
use log::LevelFilter;
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::process::exit;
use std::rc::Rc;
use std::thread::sleep;
use std::time::Duration;

const WINDOW_WIDTH: u32 = 1280;
const WINDOW_HEIGHT: u32 = 800;
const SIDEBAR_WIDTH: i32 = 260;
const PANEL_HEIGHT: i32 = 200;
const POPUP_WIDTH: u32 = 640;
const POPUP_HEIGHT: u32 = 480;

const FILE_WELCOME: &str = r#"// Welcome to Aurea Editor
// Try: View > Move to New Window (detach tab)
//      Then "Return to Main" in the popup

fn main() {
    println!("Hello, Aurea!");
}"#;

const FILE_MAIN: &str = r#"mod utils;

fn main() {
    let name = "Aurea";
    println!("Hello from {}!", name);
    utils::greet();
}"#;

const FILE_UTILS: &str = r#"pub fn greet() {
    println!("Welcome to the Aurea Editor demo.");
}"#;

const FILE_CARGO: &str = r#"[package]
name = "aurea-editor"
version = "0.1.0"
edition = "2024"

[dependencies]
"#;

const FILE_README: &str = r#"# Aurea Editor

A VS Code-like IDE layout with detachable tabs.
"#;

const TERMINAL_OUTPUT: &str = r#"> cargo build
   Compiling aurea-editor v0.1.0
    Finished dev [unoptimized + debuginfo] target(s) in 0.42s

> _"#;

const FILES: &[(&str, &str)] = &[
    ("Welcome", FILE_WELCOME),
    ("main.rs", FILE_MAIN),
    ("utils.rs", FILE_UTILS),
    ("Cargo.toml", FILE_CARGO),
    ("README.md", FILE_README),
];

#[derive(Clone)]
struct DetachedPopup {
    window: Rc<Window>,
    filename: String,
    editor: Shared<TextEditor>,
}

/// One buffer per document in `file_contents`; the main editor shows `current_file` and is
/// copied back into its buffer before it shows anything else.
struct AppState {
    file_contents: HashMap<String, String>,
    saved: HashMap<String, String>,
    current_file: Option<String>,
    detached: Vec<DetachedPopup>,
    pending_file_index: Option<usize>,
    /// Show the current file again from its buffer, after a detached copy came back.
    reload: bool,
}

impl AppState {
    fn new() -> Self {
        let mut file_contents = HashMap::new();
        for (name, content) in FILES {
            file_contents.insert((*name).to_string(), (*content).to_string());
        }
        Self {
            saved: file_contents.clone(),
            file_contents,
            current_file: Some("Welcome".to_string()),
            detached: Vec::new(),
            pending_file_index: None,
            reload: false,
        }
    }

    /// Copies the main editor into the buffer of the file it shows.
    fn stash(&mut self, editor: &TextEditor) {
        if let Some(name) = self.current_file.clone() {
            self.set(&name, editor.content().unwrap_or_default());
        }
    }

    /// Shows `name` in the main editor, keeping the edits of the file it leaves.
    fn show(&mut self, editor: &mut TextEditor, name: &str) {
        let same = self.current_file.as_deref() == Some(name);
        if same && !self.reload {
            return;
        }
        if !same {
            self.stash(editor);
        }
        let _ = editor.set_content(self.get(name).unwrap_or_default());
        self.current_file = Some(name.to_string());
        self.reload = false;
    }

    /// The text of `name`, from the editor while it is the file shown there.
    fn text_of(&self, name: &str, editor: &TextEditor) -> String {
        if self.current_file.as_deref() == Some(name) {
            editor.content().unwrap_or_default()
        } else {
            self.get(name).unwrap_or_default().to_string()
        }
    }

    fn is_dirty(&self, name: &str, editor: &TextEditor) -> bool {
        self.saved.get(name).map(String::as_str) != Some(self.text_of(name, editor).as_str())
    }

    fn title(&self, editor: &TextEditor) -> String {
        let current = self.current_file.as_deref().unwrap_or("Untitled");
        let mark = if self.is_dirty(current, editor) {
            "*"
        } else {
            ""
        };
        let others = FILES
            .iter()
            .filter(|(n, _)| *n != current && self.is_dirty(n, editor))
            .count();
        match others {
            0 => format!("Aurea Editor - {current}{mark}"),
            n => format!("Aurea Editor - {current}{mark} (+{n} unsaved)"),
        }
    }

    fn get(&self, name: &str) -> Option<&str> {
        self.file_contents.get(name).map(|s| s.as_str())
    }

    fn set(&mut self, name: &str, content: String) {
        self.file_contents.insert(name.to_string(), content);
    }
}

/// A split the app keeps for itself while another one holds it: the element of what it wraps.
struct SharedSplit(Rc<SplitView>);

impl Element for SharedSplit {
    fn native(&self) -> &NativeElement {
        self.0.native()
    }
}

fn main() -> AureaResult<()> {
    logger::init(LevelFilter::Info).unwrap_or_else(|e| {
        eprintln!("Failed to init logger: {}", e);
    });

    let state = Rc::new(RefCell::new(AppState::new()));
    let manager = Rc::new(WindowManager::new());

    let mut main_win = Window::new("Aurea Editor - VS Code-like", (WINDOW_WIDTH, WINDOW_HEIGHT))?;
    let ui = setup_main_ui(&mut main_win, Rc::clone(&state), Rc::clone(&manager))?;
    setup_main_menu(&mut main_win, Rc::clone(&state), &ui, Rc::clone(&manager))?;

    let main_arc = Rc::new(main_win);
    manager.register(main_arc.clone());

    let mut last_sidebar_idx: usize = 0;
    let mut last_title = String::new();

    loop {
        if main_arc
            .poll_events()
            .iter()
            .any(|event| matches!(event, WindowEvent::CloseRequested))
        {
            break;
        }

        let pending = {
            let mut s = state.borrow_mut();
            s.pending_file_index.take()
        };
        if let Some(idx) = pending {
            apply_pending_file_index(idx, &ui, &state);
            last_sidebar_idx = idx;
        }

        if sync_sidebar_selection(&ui, &state, &mut last_sidebar_idx) {
            continue;
        }

        let detached = {
            let s = state.borrow_mut();
            s.detached.clone()
        };
        for dp in &detached {
            handle_detached_window(dp, &state, &ui, &manager, &mut last_sidebar_idx);
        }

        let title = state.borrow().title(&ui.editor.borrow());
        if title != last_title {
            let _ = main_arc.set_title(&title);
            last_title = title;
        }

        manager.process_all_frames()?;
        sleep(Duration::from_millis(16));
    }

    Ok(())
}

fn apply_pending_file_index(idx: usize, ui: &UiRefs, state: &Rc<RefCell<AppState>>) {
    let Some((name, _)) = FILES.get(idx) else {
        return;
    };
    state.borrow_mut().show(&mut ui.editor.borrow_mut(), name);
    let _ = ui.tab_bar.borrow_mut().set_selected(idx);
    let _ = ui.sidebar_list.borrow_mut().set_selected(Some(idx));
}

fn sync_sidebar_selection(
    ui: &UiRefs,
    state: &Rc<RefCell<AppState>>,
    last_sidebar_idx: &mut usize,
) -> bool {
    let sidebar_list = ui.sidebar_list.borrow_mut();
    let mut main_ed = ui.editor.borrow_mut();
    let mut st = state.borrow_mut();

    let Some(file_idx) = sidebar_list.selected().and_then(sidebar_idx_to_file_idx) else {
        return false;
    };
    if file_idx == *last_sidebar_idx {
        return false;
    }

    *last_sidebar_idx = file_idx;
    if let Some((name, _)) = FILES.get(file_idx) {
        st.show(&mut main_ed, name);
    }
    drop((sidebar_list, main_ed, st));
    {
        let mut tc = ui.tab_bar.borrow_mut();
        let mut sl = ui.sidebar_list.borrow_mut();
        let _ = tc.set_selected(file_idx);
        let _ = sl.set_selected(Some(file_idx));
    }
    true
}

fn handle_detached_window(
    dp: &DetachedPopup,
    state: &Rc<RefCell<AppState>>,
    ui: &UiRefs,
    manager: &Rc<WindowManager>,
    last_sidebar_idx: &mut usize,
) {
    for event in dp.window.poll_events() {
        if let WindowEvent::CloseRequested = event {
            let id = dp.window.id();
            {
                let ed = dp.editor.borrow_mut();
                let mut s = state.borrow_mut();
                let mut main_ed = ui.editor.borrow_mut();
                let content: String = ed.content().unwrap_or_default();
                s.set(&dp.filename, content);
                s.reload = s.current_file.as_deref() == Some(dp.filename.as_str());
                s.show(&mut main_ed, &dp.filename);
                if let Some(idx) = FILES.iter().position(|(n, _)| n == &dp.filename) {
                    *last_sidebar_idx = idx;
                    {
                        let mut tc = ui.tab_bar.borrow_mut();
                        let mut sl = ui.sidebar_list.borrow_mut();
                        let _ = tc.set_selected(idx);
                        let _ = sl.set_selected(Some(idx));
                    }
                }
            }
            manager.remove(id);
            {
                let mut s = state.borrow_mut();
                s.detached.retain(|d| d.window.id() != id);
            }
        }
    }
}

fn setup_main_menu(
    window: &mut Window,
    state: Rc<RefCell<AppState>>,
    ui: &UiRefs,
    manager: Rc<WindowManager>,
) -> AureaResult<()> {
    let menu_bar = window.create_menu_bar()?;

    let mut file = menu_bar.add_submenu("File")?;
    file.add_item("New File\tCtrl+N", || println!("File -> New File"))?;
    file.add_item("Open...\tCtrl+O", || println!("File -> Open"))?;
    file.add_separator()?;
    for (i, (title, _)) in FILES.iter().enumerate() {
        let st = Rc::clone(&state);
        file.add_item(title, move || {
            let mut s = st.borrow_mut();
            s.pending_file_index = Some(i);
        })?;
    }
    file.add_separator()?;
    let st = Rc::clone(&state);
    let ed = ui.editor.clone();
    file.add_item("Save\tCtrl+S", move || {
        let mut s = st.borrow_mut();
        s.stash(&ed.borrow());
        if let Some(name) = s.current_file.clone() {
            let content = s.get(&name).unwrap_or_default().to_string();
            s.saved.insert(name, content);
        }
    })?;
    file.add_item("Save As...\tCtrl+Shift+S", || println!("File -> Save As"))?;
    file.add_item("Exit\tAlt+F4", || exit(0))?;

    let mut edit = menu_bar.add_submenu("Edit")?;
    edit.add_item("Undo\tCtrl+Z", || println!("Edit -> Undo"))?;
    edit.add_item("Redo\tCtrl+Y", || println!("Edit -> Redo"))?;
    edit.add_item("Cut\tCtrl+X", || println!("Edit -> Cut"))?;
    edit.add_item("Copy\tCtrl+C", || println!("Edit -> Copy"))?;
    edit.add_item("Paste\tCtrl+V", || println!("Edit -> Paste"))?;

    let mut view = menu_bar.add_submenu("View")?;
    view.add_item("Explorer\tCtrl+Shift+E", || println!("View -> Explorer"))?;
    view.add_item("Terminal\tCtrl+`", || println!("View -> Terminal"))?;
    let editor_area = Rc::clone(&ui.editor_area);
    let sidebar_open = Cell::new(true);
    view.add_item("Toggle Sidebar\tCtrl+B", move || {
        let open = !sidebar_open.get();
        let width = if open { SIDEBAR_WIDTH as f32 } else { 0.0 };
        if editor_area.set_divider_position(0, width).is_ok() {
            sidebar_open.set(open);
        }
    })?;

    let state_clone = Rc::clone(&state);
    let editor_clone = ui.editor.clone();
    let manager_clone = Rc::clone(&manager);
    view.add_item("Move to New Window\tCtrl+Shift+W", move || {
        let mut s = state_clone.borrow_mut();
        let ed = editor_clone.borrow_mut();
        let name = s
            .current_file
            .clone()
            .unwrap_or_else(|| "Untitled".to_string());
        let content = s.text_of(&name, &ed);
        s.set(&name, content.clone());
        drop(s);
        drop(ed);
        if let Ok((popup, popup_editor)) =
            create_editor_popup(&name, content, Rc::clone(&state_clone))
        {
            let popup_arc = Rc::new(popup);
            popup_arc.show();
            manager_clone.register(popup_arc.clone());
            {
                let mut s = state_clone.borrow_mut();
                s.detached.push(DetachedPopup {
                    window: popup_arc,
                    filename: name,
                    editor: popup_editor,
                });
            }
        }
    })?;

    let mut help = menu_bar.add_submenu("Help")?;
    help.add_item("Documentation", || println!("Help -> Documentation"))?;
    help.add_item("About Aurea Editor", || println!("About Aurea Editor"))?;

    Ok(())
}

fn create_editor_popup(
    filename: &str,
    content: String,
    state: Rc<RefCell<AppState>>,
) -> AureaResult<(Window, Shared<TextEditor>)> {
    let mut popup = Window::with_type(
        &format!("{filename} (detached)"),
        (POPUP_WIDTH, POPUP_HEIGHT),
        WindowType::Utility,
    )?;

    let proxy = popup.proxy();

    let popup_editor = Shared::new(TextEditor::new()?.initial_content(&content)?);

    let mut box_ = Stack::new(Axis::Column)?;

    let name = filename.to_string();
    let pe = popup_editor.clone();
    let st = Rc::clone(&state);

    box_.add_weighted(popup_editor.clone(), 1.0)?;

    let name2 = name.clone();
    let pe2 = pe.clone();
    let st2 = Rc::clone(&st);
    let idx = FILES.iter().position(|(n, _)| *n == name2).unwrap_or(0);
    box_.add(Button::new("Return to Main")?.on_click(move || {
        {
            let ed = pe2.borrow_mut();
            let mut s = st2.borrow_mut();
            let content = ed.content().unwrap_or_default();
            s.set(&name2, content);
            s.reload = s.current_file.as_deref() == Some(name2.as_str());
            s.pending_file_index = Some(idx);
        }
        // fails only once the popup is gone
        let _ = proxy.dispatch(Window::request_close);
    })?)?;

    popup.set_content(box_)?;

    Ok((popup, popup_editor))
}

struct UiRefs {
    editor: Shared<TextEditor>,
    tab_bar: Shared<TabBar>,
    sidebar_list: Shared<SidebarList>,
    editor_area: Rc<SplitView>,
}

fn setup_main_ui(
    window: &mut Window,
    state: Rc<RefCell<AppState>>,
    manager: Rc<WindowManager>,
) -> AureaResult<UiRefs> {
    let editor_arc = Shared::new(TextEditor::new()?.initial_content(FILE_WELCOME)?);

    let (tab_bar, tab_bar_arc) =
        build_tab_bar(Rc::clone(&state), editor_arc.clone(), Rc::clone(&manager))?;
    let (sidebar, sidebar_list) = build_sidebar(Rc::clone(&state))?;
    let panel = build_panel()?;
    let status_bar = build_status_bar()?;

    let editor_with_tabs = Stack::new(Axis::Column)?
        .child(tab_bar)?
        .child_weighted(editor_arc.clone(), 1.0)?;

    let editor_area = SplitView::new(Axis::Row)?
        .child(sidebar)?
        .child(editor_with_tabs)?;
    editor_area.set_divider_position(0, SIDEBAR_WIDTH as f32)?;
    let editor_area = Rc::new(editor_area);

    let main_split = SplitView::new(Axis::Column)?
        .child(SharedSplit(Rc::clone(&editor_area)))?
        .child(panel)?;
    main_split.set_divider_position(0, (WINDOW_HEIGHT.cast_signed() - PANEL_HEIGHT) as f32)?;

    let content_box = Stack::new(Axis::Column)?
        .child_weighted(main_split, 1.0)?
        .child(status_bar)?;

    window.set_content(content_box)?;

    Ok(UiRefs {
        editor: editor_arc,
        tab_bar: tab_bar_arc,
        sidebar_list,
        editor_area,
    })
}

fn build_tab_bar(
    state: Rc<RefCell<AppState>>,
    editor_arc: Shared<TextEditor>,
    manager: Rc<WindowManager>,
) -> AureaResult<(Stack, Shared<TabBar>)> {
    let mut tab_bar_box = Stack::new(Axis::Row)?;

    let state_sel = Rc::clone(&state);
    let state_det = Rc::clone(&state);
    let editor_det = editor_arc.clone();
    let tab_bar = TabBar::new()?
        .tabs(FILES.iter().map(|(title, _)| title))?
        .initial_selected(0)?
        .on_select(move |idx| {
            if FILES.get(idx).is_some() {
                state_sel.borrow_mut().pending_file_index = Some(idx);
            }
        })?
        .on_detach(move |idx| {
            if let Some((name, _)) = FILES.get(idx) {
                let mut s = state_det.borrow_mut();
                let ed = editor_det.borrow_mut();
                let content = s.text_of(name, &ed);
                s.set(name, content.clone());
                drop(s);
                drop(ed);
                if let Ok((popup, popup_editor)) =
                    create_editor_popup(name, content, Rc::clone(&state_det))
                {
                    let popup_arc = Rc::new(popup);
                    popup_arc.show();
                    manager.register(popup_arc.clone());
                    {
                        let mut s = state_det.borrow_mut();
                        s.detached.push(DetachedPopup {
                            window: popup_arc,
                            filename: (*name).to_string(),
                            editor: popup_editor,
                        });
                    }
                }
            }
        })?;

    let tab_bar_arc = Shared::new(tab_bar);
    tab_bar_box.add_weighted(tab_bar_arc.clone(), 1.0)?;
    tab_bar_box.add(Button::new("+")?.on_click(|| println!("New file"))?)?;

    Ok((tab_bar_box, tab_bar_arc))
}

fn build_activity_bar() -> AureaResult<Stack> {
    Stack::new(Axis::Column)?
        .child(Button::new("Ex")?)?
        .child(Button::new("Se")?.on_click(|| println!("Search"))?)?
        .child(Button::new("Gi")?.on_click(|| println!("Source Control"))?)?
        .child(Label::new("")?)
}

fn sidebar_idx_to_file_idx(idx: usize) -> Option<usize> {
    match idx {
        0..=4 => Some(idx),
        5..=9 => Some(idx - 5),
        _ => None,
    }
}

fn build_sidebar(state: Rc<RefCell<AppState>>) -> AureaResult<(Stack, Shared<SidebarList>)> {
    let st = Rc::clone(&state);
    let mut list = SidebarList::new()?.on_select(move |idx| {
        if let Some(file_idx) = sidebar_idx_to_file_idx(idx) {
            st.borrow_mut().pending_file_index = Some(file_idx);
        }
    })?;

    list.add_section("OPEN EDITORS")?;
    for (title, _) in FILES {
        list.add_item(title, 0)?;
    }

    list.add_section("EXPLORER")?;
    list.add_section("AUREA-EDITOR")?;
    list.add_item("Welcome", 0)?;
    list.add_item("main.rs", 1)?;
    list.add_item("utils.rs", 1)?;
    list.add_item("Cargo.toml", 0)?;
    list.add_item("README.md", 0)?;

    list.add_section("OUTLINE")?;
    list.add_item("main", 0)?;
    list.add_item("greet", 0)?;

    list.add_section("FINDER")?;
    list.add_item("Recent", 0)?;
    list.add_item("Desktop", 0)?;
    list.add_item("Documents", 0)?;
    list.add_section("LOCATIONS")?;
    list.add_item("Aurea-Editor", 0)?;

    list.set_selected(Some(0))?;

    let list_arc = Shared::new(list);

    let activity_bar = build_activity_bar()?;
    let sidebar = Stack::new(Axis::Row)?
        .child(activity_bar)?
        .child_weighted(list_arc.clone(), 1.0)?;

    Ok((sidebar, list_arc))
}

fn build_panel() -> AureaResult<Stack> {
    let tabs = Stack::new(Axis::Row)?
        .child(Button::new("Terminal")?)?
        .child(Button::new("Problems")?.on_click(|| println!("Problems"))?)?
        .child(Button::new("Output")?.on_click(|| println!("Output"))?)?
        .child(Button::new("Debug Console")?.on_click(|| println!("Debug Console"))?)?
        .child(Label::new("")?)?;
    let terminal = TextView::new()?
        .read_only(true)?
        .initial_content(TERMINAL_OUTPUT)?;
    Stack::new(Axis::Column)?
        .child(tabs)?
        .child_weighted(terminal, 1.0)
}

fn build_status_bar() -> AureaResult<Stack> {
    let mut bar = Stack::new(Axis::Row)?;
    for text in [
        "main",
        "  |  ",
        "UTF-8",
        "  |  ",
        "LF",
        "  |  ",
        "Rust",
        "  |  ",
        "Ln 1, Col 1",
        "",
    ] {
        bar.add(Label::new(text)?)?;
    }
    Ok(bar)
}
