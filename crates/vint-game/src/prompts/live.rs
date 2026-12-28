//! LMB live icons. Each wrapper owns the controller and keyboard drawings and selects one
//! through the title VM's class lookup on each frame.
use super::*;
use vint_formats::abc::{Abc, Body, Code, SPRITE_ASSET_ANCESTRY};
pub(crate) const ICON_CLASS: &[u8] = b"platform_xbsx.input_icons.Main_Button_";

pub(crate) fn alternate_platform(style: Option<Style>) -> &'static [u8] {
    match style {
        None => b"platform_xbox",
        Some(Style::KeyCaps) => b"platform_keys",
        Some(Style::PlayStation) => b"platform_ps5x",
        Some(Style::DrivingKeys) => b"platform_drive",
    }
}

pub(crate) const LOOKS: [Option<Style>; 4] = [
    None,
    Some(Style::KeyCaps),
    Some(Style::PlayStation),
    Some(Style::DrivingKeys),
];

pub(crate) const LIVE_PLATFORM: &[u8] = b"platform_live";

pub(crate) const LOOK_PROBE: &[u8] = b"vint_look.Current";

pub(crate) const LOOK_MARKERS: [&[u8]; LOOKS.len()] = [
    b"vint_look.L0",
    b"vint_look.L1",
    b"vint_look.L2",
    b"vint_look.L3",
];

const LIVE_BASE: &[u8] = b"vint_live.LiveIcon";

