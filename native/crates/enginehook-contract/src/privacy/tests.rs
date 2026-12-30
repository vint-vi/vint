use std::io::Write;

use super::*;

const B: &str = "\\";

/// `C:\Users\<name><rest>`, put together here so that no such path is in the
/// source.
fn home(name: &str) -> String {
    ["C:", "Users", name].join(B)
}

fn computer() -> String {
    ["DESKTOP", "Q7ZK2LM"].join("-")
}

fn filter(name: &str) -> Filter {
    let mut known = Known::default();
    known.root(&format!("{}\\AppData\\Local\\EngineHook\\cache", home(name)), CACHE);
    known.root(&format!("{}\\AppData\\Local\\EngineHook", home(name)), DATA);
    known.root("D:\\My Games\\Six", GAME);
    known.root("C:\\Windows", WINDOWS);
    known.root(&home(name), USER);
    known.user(name);
    known.computer(&computer());
    Filter::new(&known)
}

fn clean(filter: &Filter, text: &str) -> String {
    String::from_utf8(filter.scrub(text.as_bytes()).into_owned()).expect("text stays text")
}

/// Short, with a space, not ASCII, an ordinary word, no spaces between words,
/// with a dot, all hex digits.
const NAMES: [&str; 9] = ["Bo", "Peter Smith", "José", "Ирина", "game", "李雷", "anna.green", "ada", "ubeda"];

#[test]
fn a_known_folder_becomes_its_token_in_every_spelling() {
    for name in NAMES {
        let f = filter(name);
        let log = format!("{}\\AppData\\Local\\EngineHook\\logs\\a.log", home(name));
        let url = |text: &str, all: bool| -> String {
            text.bytes()
                .map(|b| if b.is_ascii_alphanumeric() || b == b'.' || (!all && b == b'/') { char::from(b).to_string() } else { format!("%{b:02X}") })
                .collect()
        };
        let forward = log.replace('\\', "/");
        let spellings = [
            log.clone(),
            log.to_uppercase(),
            forward.clone(),
            log.replace('\\', "\\\\"),
            format!("{log:?}").trim_matches('"').to_owned(),
            format!("\\\\?\\{log}"),
            format!("\\\\\\\\?\\\\{}", log.replace('\\', "\\\\")),
            format!("\\??\\{log}"),
            url(&forward, false),
            url(&log, true),
        ];
        for text in spellings {
            let got = clean(&f, &format!("cannot open {text}: denied (os error 5)"));
            assert_eq!(got.to_lowercase(), "cannot open <data>/logs/a.log: denied (os error 5)", "{name}: {text}");
        }
        assert_eq!(clean(&f, &format!("file:///{}", url(&forward, false))), "file:///<data>/logs/a.log", "{name}");
    }
}

#[test]
fn source_escapes_and_wide_text_are_read() {
    let f = filter("José");
    let path = format!("{}\\AppData\\x.txt", home("José"));
    for escaped in ["\\u00e9", "\\u{e9}", "\\xc3\\xa9"] {
        let text = path.replace('\\', "\\\\").replace('é', escaped);
        assert_eq!(clean(&f, &format!("open {text}")), "open <user>/AppData/x.txt", "{escaped}");
    }
    for name in NAMES {
        let f = filter(name);
        let wide: Vec<u8> = format!("{}\\AppData\\x.txt ", home(name)).encode_utf16().flat_map(u16::to_le_bytes).collect();
        for lead in [&b"text="[..], b"text ="] {
            let line = [lead, &wide, b"\n"].concat();
            let got = f.scrub(&line).into_owned();
            let left: Vec<u8> = name.encode_utf16().flat_map(u16::to_le_bytes).collect();
            assert!(!got.windows(left.len()).any(|w| w == left), "{name}: {got:?}");
            assert!(got.windows(6).any(|w| w == b"<user>"), "{name}: {got:?}");
        }
        // The same bytes after a lossy conversion to text.
        let got = clean(&f, &String::from_utf8_lossy(&wide));
        assert!(got.contains("<user>"), "{name}: {got:?}");
    }
    // A URL inside wide text.
    let wide: Vec<u8> = "users%5Cjos%C3%A9%5Cx".encode_utf16().flat_map(u16::to_le_bytes).collect();
    let got = clean(&f, std::str::from_utf8(&wide).unwrap());
    assert!(got.contains("<user>") && !got.contains("j\0o\0s"), "{got:?}");
    // An ANSI path: the byte that is not UTF-8 stands for the letter.
    let ansi = [home("Jos").as_bytes(), &[0xe9], b"\\AppData\\x"].concat();
    assert_eq!(f.scrub(&ansi).into_owned(), b"<user>/AppData/x");
}

