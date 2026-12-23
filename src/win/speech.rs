//! Reading aloud with the voice chosen in Windows.

use std::sync::mpsc::{channel, Sender};
use std::sync::{Mutex, OnceLock};

use windows::core::PCWSTR;
use windows::Win32::Media::Speech::{ISpVoice, SpVoice, SPF_ASYNC, SPF_IS_NOT_XML, SPF_PURGEBEFORESPEAK};
use windows::Win32::System::Com::{CoCreateInstance, CoInitializeEx, CLSCTX_ALL, COINIT_APARTMENTTHREADED};

/// The voice lives on a thread of its own and is made when first needed.
fn voice() -> &'static Mutex<Sender<String>> {
    static VOICE: OnceLock<Mutex<Sender<String>>> = OnceLock::new();
    VOICE.get_or_init(|| {
        let (tx, rx) = channel::<String>();
        let _ = std::thread::Builder::new().name("cairn-voice".into()).spawn(move || unsafe {
            let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
            let Ok(v) = CoCreateInstance::<_, ISpVoice>(&SpVoice, None, CLSCTX_ALL) else { return };
            while let Ok(text) = rx.recv() {
                let wide: Vec<u16> = text.encode_utf16().chain([0]).collect();
                // What was being said makes way for the new words.
                let flags = SPF_ASYNC.0 | SPF_PURGEBEFORESPEAK.0 | SPF_IS_NOT_XML.0;
                let _ = v.Speak(PCWSTR(wide.as_ptr()), flags as u32, None);
            }
        });
        Mutex::new(tx)
    })
}

/// Says `text`; an empty text stops.
pub fn say(text: &str) -> bool {
    if crate::dry::held(format!("say {text}")) {
        return true;
    }
    voice().lock().map(|v| v.send(text.to_string()).is_ok()).unwrap_or(false)
}
