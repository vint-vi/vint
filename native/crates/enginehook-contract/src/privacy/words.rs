//! Names that are also ordinary words of a log.
//!
//! A user or computer called `game` cannot have every `game` replaced: the log
//! would be unreadable, and `<user>` in the middle of a fixed sentence would
//! tell the name. Such a name is replaced only where the text says it is one
//! (a profile folder, `user=`, `name@`), see [`super::filter`].

const WORDS: &str = "
access account ace acer action actor adapter address admin administrator age agent air alloc allocation
alpha amd angel answer app apple apps archive area arena arg args art ash asset assets asus atlas audio aurora auto
back base bat bear begin best beta bill bind bit black block blue body book boot box branch buffer build bye byte
cache call camera card case cash cat change chase check chunk city class clay clean clear click client clock close
code color colour command commit common computer config console content controller copy core corp count cpu crash create
creek current cursor
dark data date dawn day dead debug deck default dell depth desk desktop detail dev developer device direct dispatch
display dll dog domain done down draw drew drive driver dump
edge effect empty end engine enginehook entry error event exe exit
failed false family fast fault fence field file files fill find fire first flag flush font forest format found frame
frank free full
gaming game gamer games gene general geometry get gpu grace grant graphics green grey group grow guest guide guy
handle hang head heap heat height help here high hill hit home hook hope host hot house hp hunter
icon image import index info input install int intel invalid iron
job joy jobs just
key keyboard keys kill kind king known
lane laptop large last late launch layer layout lee left lenovo level levels light limit line link linux list load local
lock log logs long look low
main major make map mark marker mask master match material max may media mem memory menu merge mesh message meta
microsoft miles min mini miss mode model module monitor mount mouse move msi music
name native net network new next nick night none normal north null number nvidia
object off office offline old open option order other out output owner
pack package pad page part pass patch path pat pay pending phase picture piece pierce pipeline pixel place play player
point pool port power present press private process product profile program progress public pure
quad query queue quick
race radeon random range rate raw ray read ready real record red reed region release render replay report request reset
resource result rich right river road rob rock role roman root rose round row run running
safe sample save saves say scene screen scale seam second seed sequence server set setting settings shader shape share
shot show shut sample size skip skip sky slot small sound source space spencer split stage star start state status steam
step stone stop store storm stream string sub submit summer sun surface swap switch sync system
table target task temp test tester text texture thread tile time timer title token tool total trace track true type
unit unknown update upload usage use user username users
valid value van vector version vertex video view vista void volume
wade wait walk wall ward warn warning watch water wave way web west white wide width will win window windows winter wood
word work worker workgroup workstation world write
xbox xeon year young yes zero zone
";

/// Whether `name` (lower case) cannot be looked for on its own: an ordinary
/// word, one or two ASCII characters, or a plain number.
pub(super) fn ordinary(name: &str) -> bool {
    (name.is_ascii() && name.len() <= 2)
        || name.bytes().all(|b| b.is_ascii_digit())
        || WORDS.split_ascii_whitespace().any(|word| word == name)
}
