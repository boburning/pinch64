// SPDX-License-Identifier: GPL-3.0-or-later

use super::*;
use std::time::Duration;

/// Test pictures are drawn for this size and keep every second pixel.
const W: usize = 320;
const H: usize = 240;
type Rgb = [u8; 3];

/// Judge shown pictures per pixel. It shares no code or grid with the limiter.
/// Returns the most flashes in any second, for luminance and saturated red.
fn judge(pictures: &[Vec<Rgb>]) -> [usize; 2] {
    judge_at(pictures, |i| {
        Duration::from_nanos(i as u64 * 1_000_000_000 / 60)
    })
}

pub(crate) fn judge_at(pictures: &[Vec<Rgb>], time: impl Fn(usize) -> Duration) -> [usize; 2] {
    const SECOND: Duration = Duration::from_secs(1);
    const TOGETHER: Duration = Duration::from_millis(50);
    // Every fourth pixel each way: 40 by 30, and windows of a third of that.
    const X: usize = 40;
    const Y: usize = 30;
    let linear: [f64; 256] = std::array::from_fn(|v| {
        let v = v as f64 / 255.;
        if v <= 0.04045 {
            v / 12.92
        } else {
            ((v + 0.055) / 1.055).powf(2.4)
        }
    });
    // Luminance, red share, u' and v'.
    let state = |p: Rgb| -> [f64; 4] {
        let [r, g, b] = p.map(|v| linear[v as usize]);
        let x = 0.4124 * r + 0.3576 * g + 0.1805 * b;
        let y = 0.2126 * r + 0.7152 * g + 0.0722 * b;
        let z = 0.0193 * r + 0.1192 * g + 0.9505 * b;
        let d = x + 15. * y + 3. * z;
        // Black has no color. Take it for white.
        let (u, v) = if d < 1e-3 {
            (0.1978, 0.4683)
        } else {
            (4. * x / d, 9. * y / d)
        };
        [y, if d < 1e-3 { 0. } else { r / (r + g + b) }, u, v]
    };
    let mut worst = [0; 2];
    for (red, worst) in [false, true].into_iter().zip(&mut worst) {
        // For each pixel its extreme, direction and the pictures of its changes.
        let mut track = vec![(None::<[f64; 4]>, 0i8, Vec::<Duration>::new()); X * Y];
        // For each window whether it changes now, down and up, and when it did.
        let mut windows = vec![([false; 2], [Vec::<Duration>::new(), Vec::new()]); 5 * 10];
        for (n, picture) in pictures.iter().enumerate() {
            let n = time(n);
            let mut now = vec![None; X * Y];
            for (at, (extreme, side, changes)) in track.iter_mut().enumerate() {
                let next = state(picture[(at / X * 4 + 1) * W / 2 + at % X * 4 + 1]);
                let Some(old) = *extreme else {
                    *extreme = Some(next);
                    continue;
                };
                let changed = if red {
                    let far = (next[2] - old[2]).hypot(next[3] - old[3]) > 0.2;
                    let to_red = next[1] >= 0.8 && *side <= 0;
                    let from_red = old[1] >= 0.8 && *side >= 0;
                    (far && (to_red || from_red)).then_some(if to_red { 1 } else { -1 })
                } else if next[0] - old[0] >= 0.1 && *side <= 0 && old[0] < 0.8 {
                    Some(1)
                } else if old[0] - next[0] >= 0.1 && *side >= 0 && next[0] < 0.8 {
                    Some(-1)
                } else {
                    None
                };
                if let Some(new) = changed {
                    (*side, *extreme) = (new, Some(next));
                    changes.push(n);
                } else if !red && f64::from(*side) * (next[0] - old[0]) > 0.
                    || red && (*side > 0) == (next[1] > old[1])
                {
                    *extreme = Some(next);
                }
                changes.retain(|&then| n - then < SECOND);
                now[at] = changes.last().copied().filter(|&then| n - then < TOGETHER);
            }
            // Changes that a quarter of some window makes together, one way.
            let mut window = windows.iter_mut();
            for top in (0..=Y - 10).step_by(5) {
                for left in (0..=X - 13).step_by(3) {
                    let (together, events) = window.next().unwrap();
                    for ((way, together), events) in
                        [-1, 1].into_iter().zip(together).zip(&mut *events)
                    {
                        let changed = (top..top + 10)
                            .flat_map(|y| (left..left + 13).map(move |x| y * X + x))
                            .filter(|&at| track[at].1 == way)
                            .filter_map(|at| now[at]);
                        // One half of the window can start while the other
                        // still counts.
                        let last = events.last().copied();
                        let new = changed
                            .clone()
                            .filter(|&then| last.is_none_or(|n| then >= n + TOGETHER));
                        let count = changed.count();
                        if count >= 33 && (!*together || new.count() >= 33) {
                            events.push(n);
                        }
                        *together = count >= 33;
                        events.retain(|&then| n - then < SECOND);
                    }
                    // A flash goes there and back.
                    *worst = (*worst).max(events[0].len().min(events[1].len()));
                }
            }
        }
    }
    worst
}

