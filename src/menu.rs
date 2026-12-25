//! `foreshell settings` and `foreshell connections` in a terminal: two screens to see and
//! change everything, with Tab between them. Keys go in, lines of text come out, so all of it
//! can be tested without a terminal.
use crate::config::{self, Home, Llm};
use crate::links::{self, Link, Links, Problem};
use crate::settings::{self, SETTINGS};
use crate::{know, providers, util};
use serde_json::{json, Value};
use std::io::{Read, Write};

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Key {
    Up,
    Down,
    Left,
    Right,
    Home,
    End,
    PageUp,
    PageDown,
    Enter,
    Esc,
    Tab,
    BackTab,
    Back,
    Delete,
    Clear,
    Quit,
    Char(char),
}

#[derive(Clone, Copy, PartialEq)]
pub enum Tab {
    Settings,
    Connections,
}

pub struct App {
    home: Home,
    ask: Box<dyn Fn(&Value) -> Option<Value>>, // the daemon
    reload: Box<dyn Fn()>,                     // have it read the settings again
    cfg: Value,
    tab: Tab,
    view: View,
    note: Note,
    stale: bool,             // settings were changed and the daemon doesn't know yet
    stop: Box<dyn Fn()>,                       // stop it, before changing what it knows
    doing: Option<Job>,      // something slow to do, once the screen says so
    at: usize,               // the selected setting
    history: bool,           // connections are made from it too, not just from the template
    groups: Vec<Group>,      // every connection, by the command before it
    moved: bool,             // scores changed, so what's offered may have too
    sel: usize,              // the selected line of the list
    search: Field,
    open: Option<usize>,     // the group being looked at
    opt: usize,              // the selected line in there
    last: Option<(Vec<Link>, Vec<Link>)>, // what there was before removing one, to undo that
}

enum View {
    Main,
    Pick(usize),
    Form(Form),
    RemoveAll(usize),
    Confirm(Value), // AI settings that would send commands elsewhere
}

#[derive(Clone)]
enum Job {
    Ai(Value), // try these settings
    History(bool), // make connections from it, or from the template alone
}

enum Note {
    None,
    Good(String),
    Bad(String),
}

struct Group {
    when: String,
    options: Vec<Opt>,
}

impl Group {
    fn section(&self) -> &'static str {
        let has = |k: &str| self.options.iter().any(|o| o.kind == k || (k == "learned" && o.count > 0));
        if has("yours") { "Yours" } else if has("learned") { "Learned from you" } else { "From the template" }
    }
}

/// A line of the list of connections.
#[derive(Clone, Copy, PartialEq)]
enum Line {
    New,
    Try,
    From,
    Open(usize),
}

const KNOWS: &str = "What it knows";

/// A line of the settings screen.
#[derive(Clone, Copy, PartialEq)]
enum Row {
    Set(usize),
    Links,
    From,
    Export,
    Import,
    Ai, // not one simple value
}

#[derive(Clone)]
struct Opt {
    when: String,
    then: String,
    kind: String,
    id: Option<i64>,
    count: i64,
    score: i64,
    first: bool,
}

#[derive(Clone, Copy, PartialEq)]
enum What {
    Link(Option<i64>),
    Try,
    Export,
    Import,
    Ai(&'static str),
}

struct Form {
    what: What,
    title: &'static str,
    fields: Vec<Field>,
    on: usize,
    found: Vec<String>, // what a try would suggest
}

/// A line of text being edited.
#[derive(Default)]
struct Field {
    label: &'static str,
    hint: &'static str,
    text: Vec<char>,
    at: usize,
}

impl Field {
    fn new(label: &'static str, hint: &'static str, text: &str) -> Field {
        let text: Vec<char> = text.chars().collect();
        Field { label, hint, at: text.len(), text }
    }
    fn get(&self) -> String {
        self.text.iter().collect::<String>().trim().to_owned()
    }
    fn key(&mut self, k: Key) {
        match k {
            Key::Left => self.at = self.at.saturating_sub(1),
            Key::Right => self.at = (self.at + 1).min(self.text.len()),
            Key::Home => self.at = 0,
            Key::End => self.at = self.text.len(),
            Key::Back if self.at > 0 => {
                self.at -= 1;
                self.text.remove(self.at);
            }
            Key::Delete if self.at < self.text.len() => {
                self.text.remove(self.at);
            }
            Key::Clear => {
                self.text.drain(..self.at);
                self.at = 0;
            }
            Key::Char(c) => {
                self.text.insert(self.at, c);
                self.at += 1;
            }
            _ => {}
        }
    }
    /// The text with a cursor in it, or the hint. Scrolls sideways when it's too long.
    fn show(&self, on: bool, w: usize) -> String {
        if !on {
            return if self.text.is_empty() { paint("2", &fit(self.hint, w)) } else { fit(&self.get(), w) };
        }
        let from = (self.at + 1).saturating_sub(w);
        let part = |a: usize, b: usize| self.text[a.min(self.text.len())..b.min(self.text.len())].iter().collect::<String>();
        let under = self.text.get(self.at).map_or(" ".into(), char::to_string);
        let rest = if self.text.is_empty() { paint("2", &fit(&self.hint.chars().skip(1).collect::<String>(), w - 1)) } else { part(self.at + 1, from + w) };
        let under = if self.text.is_empty() { self.hint.chars().next().map_or(under, |c| c.to_string()) } else { under };
        format!("{}{}{rest}", part(from, self.at), paint("7", &under))
    }
}

const AI: [(&str, &str); 5] =
    [("apple", "Apple's model, on this Mac"), ("ollama", "Ollama"), ("server", "Another server"), ("command", "Your own program"), ("off", "Off")];

// ------------------------------------------------------------------- drawing
fn paint(code: &str, s: &str) -> String {
    format!("\x1b[{code}m{s}\x1b[0m")
}

/// At most `w` characters, and nothing a terminal would act on: commands can contain anything.
fn fit(s: &str, w: usize) -> String {
    let s: String = s.chars().map(|c| if c.is_control() { ' ' } else { c }).collect();
    if util::len(&s) <= w { s } else { format!("{}…", util::head(&s, w.saturating_sub(1))) }
}

fn pad(s: &str, w: usize) -> String {
    let s = fit(s, w);
    let gap = w.saturating_sub(util::len(&s));
    s + &" ".repeat(gap)
}

/// Long text over several lines.
fn wrap(s: &str, w: usize) -> Vec<String> {
    let mut out = vec![String::new()];
    for word in s.split_whitespace() {
        let last = out.last_mut().unwrap();
        if !last.is_empty() && util::len(last) + 1 + util::len(word) > w {
            out.push(fit(word, w));
        } else {
            *last += if last.is_empty() { "" } else { " " };
            *last += &fit(word, w);
        }
    }
    out
}

/// The part of `lines` around line `at` that fits.
fn window(lines: Vec<String>, at: usize, room: usize) -> Vec<String> {
    let from = (at + 1 + room / 3).saturating_sub(room).min(lines.len().saturating_sub(room));
    lines.into_iter().skip(from).take(room).collect()
}

impl App {
    pub fn new(home: Home, tab: Tab, ask: Box<dyn Fn(&Value) -> Option<Value>>, reload: Box<dyn Fn()>, stop: Box<dyn Fn()>) -> Result<App, Problem> {
        let history = know::uses_history(&home);
        let mut app = App {
            cfg: home.load(),
            search: Self::no_search(),
            home, ask, reload, stop, tab, history,
            view: View::Main, note: Note::None, stale: false, doing: None, at: 0, groups: vec![], moved: false, sel: 0, open: None, opt: 0, last: None,
        };
        app.build();
        Ok(app)
    }

    fn no_search() -> Field {
        Field::new("Search", "type a command to find it", "")
    }

