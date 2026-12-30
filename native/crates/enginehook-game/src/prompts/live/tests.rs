// VINT, 2026-12-30. Check fixed and live controller glyphs across all distinct button families.
//! The script of the live icons is run here, by the few instructions it has:
//! no other program that runs it can be asked in a test.

use std::cell::RefCell;
use std::collections::HashMap;
use std::sync::atomic::{AtomicU32, Ordering};

use enginehook_formats::gfx::Movie;
use enginehook_keys::bindings::NO_PICTURE;
use enginehook_keys::controls::PadControl;

use super::super::Style;
use super::super::fixtures::{icon_movie, known_icons};
use super::super::playstation::tests::{square, title_like};
use super::super::shown::{Pictures, Shown};
use super::*;

const DO_ABC: u16 = 82;

struct Reader<'a>(&'a [u8]);

impl Reader<'_> {
    fn byte(&mut self) -> u8 {
        let byte = self.0[0];
        self.0 = &self.0[1..];
        byte
    }

    fn take(&mut self, count: usize) -> Vec<u8> {
        let (taken, rest) = self.0.split_at(count);
        self.0 = rest;
        taken.to_vec()
    }

    fn number(&mut self) -> usize {
        let (mut value, mut shift) = (0, 0);
        loop {
            let byte = self.byte();
            value |= usize::from(byte & 0x7F) << shift;
            shift += 7;
            if byte & 0x80 == 0 {
                return value;
            }
        }
    }

    fn list<T>(&mut self, implied: usize, mut one: impl FnMut(&mut Self) -> T) -> Vec<T> {
        let count = self.number().saturating_sub(implied);
        (0..count).map(|_| one(self)).collect()
    }
}

#[derive(Default)]
struct Code {
    stack: usize,
    locals: usize,
    bytes: Vec<u8>,
}

struct Class {
    base: String,
    constructor: usize,
    methods: HashMap<String, usize>,
}

#[derive(Default)]
struct Program {
    strings: Vec<String>,
    names: Vec<String>,
    classes: HashMap<String, Class>,
    code: HashMap<usize, Code>,
}

/// Reads what [`Abc::do_abc`] writes.
fn program(body: &[u8]) -> Program {
    let mut r = Reader(&body[9..]);
    assert_eq!(r.take(3), [0; 3], "no numbers");
    let mut strings = vec![String::new()];
    strings.extend(r.list(1, |r| {
        let len = r.number();
        String::from_utf8(r.take(len)).unwrap()
    }));
    let mut packages = vec![0];
    packages.extend(r.list(1, |r| (r.byte(), r.number()).1));
    assert_eq!(r.number(), 0);
    let mut names = vec![String::new()];
    names.extend(r.list(1, |r| {
        let (_, package, name) = (r.byte(), r.number(), r.number());
        let (package, name) = (&strings[packages[package]], &strings[name]);
        if package.is_empty() { name.clone() } else { format!("{package}.{name}") }
    }));
    r.list(0, |r| {
        let parameters = r.number();
        r.take(parameters + 3);
    });
    assert_eq!(r.number(), 0);
    let count = r.number();
    let mut classes = HashMap::new();
    for _ in 0..count {
        let (name, base) = (r.number(), r.number());
        assert_eq!(r.take(2), [1, 0]);
        let constructor = r.number();
        let mut methods = HashMap::new();
        r.list(0, |r| {
            let (name, kind) = (r.number(), r.byte());
            if kind == 0 {
                r.take(3);
            } else {
                r.number();
                methods.insert(names[name].clone(), r.number());
            }
        });
        classes.insert(names[name].clone(), Class { base: names[base].clone(), constructor, methods });
    }
    for _ in 0..count {
        r.number();
        r.byte();
    }
    r.list(0, |r| {
        for _ in 0..6 {
            r.number();
        }
    });
    let code = r.list(0, |r| {
        let method = r.number();
        let (stack, locals) = (r.number(), r.number());
        r.number();
        r.number();
        let len = r.number();
        let bytes = r.take(len);
        assert_eq!(r.take(2), [0, 0]);
        (method, Code { stack, locals, bytes })
    });
    assert!(r.0.is_empty());
    Program { strings, names, classes, code: code.into_iter().collect() }
}

