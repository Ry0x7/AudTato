//! The demo's sounds, computed as they play: nothing here is recorded or sampled.

use std::f32::consts::TAU;

use audtato::domain::models::ChannelKind;

const CHORDS: [[i32; 3]; 4] = [[0, 3, 7], [-4, 0, 3], [3, 7, 10], [-2, 2, 5]];
const VIDEO: [i32; 8] = [15, 12, 19, 15, 24, 19, 15, 12];
/// Two resonances per vowel
const VOWELS: [[f32; 2]; 5] = [
    [730.0, 1090.0],
    [270.0, 2290.0],
    [570.0, 840.0],
    [530.0, 1840.0],
    [300.0, 870.0],
];

/// One sample of what a channel of this kind plays, `seconds` into an 8 second loop.
pub fn sample(kind: ChannelKind, seconds: f64) -> f32 {
    let t = (seconds % 8.0) as f32;
    match kind {
        ChannelKind::Music => {
            let chord = CHORDS[t as usize / 2];
            let high = chord[(t * 4.0) as usize % 3];
            0.22 * pluck(t % 0.25, 10.0)
                * (tone(note(high + 12), t) + 0.4 * tone(note(high + 24), t))
                + 0.26 * pluck(t % 0.5, 4.0) * tone(note(chord[0] - 12), t)
        }
        ChannelKind::Game => {
            let shots = ring(t, &[0.5, 0.68, 0.86, 3.0, 4.4, 4.58, 6.5], 16.0, |s| {
                // Repeatable noise
                2.0 * ((s * 91_733.0).sin() * 43_758.547).rem_euclid(1.0) - 1.0
            });
            0.3 * shots
                + ring(t, &[3.0, 6.5], 3.0, |s| {
                    0.45 * tone(90.0 * (-s * 2.0).exp(), s)
                })
        }
        ChannelKind::VoiceChat => voice(t, 210.0, &[(0.2, 2.2), (4.2, 5.6)]),
        ChannelKind::Mic => voice(t, 120.0, &[(2.4, 4.0), (5.8, 7.8)]),
        ChannelKind::Browser => {
            0.4 * pluck((t + 0.25) % 0.5, 9.0)
                * tone(note(VIDEO[((t + 0.25) * 2.0) as usize % 8]), t)
        }
        _ => {
            0.4 * ring(t, &[1.0, 5.0], 5.0, |s| tone(880.0, s))
                + 0.4 * ring(t, &[1.15, 5.15], 4.0, |s| tone(1318.5, s))
        }
    }
}

fn tone(freq: f32, t: f32) -> f32 {
    (TAU * freq * t).sin()
}

fn note(semitones: i32) -> f32 {
    220.0 * (semitones as f32 / 12.0).exp2()
}

/// A note's loudness `s` seconds after it starts, rising just slowly enough not to click.
fn pluck(s: f32, fade: f32) -> f32 {
    (s * 60.0).min(1.0) * (-s * fade).exp()
}

/// Repeats `sound` from each start time, fading.
fn ring(t: f32, starts: &[f32], fade: f32, sound: impl Fn(f32) -> f32) -> f32 {
    starts
        .iter()
        .filter(|&&at| t >= at)
        .map(|at| (-(t - at) * fade).exp() * sound(t - at))
        .sum()
}

/// Babble: a buzzing pitch through two vowel resonances, a new vowel five times a second.
fn voice(t: f32, pitch: f32, talks: &[(f32, f32)]) -> f32 {
    if !talks.iter().any(|(from, to)| (*from..*to).contains(&t)) {
        return 0.0;
    }
    let syllable = (t * 5.0) as usize;
    let [low, high] = VOWELS[(syllable * 7) % 5];
    let freq = pitch * (1.0 + 0.12 * (syllable as f32 * 2.3).sin());
    let near = |f: f32, center: f32, width: f32| (-((f - center) / width).powi(2)).exp();
    let buzz: f32 = (1..)
        .map(|k| k as f32 * freq)
        .take_while(|f| *f < 3000.0)
        .map(|f| tone(f, t) * (near(f, low, 130.0) + 0.5 * near(f, high, 180.0) + 0.05))
        .sum();
    0.16 * buzz * (std::f32::consts::PI * (t * 5.0 % 1.0)).sin().powf(0.6)
}