    /// Work out every connection with its final score. An open group stays open, in the same
    /// order, so that nothing jumps away from under the selection.
    fn build(&mut self) {
        let mine = Links::open(&self.home.links());
        if let Some(e) = &mine.error {
            self.note = Note::Bad(e.clone());
        }
        let asked = (self.ask)(&json!({"connections": true})).and_then(|r| r["connections"].as_array().cloned());
        let groups = asked.or_else(|| know::connections(&self.home).ok().map(|mut f| f.table())).unwrap_or_default();
        let text = |v: &Value| v.as_str().unwrap_or("").to_owned();
        let option = |o: &Value| Opt {
            when: text(&o["when"]),
            then: text(&o["then"]),
            kind: text(&o["kind"]),
            id: o["id"].as_i64(),
            count: o["count"].as_i64().unwrap_or(0),
            score: o["score"].as_i64().unwrap_or(0),
            first: o["first"] == true,
        };
        let mut new: Vec<Group> = groups
            .iter()
            .map(|g| {
                let mut options: Vec<Opt> = g["options"].as_array().into_iter().flatten().map(option).collect();
                // The same command typed with other spaces would look like a mistake here.
                let mut seen = std::collections::HashSet::new();
                options.retain(|o| seen.insert(o.then.split_whitespace().collect::<Vec<_>>().join(" ")) || o.kind == "yours");
                Group { when: text(&g["when"]), options }
            })
            .collect();
        let order = ["Yours", "Learned from you", "From the template"];
        new.sort_by_key(|g| order.iter().position(|s| *s == g.section()));
        let old = std::mem::replace(&mut self.groups, new);
        self.moved = false;
        if let Some(was) = self.open.and_then(|i| old.get(i)) {
            let place = |o: &Opt| was.options.iter().position(|w| w.when == o.when && w.then == o.then);
            let same = |g: &Group| g.when == was.when || g.options.iter().any(|o| place(o).is_some());
            self.open = self.groups.iter().position(|g| g.when == was.when).or_else(|| self.groups.iter().position(same));
            if self.open.is_none() && self.last.is_some() {
                // The last one was removed. Stay, so that it can be undone.
                self.groups.push(Group { when: was.when.clone(), options: vec![] });
                self.open = Some(self.groups.len() - 1);
            }
            if let Some(i) = self.open {
                self.groups[i].options.sort_by_key(|o| place(o).unwrap_or(usize::MAX));
                self.opt = self.opt.min(self.groups[i].options.len());
            }
        }
        self.sel = self.sel.min(self.lines().len() - 1);
    }

    /// What the list shows. A search looks for every word, in both commands, and also finds
    /// what a real command like "mkdir photos" would match. The closest come first.
    fn lines(&self) -> Vec<Line> {
        let f = self.search.get();
        if f.is_empty() {
            return [Line::New, Line::Try, Line::From].into_iter().chain((0..self.groups.len()).map(Line::Open)).collect();
        }
        let low = f.to_lowercase();
        let near = |g: &Group| -> Option<u8> {
            let when = g.when.to_lowercase();
            let has = |text: &str| low.split_whitespace().all(|w| text.contains(w));
            if when.starts_with(&low) || g.options.iter().any(|o| links::matches(&o.when, &f, false).is_some()) {
                Some(0)
            } else if has(&when) {
                Some(1)
            } else {
                g.options.iter().any(|o| has(&format!("{when} {}", o.then.to_lowercase()))).then_some(2)
            }
        };
        let mut found: Vec<_> = self.groups.iter().enumerate().filter_map(|(i, g)| Some((near(g)?, i))).collect();
        found.sort();
        found.into_iter().map(|(_, i)| Line::Open(i)).chain([Line::New]).collect()
    }

    /// The suggestion that was searched for, when it wasn't the command itself.
    fn hit(&self, g: &Group) -> Option<usize> {
        let (f, when) = (self.search.get(), g.when.to_lowercase());
        let low = f.to_lowercase();
        let has = |text: &str| low.split_whitespace().all(|w| text.contains(w));
        if has(&when) || g.options.iter().any(|o| links::matches(&o.when, &f, false).is_some()) {
            return None;
        }
        g.options.iter().position(|o| has(&format!("{when} {}", o.then.to_lowercase())))
    }

    /// The option under the cursor, if a group is open. After the last there's a line to add one.
    fn selected(&self) -> Option<&Opt> {
        self.groups.get(self.open?)?.options.get(self.opt)
    }

    // ----------------------------------------------------------------- changing
    fn save(&mut self) {
        self.stale = true;
        if let Err(e) = self.home.save(&self.cfg) {
            self.note = Note::Bad(format!("Couldn't save the settings: {e}"));
        }
    }

    /// Keys have stopped for a moment: do what would be too slow for each of them.
    pub fn settle(&mut self) {
        if std::mem::take(&mut self.stale) {
            (self.reload)();
            self.moved = true;
        }
        if self.moved && matches!(self.view, View::Main) {
            self.build();
        }
    }

    /// Something slow that the screen has announced. True if there was.
    pub fn work(&mut self) -> bool {
        let new = match self.doing.take() {
            None => return false,
            Some(Job::Ai(new)) => new,
            Some(Job::History(yes)) => {
                self.use_history(yes);
                return true;
            }
        };
        match providers::try_out(&self.home, &Llm::of(&new)) {
            Err(e) => self.note = Note::Bad(e.0),
            Ok((answer, took)) => {
                self.cfg["llm"] = new;
                self.view = View::Main;
                self.note = Note::Good(match answer {
                    Some(_) => format!("It works, and answered in {} ms", took.as_millis()),
                    None => "Saved. It answered, but not with a usable command, so it may not suit this".into(),
                });
                self.save();
            }
        }
        true
    }

    fn try_ai(&mut self, new: Value) {
        self.note = Note::Good("Trying it...".into());
        self.doing = Some(Job::Ai(new));
    }

    fn from(&self) -> &'static str {
        if self.history { "The template and your history" } else { "The template" }
    }

    fn switch(&mut self) {
        self.note = Note::Good("Working it out...".into());
        self.doing = Some(Job::History(!self.history));
    }

    fn use_history(&mut self, yes: bool) {
        (self.stop)();
        let done = know::use_history(&self.home, yes);
        self.know_again();
        self.note = match done {
            Err(e) => Note::Bad(e.0),
            Ok(()) if yes => Note::Good("Connections are made from the template and your history".into()),
            Ok(()) => Note::Good("Back to the template, and learning from now on. Your history is kept, so you can add it again".into()),
        };
    }

    /// What's known has changed under the background process.
    fn know_again(&mut self) {
        (self.reload)();
        self.stale = false;
        self.history = know::uses_history(&self.home);
        self.open = None;
        self.build();
    }

    fn rescore(&mut self, score: impl Fn(i64) -> i64) {
        let Some(o) = self.selected().cloned() else { return };
        let new = score(o.score).clamp(0, 100);
        self.last = None;
        if new == o.score && o.kind == "yours" {
            return;
        }
        match Links::open(&self.home.links()).put(&json!(o.when), &json!(o.then), &json!(new), o.id) {
            Err(e) => self.note = Note::Bad(e.0),
            Ok(x) => {
                let (i, n) = (self.open.unwrap_or(0), self.opt);
                let all = &mut self.groups[i].options;
                // The others share the rest. The exact numbers follow.
                let others: i64 = all.iter().enumerate().filter(|o| o.0 != n).map(|o| o.1.score).sum();
                for (_, o) in all.iter_mut().enumerate().filter(|o| o.0 != n && others > 0) {
                    o.score = (o.score * (100 - new) + others / 2) / others;
                }
                if others == 0 && (1..99).contains(&new) {
                    self.note = Note::Good("It's the only one, so it has all of it. Add another to share it".into());
                }
                let o = &mut all[n];
                (o.score, o.id, o.kind) = (new, Some(x.id), "yours".into());
                self.moved = true;
            }
        }
    }

