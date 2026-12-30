#[cfg(windows)]
pub mod apu;
pub mod audio;
pub mod display;
pub mod dsp;
#[cfg(windows)]
pub mod files;
pub mod gameinput;
#[cfg(windows)]
pub mod icon;
pub mod kernel;
#[cfg(windows)]
pub mod lifecycle;
pub mod locale;
#[cfg(windows)]
pub mod media;
#[cfg(windows)]
pub mod native_input;
pub mod net;
pub mod rpcrt4;
pub mod speech;
#[cfg(windows)]
pub mod theme;
pub mod storage;
pub mod xasync;
#[cfg(windows)]
pub mod xaudio2;
pub mod xcurl;
pub mod xgame;
pub mod xgameruntime;
pub mod xgamesave;
pub mod xgameui;
pub mod xnetworking;
pub mod xpackage;
pub mod xstore;
pub mod xsystem;
pub mod xuser;

use crate::HleModule;

pub(crate) fn all() -> Vec<HleModule> {
    let mut all = vec![
        kernel::module(),
        xgameruntime::module(),
        gameinput::module(),
        audio::module(),
        dsp::module(),
        locale::module(),
    ];
    #[cfg(windows)]
    all.push(apu::module());
    #[cfg(windows)]
    all.push(media::module());
    #[cfg(windows)]
    all.push(media::readers());
    #[cfg(windows)]
    all.push(xaudio2::module());
    all.push(xcurl::module());
    #[cfg(windows)]
    all.push(files::module());
    #[cfg(windows)]
    all.push(lifecycle::module());
    #[cfg(windows)]
    all.push(net::module());
    all.push(rpcrt4::module());
    all
}

pub(crate) fn trainer() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("ENGINEHOOK_TRAINER").is_some_and(|v| v == "1"))
}