fn run(pictures: &[Vec<Rgb>]) -> Vec<Vec<Rgb>> {
    let mut limiter = Limiter::default();
    pictures
        .iter()
        .enumerate()
        .map(|(n, picture)| {
            let mut buffer = SharedPixelBuffer::<Rgba8Pixel>::new(W as u32 / 2, H as u32 / 2);
            for (to, &[r, g, b]) in buffer.make_mut_slice().iter_mut().zip(picture) {
                *to = Rgba8Pixel::new(r, g, b, 255);
            }
            let shown = limiter.show(buffer, n as f64 / 60.);
            shown.as_slice().iter().map(|p| [p.r, p.g, p.b]).collect()
        })
        .collect()
}

pub(crate) fn paint(count: usize, color: impl Fn(usize, usize, usize) -> Rgb) -> Vec<Vec<Rgb>> {
    (0..count)
        .map(|n| {
            let rows = (0..H).step_by(2);
            rows.flat_map(|y| (0..W).step_by(2).map(move |x| (x, y)))
                .map(|(x, y)| color(n, x, y))
                .collect()
        })
        .collect()
}

pub(crate) fn gray(luminance: f64) -> Rgb {
    let v = if luminance <= 0.0031308 {
        luminance * 12.92
    } else {
        1.055 * luminance.powf(1. / 2.4) - 0.055
    };
    [(v * 255.).round() as u8; 3]
}

/// Hills, sky and trees that move past.
pub(crate) fn scene(n: usize, x: usize, y: usize) -> Rgb {
    let x = x + 2 * n;
    let hill = 130. + 30. * (x as f64 / 47.).sin();
    if (x % 61) < 9 && y > 90 {
        [90, 50, 20]
    } else if y as f64 > hill {
        [40, (110 + (x * 7 + y * 13) % 20) as u8, 30]
    } else {
        [110, 160, (190 + y / 4) as u8]
    }
}

/// On for the first half of each period.
pub(crate) fn on(n: usize, hertz: f64) -> bool {
    (n as f64 * hertz / 60. + 1e-9).fract() < 0.5
}

const BLACK: Rgb = [0; 3];
const WHITE: Rgb = [255; 3];

