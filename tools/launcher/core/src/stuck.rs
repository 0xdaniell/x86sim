//! Whether a video of a screen got stuck: it stood still, or it went round in a circle of 2 to 4 screens (a redirect
//! loop, an agent or a test tapping back and forth). `x86sim capture check VIDEO`, and a capture bundle's summary.
//! Only pixels: ffmpeg gives frames as small as a [`Sample`], which tells movement from a caret, a spinner or the clock.
use crate::json::Schema;
use crate::ring::Sample;
use anyhow::{bail, Context, Result};
use schemars::JsonSchema;
use serde::Serialize;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

/// Frames a second that are looked at
const FPS: f64 = 8.0;
/// The frames' size (a Sample of an iPhone's screen has about as many)
const SIZE: (usize, usize) = (152, 328);
/// A screen counts once it stood still this long: what passes by in a transition doesn't
const SETTLED: f64 = 0.25;
/// Screens at rest are one when no more than this share of them differs (a tab bar still settling is 0.5%, two sparse
/// tabs 2.3%)
const SAME: f64 = 0.01;
/// The most screens in a circle
const CIRCLE: usize = 4;
/// Rounds that make a circle
const ROUNDS: usize = 3;
/// Seconds without movement that are worth saying
pub const STILL: f64 = 5.0;

#[derive(Debug, Clone, PartialEq, Serialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    /// one screen, no movement
    Still,
    /// the same screens in the same order, again and again
    Loop,
}

#[derive(Debug, Clone, PartialEq, Serialize, JsonSchema)]
pub struct Stretch {
    pub kind: Kind,
    pub from_ms: u64,
    pub to_ms: u64,
    /// different screens in it (still: 1; a loop: 2 to 4)
    pub screens: usize,
    /// a loop's full rounds (still: 1)
    pub rounds: usize,
}

/// `x86sim capture check --json`: where a video of a screen stood still or went round in a circle
#[derive(Debug, Clone, Default, Serialize, JsonSchema)]
pub struct Check {
    pub schema: Schema<1>,
    pub file: PathBuf,
    pub duration_ms: u64,
    /// different screens that came to rest
    pub screens: usize,
    /// in the order they began; a screen that stands still inside a loop is there too
    pub stuck: Vec<Stretch>,
}

impl Check {
    /// One line for each stretch
    pub fn lines(&self) -> Vec<String> {
        let s = |ms: u64| format!("{:.1} s", ms as f64 / 1000.0);
        let line = |x: &Stretch| {
            let when = if x.to_ms == self.duration_ms { format!("the last {}", s(x.to_ms - x.from_ms)) } else { format!("{} from {}", s(x.to_ms - x.from_ms), s(x.from_ms)) };
            match x.kind {
                Kind::Still => format!("stood still for {when}"),
                Kind::Loop => format!("went round the same {} screens {} times in {when}", x.screens, x.rounds),
            }
        };
        self.stuck.iter().map(line).collect()
    }
}

/// A screen at rest, from its first frame to the next one that moved
struct Rest {
    id: usize,
    from: f64,
    to: f64,
}

/// Takes the frames in order; keeps one sample per different screen
#[derive(Default)]
struct Watch {
    /// the frame movement was last seen on, and when
    at: Option<(Sample, f64)>,
    screens: Vec<Sample>,
    rests: Vec<Rest>,
}

impl Watch {
    fn frame(&mut self, t: f64, s: Sample) {
        if self.at.as_ref().is_some_and(|(a, _)| a.change(&s) <= Sample::SHARE) {
            return;
        }
        self.moved(t);
        self.at = Some((s, t));
    }

    fn moved(&mut self, t: f64) {
        let Some((s, from)) = self.at.take().filter(|x| t - x.1 >= SETTLED) else { return };
        let id = self.screens.iter().position(|k| k.change(&s) <= SAME).unwrap_or_else(|| {
            self.screens.push(s);
            self.screens.len() - 1
        });
        self.rests.push(Rest { id, from, to: t });
    }