#[derive(Clone, Debug, PartialEq)]
enum Value {
    Nothing,
    Bool(bool),
    Number(f64),
    Text(String),
    Class(String),
    Object(usize),
    Method(usize, String),
    Domain,
}

#[derive(Default)]
struct Object {
    class: String,
    own: HashMap<String, Value>,
    children: Vec<usize>,
    each_frame: Option<Value>,
}

/// The title's side: it has the program's classes and the lookup hook.
struct Player<'a> {
    program: Program,
    shown: &'a Shown,
    objects: RefCell<Vec<Object>>,
    lookups: RefCell<usize>,
}

impl Player<'_> {
    fn definition(&self, name: &str) -> Value {
        self.meant(name, Meant::Now)
    }

    fn meant(&self, name: &str, meant: Meant) -> Value {
        *self.lookups.borrow_mut() += 1;
        let name = self.shown.answer(name.as_bytes(), meant).map_or(name, |n| std::str::from_utf8(n).unwrap());
        // Its own classes are not in the program, which only adds to them.
        assert!(self.program.classes.contains_key(name) || name.starts_with(TITLES_OWN), "{name} is no class");
        Value::Class(name.to_owned())
    }

    fn new_object(&self, class: &str, arguments: Vec<Value>) -> usize {
        let at = self.objects.borrow().len();
        self.objects.borrow_mut().push(Object { class: class.to_owned(), ..Object::default() });
        self.build(class, at, arguments);
        at
    }

    fn build(&self, class: &str, this: usize, arguments: Vec<Value>) {
        if let Some(class) = self.program.classes.get(class) {
            self.run(class.constructor, &class.base, this, arguments);
        }
    }

    fn method(&self, this: usize, name: &str) -> Option<(usize, &str)> {
        let mut class = self.objects.borrow()[this].class.clone();
        loop {
            let found = self.program.classes.get(&class)?;
            if let Some(&method) = found.methods.get(name) {
                return Some((method, &found.base));
            }
            class = found.base.clone();
        }
    }

    fn call(&self, this: &Value, name: &str, arguments: Vec<Value>) -> Value {
        if (this, name) == (&Value::Domain, "getDefinition") {
            let [Value::Text(name)] = &arguments[..] else { panic!("{arguments:?}") };
            return self.definition(name);
        }
        let Value::Object(this) = *this else { panic!("{name} of {this:?}") };
        match (name, &arguments[..]) {
            ("addChild", [Value::Object(child)]) => self.objects.borrow_mut()[this].children.push(*child),
            ("removeChildAt", [Value::Number(at)]) => {
                let child = self.objects.borrow_mut()[this].children.remove(*at as usize);
                return Value::Object(child);
            }
            ("addEventListener", [Value::Text(event), call, Value::Bool(false), Value::Number(0.0), Value::Bool(true)]) => {
                assert_eq!(event, "enterFrame");
                self.objects.borrow_mut()[this].each_frame = Some(call.clone());
            }
            _ => {
                let (method, base) = self.method(this, name).unwrap_or_else(|| panic!("{name}({arguments:?})"));
                self.run(method, base, this, arguments);
            }
        }
        Value::Nothing
    }

    fn run(&self, method: usize, base: &str, this: usize, arguments: Vec<Value>) {
        let code = &self.program.code[&method];
        let mut locals = vec![Value::Object(this)];
        locals.extend(arguments);
        locals.resize(code.locals, Value::Nothing);
        let mut stack: Vec<Value> = Vec::new();
        let mut r = Reader(&code.bytes);
        loop {
            assert!(stack.len() <= code.stack);
            let op = r.byte();
            let name = |r: &mut Reader| self.program.names[r.number()].clone();
            let mut pop = || stack.pop().expect("a value");
            let pushed = match op {
                0xD0..=0xD3 => locals[usize::from(op - 0xD0)].clone(),
                0xD4..=0xD7 => {
                    locals[usize::from(op - 0xD4)] = pop();
                    continue;
                }
                0x30 => {
                    pop();
                    continue;
                }
                0x20 => Value::Nothing,
                0x24 => Value::Number(f64::from(r.byte())),
                0x26 | 0x27 => Value::Bool(op == 0x26),
                0x2C => Value::Text(self.program.strings[r.number()].clone()),
                0xA0 => match (pop(), pop()) {
                    (Value::Text(b), Value::Text(a)) => Value::Text(a + &b),
                    other => panic!("{other:?}"),
                },
                0xA3 => match (pop(), pop()) {
                    (Value::Number(b), Value::Number(a)) => Value::Number(a / b),
                    other => panic!("{other:?}"),
                },
                0xAC => Value::Bool(pop() == pop()),
                0x12 => {
                    let step = r.take(3);
                    if pop() == Value::Bool(false) {
                        r.take(usize::from(step[0]));
                    }
                    continue;
                }
                0x47 => {
                    assert!(stack.is_empty(), "{stack:?}");
                    return;
                }
                0x60 => Value::Class(name(&mut r)),
                0x66 => match (name(&mut r), pop()) {
                    (name, Value::Class(_)) if name == "currentDomain" => Value::Domain,
                    (name, Value::Object(of)) if self.method(of, &name).is_some() => Value::Method(of, name),
                    (name, Value::Object(of)) => self.objects.borrow()[of].own.get(&name).cloned().unwrap_or(Value::Nothing),
                    other => panic!("{other:?}"),
                },
                0x61 => {
                    let (name, value, Value::Object(of)) = (name(&mut r), pop(), pop()) else { panic!() };
                    self.objects.borrow_mut()[of].own.insert(name, value);
                    continue;
                }
                0x42 | 0x49 | 0x46 | 0x4F => {
                    let name = if op & 0xF0 == 0x40 && matches!(op, 0x46 | 0x4F) { name(&mut r) } else { String::new() };
                    let mut arguments: Vec<Value> = (0..r.number()).map(|_| pop()).collect();
                    arguments.reverse();
                    match (op, pop()) {
                        (0x42, Value::Class(class)) => Value::Object(self.new_object(&class, arguments)),
                        (0x49, Value::Object(this)) => {
                            self.build(base, this, arguments);
                            continue;
                        }
                        (0x46, on) => self.call(&on, &name, arguments),
                        (0x4F, on) => {
                            self.call(&on, &name, arguments);
                            continue;
                        }
                        other => panic!("{other:?}"),
                    }
                }
                _ => panic!("instruction {op:#x}"),
            };
            stack.push(pushed);
        }
    }

    /// What the title does for a prompt.
    fn prompt(&self, number: u32) -> usize {
        let Value::Class(class) = self.definition(&titles_name(number)) else { unreachable!() };
        self.new_object(&class, Vec::new())
    }

    /// What the title does for a control named in a line of text.
    fn text(&self, number: u32, meant: Meant) -> usize {
        let Value::Class(class) = self.meant(&titles_name(number), meant) else { unreachable!() };
        self.new_object(&class, Vec::new())
    }

    fn next_frame(&self, icon: usize) {
        let Some(Value::Method(on, name)) = self.objects.borrow()[icon].each_frame.clone() else { panic!() };
        self.call(&Value::Object(on), &name, vec![Value::Nothing]);
    }

    /// The class in each place of `icon`.
    fn sees(&self, icon: usize) -> Vec<String> {
        let objects = self.objects.borrow();
        let boxes = &objects[icon].children;
        boxes
            .iter()
            .map(|&one| {
                let [picture] = objects[one].children[..] else { panic!("{:?}", objects[one].children) };
                objects[picture].class.clone()
            })
            .collect()
    }
}