pub(crate) fn icon_class(platform: &[u8], number: u32) -> Vec<u8> {
    let mut class = platform.to_vec();
    class.extend(ICON_CLASS.get(b"platform_xbsx".len()..).unwrap_or_default());
    class.extend(number.to_string().bytes());
    class
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Exported {
    pub(crate) style: Option<Style>,
    pub(crate) numbers: u64,
}

fn live_classes(abc: &mut Abc, numbers: &[(u32, [Vec<u8>; LOOKS.len()])]) -> Option<()> {
    let object = abc.ancestry(&SPRITE_ASSET_ANCESTRY[..1]);
    let sprite = abc.ancestry(&SPRITE_ASSET_ANCESTRY[..6]);
    let markers: Vec<u32> = LOOK_MARKERS
        .iter()
        .map(|marker| abc.class_name(marker))
        .collect::<Option<_>>()?;
    for &marker in &markers {
        let constructor = Body {
            parameters: 0,
            max_stack: 1,
            locals: 1,
            code: Code::new()
                .getlocal(0)
                .pushscope()
                .getlocal(0)
                .constructsuper(0)
                .returnvoid(),
        };
        abc.class(marker, &object, constructor, &[], Vec::new())?;
    }
    let base = abc.class_name(LIVE_BASE)?;
    let slots = std::array::from_fn::<_, { LOOKS.len() }, _>(|index| {
        abc.qname(b"", format!("vintLook{index}").as_bytes())
    });
    let frame = abc.qname(b"", b"vintFrame");
    let add_child = abc.qname(b"", b"addChild");
    let add_listener = abc.qname(b"", b"addEventListener");
    let enter_frame = abc.string(b"enterFrame");
    let domain = abc.qname(b"flash.system", b"ApplicationDomain");
    let current_domain = abc.qname(b"", b"currentDomain");
    let get_definition = abc.qname(b"", b"getDefinition");
    let probe = abc.string(LOOK_PROBE);
    let visible = abc.qname(b"", b"visible");

    let mut code = Code::new()
        .getlocal(0)
        .pushscope()
        .getlocal(0)
        .constructsuper(0);
    for (index, &slot) in slots.iter().enumerate() {
        code = code
            .getlocal(0)
            .getlocal(index as u8 + 1)
            .construct(0)
            .setproperty(slot);
    }
    for &slot in &slots {
        code = code
            .getlocal(0)
            .getlocal(0)
            .getproperty(slot)
            .callpropvoid(add_child, 1);
    }
    code = code
        .getlocal(0)
        .pushstring(enter_frame)
        .getlocal(0)
        .getproperty(frame)
        .pushfalse()
        .pushbyte(0)
        .pushtrue()
        .callpropvoid(add_listener, 5)
        .getlocal(0)
        .pushnull()
        .callpropvoid(frame, 1)
        .returnvoid();
    let constructor = Body {
        parameters: LOOKS.len() as u32,
        max_stack: 8,
        locals: LOOKS.len() as u32 + 1,
        code,
    };
    let mut code = Code::new()
        .getlocal(0)
        .pushscope()
        .getlex(domain)
        .getproperty(current_domain)
        .pushstring(probe)
        .callproperty(get_definition, 1)
        .setlocal(2);
    for look in 1..LOOKS.len() {
        code = code
            .getlocal(0)
            .getproperty(slots[look])
            .getlocal(2)
            .getlex(markers[look])
            .strictequals()
            .setproperty(visible);
    }
    code = code.getlocal(0).getproperty(slots[0]).pushtrue();
    for &marker in &markers[1..] {
        code = code
            .getlocal(2)
            .getlex(marker)
            .strictequals()
            .logical_not()
            .bitand();
    }
    code = code.convert_b().setproperty(visible).returnvoid();
    let on_frame = Body {
        parameters: 1,
        max_stack: 6,
        locals: 3,
        code,
    };
    abc.class(base, &sprite, constructor, &slots, vec![(frame, on_frame)])?;

    let mut live_ancestry = sprite;
    live_ancestry.push(base);
    for (number, classes) in numbers {
        let name = abc.class_name(&icon_class(LIVE_PLATFORM, *number))?;
        let mut code = Code::new().getlocal(0).pushscope().getlocal(0);
        for class in classes {
            let class = abc.class_name(class)?;
            code = code.getlex(class);
        }
        code = code.constructsuper(LOOKS.len() as u32).returnvoid();
        let constructor = Body {
            parameters: 0,
            max_stack: LOOKS.len() as u32 + 1,
            locals: 1,
            code,
        };
        abc.class(name, &live_ancestry, constructor, &[], Vec::new())?;
    }
    Some(())
}

#[cfg_attr(
    not(any(windows, test)),
    expect(dead_code, reason = "only the Windows hook serves the icon movie")
)]
pub(crate) fn with_alternates(
    base: &[u8],
    looks: &[(Option<Style>, &[u8])],
) -> Result<(Vec<u8>, Vec<Exported>), Refusal> {
    let movie = Movie::parse(base).ok_or(Refusal::NotIconMovie)?;
    let read: Vec<(Option<Style>, Icons)> = looks
        .iter()
        .map(|&(style, bytes)| Ok((style, read_icons(bytes)?)))
        .collect::<Result<_, Refusal>>()?;
    let mut copies = Vec::new();
    let mut exported = Vec::with_capacity(read.len());
    for (style, icons) in &read {
        let mut sprites: HashMap<u32, u16> = HashMap::new();
        for (sprite, name) in icons.movie.classes().ok_or(Refusal::Unreadable)? {
            if let Some(number) = name
                .strip_prefix(ICON_CLASS)
                .and_then(|_| icon_number(name))
            {
                sprites.entry(number).or_insert(sprite);
            }
        }
        let mut numbers = 0u64;
        for &(number, _) in &icons.icons {
            let Some(&sprite) = sprites.get(&number) else {
                continue;
            };
            if number >= u64::BITS {
                continue;
            }
            let class = icon_class(alternate_platform(*style), number);
            copies.push(gfx::SpriteCopy {
                from: &icons.movie,
                sprite,
                class,
            });
            numbers |= 1 << number;
        }
        exported.push(Exported {
            style: *style,
            numbers,
        });
    }
    if copies.is_empty() {
        return Err(Refusal::NothingDrawn);
    }
    let mut abc = Abc::new();
    for copy in &copies {
        abc.sprite_asset(&copy.class).ok_or(Refusal::Unreadable)?;
    }
    let any = exported.iter().fold(0, |all, look| all | look.numbers);
    let live: Vec<(u32, [Vec<u8>; LOOKS.len()])> = (0..u64::BITS)
        .filter(|number| any & (1 << number) != 0)
        .map(|number| {
            let first = exported
                .iter()
                .find(|look| look.numbers & (1 << number) != 0)
                .and_then(|look| look.style);
            let class = |style: Option<Style>| {
                let has = exported
                    .iter()
                    .any(|look| look.style == style && look.numbers & (1 << number) != 0);
                icon_class(alternate_platform(if has { style } else { first }), number)
            };
            (number, LOOKS.map(class))
        })
        .collect();
    live_classes(&mut abc, &live).ok_or(Refusal::Unreadable)?;
    let abc = abc.do_abc().ok_or(Refusal::Unreadable)?;
    let combined = movie
        .with_sprite_copies(&copies, &abc)
        .ok_or(Refusal::Unreadable)?;
    Ok((combined, exported))
}