    fn end(mut self, t: f64, still: f64) -> (usize, Vec<Stretch>) {
        self.moved(t);
        let ms = |t: f64| (t * 1000.0).round() as u64;
        let mut out: Vec<Stretch> = self.rests.iter().filter(|r| r.to - r.from >= still).map(|r| Stretch { kind: Kind::Still, from_ms: ms(r.from), to_ms: ms(r.to), screens: 1, rounds: 1 }).collect();
        // one screen after itself (it blinked) is one step
        let mut steps: Vec<Rest> = vec![];
        for r in self.rests {
            match steps.last_mut().filter(|l| l.id == r.id) {
                Some(l) => l.to = r.to,
                None => steps.push(r),
            }
        }
        let mut i = 0;
        while i < steps.len() {
            let len = |p: usize| p + (i + p..steps.len()).take_while(|&k| steps[k].id == steps[k - p].id).count();
            match (2..=CIRCLE).map(|p| (p, len(p))).find(|(p, n)| *n >= p * ROUNDS) {
                Some((p, n)) => {
                    let screens = steps[i..i + p].iter().map(|r| r.id).collect::<std::collections::BTreeSet<_>>().len();
                    out.push(Stretch { kind: Kind::Loop, from_ms: ms(steps[i].from), to_ms: ms(steps[i + n - 1].to), screens, rounds: n / p });
                    i += n;
                }
                None => i += 1,
            }
        }
        out.sort_by_key(|s| s.from_ms);
        (self.screens.len(), out)
    }
}

/// Looks through a video. `still`: the seconds without movement that count
pub fn check(file: &Path, still: f64) -> Result<Check> {
    anyhow::ensure!(file.is_file(), "{}: no such file", file.display());
    let mut url = std::ffi::OsString::from("file:");
    url.push(file);
    let mut ff = Command::new("ffmpeg")
        .args(["-nostdin", "-loglevel", "error", "-timelimit", "300", "-i"])
        .arg(url)
        .args(["-an", "-vf", &format!("fps={FPS},scale={}:{}:flags=neighbor", SIZE.0, SIZE.1), "-pix_fmt", "rgb24", "-f", "rawvideo", "-"])
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .with_context(|| crate::hosttools::missing("ffmpeg").unwrap_or_else(|| "ffmpeg".into()))?;
    let mut o = ff.stdout.take().context("ffmpeg's output")?;
    let (mut w, mut n, mut px) = (Watch::default(), 0u64, vec![0u8; SIZE.0 * SIZE.1 * 3]);
    while o.read_exact(&mut px).is_ok() {
        w.frame(n as f64 / FPS, Sample::of_rgb(SIZE.0, SIZE.1, &px));
        n += 1;
    }
    if !ff.wait()?.success() || n == 0 {
        bail!("{}: not a video ffmpeg reads", file.display());
    }
    let t = n as f64 / FPS;
    let (screens, stuck) = w.end(t, still);
    Ok(Check { file: file.into(), duration_ms: (t * 1000.0) as u64, screens, stuck, ..Default::default() })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A letter: a screen for that many eighths of a second; '-': a transition's frame, unlike any other
    fn watched(tape: &str) -> (usize, Vec<Stretch>) {
        let (mut w, mut n, mut last) = (Watch::default(), 0u32, ' ');
        for c in tape.chars() {
            n += 1;
            let v = if c == '-' { [n as u8, 255, 255] } else { [(c as u8 - b'a') * 40, 0, 0] };
            let mut px = v.repeat(1000);
            px[0] = (n % 2) as u8 * 255; // a caret
            px[3..if last == c { 3 } else { 18 }].fill(255); // a bar that settles as the screen comes up
            last = c;
            w.frame((n - 1) as f64 / FPS, Sample::of_rgb(10, 100, &px));
        }
        w.end(n as f64 / FPS, STILL)
    }

    #[test]
    fn finds_what_stands_still_and_what_goes_round() {
        let of = |tape: &str| watched(tape).1.into_iter().map(|s| (s.kind, s.screens, s.rounds)).collect::<Vec<_>>();
        // on through the app, at its own pace
        assert_eq!(watched("aaaaa-bbbb-ccccccccc-dddd-e"), (4, vec![]));
        // still at its end: five seconds from when the bar settled, caret and all
        let (_, s) = watched(&format!("aaaa-{}", "b".repeat(41)));
        assert_eq!(s, [Stretch { kind: Kind::Still, from_ms: 750, to_ms: 5750, screens: 1, rounds: 1 }]);
        // a circle of two, three and four; a round and a half more is said as whole rounds
        assert_eq!(of("ccc-aaa-bbb-aaa-bbb-aaa-bbb-aaa"), [(Kind::Loop, 2, 3)]);
        assert_eq!(of("aaabbbcccaaabbbcccaaabbbccc"), [(Kind::Loop, 3, 3)]);
        assert_eq!(of("aaabbbaaacccaaabbbaaacccaaabbbaaaccc"), [(Kind::Loop, 3, 3)]); // a, b, a, c
        // there and back twice is not one; nor is one screen that blinks
        assert_eq!(of("aaa-bbb-aaa-bbb-aaa-ccc"), []);
        assert_eq!(of("aaa-aaa-aaa-aaa-aaa"), []);
    }
}