#[test]
fn large_flashes_stay_at_three_a_second() {
    type Paint = Box<dyn Fn(usize, usize, usize) -> Rgb>;
    let mut cases: Vec<(String, Paint)> = Vec::new();
    for hertz in [4., 5., 7.5, 10., 15., 30.] {
        for first in [false, true] {
            if first && ![4., 10.].contains(&hertz) {
                continue;
            }
            cases.push((
                format!("{hertz} Hz, bright first: {first}"),
                Box::new(move |n, _, _| if on(n, hertz) == first { WHITE } else { BLACK }),
            ));
        }
    }
    let mut add = |name: &str, paint: Paint| cases.push((name.into(), paint));
    add(
        "one in six",
        Box::new(|n, _, _| if n % 6 == 0 { WHITE } else { BLACK }),
    );
    add(
        "low contrast",
        Box::new(|n, _, _| gray(if on(n, 10.) { 0.4 } else { 0.2 })),
    );
    add(
        "smooth",
        Box::new(|n, _, _| gray(0.5 - 0.5 * (n as f64 / 60. * 6. * std::f64::consts::TAU).cos())),
    );
    add(
        "a quarter",
        Box::new(|n, x, y| {
            if x < W / 2 && y < H / 2 && on(n, 10.) {
                WHITE
            } else {
                scene(0, x, y)
            }
        }),
    );
    for hertz in [5., 10., 30.] {
        for (name, strobe) in [("black", BLACK), ("white", WHITE)] {
            add(
                &format!("scene with {name} at {hertz} Hz"),
                Box::new(move |n, x, y| if on(n, hertz) { scene(n, x, y) } else { strobe }),
            );
        }
    }
    add(
        "red and black",
        Box::new(|n, _, _| if on(n, 10.) { [255, 0, 0] } else { BLACK }),
    );
    add(
        "red and gray",
        Box::new(|n, _, _| {
            if on(n, 10.) {
                [255, 0, 0]
            } else {
                gray(0.2126)
            }
        }),
    );
    add(
        "a small step inside each flash",
        Box::new(|n, _, _| {
            gray(match n % 12 {
                0 => 1.,
                1..=10 => 0.75,
                _ => 0.,
            })
        }),
    );
    add(
        "bursts",
        Box::new(|n, _, _| {
            if n % 60 < 36 && on(n, 10.) {
                WHITE
            } else {
                BLACK
            }
        }),
    );
    add(
        "bursts over a scene",
        Box::new(|n, x, y| {
            if n % 60 < 36 && on(n, 10.) {
                WHITE
            } else {
                scene(n, x, y)
            }
        }),
    );
    add(
        "red over a scene",
        Box::new(|n, x, y| {
            if on(n, 10.) {
                [255, 0, 0]
            } else {
                scene(n, x, y)
            }
        }),
    );
    for (name, color) in cases {
        let pictures = paint(120, color);
        let shown = run(&pictures);
        let (before, after) = (judge(&pictures), judge(&shown));
        assert!(before.iter().any(|&count| count > 3), "{name}: {before:?}");
        assert!(after.iter().all(|&count| count <= 3), "{name}: {after:?}");
    }
}

#[test]
fn ordinary_pictures_are_shown_as_they_are() {
    let check = |x: usize, y: usize| {
        if (x / 32 + y / 32).is_multiple_of(2) {
            WHITE
        } else {
            BLACK
        }
    };
    let cases: [(&str, Vec<Vec<Rgb>>); 8] = [
        (
            "cuts",
            paint(240, |n, x, y| scene(n / 30 * 95, x, (y + n / 30 * 70) % H)),
        ),
        (
            "2 Hz",
            paint(240, |n, _, _| if on(n, 2.) { WHITE } else { BLACK }),
        ),
        ("pan", paint(240, |n, x, y| scene(2 * n, x, y))),
        ("scroll", paint(240, |n, x, y| check(x + n, y))),
        (
            "fade",
            paint(240, |n, x, y| {
                let light = 0.5 + 0.5 * (n as f64 / 60. * std::f64::consts::TAU).cos();
                scene(0, x, y).map(|v| (f64::from(v) * light) as u8)
            }),
        ),
        (
            "explosion",
            paint(240, |n, x, y| {
                let light = 255. * (-(n.saturating_sub(60) as f64) / 15.).exp();
                let light = if n < 60 { 0. } else { light };
                scene(n, x, y).map(|v| (f64::from(v) + light).min(255.) as u8)
            }),
        ),
        (
            "flicker",
            paint(240, |n, _, _| gray(if on(n, 30.) { 0.3 } else { 0.38 })),
        ),
        (
            "small",
            paint(240, |n, x, y| {
                if (100..148).contains(&x) && (100..132).contains(&y) && on(n, 10.) {
                    WHITE
                } else {
                    scene(n, x, y)
                }
            }),
        ),
    ];
    for (name, pictures) in cases {
        let shown = run(&pictures);
        let changed = pictures.iter().zip(&shown).filter(|(a, b)| a != b).count();
        assert_eq!(changed, 0, "{name}: {:?}", judge(&pictures));
    }
}

#[test]
fn dimming_keeps_the_scene_and_ends_with_the_flashing() {
    // Two seconds of flashes over a scene, then only the scene.
    let end = 120;
    let pictures = paint(end + 120, |n, x, y| {
        if n < end && on(n, 10.) {
            WHITE
        } else {
            scene(n, x, y)
        }
    });
    let shown = run(&pictures);
    let after = pictures[end..].iter().zip(&shown[end..]);
    let dimmed = after.take_while(|(a, b)| a != b).count();
    assert!((20..100).contains(&dimmed), "{dimmed}");
    assert!(pictures[end + dimmed..] == shown[end + dimmed..]);
    assert!(judge(&shown).iter().all(|&count| count <= 3));

    let (picture, dim) = (&pictures[end], &shown[end]);
    let sum = |p: &Rgb| p.iter().map(|&v| u32::from(v)).sum::<u32>();
    assert!(dim.iter().map(sum).sum::<u32>() * 2 < picture.iter().map(sum).sum());
    // What was brighter still is, and different colors stay different.
    let mut shades = std::collections::BTreeMap::new();
    for (from, to) in picture.iter().flatten().zip(dim.iter().flatten()) {
        assert_eq!(*shades.entry(*from).or_insert(*to), *to);
    }
    assert!(shades.values().is_sorted());
    assert!(
        shades
            .values()
            .collect::<std::collections::BTreeSet<_>>()
            .len()
            > 20
    );
}