    fn remove(&mut self) {
        let Some(o) = self.selected().cloned() else { return };
        let mut mine = Links::open(&self.home.links());
        let before = (mine.items.clone(), mine.removed.clone());
        match mine.remove(&o.when, &o.then) {
            Err(e) => self.note = Note::Bad(e.0),
            Ok(()) => {
                self.last = Some(before);
                self.build();
                self.note = Note::Good("Removed. Press u to undo. It comes back if you keep running it, so use 0 for never".into());
            }
        }
    }

    fn undo(&mut self) {
        let Some((items, removed)) = self.last.take() else { return };
        match Links::open(&self.home.links()).restore(items, removed) {
            Err(e) => self.note = Note::Bad(e.0),
            Ok(()) => {
                self.build();
                self.note = Note::Good("It's back".into());
            }
        }
    }

    /// Everything after one command.
    fn remove_all(&mut self, i: usize) {
        let g = &self.groups[i];
        let mut mine = Links::open(&self.home.links());
        let own = g.options.iter().filter(|o| o.id.is_some()).try_for_each(|o| mine.remove(&o.when, &o.then));
        self.note = match own.and_then(|()| mine.remove(&g.when, "")) {
            Err(e) => Note::Bad(e.0),
            Ok(()) => Note::Good(format!("Removed what followed  {}", g.when)),
        };
        self.close();
        self.build();
    }

    fn close(&mut self) {
        (self.open, self.last) = (None, None);
        self.groups.retain(|g| !g.options.is_empty());
        self.sel = self.sel.min(self.lines().len() - 1);
    }

    fn submit(&mut self) {
        let View::Form(f) = &mut self.view else { return };
        let v: Vec<String> = f.fields.iter().map(Field::get).collect();
        match f.what {
            What::Link(id) => {
                let score = v[2].parse::<f64>().map_or(Value::Null, |n| json!(n));
                match Links::open(&self.home.links()).put(&json!(v[0]), &json!(v[1]), &score, id) {
                    Err(e) => self.note = Note::Bad(e.0),
                    Ok(x) => {
                        self.note = Note::Good(format!("Saved  {}  →  {}", x.when, x.then));
                        (self.view, self.last) = (View::Main, None);
                        self.build();
                        // Show it, whichever way this was reached.
                        let at = |g: &Group| g.options.iter().position(|o| o.id == Some(x.id));
                        self.open = self.groups.iter().position(|g| at(g).is_some());
                        self.opt = self.open.and_then(|i| at(&self.groups[i])).unwrap_or(0);
                    }
                }
            }
            What::Try => {
                let Some(d) = (self.ask)(&json!({"history": [v[0]], "buffer": v[1], "k": 5})) else {
                    self.note = Note::Bad("The background process isn't running. Start it with: foreshell start".into());
                    return;
                };
                let rows = d["candidates"].as_array().cloned().unwrap_or_default();
                f.found = rows.iter().map(|c| format!("{:>4}  {}  ({})", c["share"].as_i64().map_or(String::new(), |s| format!("{s}%")), c["cmd"].as_str().unwrap_or(""), c["source"].as_str().unwrap_or(""))).collect();
                self.note = Note::Good(match (rows.is_empty(), d["shown"] == true) {
                    (true, _) => "Nothing to suggest".into(),
                    (_, true) => "Offers the first of these".into(),
                    _ => "What may follow. The first that fits is offered once you type".into(),
                });
            }
            What::Export | What::Import if v[0].is_empty() => self.note = Note::Bad("Which file?".into()),
            What::Export => {
                self.note = match know::export_to(&self.home, &know::expand(&v[0])) {
                    Err(e) => Note::Bad(e.0),
                    Ok((yours, learned)) => {
                        self.view = View::Main;
                        Note::Good(format!("Exported {yours} of your own connections and {learned} learned ones to {}. They're made from commands you ran, so look through them before you share the file", v[0]))
                    }
                }
            }
            What::Import => match know::import(&self.home, &know::expand(&v[0])) {
                Err(e) => self.note = Note::Bad(e.0),
                Ok(got) => {
                    self.view = View::Main;
                    self.know_again();
                    self.note = Note::Good(got.words());
                }
            },
            What::Ai(what) => {
                let some = |i: usize| v.get(i).map(String::as_str).filter(|s| !s.is_empty());
                let new = match what {
                    "ollama" => providers::choose(&self.cfg["llm"], what, None, some(0), None),
                    "server" => providers::choose(&self.cfg["llm"], what, some(0), some(1), some(2)),
                    _ => providers::choose(&self.cfg["llm"], what, some(0), None, None),
                };
                match new {
                    Err(_) => self.note = Note::Bad(format!("{} is needed", f.fields[0].label)),
                    Ok(new) if providers::is_remote(&Llm::of(&new)) => {
                        self.note = Note::None;
                        self.view = View::Confirm(new);
                    }
                    Ok(new) => self.try_ai(new),
                }
            }
        }
    }

    fn link_form(&mut self, title: &'static str, id: Option<i64>, when: &str, then: &str, score: i64) {
        let fields = vec![
            Field::new("After I run", "mkdir {a}", when),
            Field::new("Suggest", "cd {a}", then),
            Field::new("Score", "0 to 100, 0 is never", &score.to_string()),
            Field::new("Example", "mkdir photos, to see what it would suggest", ""),
        ];
        let on = if when.is_empty() { 0 } else { 1 };
        self.view = View::Form(Form { what: What::Link(id), title, fields, on, found: vec![] });
    }

    fn file_form(&mut self, what: What, title: &'static str) {
        self.view = View::Form(Form { what, title, fields: vec![Field::new("File", know::FILE, know::FILE)], on: 0, found: vec![] });
    }

    fn ai_form(&mut self, what: &'static str) {
        let lc = Llm::of(&self.cfg["llm"]);
        let now = |x: &Option<String>| x.clone().unwrap_or_default();
        let model = Field::new("Model", "the first one it has", &now(&lc.model));
        let (title, fields) = match what {
            "ollama" => ("Use a model in Ollama", vec![model]),
            "server" => ("Use another server", vec![
                Field::new("Address", "http://localhost:1234/v1", &now(&lc.url)),
                model,
                Field::new("API key variable", "none, or the name of the variable that holds it", &now(&lc.key_env)),
            ]),
            _ => ("Use your own program", vec![Field::new("Command", "my-model --quiet", &now(&lc.command))]),
        };
        self.view = View::Form(Form { what: What::Ai(what), title, fields, on: 0, found: vec![] });
    }

    fn rows() -> Vec<Row> {
        let ai = SETTINGS.iter().position(|s| s.group == settings::AI).unwrap_or(0);
        let mut rows: Vec<_> = (0..SETTINGS.len()).map(Row::Set).collect();
        rows.splice(ai..ai, [Row::Links, Row::From, Row::Export, Row::Import, Row::Ai]);
        rows
    }

    fn ai_now(&self) -> usize {
        let lc = Llm::of(&self.cfg["llm"]);
        let what = match lc.provider.as_str() {
            _ if !lc.enabled => "off",
            "server" if lc.url.as_deref().map_or(true, |u| u.contains(":11434")) => "ollama",
            p => p,
        };
        AI.iter().position(|a| a.0 == what).unwrap_or(0)
    }

