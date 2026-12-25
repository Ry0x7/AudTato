//! The demo's sounds, computed as they play: nothing here is recorded or sampled.
//! They share one key, so any mix of them sounds like it belongs together.

use std::f64::consts::{PI, TAU};

use audtato::domain::models::ChannelKind;

const CHORDS: [[i32; 3]; 4] = [[0, 3, 7], [-4, 0, 3], [3, 7, 10], [-2, 2, 5]];
const VIDEO: [i32; 8] = [15, 12, 19, 15, 24, 19, 15, 12];
const SPEECH: [i32; 7] = [0, 3, 0, 5, 3, 7, 5];
/// Two resonances per vowel
const VOWELS: [[f64; 2]; 4] = [
    [700.0, 1100.0],
    [450.0, 1600.0],
    [550.0, 850.0],
    [320.0, 900.0],
];

/// One sample of what a channel of this kind plays, `seconds` into an 8 second loop.
pub fn sample(kind: ChannelKind, seconds: f64) -> f32 {
    let t = seconds % 8.0;
    let sound = match kind {
        ChannelKind::Music => {
            let chord = CHORDS[t as usize / 2];
            let high = chord[(t * 4.0) as usize % 3];
            0.22 * pluck(t, 0.25, 10.0)
                * (tone(note(high + 12), t) + 0.4 * tone(note(high + 24), t))
                + 0.26 * pluck(t, 0.5, 4.0) * tone(note(chord[0] - 12), t)
        }
        ChannelKind::Game => {
            0.24 * ring(t, &[0.5, 0.75, 1.0, 4.5, 4.75, 5.5], 12.0, |s| {
                sweep(1100.0, 220.0, s)
            }) + 0.5 * ring(t, &[3.0, 6.5], 4.0, |s| sweep(160.0, 55.0, s))
        }
        ChannelKind::VoiceChat => voice(t, 0, &[(0.25, 2.25), (4.25, 5.75)]),
        ChannelKind::Mic => voice(t, -12, &[(2.5, 4.0), (5.75, 7.75)]),
        ChannelKind::Browser => {
            let t = t + 0.25;
            0.3 * pluck(t, 0.5, 9.0) * tone(note(VIDEO[(t * 2.0) as usize % 8]), t)
        }
        _ => {
            0.3 * ring(t, &[1.0, 5.0], 5.0, |s| tone(880.0, s))
                + 0.3 * ring(t, &[1.25, 5.25], 5.0, |s| tone(1318.5, s))
        }
    };
    sound as f32
}

fn tone(freq: f64, t: f64) -> f64 {
    (TAU * freq * t).sin()
}

fn note(semitones: i32) -> f64 {
    220.0 * (f64::from(semitones) / 12.0).exp2()
}

/// A tone falling quickly from one pitch to another.
fn sweep(from: f64, to: f64, s: f64) -> f64 {
    const RATE: f64 = 18.0;
    (TAU * ((from - to) * (1.0 - (-s * RATE).exp()) / RATE + to * s)).sin()
}

/// Loudness of a note played every `length` seconds. Both ends are eased so neither clicks.
fn pluck(t: f64, length: f64, fade: f64) -> f64 {
    let s = t % length;
    (s * 100.0).min((length - s) * 50.0).min(1.0) * (-s * fade).exp()
}

/// Plays `sound` from each start time, fading.
fn ring(t: f64, starts: &[f64], fade: f64, sound: impl Fn(f64) -> f64) -> f64 {
    starts
        .iter()
        .map(|at| t - at)
        .filter(|s| *s >= 0.0)
        .map(|s| (s * 200.0).min(1.0) * (-s * fade).exp() * sound(s))
        .sum()
}

/// Wordless speech: a new note and vowel four times a second.
fn voice(t: f64, pitch: i32, talks: &[(f64, f64)]) -> f64 {
    if !talks.iter().any(|(from, to)| (*from..*to).contains(&t)) {
        return 0.0;
    }
    let syllable = (t * 4.0) as usize;
    let freq = note(pitch + SPEECH[syllable % SPEECH.len()]);
    let near = |f: f64, center: f64| (-((f - center) / 220.0).powi(2)).exp();
    let [low, high] = VOWELS[syllable * 3 % VOWELS.len()];
    let hum: f64 = (1..=12)
        .map(|k| f64::from(k) * freq)
        .take_while(|f| *f < 2000.0)
        .map(|f| tone(f, t) * (near(f, low) + 0.4 * near(f, high) + 0.3 * freq / f))
        .sum();
    0.16 * hum * (PI * (t * 4.0 % 1.0)).sin()
}