fn script(movie: &[u8]) -> Program {
    let mut at = 8 + (5 + 4 * usize::from(movie[8] >> 3)).div_ceil(8) + 4;
    loop {
        let head = u16::from_le_bytes([movie[at], movie[at + 1]]);
        let len = u32::from_le_bytes(movie[at + 2..at + 6].try_into().unwrap()) as usize;
        assert_eq!(head & 0x3F, 0x3F, "the fixture has long tags only");
        if head >> 6 == DO_ABC {
            return program(&movie[at + 6..at + 6 + len]);
        }
        at += 6 + len;
    }
}

/// 0: the title's own, 1: keys, 2: PlayStation; and the player's keys.
static DEVICE: AtomicU32 = AtomicU32::new(0);
static KEYS: AtomicU32 = AtomicU32::new(0);

const OTHERS: [(Meant, u8); 5] = [
    (Meant::Flying, b'A'),
    (Meant::Riding, b'S'),
    (Meant::OnFoot, b'D'),
    (Meant::SpecialAbility, b'W'),
    (Meant::SpecialAbilityToo, NO_PICTURE),
];

fn keys() -> [Vec<(PadControl, Vec<u8>)>; Meant::ALL.len()] {
    let other = KEYS.load(Ordering::Relaxed) != 0;
    let now = vec![
        (PadControl::X, vec![if other { b'T' } else { b'R' }]),
        (PadControl::LeftStickUp, vec![b'W']),
        (PadControl::LeftStickLeft, vec![b'A']),
        (PadControl::LeftStickDown, vec![b'S']),
        (PadControl::LeftStickRight, vec![if other { b'F' } else { b'D' }]),
    ];
    // X alone, with another key for each kind of control.
    let mut all = Meant::ALL.map(|_| Vec::new());
    for (meant, key) in OTHERS {
        all[meant as usize] = vec![(PadControl::X, vec![key])];
    }
    all[Meant::Now as usize] = now;
    all
}

