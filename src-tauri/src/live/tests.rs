//! What must not go wrong silently: a stream that outlives its pin or runs behind a locked
//! screen, and an old picture that calls itself live.

use std::sync::atomic::Ordering;

use super::played::{until, Played, SOURCE};
use super::*;

fn view(played: &Played) -> LiveView {
    let view = LiveView::start(played.backend(), played.around.clone(), SOURCE, |_| {}).unwrap();
    until("the first picture", || view.shot().state == LiveState::Live && view.shot().picture > 0);
    view
}

#[test]
fn closing_the_view_ends_its_stream() {
    let played = Played::new();
    let first = view(&played);
    assert_eq!(played.running(), 1);
    drop(first);
    until("the stream ends", || played.running() == 0);
    assert!(played.silent());
    // One closed while its stream still opens leaves none behind either.
    drop(LiveView::start(played.backend(), played.around.clone(), SOURCE, |_| {}).unwrap());
    assert!(played.silent());
}

#[test]
fn a_locked_screen_ends_the_stream_until_it_is_unlocked() {
    let played = Played::new();
    let view = view(&played);
    let picture = view.shot().picture;
    played.around.locked.store(true, Ordering::SeqCst);
    view.look();
    until("the stream ends", || view.shot().state == LiveState::Locked && played.running() == 0);
    played.paint(90);
    assert!(played.silent());
    assert_eq!(view.shot().picture, picture);

    played.around.locked.store(false, Ordering::SeqCst);
    until("the picture goes on", || view.shot().state == LiveState::Live && view.shot().picture > picture);
    assert_eq!(played.running(), 1);
}

#[test]
fn a_picture_that_may_be_old_says_so() {
    let played = Played::new();
    let view = view(&played);
    for (state, says) in
        [("minimised", LiveState::Minimised), ("blank", LiveState::Stale), ("denied", LiveState::Denied)]
    {
        played.window(400.0, Some(state));
        until(state, || view.shot().state == says);
        played.window(400.0, None);
        view.again();
        played.paint(says as u8 + 100);
        until("it is live again", || view.shot().state == LiveState::Live);
    }
    // Half of the part is left in the smaller window, and the view says which half it shows.
    played.window(200.0, None);
    until("the cut part", || view.shot().shown.width == 100.0 && view.shot().resized);

    view.set_paused(true);
    until("a paused view has no stream", || played.running() == 0);
    view.set_paused(false);
    played.close();
    until("the window is closed", || view.shot().state == LiveState::Closed);
    assert!(view.shot().frame.is_some());
    until("nothing runs for a closed window", || played.running() == 0);
}