#[test]
fn short_names_and_other_profiles_are_covered_without_being_known() {
    let f = filter("Peter Smith");
    assert_eq!(clean(&f, &format!("at {}\\AppData\\Local\\a.bin", home("PETERS~1"))), "at <user>/AppData/Local/a.bin");
    assert_eq!(clean(&f, "owner PETERS~1"), "owner <user>");
    let other = home("someone else");
    for text in [
        format!("{other}\\AppData\\b.dll"),
        other.replace("C:", "/c").replace('\\', "/") + "/AppData/b.dll",
        other.replace("C:", "/mnt/c").replace('\\', "/") + "/AppData/b.dll",
        other.replace("C:", "E:") + "\\AppData\\b.dll",
        other.replace("C:", "") + "\\AppData\\b.dll",
    ] {
        assert_eq!(clean(&f, &format!("load {text}, 3 B")), "load <user>/AppData/b.dll, 3 B", "{text}");
    }
}

#[test]
fn folders_no_one_named_keep_only_the_file() {
    let f = filter("Peter Smith");
    assert_eq!(clean(&f, "copy E:\\Smith family\\old saves\\s1.sav (12 B)"), "copy <path>/s1.sav (12 B)");
    assert_eq!(clean(&f, "copy \"E:\\Smith family\\old saves\" now"), "copy \"<path>\" now");
    assert_eq!(clean(&f, "at \\\\nas\\famiglia\\x\\s1.sav:7"), "at <path>/s1.sav:7");
    assert_eq!(clean(&f, "at E:\\work\\eh\\crates\\enginehook-seam\\src\\panic.rs:61"), "at <path>/crates/enginehook-seam/src/panic.rs:61");
    assert_eq!(clean(&f, &format!("{}\\Documents\\Green divorce\\a.toml", home("Peter Smith"))), "<user>/a.toml");
    assert_eq!(clean(&f, "D:\\My Games\\Six\\x64\\a.rpf and C:\\Windows\\System32\\d3d12.dll+0x10"), "<game>/x64/a.rpf and <windows>/System32/d3d12.dll+0x10");
    // Another folder that only begins like a known one.
    assert_eq!(clean(&f, "D:\\My Games\\Sixty\\a.rpf"), "<path>/a.rpf");
}

/// Before the host's start call nothing is known: a profile folder, another
/// folder and an address are still told by their shape.
#[test]
fn nothing_learned_still_covers_profiles_and_shapes() {
    let f = Filter::new(&Known::default());
    for name in NAMES {
        let log = format!("{}\\AppData\\Local\\a.log", home(name));
        for text in [log.clone(), log.replace('\\', "/"), format!("\\\\?\\{log}"), log.replace('\\', "\\\\")] {
            assert_eq!(clean(&f, &format!("open {text}: denied")), "open <user>/AppData/Local/a.log: denied", "{name}: {text}");
        }
        assert_eq!(clean(&f, &format!("in \"{}\"", home(name))), "in \"<user>\"", "{name}");
    }
    assert_eq!(clean(&f, "E:\\Smith family\\s1.sav 203.0.113.7"), "<path>/s1.sav <ip>");
}