const PICTURES: Pictures = Pictures {
    pad: PadPictures::Active,
    pick: || match DEVICE.load(Ordering::Relaxed) {
        0 => None,
        1 => Some(Style::KeyCaps),
        _ => Some(Style::PlayStation),
    },
    keys,
    changes: || KEYS.load(Ordering::Relaxed),
};

#[test]
fn an_icon_on_the_screen_follows_the_device_and_the_keys() {
    let made = make(&title_like(), &square, PadPictures::Active).unwrap();
    let shown = Shown::new();
    assert!(shown.use_pictures(PICTURES) && shown.serves(&made.has));
    let player = Player {
        program: script(&made.movie),
        shown: &shown,
        objects: RefCell::default(),
        lookups: RefCell::default(),
    };
    let key = |text: &str| key_name(made.has.labels.iter().position(|l| *l == text).unwrap());
    let nothing = || NOTHING.to_owned();

    let (x, stick, right) = (player.prompt(32), player.prompt(17), player.prompt(26));
    assert_eq!(player.sees(x), [titles_name(32), nothing()]);

    DEVICE.store(1, Ordering::Relaxed);
    for icon in [x, stick, right] {
        player.next_frame(icon);
    }
    assert_eq!(player.sees(x), [CAP.to_owned(), key("R")]);
    assert_eq!(player.sees(stick), [CAP.to_owned(), key("W"), key("A"), key("S"), key("D")]);
    assert_eq!(player.sees(right)[0], titles_name(26), "no key moves it");
    // Side by side, one button has the keys of each kind of control.
    let texts = Meant::ALL.map(|meant| player.text(32, meant));
    assert_eq!([0, 1, 2, 3, 5].map(|n| player.sees(texts[n])[1].clone()), ["R", "A", "S", "D", "W"].map(key));
    assert_eq!(player.sees(texts[6]), [nothing(), nothing()], "the key stands in the first of the two");
    assert_eq!(player.sees(texts[4]), [titles_name(32), nothing()], "no key does it");
    // A whole stick is no picture of one control.
    assert_eq!(player.sees(player.text(17, Meant::SpecialAbility)), player.sees(stick));

    // Nothing changed: one lookup a frame, no new object.
    let (lookups, objects) = (*player.lookups.borrow(), player.objects.borrow().len());
    player.next_frame(x);
    assert_eq!((*player.lookups.borrow(), player.objects.borrow().len()), (lookups + 1, objects));

    KEYS.store(1, Ordering::Relaxed);
    player.next_frame(x);
    player.next_frame(stick);
    assert_eq!(player.sees(x), [CAP.to_owned(), key("T")]);
    player.next_frame(texts[1]);
    assert_eq!(player.sees(texts[1]), [CAP.to_owned(), key("A")]);
    assert_eq!(player.sees(stick)[4], key("F"));

    DEVICE.store(2, Ordering::Relaxed);
    player.next_frame(x);
    player.next_frame(stick);
    assert_eq!(player.sees(x), [pad_name(32), nothing()]);
    player.next_frame(texts[6]);
    assert_eq!(player.sees(texts[6]), [pad_name(32), nothing()], "a pad has both");
    assert_eq!(player.sees(stick)[0], titles_name(17), "that pad has the same stick");
    assert_eq!(player.sees(player.prompt(30)), [pad_name(30), nothing()], "a new prompt at once");

    DEVICE.store(0, Ordering::Relaxed);
    player.next_frame(x);
    assert_eq!(player.sees(x), [titles_name(32), nothing()]);

    // The four keys are at half size in the four corners of the cell.
    let objects = player.objects.borrow();
    let at = |n: usize| {
        let own = &objects[objects[stick].children[n]].own;
        ["x", "y", "scaleX", "scaleY"].map(|name| match own.get(name) {
            Some(Value::Number(value)) => *value,
            _ => f64::NAN,
        })
    };
    assert_eq!([1, 2, 3, 4].map(at), [[6., 6., 0.5, 0.5], [26., 6., 0.5, 0.5], [6., 26., 0.5, 0.5], [26., 26., 0.5, 0.5]]);
    assert!(at(0)[0].is_nan());
}