#[test]
fn a_flash_goes_on_through_other_picture_sizes() {
    let mut limiter = Limiter::default();
    let mut dimmed = 0;
    for n in 0..120 {
        let (width, height) = [(320, 240), (640, 480), (256, 224), (20, 10), (1, 1)][n / 5 % 5];
        let mut picture = SharedPixelBuffer::<Rgba8Pixel>::new(width, height);
        let value = if on(n, 10.) { 255 } else { 0 };
        let color = Rgba8Pixel::new(value, value, value, 255);
        picture.make_mut_slice().fill(color);
        let shown = limiter.show(picture, n as f64 / 60.);
        assert_eq!((shown.width(), shown.height()), (width, height));
        assert!(shown.as_slice().iter().all(|pixel| pixel.a == 255));
        dimmed += usize::from(shown.as_slice()[0] != color);
    }
    assert!(dimmed > 30, "{dimmed}");
}

#[test]
fn turning_the_picture_off_and_on_is_a_flash() {
    let mut limiter = Limiter::default();
    let mut dimmed = 0;
    for n in 0..120 {
        if on(n, 10.) {
            let mut picture = SharedPixelBuffer::<Rgba8Pixel>::new(320, 240);
            picture
                .make_mut_slice()
                .fill(Rgba8Pixel::new(255, 255, 255, 255));
            let shown = limiter.show(picture, n as f64 / 60.);
            dimmed += usize::from(shown.as_slice()[0].r < 100);
        } else {
            limiter.blank(n as f64 / 60.);
        }
    }
    // All but the first four times that it was on: three flashes.
    assert_eq!(dimmed, 60 - 12);
}

#[test]
fn any_repeating_flash_stays_at_three_a_second() {
    // Full pictures of one shade need no judge for areas.
    fn flashes(shades: &[f32]) -> usize {
        let (mut extreme, mut side) = (shades[0], 0);
        let mut changes = Vec::new();
        for (n, &shade) in shades.iter().enumerate() {
            let step = shade - extreme;
            let way = if step > 0. { 1 } else { -1 };
            if way == side {
                extreme = shade;
            } else if step.abs() >= 0.1 && shade.min(extreme) < 0.8 {
                (extreme, side) = (shade, way);
                changes.push((n, way));
            }
        }
        let within = |n: usize, way| {
            let near = |&&(at, side): &&(usize, i32)| side == way && (n..n + 60).contains(&at);
            changes.iter().filter(near).count()
        };
        (0..shades.len())
            .map(|n| within(n, 1).min(within(n, -1)))
            .max()
            .unwrap()
    }
    let mut seed = 1u32;
    let mut random = |below: u32| {
        seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        (seed >> 8) % below
    };
    let mut fast = 0;
    for _ in 0..100 {
        let period: Vec<(u8, usize)> = (0..2 + random(4))
            .map(|_| (random(256) as u8, 1 + random(8) as usize))
            .collect();
        let once = period.iter().flat_map(|&(v, n)| std::iter::repeat_n(v, n));
        let mut limiter = Limiter::default();
        let (before, after): (Vec<_>, Vec<_>) = once
            .cycle()
            .take(120)
            .enumerate()
            .map(|(n, v)| {
                let mut picture = SharedPixelBuffer::<Rgba8Pixel>::new(48, 36);
                let slice = picture.make_mut_slice();
                slice.fill(Rgba8Pixel::new(v, v, v, 255));
                let shown = limiter.show(picture, n as f64 / 60.).as_slice()[0].r;
                (limiter.linear[v as usize], limiter.linear[shown as usize])
            })
            .unzip();
        fast += usize::from(flashes(&before) > 3);
        assert!(flashes(&after) <= 3, "{period:?}");
    }
    assert!(fast > 30, "{fast}");
}