/// A cloud folder outside the profile is a folder like any other.
#[test]
fn a_cloud_folder_outside_the_profile_is_only_a_path() {
    let f = filter("Peter Smith");
    for dir in ["E:\\OneDrive", "E:\\OneDrive - Green Ltd", "E:\\cloud\\OneDrive - Green Ltd\\Documents"] {
        assert_eq!(clean(&f, &format!("copy {dir}\\s1.sav (12 B)")), "copy <path>/s1.sav (12 B)", "{dir}");
        assert_eq!(clean(&f, &format!("copy \"{dir}\" now")), "copy \"<path>\" now", "{dir}");
    }
}

#[test]
fn a_name_is_replaced_as_a_whole_word_only() {
    let f = filter("Peter Smith");
    assert_eq!(clean(&f, "hi Peter Smith, peter_1.sav of SMITH"), "hi <user>, <user>_1.sav of <user>");
    assert_eq!(clean(&f, "petersburg smithereens"), "petersburg smithereens");
    assert_eq!(clean(&f, &format!("on {} / {}", computer(), computer().to_lowercase())), "on <pc> / <pc>");
    let short = filter("Bo");
    assert_eq!(clean(&short, "book bo=3 0xbo user=Bo; Bo@"), "book bo=3 0xbo user=<user>; <user>@");
    let mapped = filter("李雷");
    assert_eq!(clean(&mapped, "用户李雷的文件"), "用户<user>的文件");
}

/// A log of a user whose name is one of its words stays readable, and does not
/// tell the name by the holes in its fixed sentences.
#[test]
fn a_name_that_is_an_ordinary_word_does_not_break_the_log() {
    let f = filter("game");
    let line = "  1.234 #000012  INFO [title] enginehook: game save written, game speed 1.0";
    assert_eq!(clean(&f, line), line);
    assert_eq!(clean(&f, &format!("{}\\AppData\\g USERNAME=game", home("game"))), "<user>/AppData/g USERNAME=<user>");
}

#[test]
fn addresses_and_ids_are_told_by_their_shape() {
    let f = filter("Peter Smith");
    let sid = ["S-1-5", "21-1111111111-222222222-333333333-1001"].join("-");
    let mac = ["0a", "1b", "2c", "3d", "4e", "5f"];
    for (text, want) in [
        ("to 203.0.113.7:443 blocked".to_owned(), "to <ip>:443 blocked"),
        ("to [2001:db8::17]:443 blocked".to_owned(), "to [<ip>]:443 blocked"),
        ("from fe80::1c2d:3e4f%4".to_owned(), "from <ip>"),
        (format!("pad {}", mac.join(":")), "pad <mac>"),
        (format!("pad {}", mac.join("-")), "pad <mac>"),
        (format!("owner {sid} ok"), "owner <id> ok"),
        ("xuid 2533274812345678".to_owned(), "xuid <id>"),
        ("mail peter.s@mail.example.com.".to_owned(), "mail <mail>."),
        ("path=\\\\?\\hid#vid_054c&pid_0ce6&mi_03#8&1a2b3c4d&0&0000#{4d1e55b2} pad=x".to_owned(), "path=\\\\?\\<device> pad=x"),
    ] {
        assert_eq!(clean(&f, &text), want, "{text}");
    }
}

