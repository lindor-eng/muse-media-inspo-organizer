//! Spelling. What macOS does to words as they're typed, and reading them aloud, 1.6.0 only has there.

use std::ops::Range;

use futures::channel::oneshot;
use gpui::{Bounds, Pixels, Window};
use windows::Win32::Globalization::{
    CORRECTIVE_ACTION_NONE, ISpellChecker, ISpellCheckerFactory, SpellCheckerFactory,
};
use windows::Win32::System::Com::{
    CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx, CoUninitialize,
};
use windows::core::{HSTRING, Result};

use crate::platform::{Smart, Substitute, language};

/// The words in `text` that are spelled wrong, in UTF-16.
fn check(text: &str) -> Result<Vec<Range<usize>>> {
    // SAFETY: COM is running on this thread; each thing outlives its use.
    unsafe {
        let factory: ISpellCheckerFactory =
            CoCreateInstance(&SpellCheckerFactory, None, CLSCTX_INPROC_SERVER)?;
        let language = language();
        if !factory.IsSupported(&language)?.as_bool() {
            return Ok(vec![]);
        }
        let checker: ISpellChecker = factory.CreateSpellChecker(&language)?;
        let wrong = checker.Check(&HSTRING::from(text))?;
        let mut found = vec![];
        let mut next = None;
        while wrong.Next(&mut next).is_ok() {
            let Some(error) = next.take() else { break };
            if error.CorrectiveAction()? != CORRECTIVE_ACTION_NONE {
                let start = error.StartIndex()? as usize;
                found.push(start..start + error.Length()? as usize);
            }
        }
        Ok(found)
    }
}

pub fn misspelled(text: &str) -> oneshot::Receiver<Vec<Range<usize>>> {
    let (say, heard) = oneshot::channel();
    let text = text.to_owned();
    std::thread::spawn(move || {
        // SAFETY: paired with the one below, on this thread.
        let began = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) }.is_ok();
        match check(&text) {
            Ok(found) => _ = say.send(found),
            Err(e) => log::warn!("spelling can't be checked: {e}"),
        }
        if began {
            unsafe { CoUninitialize() };
        }
    });
    heard
}

pub fn is_smart(_: Smart) -> bool {
    false
}

pub fn toggle_smart(_: Smart) {}

pub fn substitutes(_: &str) -> Vec<Substitute> {
    vec![]
}

pub fn offer(_: &str, _: Bounds<Pixels>, _: &Window, _: impl FnOnce(Option<String>) + 'static) {}

pub fn end_offer(_: &Window) {}

pub fn show_substitutions() {}

pub fn read_aloud(_: &str) {}

pub fn stop_reading() {}

pub fn is_reading() -> bool {
    false
}