    // --------------------------------------------------------------------- keys
    /// Returns false when it's time to leave.
    pub fn key(&mut self, k: Key) -> bool {
        if k == Key::Quit {
            return false;
        }
        self.note = Note::None;
        match &mut self.view {
            View::Form(f) => match k {
                Key::Esc => self.view = View::Main,
                Key::Enter if f.on == 0 && f.fields.len() > 1 && f.fields[1].text.is_empty() && f.what == What::Link(None) => f.on = 1,
                Key::Enter => self.submit(),
                Key::Up | Key::BackTab => f.on = (f.on + f.fields.len() - 1) % f.fields.len(),
                Key::Down | Key::Tab => f.on = (f.on + 1) % f.fields.len(),
                _ => {
                    f.fields[f.on].key(k);
                    f.found.clear();
                }
            },
            View::Pick(i) => match k {
                Key::Esc | Key::Left => self.view = View::Main,
                Key::Up => *i = i.saturating_sub(1),
                Key::Down => *i = (*i + 1).min(AI.len() - 1),
                Key::Enter | Key::Right | Key::Char(' ') => match AI[*i].0 {
                    "off" => {
                        config::set(&mut self.cfg, "llm.enabled", json!(false));
                        self.view = View::Main;
                        self.save();
                    }
                    "apple" => {
                        if let Ok(new) = providers::choose(&self.cfg["llm"], "apple", None, None, None) {
                            self.try_ai(new);
                        }
                    }
                    what => self.ai_form(what),
                },
                _ => {}
            },
            View::RemoveAll(i) => {
                let i = *i;
                self.view = View::Main;
                if matches!(k, Key::Char('y' | 'Y')) {
                    self.remove_all(i);
                }
            }
            View::Confirm(new) => {
                let new = std::mem::take(new);
                self.view = View::Main;
                if matches!(k, Key::Char('y' | 'Y')) {
                    self.try_ai(new);
                } else {
                    self.note = Note::Good("Nothing changed".into());
                }
            }
            View::Main => return self.list_key(k),
        }
        true
    }

    fn list_key(&mut self, k: Key) -> bool {
        if matches!(k, Key::Tab | Key::BackTab) {
            self.go(if self.tab == Tab::Settings { Tab::Connections } else { Tab::Settings });
        } else if self.tab == Tab::Settings {
            if matches!(k, Key::Esc | Key::Char('q')) {
                return false;
            }
            self.settings_key(k);
        } else if let Some(i) = self.open {
            self.group_key(k, i);
        } else if k == Key::Esc && self.search.text.is_empty() {
            return false;
        } else {
            self.connections_key(k);
        }
        true
    }

    fn go(&mut self, tab: Tab) {
        self.tab = tab;
        self.close();
    }

    fn settings_key(&mut self, k: Key) {
        let rows = Self::rows();
        match (k, rows[self.at]) {
            (Key::Up, _) => self.at = self.at.saturating_sub(1),
            (Key::Down, _) => self.at = (self.at + 1).min(rows.len() - 1),
            (Key::Home | Key::PageUp, _) => self.at = 0,
            (Key::End | Key::PageDown, _) => self.at = rows.len() - 1,
            (Key::Enter | Key::Right | Key::Char(' '), Row::Ai) => self.view = View::Pick(self.ai_now()),
            (Key::Enter | Key::Right | Key::Char(' '), Row::Links) => self.go(Tab::Connections),
            (Key::Enter | Key::Right | Key::Left | Key::Char(' '), Row::From) => self.switch(),
            (Key::Enter | Key::Right | Key::Char(' '), Row::Export) => self.file_form(What::Export, "Export connections"),
            (Key::Enter | Key::Right | Key::Char(' '), Row::Import) => self.file_form(What::Import, "Import connections"),
            (Key::Enter | Key::Right | Key::Left | Key::Char(' '), Row::Set(i)) => {
                if settings::turn(&mut self.cfg, &SETTINGS[i], k != Key::Left, k == Key::Enter || k == Key::Char(' ')) {
                    self.save();
                }
            }
            _ => {}
        }
    }

    /// The list: arrows move, Enter opens, and everything else is typed into the search.
    fn connections_key(&mut self, k: Key) {
        let lines = self.lines();
        let last = lines.len() - 1;
        match k {
            Key::Up => self.sel = self.sel.saturating_sub(1),
            Key::Down => self.sel = (self.sel + 1).min(last),
            Key::PageUp => self.sel = self.sel.saturating_sub(10),
            Key::PageDown => self.sel = (self.sel + 10).min(last),
            Key::Home => self.sel = 0,
            Key::End => self.sel = last,
            Key::Enter | Key::Right => match lines[self.sel] {
                Line::New => {
                    let when = self.search.get();
                    self.link_form("New connection", None, &when, "", links::DEFAULT_SCORE);
                }
                Line::Try => {
                    let fields = vec![Field::new("After I run", "git add README.md", ""), Field::new("And have typed", "nothing yet", "")];
                    self.view = View::Form(Form { what: What::Try, title: "What would foreshell suggest?", fields, on: 0, found: vec![] });
                }
                Line::From => self.switch(),
                Line::Open(i) => {
                    self.opt = self.hit(&self.groups[i]).unwrap_or(0);
                    self.open = Some(i);
                }
            },
            Key::Left => {}
            Key::Esc => (self.search, self.sel) = (Self::no_search(), 0),
            _ => {
                self.search.key(k);
                self.sel = 0;
            }
        }
    }

    fn group_key(&mut self, k: Key, i: usize) {
        let add = self.groups[i].options.len(); // the line that adds one, and one to remove them all
        let last = add + (add > 0) as usize;
        match k {
            Key::Esc => self.close(),
            Key::Up => self.opt = self.opt.saturating_sub(1),
            Key::Down => self.opt = (self.opt + 1).min(last),
            Key::Home | Key::PageUp => self.opt = 0,
            Key::End | Key::PageDown => self.opt = last,
            Key::Left => self.rescore(|s| s - 5),
            Key::Right if self.opt < add => self.rescore(|s| s + 5),
            Key::Char('0') => self.rescore(|_| 0),
            Key::Back | Key::Delete => self.remove(),
            Key::Char('u') => self.undo(),
            Key::Enter | Key::Right if self.opt > add => self.view = View::RemoveAll(i),
            Key::Enter | Key::Right => match self.selected().cloned() {
                Some(o) => self.link_form("Change connection", o.id, &o.when, &o.then, o.score),
                None => {
                    let when = self.groups[i].options.first().map_or(self.groups[i].when.clone(), |o| o.when.clone());
                    self.link_form("Another suggestion", None, &when, "", links::DEFAULT_SCORE);
                }
            },
            _ => {}
        }
    }

    // ------------------------------------------------------------------- screen
    pub fn draw(&self, w: usize, h: usize) -> Vec<String> {
        let w = w.max(30) - 4; // two spaces on each side
        let name = |t: Tab, s: &str| if t == self.tab { paint("7", &format!(" {s} ")) } else { paint("2", &format!(" {s} ")) };
        let mut top = vec![String::new(), format!("{}{} {}", if w < 40 { String::new() } else { paint("1", "foreshell  ") }, name(Tab::Settings, "Settings"), name(Tab::Connections, "Connections")), String::new()];
        let (body, at, keys) = match &self.view {
            View::Form(f) => self.draw_form(f, w),
            View::Pick(i) => {
                let row = |(n, a): (usize, &(&str, &str))| if n == *i { paint("1", &format!("› {}", a.1)) } else { format!("  {}", a.1) };
                let mut body = vec![paint("1", "AI model"), String::new()];
                body.extend(AI.iter().enumerate().map(row));
                (body, i + 2, "↑↓ move   enter choose   esc back")
            }
            View::RemoveAll(i) => {
                let g = &self.groups[*i];
                let mut body = vec![paint("1", &fit(&format!("Remove everything after  {} ?", g.when), w)), String::new()];
                body.extend(g.options.iter().map(|o| fit(&format!("  {}", o.then), w)));
                body.extend([String::new(), paint("2", &fit("What you keep running after it is learned again", w))]);
                (body, 0, "y yes   any other key no")
            }
            View::Confirm(new) => {
                let mut body = wrap(&providers::remote_warning(&Llm::of(new)), w);
                body.extend([String::new(), paint("1", "Send them there?")]);
                (body, 0, "y yes   any other key no")
            }
            _ if self.tab == Tab::Settings => self.draw_settings(w),
            _ => match self.open {
                Some(i) => self.draw_group(&self.groups[i], w),
                None => self.draw_connections(w),
            },
        };
        if self.tab == Tab::Connections && self.open.is_none() && matches!(self.view, View::Main) {
            top.push(format!("{}  {}", paint("1", "Search"), self.search.show(true, w - 8)));
            top.push(String::new());
        }
        let mut end = vec![String::new()];
        match &self.note {
            Note::None => {}
            Note::Good(s) => end.extend(wrap(s, w)),
            Note::Bad(s) => end.extend(wrap(s, w).iter().map(|l| paint("31", l))),
        }
        let mut line = String::new(); // the keys, whole ones only
        for part in keys.split("   ") {
            if util::len(&line) + util::len(part) + 3 > w {
                end.push(paint("2", &line));
                line.clear();
            }
            line += if line.is_empty() { "" } else { "   " };
            line += part;
        }
        end.push(paint("2", &line));
        let room = h.saturating_sub(top.len() + end.len()).max(1);
        top.extend(window(body, at, room));
        top.extend(end);
        top.truncate(h);
        top.into_iter().map(|l| format!("  {l}")).collect()
    }

