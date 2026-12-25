//! A few seconds of speech as one line of text, for a note that is spoken onto a picture.
//!
//! A note differs from a recording ([`crate::analyze`]) in two ways. Nobody cuts it, so it needs
//! no times and no fillers: the model gets no prompt that makes it write hesitations out, and
//! those it writes anyway are left out. And it is written onto the picture without being read
//! first, while Whisper answers silence and noise with a sentence of its training data
//! ("Altyazı M.K.", "Thanks for watching"), often with full confidence and with a no-speech
//! probability of zero. So the model's word is not enough: a note is given only when the sound
//! holds a voice ([`voiced_ms`]), the words fit into it, the model was sure of them, and they are
//! not one of those sentences. Everything else is `None`, which the app shows as "not understood".

use crate::engine::{unspaced, Request};
use crate::silence::{Envelope, FRAME_MS};
use crate::{captions, sample, CancelToken, FillerKind, Result, SpeechEngine, SpeechError, Stage, Word, SAMPLE_RATE};

/// The sound kept around the audible part, so no word loses its first or last breath.
const MARGIN_MS: u64 = 250;
/// Less audible sound than this is a click or a breath: the shortest words ("no", "ok") are longer.
const MIN_AUDIBLE_MS: u64 = 120;
/// How much of a voice's tone a note has to hold; a single short word has about twice as much.
const MIN_VOICED_MS: u64 = 80;
/// The mean probability of the words below which a note is a guess. Noise read as a word ("Evet.",
/// "Okay.") reached 0.55 in the measurements, the shortest real words 0.75.
const SURE: f32 = 0.6;
/// The same for sound without a voice's tone, which is a whisper at best.
const SURE_WHISPER: f32 = 0.85;
/// Nobody says more words in a second; a model that repeats itself writes more.
const WORDS_PER_SECOND: f32 = 8.0;
/// Below this, the language heard in a few words is a guess, and the caller's is a better one.
const SURE_LANGUAGE: f32 = 0.8;

/// How a note is read.
#[derive(Clone, Copy, Debug, Default)]
pub struct NoteOptions<'a> {
    /// The spoken language as a BCP 47 tag or the model's code; `None` detects it.
    pub language: Option<&'a str>,
    /// The language to take when the detection is not sure, which one short word often leaves it.
    pub likely: Option<&'a str>,
}

/// What was said in `audio` (16 kHz mono) as one line, or `None` when nothing was understood.
pub fn note(
    engine: &dyn SpeechEngine,
    audio: &[f32],
    options: NoteOptions<'_>,
    cancel: &CancelToken,
) -> Result<Option<String>> {
    cancel.check()?;
    let whole = Envelope::new(audio);
    let total = whole.duration_ms();
    let runs = whole.voiced_runs(0, total);
    let (Some(first), Some(last)) = (runs.first(), runs.last()) else { return Ok(None) };
    let audible_ms = u64::from(whole.voiced_between(0, total)) * FRAME_MS;
    if audible_ms < MIN_AUDIBLE_MS {
        return Ok(None);
    }
    // The silence around the words only invites the model to fill it.
    let audio = &audio[sample(first.0.saturating_sub(MARGIN_MS), audio)..sample(last.1 + MARGIN_MS, audio)];
    let envelope = Envelope::new(audio);

    let language = match options.language {
        Some(tag) => engine.language(tag).ok_or_else(|| SpeechError::Engine(format!("the model cannot read {tag}")))?,
        None => {
            let heard = engine.detect_language(audio, cancel)?;
            let likely = options.likely.and_then(|tag| engine.language(tag));
            likely.filter(|_| heard.probability < SURE_LANGUAGE).unwrap_or(heard.language)
        }
    };
    let mut stage = Stage::new(&envelope, &language, false);
    let mut words = Vec::new();
    let request = Request { language: &language, prompt: None };
    engine.recognize(audio, &request, &mut |r| words.extend(stage.push(r.words)), cancel)?;
    cancel.check()?;
    words.extend(stage.finish());
    words.retain(|w| w.filler != Some(FillerKind::Sound));

    if !trusted(&words, audible_ms, voiced_ms(audio) >= MIN_VOICED_MS) {
        return Ok(None);
    }
    let lines: Vec<String> = captions::sentences(&words, &language).into_iter().map(|s| s.text).collect();
    let text = lines.join(if unspaced(&language) { "" } else { " " });
    let text = text.trim();
    Ok((!text.is_empty() && !invented(text)).then(|| capitalized(text, &language)))
}

