//! Reads WAV files the way a voice note is read and prints each one's note and the time it
//! took, to check that silence and noise give no note.
//!
//! ```sh
//! cargo run -p glimpsfy-speech --example note -- --language tr clip.wav noise.wav
//! cargo run -p glimpsfy-speech --example note -- --likely tr clip.wav   # detects the language
//! ```

mod common;

use std::path::PathBuf;
use std::time::Instant;

use glimpsfy_speech::model::SpeechModelStore;
use glimpsfy_speech::note::{note, NoteOptions};
use glimpsfy_speech::whisper::WhisperEngine;
use glimpsfy_speech::CancelToken;

fn main() {
    let mut args = std::env::args().skip(1);
    let (mut files, mut language, mut likely, mut cpu) = (Vec::new(), None, None, false);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--language" => language = args.next(),
            "--likely" => likely = args.next(),
            "--cpu" => cpu = true,
            _ => files.push(PathBuf::from(arg)),
        }
    }
    let store = SpeechModelStore::new(common::default_models());
    common::ensure_model(&store, false);
    let engine = WhisperEngine::load_with(&store, !cpu).unwrap_or_else(|e| {
        eprintln!("the model did not load: {e}");
        std::process::exit(1)
    });
    for file in files {
        let audio = common::read_wav(&file);
        let started = Instant::now();
        let options = NoteOptions { language: language.as_deref(), likely: likely.as_deref() };
        let outcome = note(&engine, &audio, options, &CancelToken::new());
        println!("{} ({} ms): {outcome:?}", file.display(), started.elapsed().as_millis());
    }
}
