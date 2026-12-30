//! What macOS does with words being written: finding misspelled ones, changing them for others, and
//! reading them aloud. 1.6.0's browser asked the same of it, and kept the choices under these names.

// What replaced the speech here doesn't use the voice chosen in System Settings.
#![allow(deprecated)]

use std::cell::RefCell;
use std::ops::Range;
use std::sync::Mutex;

use block2::RcBlock;
use futures::channel::oneshot;
use gpui::{Bounds, Pixels, Window};
use objc2::MainThreadMarker;
use objc2::rc::Retained;
use objc2_app_kit::{NSCorrectionIndicatorType, NSSpeechSynthesizer, NSSpellChecker};
use objc2_foundation::{
    NSArray, NSInteger, NSOrthography, NSPoint, NSRange, NSRect, NSSize, NSString,
    NSTextCheckingResult, NSTextCheckingType, NSUserDefaults,
};

use crate::platform::{Smart, Substitute, view};

fn whole(text: &NSString) -> NSRange {
    NSRange::new(0, text.length())
}

fn range(range: NSRange) -> Range<usize> {
    range.location..range.end()
}

/// Where the misspelled words are, counted in UTF-16.
pub fn misspelled(text: &str) -> oneshot::Receiver<Vec<Range<usize>>> {
    let (say, heard) = oneshot::channel();
    let say = Mutex::new(Some(say));
    let text = NSString::from_str(text);
    let done = RcBlock::new(
        move |_: NSInteger,
              found: std::ptr::NonNull<NSArray<NSTextCheckingResult>>,
              _: std::ptr::NonNull<NSOrthography>,
              _: NSInteger| {
            // SAFETY: it's there until the block returns.
            let found = unsafe { found.as_ref() };
            let words = found.iter().map(|word| range(word.range())).collect();
            if let Some(say) = say.lock().ok().and_then(|mut say| say.take()) {
                say.send(words).ok();
            }
        },
    );
    // SAFETY: the block may be called on any thread, and the one thing it has is behind a lock.
    unsafe {
        NSSpellChecker::sharedSpellChecker()
            .requestCheckingOfString_range_types_options_inSpellDocumentWithTag_completionHandler(
                &text,
                whole(&text),
                NSTextCheckingType::Spelling.0,
                None,
                0,
                Some(&done),
            );
    }
    heard
}

fn name(smart: Smart) -> Retained<NSString> {
    NSString::from_str(match smart {
        Smart::Quotes => "WebAutomaticQuoteSubstitutionEnabled",
        Smart::Dashes => "WebAutomaticDashSubstitutionEnabled",
        Smart::Replacement => "WebAutomaticTextReplacementEnabled",
    })
}

pub fn is_smart(smart: Smart) -> bool {
    let settings = NSUserDefaults::standardUserDefaults();
    let name = name(smart);
    if smart == Smart::Replacement && settings.objectForKey(&name).is_none() {
        return NSSpellChecker::isAutomaticTextReplacementEnabled();
    }
    settings.boolForKey(&name)
}

pub fn toggle_smart(smart: Smart) {
    let on = !is_smart(smart);
    NSUserDefaults::standardUserDefaults().setBool_forKey(on, &name(smart));
}

/// What could go in place of parts of `text`, as is switched on, with ranges in UTF-16.
pub fn substitutes(text: &str) -> Vec<Substitute> {
    let kinds = [
        (Smart::Quotes, NSTextCheckingType::Quote),
        (Smart::Dashes, NSTextCheckingType::Dash),
        (Smart::Replacement, NSTextCheckingType::Replacement),
    ];
    let wanted = kinds
        .iter()
        .filter(|(smart, _)| is_smart(*smart))
        .fold(0, |all, (_, kind)| all | kind.0);
    if wanted == 0 {
        return vec![];
    }
    changes(text, wanted)
}