#[test]
fn technical_text_is_left_alone() {
    let f = filter("Peter Smith");
    for line in [
        "    0.001 #000001  INFO [boot] enginehook::run: build=release gpu=\"AMD Radeon RX 7900 XTX\" driver=32.0.21025.1024 windows=10.0.26200",
        "[stop] STRICT STOP seam=texture/create refusal=texture-shape rec=0x7ff612345678 hr=0x80070057:E_INVALIDARG at=crates/enginehook-adapter/src/a.rs:7",
        "  #3  title+0x23cf683 va=0x1423cf683 (caller) core::ops::function::FnOnce::call_once 12:34:56.789",
        "iid {8bf6b1a0-5b2c-4a3e-9d10-0f1e2d3c4b5a} adapter 0x0000f1c2 key 0f-1e-2d 100% done 50%/s",
        "  code 0f 01 fc 48 83 c0 40 48 3b c1 72 f4 a::b add::fed ::1 127.0.0.1 version=2.0.0.0 https://a.example/b//c",
        "frame\tms\t16.6\n12\t3\t\n",
        "root \\ and / and // and a/b \\n x:\\ y",
    ] {
        assert!(matches!(f.scrub(line.as_bytes()), Cow::Borrowed(_)), "{line}\n{}", clean(&f, line));
    }
}

#[test]
fn filtered_text_does_not_change_again() {
    let f = filter("Peter Smith");
    let text = format!("a {}\\x\\y.txt b {} c 203.0.113.7 <arg> <host>", home("Peter Smith"), computer());
    let once = clean(&f, &text);
    assert_eq!(clean(&f, &once), once);
    for token in TOKENS {
        assert_eq!(clean(&f, &format!("{token}/a {token}")), format!("{token}/a {token}"));
    }
}

/// The process-wide side. One test: the values learned here stay for the
/// whole test process.
#[test]
fn what_is_learned_is_filtered_in_every_writer() {
    learn(|known| known.user("Zelmira Quintavalle"));
    assert_eq!(scrub("by zelmira"), "by <user>");
    let mut out = Vec::new();
    {
        let mut lines = Lines::new(&mut out);
        lines.write_all(b"one Zelm").unwrap();
        lines.flush().unwrap();
        lines.write_all(b"ira two\nthree Quinta").unwrap();
        lines.write_all(b"valle").unwrap();
    }
    assert_eq!(String::from_utf8(out).unwrap(), "one <user> two\nthree <user>");
    learn(|known| known.root("Q:\\Quiet\\Place", EXE));
    assert_eq!(scrub("Q:\\Quiet\\Place\\a zelmira"), "<exe>/a <user>");
    assert_eq!(arguments(&["-skipToIIS", "-user=Zelmira", "D:\\x", "-a b", "--set"]), "-skipToIIS -user=<arg> <arg> -a=<arg> --set");
}

#[test]
fn host_names_of_the_home_network_are_not_shown() {
    learn(|known| known.computer("Torre-Grande"));
    for (name, want) in [
        ("prod.example.com", "prod.example.com"),
        ("torre-grande", PC),
        ("nas-famiglia", HOST),
        ("nas.fritz.box", HOST),
        ("tv.local", HOST),
        ("203.0.113.7", IP),
        ("[2001:db8::17]", IP),
    ] {
        assert_eq!(host(name), want, "{name}");
    }
}

/// Every token is in the table of `docs/debugging.md`, and no other.
#[test]
fn the_documented_tokens_are_these() {
    let doc = include_str!("../../../../docs/debugging.md");
    let table = doc.split("## Tokens in the logs").nth(1).expect("the section").split("\n## ").next().unwrap_or_default();
    let listed: Vec<&str> = table.lines().filter_map(|l| l.strip_prefix("| `")?.split('`').next()).collect();
    assert_eq!(listed, TOKENS);
}

/// The cost on the log's thread. Ignored: a measurement, not a check.
#[test]
#[ignore]
fn cost_per_line() {
    let f = filter("Peter Smith");
    let line = "   12.345 #000123  INFO [texture] enginehook_d3d12::texture: created key=0x7ff612345678 format=BC7 size=2048x2048 mips=12 bytes=5592408 place=committed heap=default owner=streamer";
    let start = std::time::Instant::now();
    for _ in 0..100_000 {
        std::hint::black_box(f.scrub(std::hint::black_box(line.as_bytes())));
    }
    std::println!("{} bytes: {:.2} us", line.len(), start.elapsed().as_secs_f64() * 10.0);
}