/// Whether the words can be what was said: some are there, they fit into the sound, and the model
/// was sure of them.
fn trusted(words: &[Word], audible_ms: u64, voice: bool) -> bool {
    if words.is_empty() || words.len() as f32 > 2.0 + WORDS_PER_SECOND * audible_ms as f32 / 1000.0 {
        return false;
    }
    let mean = words.iter().map(|w| w.probability).sum::<f32>() / words.len() as f32;
    mean >= if voice { SURE } else { SURE_WHISPER }
}

/// How much of the sound has the tone of a voice: it repeats itself 70 to 400 times a second, as
/// vowels do and hiss, wind, taps and mains hum do not.
fn voiced_ms(audio: &[f32]) -> u64 {
    // A quarter of the rate keeps every pitch in question and costs a sixteenth of the work.
    const RATE: usize = SAMPLE_RATE as usize / 4;
    const WINDOW: usize = RATE * 40 / 1000;
    const STEP: usize = RATE * 20 / 1000;
    const SHORT: usize = RATE / 400;
    const LONG: usize = RATE / 70;
    let slow: Vec<f32> = audio.chunks_exact(4).map(|c| c.iter().sum::<f32>() / 4.0).collect();
    let mut voiced = 0;
    for start in (0..slow.len().saturating_sub(WINDOW + LONG + 1)).step_by(STEP) {
        let likeness = |lag: usize| {
            let (a, b) = (&slow[start..start + WINDOW], &slow[start + lag..start + lag + WINDOW]);
            let (mut ab, mut aa, mut bb) = (0.0f32, 1e-9f32, 1e-9f32);
            for (x, y) in a.iter().zip(b) {
                ab += x * y;
                aa += x * x;
                bb += y * y;
            }
            (ab / (aa * bb).sqrt(), aa / WINDOW as f32)
        };
        // -60 dBFS: a quieter window holds nothing to hear.
        if likeness(0).1 < 1e-6 {
            continue;
        }
        // A peak, and not the slope a slow hum leaves over all these lags.
        let near: Vec<f32> = (SHORT - 1..=LONG + 1).map(|lag| likeness(lag).0).collect();
        if near.windows(3).any(|w| w[1] >= 0.7 && w[1] > w[0] && w[1] >= w[2]) {
            voiced += 1;
        }
    }
    voiced * 20
}

/// Whole notes that Whisper writes for sound without words, in lower case and with letters only:
/// the credits and farewells its training subtitles end with. A person who says exactly one of
/// these is told that it was not understood, and can type it.
const INVENTED: &[&str] = &[
    "teşekkürler",
    "teşekkürederim",
    "izlediğiniziçinteşekkürler",
    "izlediğiniziçinteşekkürederim",
    "you",
    "bye",
    "byebye",
    "thankyou",
    "thankyouverymuch",
    "thankyousomuch",
    "thanksforwatching",
    "thankyouforwatching",
    "vielendank",
    "vielendankfürszuschauen",
    "tschüss",
    "gracias",
    "graciasporverelvideo",
    "спасибо",
    "спасибозапросмотр",
    "спасибозавнимание",
    "продолжениеследует",
    "ご視聴ありがとうございました",
    "ありがとうございました",
    "谢谢",
    "谢谢大家",
    "谢谢观看",
    "谢谢收看",
];

/// The same, for the credits that go on with a name or an address.
const INVENTED_PARTS: &[&str] = &[
    "altyazımk",
    "aboneolmayıunutmayın",
    "videoyubeğenmeyiunutmayın",
    "subtitlesby",
    "captionsby",
    "transcriptionby",
    "amaraorg",
    "untertitelimauftrag",
    "subtítulospor",
    "subtítulosrealizados",
    "субтитрысделал",
    "субтитрысоздавал",
    "редакторсубтитров",
    "チャンネル登録をお願い",
    "字幕by",
    "字幕由",
    "请不吝点赞",
];

/// Whether `text` is one of the sentences the model makes up.
fn invented(text: &str) -> bool {
    // Turkish's capital dotted İ lowers to an i and a combining dot, which is no letter.
    let letters: String = text.to_lowercase().chars().filter(|c| c.is_alphanumeric()).collect();
    INVENTED.contains(&letters.as_str()) || INVENTED_PARTS.iter().any(|part| letters.contains(part))
}

/// The note with a capital first letter, which a hesitation left out before it may have taken.
fn capitalized(text: &str, language: &str) -> String {
    let mut letters = text.chars();
    match letters.next() {
        Some('i') if matches!(language, "tr" | "az") => format!("İ{}", letters.as_str()),
        Some(first) => first.to_uppercase().chain(letters).collect(),
        None => String::new(),
    }
}