    fn draw_settings(&self, w: usize) -> (Vec<String>, usize, &'static str) {
        let (mut out, mut line, mut group) = (vec![], 0, "");
        let name = SETTINGS.iter().map(|s| util::len(s.label)).max().unwrap_or(0).min(w / 2);
        for (n, row) in Self::rows().into_iter().enumerate() {
            let on = n == self.at;
            let (g, label, value) = match row {
                Row::Set(i) => (SETTINGS[i].group, SETTINGS[i].label, settings::words(&self.cfg, &SETTINGS[i])),
                Row::Links => (KNOWS, "Connections", {
                    let mine = self.groups.iter().filter(|g| g.section() == "Yours").count();
                    let own = if mine > 0 { format!(", {mine} with your changes") } else { String::new() };
                    format!("{} commands{own}", self.groups.len())
                }),
                Row::From => (KNOWS, "Connections are made from", self.from().into()),
                Row::Export => (KNOWS, "Export connections", "to a file".into()),
                Row::Import => (KNOWS, "Import connections", "from a file".into()),
                Row::Ai => (settings::AI, "AI model", AI[self.ai_now()].1.to_owned()),
            };
            if g != group {
                out.extend((!group.is_empty()).then(String::new));
                out.push(paint("2", g));
                group = g;
            }
            let value = fit(&value, w.saturating_sub(name + 8));
            if on {
                line = out.len();
                let value = if matches!(row, Row::Set(_) | Row::From) { format!("‹ {value} ›") } else { format!("  {value} →") };
                out.push(paint("1", &format!("› {}  {value}", pad(label, name))));
            } else {
                out.push(format!("  {}    {}", pad(label, name), value));
            }
        }
        let about = match Self::rows()[self.at] {
            Row::Set(i) => format!("{}foreshell settings {} {}", if SETTINGS[i].help.is_empty() { String::new() } else { format!("{}.  ", SETTINGS[i].help) },
                SETTINGS[i].name, settings::show(&self.cfg, &SETTINGS[i])),
            Row::Links => "What is suggested after each command. Enter opens them".into(),
            Row::From => "What usually comes next. Your history completes what you type either way".into(),
            Row::Export => "Yours and what was learned, for another computer or to share".into(),
            Row::Import => "Adds them to what's here".into(),
            Row::Ai => providers::status(&self.home, &Llm::of(&self.cfg["llm"])),
        };
        out.push(String::new());
        out.push(paint("2", &fit(&about, w)));
        (out, line, "↑↓ move   ←→ change   tab connections   q close")
    }

    /// One line for each command: what it is, and what's offered after it.
    fn draw_connections(&self, w: usize) -> (Vec<String>, usize, &'static str) {
        let lines = self.lines();
        let searching = !self.search.text.is_empty();
        let left = self.groups.iter().map(|g| util::len(&g.when)).max().unwrap_or(0).min(w * 2 / 5);
        let (mut out, mut line, mut section) = (vec![], 0, "");
        for (n, l) in lines.iter().enumerate() {
            let on = n == self.sel;
            let row = match l {
                Line::New if searching => format!("+ New connection after  {}", self.search.get()),
                Line::New => "+ New connection".into(),
                Line::Try => "? Try a command, to see what it would suggest".into(),
                Line::From => format!("↺ Made from {}. Enter: {}", self.from().to_lowercase(), if self.history { "only the template" } else { "add your history" }),
                Line::Open(i) => {
                    let g = &self.groups[*i];
                    if !searching && g.section() != section {
                        section = g.section();
                        out.extend([String::new(), paint("2", section)]);
                    }
                    // The likeliest one.
                    // In a search, the one that was found.
                    let sure = self.hit(g).map(|i| &g.options[i]).or(g.options.iter().find(|o| o.first));
                    let then = sure.or(g.options.iter().max_by_key(|o| o.score)).map_or("", |o| &o.then);
                    let (when, room) = (pad(&g.when, left), w.saturating_sub(left + 7));
                    let then = if sure.is_some() { fit(then, room) } else { format!("{}  (never)", fit(then, room.saturating_sub(9))) };
                    match (on, sure) {
                        (true, _) => format!("{when}  →  {then}"),
                        (_, Some(_)) => format!("{when}  {}  {then}", paint("2", "→")),
                        _ => format!("{when}  {}", paint("2", &format!("→  {then}"))),
                    }
                }
            };
            if on {
                line = out.len();
                out.push(paint("1", &format!("› {}", fit(&row, w - 2))));
            } else {
                out.push(format!("  {}", if matches!(l, Line::Open(_)) { row } else { fit(&row, w - 2) }));
            }
        }
        (out, line, if searching { "↑↓ move   enter open   esc clear the search" } else { "↑↓ move   enter open   type to search   tab settings   esc close" })
    }

    /// Everything that can follow one command.
    fn draw_group(&self, g: &Group, w: usize) -> (Vec<String>, usize, &'static str) {
        let mut out = vec![format!("After  {}", paint("1", &fit(&g.when, w - 7))), paint("2", &fit("how likely each one is, in percent. The likeliest that fits what you type is suggested", w)), String::new()];
        let left = g.options.iter().map(|o| util::len(&o.then)).max().unwrap_or(0).max(20).min(w.saturating_sub(28).max(10));
        for (n, o) in g.options.iter().enumerate() {
            let on = n == self.opt;
            let bar = "█".repeat(((o.score + 9) / 10) as usize);
            let mark = if on { "›" } else { " " };
            let row = fit(&format!("{mark} {}  {bar:<10} {:>3}", pad(&o.then, left), o.score), w);
            let tag = if o.first { "first" } else if o.score == 0 { "never" } else { "" };
            let tag = if util::len(&row) + 2 + util::len(tag) > w { "" } else { tag };
            out.push(format!("{}{}{tag}", if on { paint("1", &row) } else { row }, if tag.is_empty() { "" } else { "  " }));
        }
        for (n, text) in ["+ Another suggestion", "- Remove all of these"].iter().enumerate().take(1 + !g.options.is_empty() as usize) {
            out.push(if self.opt == g.options.len() + n { paint("1", &format!("› {text}")) } else { format!("  {text}") });
        }
        let about = self.selected().map_or(String::new(), |o| match o.kind.as_str() {
            "yours" => "You set this. What you do from now on still moves it".into(),
            "learned" => format!("Learned: you did this {} times", o.count),
            _ if o.count > 0 => format!("From the template. You did this {} times", o.count),
            _ => "From the template. What you do moves it".into(),
        });
        out.extend([String::new(), paint("2", &fit(&about, w))]);
        let keys = match self.selected() {
            None => "↑↓ move   enter choose   esc back",
            Some(_) => "↑↓ move   ←→ score   0 never   backspace remove   enter edit   esc back",
        };
        (out, 3 + self.opt, keys)
    }