fn changes(text: &str, wanted: u64) -> Vec<Substitute> {
    let text = NSString::from_str(text);
    // SAFETY: the range is the whole string, and nothing's asked for that needs a place to go.
    let found = unsafe {
        NSSpellChecker::sharedSpellChecker()
            .checkString_range_types_options_inSpellDocumentWithTag_orthography_wordCount(
                &text,
                whole(&text),
                wanted,
                None,
                0,
                None,
                std::ptr::null_mut(),
            )
    };
    let substitute = |found: Retained<NSTextCheckingResult>| {
        Some(Substitute {
            range: range(found.range()),
            with: found.replacementString()?.to_string(),
            offered: found.resultType() == NSTextCheckingType::Replacement,
        })
    };
    found.iter().filter_map(substitute).collect()
}

/// Shows `with` under the words `over`, to be taken by going on or refused. `then` hears which.
pub fn offer(
    with: &str,
    over: Bounds<Pixels>,
    window: &Window,
    then: impl FnOnce(Option<String>) + 'static,
) {
    if crate::driven() {
        return;
    }
    let view = view(window);
    let place = |length: Pixels| f64::from(f32::from(length));
    let mut top = place(over.top());
    if !view.isFlipped() {
        top = view.bounds().size.height - place(over.bottom());
    }
    let over = NSRect::new(
        NSPoint::new(place(over.left()), top),
        NSSize::new(place(over.size.width), place(over.size.height)),
    );
    let then = RefCell::new(Some(then));
    let done = RcBlock::new(move |taken: *mut NSString| {
        // SAFETY: a string or nothing, there until the block returns.
        let taken = unsafe { taken.as_ref() }.map(|taken| taken.to_string());
        if let Some(then) = then.borrow_mut().take() {
            then(taken);
        }
    });
    NSSpellChecker::sharedSpellChecker()
        .showCorrectionIndicatorOfType_primaryString_alternativeStrings_forStringInRect_view_completionHandler(
            NSCorrectionIndicatorType::Default,
            &NSString::from_str(with),
            &NSArray::new(),
            over,
            &view,
            Some(&done),
        );
}

/// Going on is taking what's offered.
pub fn end_offer(window: &Window) {
    if !crate::driven() {
        NSSpellChecker::sharedSpellChecker().dismissCorrectionIndicatorForView(&view(window));
    }
}

pub fn show_substitutions() {
    let mtm = MainThreadMarker::new().expect("menus are on the main thread");
    NSSpellChecker::sharedSpellChecker()
        .substitutionsPanel(mtm)
        .orderFront(None);
}

thread_local! {
    static VOICE: RefCell<Option<Retained<NSSpeechSynthesizer>>> = const { RefCell::new(None) };
}

pub fn read_aloud(text: &str) {
    if crate::driven() {
        return;
    }
    VOICE.with_borrow_mut(|voice| {
        let voice = voice.get_or_insert_with(NSSpeechSynthesizer::new);
        voice.startSpeakingString(&NSString::from_str(text));
    });
}

pub fn stop_reading() {
    VOICE.with_borrow(|voice| voice.iter().for_each(|voice| voice.stopSpeaking()));
}

pub fn is_reading() -> bool {
    VOICE.with_borrow(|voice| voice.iter().any(|voice| voice.isSpeaking()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_misspelled_words() {
        let text = "é qwertish one, fine";
        let found = futures::executor::block_on(misspelled(text)).unwrap();
        assert_eq!(found, [2..10]);
    }

    #[test]
    fn curls_quotes_and_joins_dashes() {
        let wanted = NSTextCheckingType::Quote.0 | NSTextCheckingType::Dash.0;
        let found = changes("é \"hi\" -- so", wanted);
        let found: Vec<_> = found.into_iter().map(|c| (c.range, c.with)).collect();
        let expected = [(2..3, "“"), (5..6, "”"), (7..9, "—")];
        assert_eq!(
            found,
            expected.map(|(range, with)| (range, with.to_string()))
        );
    }
}