#[test]
fn the_movie_keeps_everything_of_the_titles_and_adds_the_rest() {
    let original = title_like();
    let made = make(&original, &square, PadPictures::Active).unwrap();
    let (before, after) = (Movie::parse(&original).unwrap(), Movie::parse(&made.movie).unwrap());
    let classes = after.classes().unwrap();
    for class in before.classes().unwrap() {
        assert!(classes.contains(&class));
    }
    for &id in before.shape_counts().keys() {
        assert_eq!(before.shape_body(id), after.shape_body(id));
    }
    let known = super::super::fixtures::known_icons();
    assert_eq!(made.has.live, known.iter().map(|(number, _)| *number).collect::<Vec<_>>());
    assert_eq!(made.has.labels, all_labels());
    assert!(made.has.pad.contains(&30) && !made.has.pad.contains(&17));
    let named = |name: &str| classes.iter().any(|(_, class)| *class == name.as_bytes());
    assert!(named(CAP) && named(MOUSE) && named(&key_name(0)) && named(&middle_name(0)) && named(&pad_name(30)) && !named(&pad_name(17)));

    let without = make(&original, &square, PadPictures::Xbox).unwrap();
    assert!(without.has.pad.is_empty() && without.movie.len() < made.movie.len());
}

#[test]
fn a_key_without_glyphs_has_no_label_and_other_movies_are_refused() {
    let made = make(&title_like(), &|c| if c == 'R' { square(c) } else { None }, PadPictures::Xbox).unwrap();
    assert_eq!(made.has.labels, ["R"]);
    assert_eq!(make(b"GFX", &square, PadPictures::Active).unwrap_err(), Refusal::NotIconMovie);
    // Classes of another package are not looked up under a name we know.
    let elsewhere: Vec<_> = known_icons();
    let mut movie = icon_movie(&elsewhere);
    let package = b"platform_xbsx";
    while let Some(at) = movie.windows(package.len()).position(|w| w == package) {
        movie[at] = b'q';
    }
    assert_eq!(make(&movie, &square, PadPictures::Xbox).unwrap_err(), Refusal::NothingDrawn);
}

#[test]
fn fixed_playstation_replaces_original_art_and_auto_keeps_both_sets() {
    let original = title_like();
    let fixed = make(&original, &square, PadPictures::PlayStation).unwrap();
    let live = make(&original, &square, PadPictures::Active).unwrap();
    let before = Movie::parse(&original).unwrap();
    let after = Movie::parse(&fixed.movie).unwrap();
    assert_eq!(before.classes(), after.classes());
    assert_eq!(fixed.has, Has::default(), "no live class lookup for a fixed layout");
    for (number, shapes) in known_icons() {
        let changed = shapes.into_iter().any(|id| before.shape_body(id) != after.shape_body(id));
        let distinct = matches!(number, 4..=11 | 16 | 25 | 30..=39);
        assert_eq!(changed, distinct, "fixed icon {number}");
        assert_eq!(live.has.pad.contains(&number), distinct, "auto icon {number}");
    }
}