    fn draw_form(&self, f: &Form, w: usize) -> (Vec<String>, usize, &'static str) {
        let name = f.fields.iter().map(|x| util::len(x.label)).max().unwrap_or(0);
        let mut out = vec![paint("1", f.title), String::new()];
        for (i, x) in f.fields.iter().enumerate() {
            let on = i == f.on;
            let label = format!("{} {}", if on { "›" } else { " " }, pad(x.label, name));
            out.push(format!("{}  {}", if on { paint("1", &label) } else { label }, x.show(on, w.saturating_sub(name + 5))));
        }
        out.push(String::new());
        let keys = match f.what {
            What::Link(_) => {
                let v: Vec<String> = f.fields.iter().map(Field::get).collect();
                if !v[0].is_empty() && !v[1].is_empty() {
                    out.push(match links::validate(&json!(v[0]), &json!(v[1]), &json!(1)) {
                        Err(e) => paint("31", &fit(&e.0, w)),
                        Ok(_) if v[3].is_empty() => String::new(),
                        Ok((when, then, _)) => match links::suggest(&when, &then, &v[3], &mut || Some("update readme".into())) {
                            Some(s) => format!("Suggests  {}", paint("1", &fit(&s, w.saturating_sub(10)))),
                            None => "The example doesn't match, so nothing is suggested".into(),
                        },
                    });
                    out.push(String::new());
                }
                let help = [("{a}", "one argument, with any name"), ("{user}/{repo}", "parts of one argument"), ("{files...}", "one or more arguments"),
                    ("...", "anything or nothing, only in the first"), ("{message}", "a commit message, only in the second"), ("{{a}}", "a literal {a}")];
                out.extend(help.iter().map(|(a, b)| paint("2", &fit(&format!("{a:<15}{b}"), w))));
                "↑↓ move   enter save   esc back"
            }
            What::Try => {
                out.extend(f.found.iter().map(|s| fit(s, w)));
                "↑↓ move   enter try   esc back"
            }
            What::Export => "enter export   esc back",
            What::Import => "enter import   esc back",
            What::Ai(_) => "↑↓ move   enter use it   esc back",
        };
        (out, f.on + 2, keys)
    }
}

// ------------------------------------------------------------------ terminal
/// The whole window, without echo, until this is dropped.
struct Screen {
    before: libc::termios,
    drawn: (usize, usize, Vec<String>),
    typed: Vec<u8>,
}

impl Screen {
    fn open() -> std::io::Result<Screen> {
        unsafe {
            let mut t: libc::termios = std::mem::zeroed();
            if libc::tcgetattr(0, &mut t) != 0 {
                return Err(std::io::Error::last_os_error());
            }
            let before = t;
            libc::cfmakeraw(&mut t);
            if libc::tcsetattr(0, libc::TCSAFLUSH, &t) != 0 {
                return Err(std::io::Error::last_os_error());
            }
            let s = Screen { before, drawn: Default::default(), typed: vec![] };
            s.put("\x1b[?1049h\x1b[?25l\x1b[?7l"); // its own page, no cursor, no wrapping
            Ok(s)
        }
    }

    fn put(&self, s: &str) {
        let mut o = std::io::stdout().lock();
        let _ = o.write_all(s.as_bytes()).and_then(|_| o.flush());
    }

    fn show(&mut self, app: &App) {
        let mut z: libc::winsize = unsafe { std::mem::zeroed() };
        unsafe { libc::ioctl(1, libc::TIOCGWINSZ, &mut z) };
        let (w, h) = if z.ws_col == 0 || z.ws_row == 0 { (80, 24) } else { (z.ws_col as usize, z.ws_row as usize) };
        let now = (w, h, app.draw(w, h));
        if now != self.drawn {
            let lines: Vec<_> = now.2.iter().map(|l| format!("{l}\x1b[K")).collect();
            self.put(&format!("\x1b[?2026h\x1b[H{}\x1b[J\x1b[?2026l", lines.join("\r\n")));
            self.drawn = now;
        }
    }

    /// Wait for input. False if there is none in time.
    fn wait(&self, ms: i32) -> bool {
        let mut p = libc::pollfd { fd: 0, events: libc::POLLIN, revents: 0 };
        unsafe { libc::poll(&mut p, 1, ms) > 0 }
    }

    /// None when nothing was pressed for a while.
    fn key(&mut self) -> std::io::Result<Option<Key>> {
        loop {
            // The rest of an arrow or a letter comes right after its first byte. If not, it was Esc.
            while self.typed.is_empty() || (parse(&self.typed).is_none() && self.wait(40)) {
                if self.typed.is_empty() && !self.wait(400) {
                    return Ok(None);
                }
                let mut b = [0; 256];
                let n = std::io::stdin().lock().read(&mut b)?;
                if n == 0 {
                    return Ok(Some(Key::Quit)); // the terminal is gone
                }
                self.typed.extend(&b[..n]);
            }
            let (n, k) = parse(&self.typed).unwrap_or((1, (self.typed[0] == 27).then_some(Key::Esc)));
            self.typed.drain(..n);
            if k.is_some() {
                return Ok(k);
            }
        }
    }
}

impl Drop for Screen {
    fn drop(&mut self) {
        self.put("\x1b[?7h\x1b[?25h\x1b[?1049l");
        unsafe { libc::tcsetattr(0, libc::TCSAFLUSH, &self.before) };
    }
}

/// The first key in these bytes and how many it took. None if there may be more to come.
fn parse(b: &[u8]) -> Option<(usize, Option<Key>)> {
    let one = |k| Some((1, Some(k)));
    match b[0] {
        27 => match b.get(1)? {
            b'[' | b'O' => {
                let end = b[2..].iter().position(|c| (0x40..=0x7e).contains(c))? + 2;
                let k = match (b[end], &b[2..end]) {
                    (b'A', _) => Some(Key::Up),
                    (b'B', _) => Some(Key::Down),
                    (b'C', _) => Some(Key::Right),
                    (b'D', _) => Some(Key::Left),
                    (b'H', _) | (b'~', b"1" | b"7") => Some(Key::Home),
                    (b'F', _) | (b'~', b"4" | b"8") => Some(Key::End),
                    (b'Z', _) => Some(Key::BackTab),
                    (b'~', b"3") => Some(Key::Delete),
                    (b'~', b"5") => Some(Key::PageUp),
                    (b'~', b"6") => Some(Key::PageDown),
                    _ => None,
                };
                Some((end + 1, k))
            }
            27 => one(Key::Esc),
            _ => Some((2, None)), // Alt and a key
        },
        b'\r' | b'\n' => one(Key::Enter),
        b'\t' => one(Key::Tab),
        8 | 127 => one(Key::Back),
        1 => one(Key::Home),
        3 | 4 => one(Key::Quit),
        5 => one(Key::End),
        21 => one(Key::Clear),
        c if c < 32 => Some((1, None)),
        c => {
            let n = match c { 0..=127 => 1, 0xc0..=0xdf => 2, 0xe0..=0xef => 3, 0xf0..=0xf7 => 4, _ => return Some((1, None)) };
            let k = std::str::from_utf8(b.get(..n)?).ok().and_then(|s| s.chars().next()).filter(|c| !c.is_control());
            Some((n, k.map(Key::Char)))
        }
    }
}

pub fn run(mut app: App) -> std::io::Result<()> {
    let mut s = Screen::open()?;
    loop {
        s.show(&app);
        if app.work() {
            continue;
        }
        match s.key()? {
            None => app.settle(),
            Some(k) if app.key(k) => {}
            Some(_) => break,
        }
    }
    drop(s);
    if app.stale {
        (app.reload)();
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::Cfg;
    use crate::engine::Engine;
    use crate::store::{Event, Store};
    use crate::testing::{fake_server, Dir};
    use std::cell::Cell;
    use std::rc::Rc;

    fn app(d: &Dir, tab: Tab) -> (App, Rc<Cell<u32>>) {
        d.home().ensure();
        let ev = |ts: f64, c: &str| Event { ts, session: "s".into(), cmd: c.into(), exit: Some(0), source: "live".into(), ..Default::default() };
        let t = util::now() - 100.0;
        Store::open(&d.home().db()).unwrap().add_many(&[ev(t, "mkdir aa"), ev(t + 1.0, "cd aa"), ev(t + 2.0, "mkdir bb"), ev(t + 3.0, "cd bb")]).unwrap();
        let eng = Engine::open(d.home(), Cfg::of(&d.home().load()), false).unwrap();
        let reloads = Rc::new(Cell::new(0));
        let r = reloads.clone();
        (App::new(d.home(), tab, Box::new(move |q| Some(eng.query(q))), Box::new(move || r.set(r.get() + 1)), Box::new(|| ())).unwrap(), reloads)
    }

    fn plain(a: &App, w: usize, h: usize) -> String {
        let re = regex::Regex::new("\x1b\\[[0-9;]*m").unwrap();
        re.replace_all(&a.draw(w, h).join("\n"), "").into_owned()
    }

    fn press(a: &mut App, keys: &[Key]) {
        for k in keys {
            assert!(a.key(*k));
        }
    }

    fn write(a: &mut App, s: &str) {
        s.chars().for_each(|c| press(a, &[Key::Char(c)]));
    }

    #[test]
    fn changes_settings() {
        let d = Dir::new();
        let (mut a, reloads) = app(&d, Tab::Settings);
        assert!(plain(&a, 90, 40).contains("› Options to choose from") && plain(&a, 90, 40).contains("‹ 5 ›"));
        press(&mut a, &[Key::Right, Key::Right]);
        let cfg = || Cfg::of(&d.home().load());
        assert!(cfg().count == 7 && reloads.get() == 0); // saved at once, the daemon hears later
        a.settle();
        a.settle();
        assert_eq!(reloads.get(), 1);
        press(&mut a, &[Key::Right; 5]);
        assert_eq!(cfg().count, 9);
        press(&mut a, &[Key::Down, Key::Right, Key::Right]);
        assert_eq!(cfg().keep, 7);
        press(&mut a, &[Key::Right; 5]);
        assert_eq!(cfg().keep, 10);
        press(&mut a, &[Key::Left; 9]);
        assert_eq!(cfg().keep, 3);
        press(&mut a, &[Key::Down, Key::Enter]);
        assert!(cfg().always);
        press(&mut a, &[Key::Enter]); // around
        assert!(!cfg().always);
        press(&mut a, &[Key::Down, Key::Down, Key::Right]);
        assert_eq!(cfg().dismiss, "left-left");
        press(&mut a, &[Key::Down, Key::Char(' ')]);
        assert!(!cfg().all_tabs);
        assert!(!a.key(Key::Char('q')) && !a.key(Key::Esc) && !a.key(Key::Quit));
    }

    #[test]
    fn changes_connections() {
        let d = Dir::new();
        let (mut a, _) = app(&d, Tab::Connections);
        let mine = || Links::open(&d.home().links()).items;
        let text = plain(&a, 100, 60);
        assert!(text.contains("Learned from you") && text.contains("From the template") && !text.contains("Yours"), "{text}");
        press(&mut a, &[Key::Enter]); // the first line makes a new one
        write(&mut a, "mkdir {a}");
        press(&mut a, &[Key::Enter]);
        write(&mut a, "ls {b}");
        press(&mut a, &[Key::Enter]);
        assert!(mine().is_empty() && plain(&a, 100, 40).contains("{b} is used"));
        press(&mut a, &[Key::Clear]);
        write(&mut a, "ls {a}");
        press(&mut a, &[Key::Down, Key::Down]);
        write(&mut a, "mkdir q");
        assert!(plain(&a, 100, 40).contains("Suggests  ls q"));
        press(&mut a, &[Key::Up, Key::Clear]);
        write(&mut a, "x");
        press(&mut a, &[Key::Enter]);
        assert!(plain(&a, 100, 40).contains("0 to 100"));
        press(&mut a, &[Key::Back]);
        write(&mut a, "85");
        press(&mut a, &[Key::Enter]);
        assert_eq!((mine()[0].then.as_str(), mine()[0].score), ("ls {a}", 85));
        assert_eq!(a.selected().unwrap().then, "ls {a}"); // its command is open, and it's selected
        assert!(plain(&a, 100, 40).contains("After  mkdir {a}"));
        let sum = |a: &App| a.groups[a.open.unwrap()].options.iter().map(|o| o.score).sum::<i64>();
        assert_eq!((a.selected().unwrap().score, sum(&a)), (85, 100));
        press(&mut a, &[Key::Right, Key::Right]);
        assert!(mine()[0].score == 95 && (99..=101).contains(&sum(&a)));
        let place = a.opt;
        a.settle();
        assert!(a.selected().unwrap().first && a.opt == place && sum(&a) == 100);
        press(&mut a, &[Key::Char('0')]);
        a.settle();
        assert!(mine()[0].score == 0 && a.selected().unwrap().then == "ls {a}" && a.opt == place); // nothing jumps
        assert!(plain(&a, 100, 40).contains("never"));
        press(&mut a, &[Key::Back]);
        assert!(mine().is_empty() && a.open.is_some() && !plain(&a, 100, 40).contains("ls {a}  "));
        // Changing one that was learned makes it yours.
        press(&mut a, &[Key::Home, Key::Left]);
        assert_eq!((mine().len(), mine()[0].when.as_str(), mine()[0].then.as_str()), (1, "mkdir {a}", "cd {a}"));
        press(&mut a, &[Key::End, Key::Up, Key::Enter]); // this line adds another
        assert!(plain(&a, 100, 40).contains("Another suggestion") && matches!(&a.view, View::Form(f) if f.fields[0].get() == "mkdir {a}" && f.on == 1));
        press(&mut a, &[Key::Esc, Key::Esc]);
        a.settle();
        assert!(a.open.is_none() && plain(&a, 100, 40).contains("Yours"));
    }

    #[test]
    fn removes_connections() {
        let d = Dir::new();
        let (mut a, _) = app(&d, Tab::Connections);
        let open = |a: &mut App, when: &str| {
            press(a, &[Key::Clear]);
            write(a, when);
            press(a, &[Key::Enter]);
        };
        // A built-in one, the only one there: it stays open to undo that.
        open(&mut a, "git init");
        assert!(plain(&a, 100, 40).contains("git add ."));
        press(&mut a, &[Key::Back]);
        let text = plain(&a, 100, 40);
        assert!(text.contains("Press u to undo") && text.contains("After  git init") && !text.contains("Remove all"), "{text}");
        a.settle();
        press(&mut a, &[Key::Char('u')]);
        assert!(plain(&a, 100, 40).contains("It's back") && a.selected().unwrap().then == "git add .");
        press(&mut a, &[Key::Back, Key::Esc]);
        assert!(!a.groups.iter().any(|g| g.when == "git init"));
        // Everything after a command, learned or not.
        open(&mut a, "mkdir photos");
        press(&mut a, &[Key::End, Key::Enter]);
        assert!(plain(&a, 100, 40).contains("Remove everything after"));
        press(&mut a, &[Key::Char('n')]);
        assert!(a.open.is_some());
        press(&mut a, &[Key::End, Key::Enter, Key::Char('y')]);
        assert!(a.open.is_none() && !a.groups.iter().any(|g| g.when.starts_with("mkdir")));
    }

    #[test]
    fn finds_connections() {
        let d = Dir::new();
        let (mut a, _) = app(&d, Tab::Connections);
        let first = |a: &App| match a.lines()[0] {
            Line::Open(i) => a.groups[i].when.clone(),
            _ => String::new(),
        };
        write(&mut a, "git add");
        assert_eq!(first(&a), "git add ...");
        press(&mut a, &[Key::Clear]);
        write(&mut a, "mkdir photos"); // a real command, not a template
        assert_eq!(first(&a), "mkdir {a}");
        press(&mut a, &[Key::Enter]);
        assert!(a.open.is_some() && plain(&a, 100, 40).contains("cd {a}"));
        press(&mut a, &[Key::Esc]);
        assert_eq!(a.search.get(), "mkdir photos"); // back to where you were
        press(&mut a, &[Key::Clear]);
        write(&mut a, "commit add"); // the words can be anywhere
        assert_eq!(first(&a), "git add ...");
        press(&mut a, &[Key::Clear]);
        write(&mut a, "add status"); // shows the suggestion that matched, and opens on it
        assert!(plain(&a, 100, 40).contains("→  git status"));
        press(&mut a, &[Key::Enter]);
        assert_eq!(a.selected().unwrap().then, "git status");
        press(&mut a, &[Key::Esc, Key::Clear]);
        write(&mut a, "qqq");
        assert!(a.lines() == [Line::New] && plain(&a, 100, 40).contains("New connection after  qqq"));
        press(&mut a, &[Key::Enter]);
        assert!(matches!(&a.view, View::Form(f) if f.fields[0].get() == "qqq" && f.on == 1));
        press(&mut a, &[Key::Esc, Key::Esc]);
        assert!(a.search.text.is_empty());
        press(&mut a, &[Key::Down, Key::Enter]);
        write(&mut a, "mkdir zz");
        press(&mut a, &[Key::Enter]);
        assert!(plain(&a, 100, 40).contains("cd zz"));
        press(&mut a, &[Key::Esc]);
        assert!(!a.key(Key::Esc));
        // From the settings too.
        a.go(Tab::Settings);
        a.at = App::rows().iter().position(|r| *r == Row::Links).unwrap();
        assert!(plain(&a, 100, 40).contains("Connections"));
        press(&mut a, &[Key::Enter]);
        assert!(a.tab == Tab::Connections);
    }

    #[test]
    fn a_broken_file_is_left_alone() {
        let d = Dir::new();
        std::fs::write(d.home().links(), "[oops").unwrap();
        let (mut a, _) = app(&d, Tab::Connections);
        assert!(plain(&a, 100, 40).contains("connections.json"));
        press(&mut a, &[Key::Down, Key::Down, Key::Down, Key::Enter, Key::Right]);
        assert!(plain(&a, 100, 40).contains("Fix the file first"));
        assert_eq!(std::fs::read_to_string(d.home().links()).unwrap(), "[oops");
    }

    #[test]
    fn switches_history_and_moves_connections() {
        let d = Dir::new();
        let (mut a, reloads) = app(&d, Tab::Settings);
        // Something was read from the shell's history already, so that it isn't looked for here.
        let old = Event { ts: 5.0, session: "i".into(), cmd: "ls".into(), source: "import".into(), ..Default::default() };
        Store::open(&d.home().db()).unwrap().add_many(&[old]).unwrap();
        let go = |a: &mut App, r: Row| {
            a.at = App::rows().iter().position(|x| *x == r).unwrap();
            press(a, &[Key::Enter]);
        };
        assert!(plain(&a, 100, 40).contains("What it knows") && plain(&a, 100, 40).contains("The template and your history"));
        go(&mut a, Row::From);
        assert!(plain(&a, 100, 40).contains("Working it out") && a.work() && plain(&a, 100, 40).contains("‹ The template ›"));
        assert!(!know::uses_history(&d.home()) && reloads.get() == 1);
        // And back, from the list of connections.
        a.go(Tab::Connections);
        assert!(plain(&a, 100, 40).contains("Made from the template. Enter: add your history"));
        press(&mut a, &[Key::Down, Key::Down, Key::Enter]);
        assert!(a.work() && know::uses_history(&d.home()) && plain(&a, 100, 40).contains("Enter: only the template"));
        a.go(Tab::Settings);

        Links::open(&d.home().links()).put(&json!("zip {a}"), &json!("unzip {a}"), &json!(70), None).unwrap();
        let file = d.path().join("c.json");
        let fill = |a: &mut App| {
            assert!(plain(a, 100, 40).contains("~/foreshell-connections.json"));
            press(a, &[Key::Clear]);
            write(a, file.to_str().unwrap());
            press(a, &[Key::Enter]);
        };
        go(&mut a, Row::Export);
        fill(&mut a);
        assert!(plain(&a, 100, 40).contains("Exported 1 of your own") && file.exists());
        let mine = || Links::open(&d.home().links());
        mine().remove("zip {a}", "unzip {a}").unwrap();
        go(&mut a, Row::Import);
        fill(&mut a);
        assert!(plain(&a, 100, 40).contains("Imported 1 of your own") && mine().items.len() == 1 && reloads.get() == 3);
        go(&mut a, Row::Import);
        press(&mut a, &[Key::Clear, Key::Enter]);
        assert!(plain(&a, 100, 40).contains("Which file?"));
    }

    #[test]
    fn chooses_the_ai() {
        let (d, srv) = (Dir::new(), fake_server());
        let (mut a, _) = app(&d, Tab::Settings);
        let ai = App::rows().iter().position(|r| *r == Row::Ai).unwrap();
        let llm = || Cfg::of(&d.home().load()).llm;
        let server = |a: &mut App, url: &str| {
            a.at = ai;
            press(a, &[Key::Enter, Key::Up, Key::Up, Key::Up, Key::Up, Key::Down, Key::Down, Key::Enter]);
            press(a, &[Key::Enter]);
            press(a, &[Key::Clear]);
            write(a, url);
            press(a, &[Key::Enter]);
        };
        server(&mut a, "https://ai.example.com/v1");
        assert!(plain(&a, 60, 30).contains("not on this computer") && !a.work() && !d.home().config().exists());
        press(&mut a, &[Key::Enter]); // only y is yes
        assert!(!a.work() && !d.home().config().exists());
        server(&mut a, &srv.url);
        assert!(plain(&a, 90, 30).contains("Trying it") && a.work() && plain(&a, 90, 30).contains("It works"));
        assert_eq!(llm().url.unwrap(), srv.url);
        *util::lock(&srv.status) = 500;
        a.at = ai;
        press(&mut a, &[Key::Enter, Key::Enter, Key::Enter]);
        assert!(a.work() && matches!(a.note, Note::Bad(_)) && matches!(a.view, View::Form(_)));
        press(&mut a, &[Key::Esc, Key::Enter, Key::Down, Key::Down, Key::Enter]);
        assert!(!llm().enabled);
    }

    #[test]
    fn fits_any_window() {
        let d = Dir::new();
        let (mut a, _) = app(&d, Tab::Connections);
        Links::open(&d.home().links()).put(&json!("mkdir {a}"), &json!("echo \u{1b}[31m"), &json!(99), None).unwrap();
        a.build();
        let views: [&[Key]; 8] = [&[], &[Key::End], &[Key::Enter], &[Key::End], &[Key::Esc, Key::Home, Key::Enter], &[Key::Esc, Key::Char('m')], &[Key::Tab], &[Key::End]];
        for keys in views {
            press(&mut a, keys);
            for (w, h) in [(1, 1), (30, 8), (80, 24), (200, 60)] {
                let text = plain(&a, w, h);
                assert!(text.lines().count() <= h && !text.contains('\x1b'));
                assert!(w < 30 || text.lines().all(|l| util::len(l) <= w), "{w}x{h}\n{text}");
                assert!(h < 24 || text.contains('›'), "{w}x{h}\n{text}");
            }
        }
    }

    #[test]
    fn reads_keys() {
        let all = |b: &[u8]| {
            let (mut b, mut out) = (b.to_vec(), vec![]);
            while !b.is_empty() {
                let (n, k) = parse(&b).unwrap_or((1, Some(Key::Esc)));
                b.drain(..n);
                out.extend(k);
            }
            out
        };
        assert_eq!(all(b"\x1b[A\x1bOB\x1b[1;5C\x1b[3~q\r"), [Key::Up, Key::Down, Key::Right, Key::Delete, Key::Char('q'), Key::Enter]);
        assert_eq!(all("é→\x7f\x1b".as_bytes()), [Key::Char('é'), Key::Char('→'), Key::Back, Key::Esc]);
        assert_eq!(all(b"\x1b\x1b[Dx\x1bf\xffy"), [Key::Esc, Key::Left, Key::Char('x'), Key::Char('y')]);
        assert!(parse(b"\x1b").is_none() && parse(b"\x1b[1").is_none() && parse(&"é".as_bytes()[..1]).is_none());
    }
}
