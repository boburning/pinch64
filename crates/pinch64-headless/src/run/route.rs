// SPDX-License-Identifier: GPL-3.0-or-later

//! Routes of `cartridge run` (`--route FILE`): controller input that waits
//! for the picture, and named actions whose request is reported.
//!
//! A route is a headless-only file around the shared script format:
//!
//! ```text
//! pinch64-route 1
//! program 9f86d081884c7d659a2feaa0c55ad015a3bf4f1b2b0b822cd15d6c15b0f00a08
//! grid 32x24
//! 40 0x1000 0 0
//! 41 0x0000 0 0
//! 60 wait title picture 32x24:HEX tol 6.00 hold 2 max 900
//! 0 0x8000 0 0
//! 2 0x0000 0 0
//! 30 mark star picture 32x24:HEX region 2,1,10,4 tol 8.00 max 3000
//! end 200
//! ```
//!
//! The lines after `program` and the optional `grid` form segments. A
//! segment is a script of its own: its change lines are those of
//! [`Script`], which parses them, with fields counted from the segment's
//! first request, and it starts like a script, with controller 1 at rest
//! and controllers 2 to 4 empty. The first segment starts at request 0.
//! Lines of a segment come in field order.
//!
//! `F wait NAME picture SIG [region X0,Y0,X1,Y1] tol T [hold K] [loop L]
//! max N` is the last line of its segment. From the segment's field `F`
//! on, the picture of each request is compared with `SIG`, while the
//! segment's input holds, or with `loop L` while the input of the
//! segment's fields `L` to `F - 1` repeats: the request `j` after field
//! `F` has the input of field `L + j mod (F - L)`. The wait is satisfied
//! by the `K`th request in a row whose picture is within `T` of `SIG`: the
//! next segment's field 0 is the request after it. If the `N` requests
//! from field `F` on do not satisfy it, the run stops after the last of
//! them.
//!
//! `F mark NAME picture ...`, with the same parts, steers nothing. It is
//! compared from its segment's field `F` on, through later segments, for
//! `N` requests or until `K` requests in a row match.
//!
//! `end F` is the last line: the run performs the requests before the
//! last segment's field `F` and stops.
//!
//! `count reads`, as the first line of a segment, counts that segment's
//! fields in reads of controller 1 since the segment's first request,
//! and not in requests: the fields of its script lines, the field at
//! which a mark or its wait is armed, a wait's `loop L` and `end F`. Most
//! games sample their controllers once for each of their frames, so
//! input counted in reads lands on the same frame of play however many
//! requests the game takes for it. A request has the controllers of the
//! script at the reads counted so far, and the count then goes up by the
//! connected button reads of controller 1 issued in that request. A wait
//! or mark is armed at the first request that begins with the count at
//! or past its field. `end F` stops the run after the request in which
//! the count reaches `F`, and that request arms every mark its reads
//! stepped over, so a route never completes with a mark it did not
//! compare. One request holds one value: where it holds two reads and
//! the script gives the second, before `end F`, other controllers, that
//! read is counted as late. `hold`, `max` and every reported request
//! stay requests.
//!
//! A distance is [`Signature::distance_in`] over the region, or over the
//! whole picture, and `tol 6.00` allows a distance of 600. A request
//! without a picture matches nothing and ends a row of matches. Every
//! reported request is counted from 0, like script fields.
//!
//! The route reads each request's scan-out after the request and chooses
//! only the controllers of the next one. For a segment that counts reads
//! it also takes how many times the request read controller 1, which the
//! run observes as `--controller-polls` does. It reads nothing else of
//! the guest and advances no time.
//!
//! A number the route parser reads has one spelling: decimal digits with
//! no sign and no leading zero. That is every field that starts a line,
//! `end`, `hold`, `loop`, `max`, the corners of a `region`, the sides of
//! the `grid` and the whole part of `tol`. The other words of a script
//! line are the shared parser's.
//!
//! A refusal names a line by its number and never repeats the line: a
//! route made for a private game is private, its signatures included.

use super::Scanout;
use super::picture::{Grid, Region, Signature};
use pinch64_core::ControllerState;
use pinch64_host::script::{Recorder, Script, Start};
use pinch64_host::sha256_hex;
use std::collections::HashSet;
use std::path::{Path, PathBuf};

/// The name on the first line of a route file.
const TAG: &str = "pinch64-route";
/// The grammar after the name.
const VERSION: u32 = 1;
/// The largest route file read, as for an `--input` script. A picture of
/// the default grid is about 1.5 KiB of text.
const ROUTE_LIMIT: u64 = 16 * 1024 * 1024;
/// The most characters of an action's name.
const NAME_LIMIT: usize = 32;
/// The largest `tol`, in hundredths: the largest distance there is.
const MAX_TOLERANCE: u32 = 25_500;
/// The options a route does not go with: those that fix the input or the
/// request count before the run, the other stop rules, a state file,
/// which does not say where in a route it was taken, and those that act
/// on the machine before a request named by its number, which a wait
/// moves.
const EXCLUDED: [&str; 13] = [
    "input",
    "poll_input",
    "movie",
    "movie_out",
    "verify_trace",
    "roundtrip_after",
    "state",
    "until_memory",
    "until_output",
    "pak_change",
    "disk_change",
    "say",
    "gameshark_presses",
];

#[derive(clap::Args)]
pub struct RouteOptions {
    /// Take the controllers from this route file instead of a script: a
    /// `pinch64-route 1` file of script segments, each ended by a `wait`
    /// for a picture, with `mark` lines that record when a picture is
    /// first seen, and a last `end` line (docs/TESTING.md, "Routes"). A
    /// segment that begins with `count reads` counts its fields in reads
    /// of controller 1 and not in requests. The
    /// run stops at the route's end, and --fields is the most requests it
    /// may take. A wait that times out stops the run. That, a mark that is
    /// not seen and a route that does not reach its end each fail the run.
    /// The report adds `route` with each action's request, guest ticks and
    /// distance. A wait retimes input to follow the picture, so a route's
    /// results are evidence within its tolerances only, never exact or
    /// accuracy evidence. Excludes options that fix the input or the
    /// request count before the run, --state, and --pak-change,
    /// --disk-change, --say and --gameshark-press, which act before a
    /// numbered request. --state-out and --shot-fields still count
    /// requests from the run's first.
    #[arg(
        long,
        value_name = "FILE",
        requires = "render",
        conflicts_with_all = EXCLUDED
    )]
    route: Option<PathBuf>,
    /// After the run, write the controllers the route applied as a script
    /// for --input to this new file: the `program` and `start` lines, one
    /// line per change at its request and `end` at the request count. An
    /// --input run of that many --fields with the same image and options
    /// repeats the route run exactly on the same machine. Written however
    /// the run ended.
    // The conflicts are those of --route: clap drops a requirement that
    // conflicts with an option given, and would then accept this alone.
    #[arg(
        long,
        value_name = "FILE",
        requires = "route",
        conflicts_with_all = EXCLUDED
    )]
    route_script_out: Option<PathBuf>,
}

impl RouteOptions {
    /// The file a run only reads, for the output alias check.
    pub fn input(&self) -> Option<(&'static str, &Path)> {
        self.route.as_deref().map(|path| ("--route", path))
    }

    /// The file a run writes, for the output alias check.
    pub fn output(&self) -> Option<(&'static str, &Path)> {
        self.route_script_out
            .as_deref()
            .map(|path| ("--route-script-out", path))
    }

    /// Refuse a resolved script that exists: it is always a new file.
    pub fn check_output(&self) -> Result<(), String> {
        match &self.route_script_out {
            Some(path) if path.symlink_metadata().is_ok() => Err(format!(
                "--route-script-out: {} already exists; name a new file",
                path.display()
            )),
            _ => Ok(()),
        }
    }

    /// Read and parse the `--route` file, if any.
    pub fn read(&self) -> Result<Option<Route>, String> {
        let Some(path) = &self.route else {
            return Ok(None);
        };
        let bytes = crate::case::read_bounded(path, ROUTE_LIMIT, "--route")
            .map_err(|error| error.to_string())?;
        let label = format!("--route {}", path.display());
        let sha256 = sha256_hex(&bytes);
        let text =
            String::from_utf8(bytes).map_err(|_| format!("{label}: the route is not UTF-8"))?;
        Route::parse(&text, sha256)
            .map(Some)
            .map_err(|error| format!("{label}: {error}"))
    }

    /// Start `route` on the booted cartridge `program`, whose run starts
    /// as `start`. `excluded` names attached hardware that a script with a
    /// declared start refuses, and its option: the resolved script
    /// declares its start, so no run with that hardware could replay it.
    pub fn start(
        &self,
        route: Route,
        program: &str,
        start: &Start,
        excluded: Option<(&str, &str)>,
    ) -> Result<Run<'_>, String> {
        if route.program != program {
            return Err(format!(
                "--route: the route is for program {}, not the loaded {program}",
                route.program
            ));
        }
        let script_out = self.route_script_out.as_deref();
        if let (Some(_), Some((what, option))) = (script_out, excluded) {
            return Err(format!(
                "--route-script-out: the resolved script declares a start without {what}, so no --input run with {option} could replay it; omit one of the two"
            ));
        }
        Ok(Run {
            script_out: script_out.map(|path| (path, Recorder::new(program, start))),
            pending: [None; 4],
            runner: Runner::new(route),
        })
    }
}

/// A number as a route writes it: decimal digits with no sign and no
/// leading zero, so that a number has one spelling. `0` is itself.
fn decimal(text: &str) -> Option<u32> {
    let digits = !text.is_empty() && text.bytes().all(|byte| byte.is_ascii_digit());
    let canonical = digits && (text == "0" || !text.starts_with('0'));
    canonical.then(|| text.parse().ok()).flatten()
}

/// What an action does once its picture is seen.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Kind {
    /// Ends its segment: the next one starts after the match.
    Wait,
    /// Records the request and steers nothing.
    Mark,
}

impl Kind {
    fn name(self) -> &'static str {
        match self {
            Self::Wait => "wait",
            Self::Mark => "mark",
        }
    }
}

/// A named picture to look for.
#[derive(Debug)]
struct Action {
    name: String,
    kind: Kind,
    picture: Signature,
    /// The cells compared: all of them unless the line has a `region`.
    region: Region,
    /// The largest distance that matches.
    tolerance: u32,
    /// How many requests in a row must match.
    hold: u32,
    /// How many requests are compared, from the one it is armed at.
    max: u32,
}

impl Action {
    /// Parse the words of an action line at `field` after its field and
    /// kind. Returns the action and, for a wait with `loop L`, `L`: the
    /// field of its segment from which the input repeats while it waits.
    ///
    /// No error repeats a word of the line: see the module's last rule.
    fn parse(
        kind: Kind,
        field: u32,
        words: &[&str],
        grid: Grid,
    ) -> Result<(Self, Option<u32>), String> {
        let usage = || {
            format!(
                "expected `FIELD {} NAME picture SIG [region X0,Y0,X1,Y1] tol T [hold K] {}max N`",
                kind.name(),
                match kind {
                    Kind::Wait => "[loop L] ",
                    Kind::Mark => "",
                }
            )
        };
        let [name, "picture", picture, rest @ ..] = words else {
            return Err(usage());
        };
        let (region, rest) = match rest {
            ["region", region, rest @ ..] => (Some(*region), rest),
            _ => (None, rest),
        };
        let ["tol", tolerance, rest @ ..] = rest else {
            return Err(usage());
        };
        let (hold, rest) = match rest {
            ["hold", hold, rest @ ..] => (Some(*hold), rest),
            _ => (None, rest),
        };
        let (repeat, rest) = match rest {
            ["loop", from, rest @ ..] => (Some(*from), rest),
            _ => (None, rest),
        };
        let ["max", max] = rest else {
            return Err(usage());
        };
        let named = (1..=NAME_LIMIT).contains(&name.len())
            && name
                .bytes()
                .all(|byte| matches!(byte, b'a'..=b'z' | b'0'..=b'9' | b'_' | b'-'));
        if !named {
            return Err(format!(
                "a name is 1 to {NAME_LIMIT} of the characters a-z, 0-9, `_` and `-`"
            ));
        }
        let picture: Signature = picture
            .parse()
            .map_err(|error| format!("picture: {error}"))?;
        if picture.grid() != grid {
            return Err(format!(
                "the picture's grid is {}, but the route's is {grid}",
                picture.grid()
            ));
        }
        let region = match region {
            Some(text) => corners(text)
                .and_then(|corners| Region::new(grid, corners))
                .ok_or_else(|| {
                    format!(
                        "expected `region X0,Y0,X1,Y1` with X0 below X1 and Y0 below Y1, inside the {grid} grid, each without a leading zero"
                    )
                })?,
            None => Region::whole(grid),
        };
        let tolerance = hundredths(tolerance)
            .filter(|&tolerance| tolerance <= MAX_TOLERANCE)
            .ok_or("expected `tol` as a decimal with two places, from 0.00 to 255.00, without a leading zero")?;
        let max = decimal(max)
            .filter(|&max| max > 0)
            .ok_or("expected `max` as a count of requests, from 1, without a leading zero")?;
        let hold = match hold {
            Some(hold) => decimal(hold)
                .filter(|hold| (1..=max).contains(hold))
                .ok_or("expected `hold` as a count of requests, from 1 to `max`, without a leading zero")?,
            None => 1,
        };
        let repeat = match (repeat, kind) {
            (None, _) => None,
            (Some(_), Kind::Mark) => {
                return Err("`loop` goes with a `wait`: a mark steers no input".into());
            }
            (Some(from), Kind::Wait) => {
                Some(decimal(from).filter(|&from| from < field).ok_or_else(|| {
                    format!(
                        "expected `loop` as a field of the segment before the wait's field {field}, without a leading zero"
                    )
                })?)
            }
        };
        let action = Self {
            name: (*name).to_owned(),
            kind,
            picture,
            region,
            tolerance,
            hold,
            max,
        };
        Ok((action, repeat))
    }
}

/// `X0,Y0,X1,Y1` as four numbers.
fn corners(text: &str) -> Option<[u32; 4]> {
    let mut parts = text.split(',').map(decimal);
    let corners = [
        parts.next()??,
        parts.next()??,
        parts.next()??,
        parts.next()??,
    ];
    parts.next().is_none().then_some(corners)
}

/// A decimal with exactly two places, such as `6.00`, in hundredths. Its
/// whole part is a [`decimal`].
fn hundredths(text: &str) -> Option<u32> {
    let (whole, places) = text.split_once('.')?;
    let places = match places.as_bytes() {
        [tenths @ b'0'..=b'9', units @ b'0'..=b'9'] => {
            u32::from(tenths - b'0') * 10 + u32::from(units - b'0')
        }
        _ => return None,
    };
    decimal(whole)?.checked_mul(100)?.checked_add(places)
}

/// How a segment ends.
#[derive(Debug)]
enum Exit {
    /// The wait `action` is armed at `field`, and the next segment starts
    /// after its match. Until then the segment's input holds, or that of
    /// the fields from `repeat_from` up to but not `field` repeats.
    Wait {
        field: u32,
        action: usize,
        repeat_from: Option<u32>,
    },
    /// The run performs the requests before `field` and stops.
    End(u32),
}

/// A script between two waits, with fields counted from its first request.
#[derive(Debug)]
struct Segment {
    script: Script,
    /// Whether its fields count reads of controller 1 (`count reads`), and
    /// not requests.
    reads: bool,
    /// The marks armed in this segment: each field and action, in order.
    marks: Vec<(u32, usize)>,
    exit: Exit,
}

/// The lines of the segment being read.
#[derive(Default)]
struct Body {
    /// The change lines, for [`Script::parse`].
    text: String,
    /// The route line of each line of `text`.
    lines: Vec<usize>,
    marks: Vec<(u32, usize)>,
    /// The field of the latest line.
    latest: Option<u32>,
    /// The field of the latest change line of each controller.
    changed: [Option<u32>; 4],
    /// Whether the segment began with `count reads`.
    reads: bool,
}

/// What a field must be, as every number the route parser reads.
const FIELD_NUMBER: &str =
    "expected a field number: decimal digits without a leading zero, at most 4294967295";

/// What a line that starts with a field and is no action must be.
const SCRIPT_LINE: &str = "expected a script line (`FIELD 0xBUTTONS X Y`, `FIELD none`, `FIELD port P 0xBUTTONS X Y` or `FIELD port P none`) or `FIELD wait|mark NAME picture ...`";

impl Body {
    /// Take the line `count reads`, which is the segment's first.
    fn count_reads(&mut self) -> Result<(), String> {
        if self.reads {
            return Err("`count reads` is given twice in the segment".into());
        }
        if self.latest.is_some() {
            return Err("`count reads` comes before the other lines of its segment".into());
        }
        self.reads = true;
        Ok(())
    }

    /// Take a line at `field`, which must not come before an earlier one.
    fn advance(&mut self, field: u32) -> Result<(), String> {
        match self.latest {
            Some(latest) if field < latest => Err(format!(
                "field {field} comes before an earlier line's field {latest}: a segment's lines come in field order, and its wait is its last line"
            )),
            _ => {
                self.latest = Some(field);
                Ok(())
            }
        }
    }

    /// Take the change line of `words` at `field`, the route's line
    /// `number`.
    fn change(&mut self, number: usize, field: u32, words: &[&str]) -> Result<(), String> {
        self.advance(field)?;
        // One spelling, whatever separated the words.
        let line = words.join(" ");
        // The shared parser decides what a change line is. Its refusal
        // repeats the line, so it is asked about each line alone and its
        // answer is not passed on.
        if Script::parse(&line).is_err() {
            return Err(SCRIPT_LINE.into());
        }
        // The lines come in field order, so a controller's fields go up
        // unless one field gives it twice. The shared parser would say
        // so at the segment's end: say it at the line.
        let controller = match words {
            [_, "port", "2", ..] => 1,
            [_, "port", "3", ..] => 2,
            [_, "port", "4", ..] => 3,
            _ => 0,
        };
        if self.changed[controller] == Some(field) {
            return Err(format!(
                "controller {} is given twice at field {field}",
                controller + 1
            ));
        }
        // The reads counted are those of a connected controller 1.
        if self.reads && matches!(words, [_, "none"]) {
            return Err(
                "controller 1 stays plugged in while a segment counts its reads (`count reads`)"
                    .into(),
            );
        }
        self.changed[controller] = Some(field);
        self.text.push_str(&line);
        self.text.push('\n');
        self.lines.push(number);
        Ok(())
    }

    /// The segment these lines make, ended by `exit`.
    fn finish(&mut self, exit: Exit) -> Result<Segment, String> {
        let body = std::mem::take(self);
        let script = Script::parse(&body.text).map_err(|error| body.renumber(&error))?;
        Ok(Segment {
            script,
            reads: body.reads,
            marks: body.marks,
            exit,
        })
    }

    /// [`Script::parse`] names a line of the text it was given: name the
    /// route's line instead. Each line passed alone, so what is left is
    /// how they follow each other, such as one controller given twice at
    /// a field. A refusal that repeats a line is replaced: no route
    /// refusal does.
    fn renumber(&self, error: &str) -> String {
        let line = error
            .strip_prefix("line ")
            .and_then(|rest| rest.split_once(':'))
            .and_then(|(number, rest)| {
                let line = self
                    .lines
                    .get(number.parse::<usize>().ok()?.checked_sub(1)?)?;
                Some((line, rest))
            });
        let repeats = self.text.lines().any(|line| error.contains(line));
        match (line, self.lines.first()) {
            (Some((line, rest)), _) if !repeats => format!("line {line}:{rest}"),
            (Some((line, _)), _) => format!("line {line}: {SCRIPT_LINE}"),
            (None, Some(first)) if !repeats => format!("the segment at line {first}: {error}"),
            (None, Some(first)) => format!("the segment at line {first}: {SCRIPT_LINE}"),
            (None, None) => String::from("the segment is not a script"),
        }
    }
}

/// A parsed route file.
#[derive(Debug)]
pub struct Route {
    /// SHA-256 of the file.
    sha256: String,
    /// The SHA-256 of the program the route is for.
    program: String,
    grid: Grid,
    /// Every wait and mark, in file order.
    actions: Vec<Action>,
    segments: Vec<Segment>,
}

impl Route {
    /// Parse the route file `text`, whose SHA-256 is `sha256`, or return
    /// an error that names the offending line.
    fn parse(text: &str, sha256: String) -> Result<Self, String> {
        let invalid = || String::from("not a Pinch64 route file");
        let version = text
            .lines()
            .next()
            .and_then(|first| first.strip_prefix(TAG)?.strip_prefix(' '))
            .ok_or_else(invalid)?;
        // A version has one spelling: `01` is no version.
        match decimal(version).filter(|_| !version.starts_with('0')) {
            Some(VERSION) => {}
            Some(other) => {
                return Err(format!(
                    "route version {other}, but this build reads version {VERSION}"
                ));
            }
            None => return Err(invalid()),
        }
        let (mut program, mut grid) = (None, None);
        let mut actions: Vec<Action> = Vec::new();
        let mut names = HashSet::new();
        let mut segments = Vec::new();
        let mut body = Body::default();
        // Whether a segment line was read: identity lines come before.
        let mut started = false;
        let mut ended = false;
        for (index, raw) in text.lines().enumerate().skip(1) {
            let line = raw.split('#').next().unwrap_or("").trim();
            if line.is_empty() {
                continue;
            }
            let fail = |message: String| format!("line {}: {message}", index + 1);
            if ended {
                return Err(fail("nothing may follow `end`".into()));
            }
            let words: Vec<&str> = line.split_whitespace().collect();
            let field = |text: &str| decimal(text).ok_or_else(|| fail(FIELD_NUMBER.into()));
            match words[..] {
                ["program" | "grid", ..] if started => {
                    return Err(fail(
                        "`program` and `grid` come before the first segment".into(),
                    ));
                }
                ["program", id] if program.is_none() => {
                    let hex = id.len() == 64
                        && id.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'));
                    if !hex {
                        return Err(fail(
                            "expected `program` and 64 lowercase hexadecimal digits".into(),
                        ));
                    }
                    program = Some(id.to_owned());
                }
                ["grid", sides] if grid.is_none() => {
                    grid = Some(sides.parse::<Grid>().map_err(|_| {
                        fail("expected `grid COLUMNSxROWS` with sides from 1 to 64".into())
                    })?);
                }
                ["program" | "grid", ..] => {
                    return Err(fail(
                        "expected one `program SHA256` and at most one `grid COLUMNSxROWS`".into(),
                    ));
                }
                ["count", "reads"] => {
                    started = true;
                    body.count_reads().map_err(fail)?;
                }
                ["count", ..] => {
                    return Err(fail(
                        "expected `count reads` alone, as the first line of its segment".into(),
                    ));
                }
                ["end", end] => {
                    let end = field(end)?;
                    if body.latest.is_some_and(|latest| latest >= end) {
                        return Err(fail("the end precedes an earlier line's field".into()));
                    }
                    if segments.is_empty() && end == 0 {
                        return Err(fail("the route would run no request".into()));
                    }
                    segments.push(body.finish(Exit::End(end))?);
                    ended = true;
                }
                [at, kind @ ("wait" | "mark"), ref rest @ ..] => {
                    started = true;
                    let at = field(at)?;
                    body.advance(at).map_err(fail)?;
                    let kind = if kind == "wait" {
                        Kind::Wait
                    } else {
                        Kind::Mark
                    };
                    let (action, repeat_from) =
                        Action::parse(kind, at, rest, grid.unwrap_or(Grid::DEFAULT))
                            .map_err(fail)?;
                    if !names.insert(action.name.clone()) {
                        return Err(fail(format!("the name {} is given twice", action.name)));
                    }
                    if repeat_from.is_some() && body.changed.contains(&Some(at)) {
                        return Err(fail(format!(
                            "a script line at the wait's field {at} never applies under `loop`, which repeats the fields before it"
                        )));
                    }
                    let index = actions.len();
                    actions.push(action);
                    match kind {
                        Kind::Wait => segments.push(body.finish(Exit::Wait {
                            field: at,
                            action: index,
                            repeat_from,
                        })?),
                        Kind::Mark => body.marks.push((at, index)),
                    }
                }
                [at, ..] if at.bytes().all(|byte| byte.is_ascii_digit()) => {
                    started = true;
                    let at = field(at)?;
                    body.change(index + 1, at, &words).map_err(fail)?;
                }
                _ => {
                    return Err(fail(
                        "expected `program SHA256`, `grid COLUMNSxROWS`, `count reads`, a script line such as `FIELD 0xBUTTONS X Y`, `FIELD wait|mark NAME picture ...` or `end FIELD`".into(),
                    ));
                }
            }
        }
        if !ended {
            return Err("the route has no `end FIELD` line, which ends its last segment".into());
        }
        Ok(Self {
            sha256,
            program: program.ok_or("the route has no `program SHA256` line")?,
            grid: grid.unwrap_or(Grid::DEFAULT),
            actions,
            segments,
        })
    }
}

/// A request whose picture matched an action's.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct Sighting {
    request: u32,
    /// The machine's guest time after the request.
    ticks: u64,
    distance: u32,
}

/// The row of requests that satisfied an action.
#[derive(Clone, Copy, Debug, Eq, PartialEq, serde::Serialize)]
struct Match {
    /// The first request of the row.
    request: u32,
    /// The machine's guest time after that request.
    ticks: u64,
    /// That request's distance.
    distance: u32,
    /// The last request of the row, `request` itself without a `hold`. A
    /// wait's next segment starts at the request after it.
    last_request: u32,
}

/// The closest picture an action was compared with.
#[derive(Clone, Copy, Debug, Eq, PartialEq, serde::Serialize)]
struct Best {
    request: u32,
    distance: u32,
}

/// How an armed action ended.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Outcome {
    /// Enough requests in a row matched.
    Matched(Match),
    /// Its `max` requests passed without that.
    Expired,
}

/// What became of one action so far.
#[derive(Debug, Default)]
struct Progress {
    /// The request it was armed at.
    armed: Option<u32>,
    /// The first of the matching requests up to the latest one, and how
    /// many they are.
    row: Option<(Sighting, u32)>,
    /// The closest picture seen while armed, and the first such.
    best: Option<Best>,
    outcome: Option<Outcome>,
}

impl Progress {
    /// Compare the picture of `request`, if this action is armed and
    /// undecided.
    fn see(&mut self, action: &Action, request: u32, ticks: u64, picture: Option<&Signature>) {
        let Some(armed) = self.armed else {
            return;
        };
        if self.outcome.is_some() {
            return;
        }
        let distance =
            picture.and_then(|picture| action.picture.distance_in(picture, action.region));
        if let Some(distance) = distance
            && self.best.is_none_or(|best| distance < best.distance)
        {
            self.best = Some(Best { request, distance });
        }
        match distance.filter(|&distance| distance <= action.tolerance) {
            Some(distance) => {
                let seen = Sighting {
                    request,
                    ticks,
                    distance,
                };
                let (first, length) = self.row.get_or_insert((seen, 0));
                *length += 1;
                if *length == action.hold {
                    self.outcome = Some(Outcome::Matched(Match {
                        request: first.request,
                        ticks: first.ticks,
                        distance: first.distance,
                        last_request: request,
                    }));
                }
            }
            None => self.row = None,
        }
        if self.outcome.is_none() && request - armed >= action.max - 1 {
            self.outcome = Some(Outcome::Expired);
        }
    }
}

/// Why a route asks for no further request.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Stop {
    /// The last segment's `end` was reached.
    Ended,
    /// A wait's `max` requests passed without a match.
    TimedOut,
}

/// What the report says of the segments that count reads.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, serde::Serialize)]
struct Reads {
    /// The segments that count reads and had a request.
    segments: u32,
    /// The reads of controller 1 counted in them.
    counted: u64,
    /// Those of them that a request held after its first and before
    /// `end F`, for which the script gives other controllers than the
    /// request had.
    late: u64,
}

impl Segment {
    /// The field whose input the request has that begins `position`
    /// fields into the segment: requests, or reads if it counts them.
    fn field_at(&self, position: u64) -> u64 {
        match self.exit {
            // A pending wait with a loop goes round the fields before it.
            Exit::Wait {
                field: wait,
                repeat_from: Some(from),
                ..
            } if position >= u64::from(wait) => {
                let (wait, from) = (u64::from(wait), u64::from(from));
                from + (position - wait) % (wait - from)
            }
            Exit::Wait { .. } | Exit::End(_) => position,
        }
    }

    /// Controllers 1 to 4 for the request that begins at `position`.
    fn ports_at(&self, position: u64) -> [Option<ControllerState>; 4] {
        self.script.ports_at(self.field_at(position))
    }
}

/// A route's position in a run: which segment it is in, where that
/// started and what its actions have seen. It takes each request's
/// signature and reads of controller 1, and gives the controllers of the
/// next request.
#[derive(Debug)]
struct Runner {
    route: Route,
    /// The index of the current segment.
    segment: usize,
    /// The request of the current segment's field 0.
    start: u32,
    /// The reads of controller 1 that the requests of the current segment
    /// completed, if it counts them.
    counted: u64,
    /// The progress of each of the route's actions.
    progress: Vec<Progress>,
    /// What the segments that count reads counted, if the route has one.
    reads: Option<Reads>,
    stop: Option<Stop>,
}

impl Runner {
    fn new(route: Route) -> Self {
        Self {
            progress: route.actions.iter().map(|_| Progress::default()).collect(),
            reads: route
                .segments
                .iter()
                .any(|segment| segment.reads)
                .then(Reads::default),
            route,
            segment: 0,
            start: 0,
            counted: 0,
            stop: None,
        }
    }

    /// How far into the current segment `request` begins: in reads of
    /// controller 1 if the segment counts them, and in requests if not.
    fn position(&self, request: u32) -> u64 {
        if self.route.segments[self.segment].reads {
            self.counted
        } else {
            u64::from(request - self.start)
        }
    }

    /// Controllers 1 to 4 for `request`, which is the next one.
    fn ports(&self, request: u32) -> [Option<ControllerState>; 4] {
        self.route.segments[self.segment].ports_at(self.position(request))
    }

    /// Take the signature of the picture that `request` scanned out, if
    /// it did, with the guest time after it and how many connected button
    /// reads of controller 1 it completed: arm the actions whose field it
    /// began at or past, compare the armed ones, count the reads and move
    /// to the next segment or stop.
    fn observe(&mut self, request: u32, ticks: u64, picture: Option<&Signature>, reads: u64) {
        if self.stop.is_some() {
            return;
        }
        let position = self.position(request);
        let segment = &self.route.segments[self.segment];
        // A request is one field of a segment that counts requests.
        let step = if segment.reads { reads } else { 1 };
        let after = position.saturating_add(step);
        // The fields before `end` are the segment's: a read at or past it
        // has no input of the script to miss.
        let end = match segment.exit {
            Exit::End(end) => u64::from(end),
            Exit::Wait { .. } => u64::MAX,
        };
        if segment.reads
            && let Some(counts) = &mut self.reads
        {
            counts.segments += u32::from(request == self.start);
            counts.counted = counts.counted.saturating_add(reads);
            // The request held one value: that of its first read.
            let held = segment.ports_at(position);
            let late = (1..reads)
                .map(|read| position.saturating_add(read))
                .filter(|&field| field < end && segment.ports_at(field) != held)
                .count();
            counts.late = counts.late.saturating_add(late as u64);
        }
        let wait = match segment.exit {
            Exit::Wait { field, action, .. } => Some((field, action)),
            Exit::End(_) => None,
        };
        // Requests come to each field in turn. Reads can step over one,
        // and the request whose reads reach `end` is the last that can
        // look: it arms every mark the segment has left, so that a route
        // never completes with a mark it did not compare.
        let last = segment.reads && after >= end;
        let due = segment.marks.iter().copied().chain(wait);
        for (_, action) in due.filter(|&(at, _)| last || u64::from(at) <= position) {
            self.progress[action].armed.get_or_insert(request);
        }
        for (action, progress) in self.route.actions.iter().zip(&mut self.progress) {
            progress.see(action, request, ticks, picture);
        }
        match segment.exit {
            Exit::Wait { action, .. } => match self.progress[action].outcome {
                Some(Outcome::Matched(_)) => {
                    self.segment += 1;
                    self.start = request + 1;
                    self.counted = 0;
                    // A segment that ends at its field 0 has no request.
                    if matches!(self.route.segments[self.segment].exit, Exit::End(0)) {
                        self.stop = Some(Stop::Ended);
                    }
                }
                Some(Outcome::Expired) => self.stop = Some(Stop::TimedOut),
                None if segment.reads => self.counted = after,
                None => {}
            },
            Exit::End(_) => {
                if after >= end {
                    self.stop = Some(Stop::Ended);
                } else if segment.reads {
                    self.counted = after;
                }
            }
        }
    }

    /// What the report says of the route after a run of `ran` requests
    /// out of at most `budget`, which a halt ended if `halted`. A halt
    /// is the run's end whatever the route had reached. A route that
    /// neither reached its end nor timed out was cut short by the budget
    /// or by something else that stopped the run.
    fn report(&self, ran: u32, budget: u32, halted: bool) -> Report {
        let ended = self.stop == Some(Stop::Ended) && !halted;
        let actions: Vec<_> = self
            .route
            .actions
            .iter()
            .zip(&self.progress)
            .map(|(action, progress)| {
                let status = match (progress.outcome, progress.armed, action.kind) {
                    (Some(Outcome::Matched(_)), ..) => ActionStatus::Matched,
                    (Some(Outcome::Expired), _, Kind::Wait) => ActionStatus::TimedOut,
                    (Some(Outcome::Expired), _, Kind::Mark) => ActionStatus::Missed,
                    // A route that reached its end leaves no time to see it.
                    (None, Some(_), Kind::Mark) if ended => ActionStatus::Missed,
                    (None, Some(_), _) => ActionStatus::Pending,
                    (None, None, _) => ActionStatus::NotArmed,
                };
                ActionReport {
                    name: action.name.clone(),
                    kind: action.kind.name(),
                    status,
                    armed_request: progress.armed,
                    matched: match progress.outcome {
                        Some(Outcome::Matched(matched)) => Some(matched),
                        _ => None,
                    },
                    best: progress.best,
                    expired_after: (progress.outcome == Some(Outcome::Expired))
                        .then_some(action.max),
                }
            })
            .collect();
        let missed = actions
            .iter()
            .any(|action| action.status == ActionStatus::Missed);
        let status = match self.stop {
            _ if halted => RouteStatus::Halted,
            Some(Stop::TimedOut) => RouteStatus::WaitTimedOut,
            Some(Stop::Ended) if missed => RouteStatus::MarkMissed,
            Some(Stop::Ended) => RouteStatus::Completed,
            None if ran >= budget => RouteStatus::BudgetExhausted,
            None => RouteStatus::Interrupted,
        };
        Report {
            sha256: self.route.sha256.clone(),
            grid: self.route.grid.to_string(),
            status,
            actions,
            reads: self.reads,
            script_out: None,
        }
    }
}

/// A route that a run follows.
pub struct Run<'a> {
    runner: Runner,
    /// The controllers given for the request being performed.
    pending: [Option<ControllerState>; 4],
    /// Where to write the resolved script, and the script so far.
    script_out: Option<(&'a Path, Recorder)>,
}

impl Run<'_> {
    /// Controllers 1 to 4 for `request`, which is the next one.
    pub fn ports(&mut self, request: u32) -> [Option<ControllerState>; 4] {
        self.pending = self.runner.ports(request);
        self.pending
    }

    /// Whether a segment of the route counts reads of controller 1, so
    /// that the run must observe them.
    pub fn counts_reads(&self) -> bool {
        self.runner.reads.is_some()
    }

    /// Take the picture that `request` scanned out, if it did, the guest
    /// time after it and how many connected button reads of controller 1
    /// it completed.
    pub(super) fn observe(
        &mut self,
        request: u32,
        ticks: u64,
        picture: Option<&Scanout>,
        reads: u64,
    ) {
        // Only a request that was performed is part of the resolved script.
        if let Some((_, recorder)) = &mut self.script_out {
            recorder.record(u64::from(request), self.pending);
        }
        let grid = self.runner.route.grid;
        let signature = picture.and_then(|picture| {
            Signature::of_rgb(grid, picture.width, picture.height, &picture.rgb)
        });
        self.runner
            .observe(request, ticks, signature.as_ref(), reads);
    }

    /// Whether the route asks for no further request.
    pub fn stopped(&self) -> bool {
        self.runner.stop.is_some()
    }

    /// Write the resolved script, if asked, and report the route after a
    /// run of `ran` requests out of at most `budget`, which a halt ended
    /// if `halted`.
    pub fn finish(self, ran: u32, budget: u32, halted: bool) -> Report {
        let mut report = self.runner.report(ran, budget, halted);
        report.script_out = self.script_out.map(|(path, recorder)| {
            let script = recorder.finish(u64::from(ran));
            let written = super::write_new_private(path, script.as_bytes())
                .map_err(|error| format!("--route-script-out {}: {error}", path.display()));
            ScriptOut {
                requests: ran,
                written: written.is_ok(),
                sha256: written.is_ok().then(|| sha256_hex(script.as_bytes())),
                problem: written.err(),
            }
        });
        report
    }
}

/// What became of an action, by the name the report gives it.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum ActionStatus {
    Matched,
    /// A wait whose `max` requests passed.
    TimedOut,
    /// A mark whose `max` requests passed, or that was armed at the
    /// route's end.
    Missed,
    /// Armed when the run stopped short of the route's end.
    Pending,
    NotArmed,
}

impl ActionStatus {
    fn name(self) -> &'static str {
        match self {
            Self::Matched => "matched",
            Self::TimedOut => "timed_out",
            Self::Missed => "missed",
            Self::Pending => "pending",
            Self::NotArmed => "not_armed",
        }
    }
}

impl serde::Serialize for ActionStatus {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(self.name())
    }
}

/// How a route ended, by the name the report gives it. Only `Completed`
/// succeeds.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum RouteStatus {
    Completed,
    WaitTimedOut,
    MarkMissed,
    /// The requests of `--fields` ended before the route did.
    BudgetExhausted,
    /// The machine halted.
    Halted,
    /// Something else stopped the run before the route's end.
    Interrupted,
}

impl RouteStatus {
    fn name(self) -> &'static str {
        match self {
            Self::Completed => "completed",
            Self::WaitTimedOut => "wait_timed_out",
            Self::MarkMissed => "mark_missed",
            Self::BudgetExhausted => "budget_exhausted",
            Self::Halted => "halted",
            Self::Interrupted => "interrupted",
        }
    }
}

impl serde::Serialize for RouteStatus {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(self.name())
    }
}

/// What the report says of one action.
#[derive(Debug, serde::Serialize)]
struct ActionReport {
    name: String,
    kind: &'static str,
    status: ActionStatus,
    armed_request: Option<u32>,
    /// The matching row: `request`, `ticks`, `distance` and
    /// `last_request`.
    #[serde(flatten)]
    matched: Option<Match>,
    /// The closest picture seen while armed.
    best: Option<Best>,
    /// Its `max`, if that many requests passed without a match.
    #[serde(skip)]
    expired_after: Option<u32>,
}

/// What the report says of the resolved script.
#[derive(Debug, serde::Serialize)]
struct ScriptOut {
    /// The requests the script covers: those the run performed.
    requests: u32,
    written: bool,
    sha256: Option<String>,
    #[serde(skip)]
    problem: Option<String>,
}

/// The report's `route`.
#[derive(Debug, serde::Serialize)]
pub struct Report {
    /// SHA-256 of the route file. The report never has its path or lines.
    sha256: String,
    grid: String,
    status: RouteStatus,
    actions: Vec<ActionReport>,
    /// Only of a route with a segment that counts reads.
    #[serde(skip_serializing_if = "Option::is_none")]
    reads: Option<Reads>,
    #[serde(skip_serializing_if = "Option::is_none")]
    script_out: Option<ScriptOut>,
}

impl Report {
    /// SHA-256 of the route file.
    pub fn sha256(&self) -> &str {
        &self.sha256
    }

    /// Why the run fails, if the route did not complete or its resolved
    /// script was not written.
    pub fn problems(&self) -> Vec<String> {
        let status = self.status.name();
        let mut problems = Vec::new();
        let unseen = |wanted: ActionStatus| {
            self.actions
                .iter()
                .filter(move |action| action.status == wanted)
                .map(move |action| {
                    let within = match action.expired_after {
                        Some(max) => format!("within {max} requests"),
                        None => String::from("before the route's end"),
                    };
                    format!(
                        "--route: {status}: {} {} was armed at request {} and not matched {within}",
                        action.kind,
                        action.name,
                        action.armed_request.expect("armed to be compared"),
                    )
                })
        };
        match self.status {
            RouteStatus::Completed => {}
            RouteStatus::WaitTimedOut => problems.extend(unseen(ActionStatus::TimedOut)),
            RouteStatus::MarkMissed => problems.extend(unseen(ActionStatus::Missed)),
            RouteStatus::BudgetExhausted => problems.push(format!(
                "--route: {status}: the requests of --fields ended before the route's end"
            )),
            RouteStatus::Halted => {
                problems.push(format!(
                    "--route: {status}: the machine halted during the route"
                ));
            }
            RouteStatus::Interrupted => problems.push(format!(
                "--route: {status}: the run stopped before the route's end"
            )),
        }
        problems.extend(self.script_out.iter().filter_map(|out| out.problem.clone()));
        problems
    }

    /// The `Route` line, one `Action` line for each action, the `Route
    /// reads` line of a route with a segment that counts reads and, with
    /// `--route-script-out`, the `Route script` line.
    pub fn lines(&self) -> Vec<String> {
        let mut lines = vec![format!(
            "Route {} grid {} SHA-256 {}",
            self.status.name(),
            self.grid,
            self.sha256
        )];
        lines.extend(self.actions.iter().map(|action| {
            let mut line = format!("Action {} {}", action.name, action.kind);
            match (&action.matched, action.armed_request) {
                (Some(first), _) => {
                    line += &format!(
                        " request {} ticks {} distance {}",
                        first.request, first.ticks, first.distance
                    );
                }
                (None, Some(armed)) => {
                    line += &format!(" {} armed {armed}", action.status.name());
                    match &action.best {
                        Some(best) => {
                            line += &format!(
                                " best request {} distance {}",
                                best.request, best.distance
                            );
                        }
                        None => line += " best none",
                    }
                }
                (None, None) => line += &format!(" {}", action.status.name()),
            }
            line
        }));
        lines.extend(self.reads.iter().map(|reads| {
            format!(
                "Route reads segments {} counted {} late {}",
                reads.segments, reads.counted, reads.late
            )
        }));
        lines.extend(self.script_out.iter().map(|out| match &out.sha256 {
            Some(sha256) => format!(
                "Route script written {} requests SHA-256 {sha256}",
                out.requests
            ),
            None => String::from("Route script not written"),
        }));
        lines
    }

    /// The report's `route`.
    pub fn json(&self) -> serde_json::Value {
        serde_json::json!(self)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const PROGRAM: &str = "9f86d081884c7d659a2feaa0c55ad015a3bf4f1b2b0b822cd15d6c15b0f00a08";

    /// The text of a route on a grid of two cells, with these lines.
    fn text(lines: &str) -> String {
        format!("{TAG} 1\nprogram {PROGRAM}\ngrid 2x1\n{lines}")
    }

    fn route(lines: &str) -> Route {
        Route::parse(&text(lines), String::from("digest"))
            .unwrap_or_else(|error| panic!("{lines}: {error}"))
    }

    fn refusal(text: &str) -> String {
        Route::parse(text, String::from("digest")).expect_err(text)
    }

    /// A picture whose two cells are `left` and `right`.
    fn cells(left: u8, right: u8) -> Option<Signature> {
        Some(format!("2x1:{left:02x}{right:02x}").parse().unwrap())
    }

    const DARK: (u8, u8) = (0, 0);
    /// The picture `2x1:6464` that the routes below look for.
    const DOOR: (u8, u8) = (100, 100);

    /// Follow `route` over the pictures of requests 0, 1 and so on, until
    /// it stops or they run out. Returns controller 1's buttons for each
    /// request performed, and the route's position. The guest time after
    /// request `n` is `1000 + 10 * n`. Each request reads controller 1
    /// once, as a game does in play.
    fn follow(route: Route, pictures: &[Option<(u8, u8)>]) -> (Vec<u16>, Runner) {
        follow_reads(route, pictures, &[])
    }

    /// As [`follow`], where request `n` reads controller 1 `reads[n]`
    /// times, and once past the end of `reads`.
    fn follow_reads(
        route: Route,
        pictures: &[Option<(u8, u8)>],
        reads: &[u64],
    ) -> (Vec<u16>, Runner) {
        let mut runner = Runner::new(route);
        let mut buttons = Vec::new();
        for (request, picture) in pictures.iter().enumerate() {
            if runner.stop.is_some() {
                break;
            }
            let reads = reads.get(request).copied().unwrap_or(1);
            let request = request as u32;
            let [first, ..] = runner.ports(request);
            buttons.push(first.expect("controller 1 stays connected").buttons);
            let picture = picture.and_then(|(left, right)| cells(left, right));
            let ticks = 1000 + 10 * u64::from(request);
            runner.observe(request, ticks, picture.as_ref(), reads);
        }
        (buttons, runner)
    }

    /// `count` requests that show `picture`.
    fn shown(picture: (u8, u8), count: usize) -> Vec<Option<(u8, u8)>> {
        vec![Some(picture); count]
    }

    fn report(runner: &Runner, ran: usize) -> serde_json::Value {
        runner.report(ran as u32, 1000, false).json()
    }

    const DOOR_ROUTE: &str = "\
        0 0x0001 0 0\n\
        2 0x0002 0 0\n\
        3 wait door picture 2x1:6464 tol 0.50 max 10\n\
        0 0x8000 0 0\n\
        1 0x0000 0 0\n\
        end 3\n";

    #[test]
    fn a_wait_starts_the_next_segment_after_the_picture_appears() {
        // The door shows from request 6 on, or four requests later.
        for late in [0, 4] {
            let pictures = [shown(DARK, 6 + late), shown(DOOR, 10)].concat();
            let (buttons, runner) = follow(route(DOOR_ROUTE), &pictures);
            // The first segment's last state holds through the wait, the
            // press comes on the request after the door, and the run ends
            // three requests into the second segment.
            let mut expected = vec![1, 1];
            expected.extend(vec![2; 5 + late]);
            expected.extend([0x8000, 0, 0]);
            assert_eq!(buttons, expected, "late by {late}");
            assert_eq!(runner.stop, Some(Stop::Ended));
            let door = 6 + late as u64;
            assert_eq!(
                report(&runner, buttons.len()),
                serde_json::json!({
                    "sha256": "digest",
                    "grid": "2x1",
                    "status": "completed",
                    "actions": [{
                        "name": "door",
                        "kind": "wait",
                        "status": "matched",
                        "armed_request": 3,
                        "request": door,
                        "ticks": 1000 + 10 * door,
                        "distance": 0,
                        "last_request": door,
                        "best": {"request": door, "distance": 0},
                    }],
                }),
                "late by {late}"
            );
        }
    }

    #[test]
    fn a_wait_is_compared_from_its_own_field_only() {
        // The door shows during requests 0 to 2, before the wait is armed
        // at request 3, and again at request 5.
        let pictures = [shown(DOOR, 3), shown(DARK, 2), shown(DOOR, 5)].concat();
        let (buttons, runner) = follow(route(DOOR_ROUTE), &pictures);
        assert_eq!(buttons, [1, 1, 2, 2, 2, 2, 0x8000, 0, 0]);
        let report = report(&runner, buttons.len());
        assert_eq!(report["actions"][0]["request"], 5);
        // The closest picture while armed, not the earlier door.
        assert_eq!(
            report["actions"][0]["best"],
            serde_json::json!({"request": 5, "distance": 0})
        );
    }

    #[test]
    fn a_hold_needs_its_requests_in_a_row_and_reports_the_first() {
        let lines = "2 wait door picture 2x1:6464 tol 0.50 hold 3 max 20\n0 0x8000 0 0\nend 1\n";
        // A row of two, broken by another picture or by a request without
        // a picture, and then a row of three from request 7.
        for breaker in [Some(DARK), None] {
            let pictures = [
                shown(DARK, 4),
                shown(DOOR, 2),
                vec![breaker],
                shown(DOOR, 5),
            ]
            .concat();
            let (buttons, runner) = follow(route(lines), &pictures);
            // Requests 7, 8 and 9 match, so the press is request 10.
            assert_eq!(buttons.len(), 11, "{breaker:?}");
            assert_eq!(buttons[10], 0x8000, "{breaker:?}");
            assert!(buttons[..10].iter().all(|&held| held == 0), "{breaker:?}");
            let report = report(&runner, buttons.len());
            assert_eq!(report["status"], "completed", "{breaker:?}");
            assert_eq!(report["actions"][0]["request"], 7, "{breaker:?}");
            assert_eq!(report["actions"][0]["ticks"], 1070, "{breaker:?}");
            // The row's last request: the press is the one after it.
            assert_eq!(report["actions"][0]["last_request"], 9, "{breaker:?}");
            // The first closest picture was in the broken row.
            assert_eq!(report["actions"][0]["best"]["request"], 4, "{breaker:?}");
        }
    }

    #[test]
    fn a_tolerance_is_a_largest_distance_in_hundredths() {
        // Cells 100 and 106 against 100 and 100: a mean difference of 3.
        for (tolerance, matched) in [("3.00", true), ("2.99", false), ("255.00", true)] {
            let lines = format!("0 wait door picture 2x1:6464 tol {tolerance} max 2\nend 1\n");
            let (_, runner) = follow(route(&lines), &shown((100, 106), 4));
            let report = report(&runner, 2);
            let status = if matched { "matched" } else { "timed_out" };
            assert_eq!(report["actions"][0]["status"], status, "{tolerance}");
            assert_eq!(report["actions"][0]["best"]["distance"], 300, "{tolerance}");
            assert_eq!(
                report["actions"][0].get("distance"),
                matched.then_some(&serde_json::json!(300)),
                "{tolerance}"
            );
        }
    }

    #[test]
    fn a_region_ignores_the_cells_outside_it() {
        // The left cell is the door's, and the right one is not.
        let half = shown((100, 255), 4);
        let lines = "0 wait door picture 2x1:6464 region 0,0,1,1 tol 0.00 max 2\nend 1\n";
        let (_, runner) = follow(route(lines), &half);
        let report = report(&runner, 2);
        assert_eq!(report["actions"][0]["status"], "matched");
        assert_eq!(report["actions"][0]["distance"], 0);
        // (0 + 155) * 100 / 2 over both cells, and 155 * 100 over the right.
        for (region, distance) in [("", 7750), ("region 1,0,2,1 ", 15_500)] {
            let lines = format!("0 wait door picture 2x1:6464 {region}tol 1.00 max 2\nend 1\n");
            let (_, runner) = follow(route(&lines), &half);
            let report = self::report(&runner, 2);
            assert_eq!(report["actions"][0]["status"], "timed_out", "{region}");
            assert_eq!(
                report["actions"][0]["best"]["distance"], distance,
                "{region}"
            );
        }
    }

    #[test]
    fn a_wait_that_times_out_stops_the_run_after_its_last_request() {
        let lines = "\
            2 wait door picture 2x1:6464 tol 0.50 max 4\n\
            0 0x8000 0 0\n\
            1 mark after picture 2x1:0000 tol 0.50 max 4\n\
            end 5\n";
        // Requests 2 to 5 are compared. The door at request 6 is too late.
        let pictures = [
            shown(DARK, 3),
            shown((90, 100), 1),
            shown(DARK, 2),
            shown(DOOR, 4),
        ]
        .concat();
        let (buttons, runner) = follow(route(lines), &pictures);
        assert_eq!(buttons, [0; 6]);
        assert_eq!(runner.stop, Some(Stop::TimedOut));
        let report = runner.report(6, 1000, false);
        assert_eq!(
            report.json(),
            serde_json::json!({
                "sha256": "digest",
                "grid": "2x1",
                "status": "wait_timed_out",
                "actions": [{
                    "name": "door",
                    "kind": "wait",
                    "status": "timed_out",
                    "armed_request": 2,
                    // (10 + 0) * 100 / 2 at request 3.
                    "best": {"request": 3, "distance": 500},
                }, {
                    "name": "after",
                    "kind": "mark",
                    "status": "not_armed",
                    "armed_request": null,
                    "best": null,
                }],
            })
        );
        assert_eq!(
            report.problems(),
            [
                "--route: wait_timed_out: wait door was armed at request 2 and not matched within 4 requests"
            ]
        );
        assert_eq!(
            report.lines(),
            [
                "Route wait_timed_out grid 2x1 SHA-256 digest",
                "Action door wait timed_out armed 2 best request 3 distance 500",
                "Action after mark not_armed",
            ]
        );

        // A row that starts on the last compared request is too short.
        let lines = "2 wait door picture 2x1:6464 tol 0.50 hold 2 max 4\nend 1\n";
        let pictures = [shown(DARK, 5), shown(DOOR, 4)].concat();
        let (buttons, runner) = follow(route(lines), &pictures);
        assert_eq!(buttons.len(), 6);
        assert_eq!(runner.stop, Some(Stop::TimedOut));
        // One request more, and the row of requests 5 and 6 is in time.
        let lines = "2 wait door picture 2x1:6464 tol 0.50 hold 2 max 5\nend 1\n";
        let (buttons, runner) = follow(route(lines), &pictures);
        assert_eq!(buttons.len(), 8);
        assert_eq!(self::report(&runner, 8)["actions"][0]["request"], 5);

        // Requests without a picture match nothing.
        let lines = "0 wait door picture 2x1:6464 tol 255.00 max 3\nend 1\n";
        let (buttons, runner) = follow(route(lines), &[None; 6]);
        assert_eq!(buttons.len(), 3);
        let report = runner.report(3, 1000, false);
        assert_eq!(report.json()["actions"][0]["best"], serde_json::Value::Null);
        assert_eq!(
            report.lines()[1],
            "Action door wait timed_out armed 0 best none"
        );
    }

    const MARKED_ROUTE: &str = "\
        1 mark early picture 2x1:6464 tol 0.50 max 3\n\
        1 mark light picture 2x1:c8c8 tol 0.50 hold 2 max 20\n\
        2 wait door picture 2x1:6464 tol 0.50 max 20\n\
        0 0x8000 0 0\n\
        1 0x0000 0 0\n\
        2 mark dark picture 2x1:0000 tol 0.50 max 20\n\
        3 mark never picture 2x1:ffff tol 0.50 max 20\n\
        end 6\n";

    #[test]
    fn marks_record_their_first_match_and_steer_nothing() {
        const LIGHT: (u8, u8) = (200, 200);
        // The door at request 5 ends the first segment. The light shows
        // for one request during it and for three in the second segment.
        let pictures = [
            shown(DARK, 3),
            shown(LIGHT, 1),
            shown(DARK, 1),
            shown(DOOR, 1),
            shown(DARK, 1),
            shown(LIGHT, 3),
            shown(DARK, 4),
        ]
        .concat();
        let (buttons, runner) = follow(route(MARKED_ROUTE), &pictures);
        // The second segment is requests 6 to 11, whatever the marks saw.
        assert_eq!(buttons, [0, 0, 0, 0, 0, 0, 0x8000, 0, 0, 0, 0, 0]);
        assert_eq!(runner.stop, Some(Stop::Ended));
        let report = runner.report(12, 1000, false);
        let json = report.json();
        let action = |index: usize| {
            let action = &json["actions"][index];
            (
                action["name"].as_str().unwrap(),
                action["status"].as_str().unwrap(),
                action["armed_request"].as_u64(),
                action.get("request").and_then(serde_json::Value::as_u64),
                action["best"]["request"].as_u64(),
            )
        };
        // Armed at request 1 for requests 1 to 3: the door comes later.
        assert_eq!(action(0), ("early", "missed", Some(1), None, Some(1)));
        // Armed in the first segment, matched by the row in the second.
        assert_eq!(action(1), ("light", "matched", Some(1), Some(7), Some(3)));
        assert_eq!(action(2), ("door", "matched", Some(2), Some(5), Some(5)));
        // Armed at the second segment's field 2, request 8, while the
        // light shows: the first dark picture after it is request 10.
        assert_eq!(action(3), ("dark", "matched", Some(8), Some(10), Some(10)));
        // Still armed when the route ends, after requests 9 to 11.
        assert_eq!(action(4), ("never", "missed", Some(9), None, Some(9)));
        assert_eq!(json["actions"][1]["ticks"], 1070);
        // The light's row of two is requests 7 and 8.
        assert_eq!(json["actions"][1]["last_request"], 8);
        assert_eq!(json["actions"][2]["last_request"], 5);
        assert_eq!(json["status"], "mark_missed");
        assert_eq!(
            report.problems(),
            [
                "--route: mark_missed: mark early was armed at request 1 and not matched within 3 requests",
                "--route: mark_missed: mark never was armed at request 9 and not matched before the route's end",
            ]
        );
        assert_eq!(
            report.lines(),
            [
                "Route mark_missed grid 2x1 SHA-256 digest",
                "Action early mark missed armed 1 best request 1 distance 10000",
                "Action light mark request 7 ticks 1070 distance 0",
                "Action door wait request 5 ticks 1050 distance 0",
                "Action dark mark request 10 ticks 1100 distance 0",
                // The light of request 9 is 55 from white. Dark is farther.
                "Action never mark missed armed 9 best request 9 distance 5500",
            ]
        );
    }

    #[test]
    fn a_run_that_stops_short_of_the_end_names_why() {
        // The run stops after request 3, while the wait and one mark are
        // armed and the second segment has not started.
        let pictures = shown(DARK, 4);
        let (buttons, runner) = follow(route(MARKED_ROUTE), &pictures);
        assert_eq!(buttons.len(), 4);
        assert_eq!(runner.stop, None);
        for (budget, halted, status, problem) in [
            (
                4,
                false,
                "budget_exhausted",
                "the requests of --fields ended before the route's end",
            ),
            (4, true, "halted", "the machine halted during the route"),
            (9, true, "halted", "the machine halted during the route"),
            (
                9,
                false,
                "interrupted",
                "the run stopped before the route's end",
            ),
        ] {
            let report = runner.report(4, budget, halted);
            let json = report.json();
            assert_eq!(json["status"], status);
            let statuses: Vec<_> = json["actions"]
                .as_array()
                .unwrap()
                .iter()
                .map(|action| action["status"].as_str().unwrap())
                .collect();
            assert_eq!(
                statuses,
                ["missed", "pending", "pending", "not_armed", "not_armed"],
                "{status}"
            );
            assert_eq!(report.problems(), [format!("--route: {status}: {problem}")]);
            assert_eq!(
                report.lines()[2],
                "Action light mark pending armed 1 best request 1 distance 20000"
            );
        }
    }

    #[test]
    fn an_end_at_field_0_stops_with_the_wait() {
        let lines = "1 wait door picture 2x1:6464 tol 0.50 max 9\nend 0\n";
        let pictures = [shown(DARK, 3), shown(DOOR, 3)].concat();
        let (buttons, runner) = follow(route(lines), &pictures);
        assert_eq!(buttons.len(), 4);
        assert_eq!(report(&runner, 4)["status"], "completed");
        // A route without actions is a script with an end.
        let (buttons, runner) = follow(route("1 0x0010 0 0\nend 3\n"), &[None; 9]);
        assert_eq!(buttons, [0, 0x10, 0x10]);
        assert_eq!(
            report(&runner, 3),
            serde_json::json!({
                "sha256": "digest", "grid": "2x1", "status": "completed", "actions": [],
            })
        );
        assert_eq!(runner.report(3, 3, false).problems(), [""; 0]);
    }

    #[test]
    fn a_halt_is_the_end_of_the_run_whatever_the_route_reached() {
        // The route's last request, or the wait's last one, halts.
        let lines = "\
            0 mark light picture 2x1:c8c8 tol 0.50 max 9\n\
            1 wait door picture 2x1:6464 tol 0.50 max 2\n\
            end 0\n";
        for (pictures, stop, wait) in [
            (shown(DOOR, 2), Stop::Ended, "matched"),
            (shown(DARK, 3), Stop::TimedOut, "timed_out"),
        ] {
            let (buttons, runner) = follow(route(lines), &pictures);
            assert_eq!(runner.stop, Some(stop));
            let report = runner.report(buttons.len() as u32, 1000, true);
            let json = report.json();
            assert_eq!(json["status"], "halted", "{stop:?}");
            // The mark is not missed: the halt left no time to see it.
            assert_eq!(json["actions"][0]["status"], "pending", "{stop:?}");
            assert_eq!(json["actions"][1]["status"], wait, "{stop:?}");
            assert_eq!(
                report.problems(),
                ["--route: halted: the machine halted during the route"],
                "{stop:?}"
            );
        }
    }

    /// The buttons of the three-field loop below: A, nothing and B.
    const TAPS: &str = "\
        2 0x8000 0 0\n\
        3 0x0000 0 0\n\
        4 0x4000 0 0\n\
        4 port 2 0x0001 0 0\n\
        5 wait door picture 2x1:6464 tol 0.50 loop 2 max 20\n\
        1 0x1000 0 0\n\
        end 3\n";

    #[test]
    fn a_loop_repeats_the_fields_before_a_pending_wait() {
        // The door shows at request 9. The segment's fields 0 to 4 are
        // requests 0 to 4: nothing, nothing, A, nothing, B. The wait is
        // pending from request 5, and fields 2, 3 and 4 repeat: A at
        // requests 5 and 8, nothing at 6 and 9, B at 7. The door ends
        // the loop in the middle of its second round, so request 10 is
        // the second segment's field 0, at rest, and not the loop's B.
        // Start is held from that segment's field 1 to its end.
        let pictures = [shown(DARK, 9), shown(DOOR, 6)].concat();
        let (buttons, runner) = follow(route(TAPS), &pictures);
        assert_eq!(
            buttons,
            [
                0, 0, 0x8000, 0, 0x4000, 0x8000, 0, 0x4000, 0x8000, 0, 0, 0x1000, 0x1000
            ]
        );
        assert_eq!(runner.stop, Some(Stop::Ended));
        let report = report(&runner, buttons.len());
        assert_eq!(report["status"], "completed");
        assert_eq!(report["actions"][0]["armed_request"], 5);
        assert_eq!(report["actions"][0]["request"], 9);
        assert_eq!(report["actions"][0]["last_request"], 9);

        // A door one request later is met by the loop's B, and the rest
        // follows one request later.
        let pictures = [shown(DARK, 10), shown(DOOR, 6)].concat();
        let (buttons, _) = follow(route(TAPS), &pictures);
        assert_eq!(
            buttons,
            [
                0, 0, 0x8000, 0, 0x4000, 0x8000, 0, 0x4000, 0x8000, 0, 0x4000, 0, 0x1000, 0x1000
            ]
        );

        // The other controllers go round with the first: controller 2
        // is plugged in at field 4 and is absent again at fields 2 and 3.
        let mut runner = Runner::new(route(TAPS));
        let second: Vec<bool> = (0..9)
            .map(|request| {
                let [_, second, ..] = runner.ports(request);
                runner.observe(request, 0, None, 1);
                second.is_some()
            })
            .collect();
        assert_eq!(
            second,
            [false, false, false, false, true, false, false, true, false]
        );
    }

    #[test]
    fn a_loop_of_one_field_and_a_wait_without_one_hold_their_input() {
        // `loop 1` before a wait at field 2 repeats field 1 alone.
        for part in ["loop 1 ", ""] {
            let lines = format!(
                "0 0x0001 0 0\n1 0x0002 0 0\n2 wait door picture 2x1:6464 tol 0.50 {part}max 9\nend 0\n"
            );
            let pictures = [shown(DARK, 5), shown(DOOR, 1)].concat();
            let (buttons, _) = follow(route(&lines), &pictures);
            assert_eq!(buttons, [1, 2, 2, 2, 2, 2], "{part:?}");
        }
        // `loop 0` goes round the whole segment before the wait.
        let lines = "0 0x0001 0 0\n1 0x0002 0 0\n2 wait door picture 2x1:6464 tol 0.50 loop 0 max 9\nend 0\n";
        let pictures = [shown(DARK, 6), shown(DOOR, 1)].concat();
        let (buttons, _) = follow(route(lines), &pictures);
        assert_eq!(buttons, [1, 2, 1, 2, 1, 2, 1]);
        // A wait that is satisfied at its own field never goes round.
        let (buttons, runner) = follow(route(lines), &shown(DOOR, 4));
        assert_eq!(buttons, [1, 2, 1]);
        assert_eq!(report(&runner, 3)["actions"][0]["request"], 2);
    }

    #[test]
    fn each_segment_is_a_script_of_its_own() {
        let lines = "\
            0 0x0001 5 -5\n\
            0 port 2 0x0002 0 0\n\
            1 wait door picture 2x1:6464 tol 0.50 max 9\n\
            1 none\n\
            1 port 4 0x0004 0 0 # the fourth pad\n\
            end 2\n";
        let mut runner = Runner::new(route(lines));
        let pad = |buttons, x, y| Some(ControllerState { buttons, x, y });
        let door = cells(100, 100);
        assert_eq!(runner.ports(0), [pad(1, 5, -5), pad(2, 0, 0), None, None]);
        runner.observe(0, 0, door.as_ref(), 1);
        assert_eq!(runner.ports(1), [pad(1, 5, -5), pad(2, 0, 0), None, None]);
        runner.observe(1, 0, door.as_ref(), 1);
        // The second segment starts at rest, with only controller 1.
        assert_eq!(runner.ports(2), [pad(0, 0, 0), None, None, None]);
        runner.observe(2, 0, None, 1);
        assert_eq!(runner.ports(3), [None, None, None, pad(4, 0, 0)]);
        runner.observe(3, 0, None, 1);
        assert_eq!(runner.stop, Some(Stop::Ended));
    }

    /// A segment whose fields count reads: buttons 1 from its field 0, 2
    /// from field 2 and 4 from field 3, and the end at field 5.
    const READ_ROUTE: &str = "\
        count reads\n\
        0 0x0001 0 0\n\
        2 0x0002 0 0\n\
        3 0x0004 0 0\n\
        end 5\n";

    #[test]
    fn a_segment_that_counts_reads_follows_the_reads_of_each_request() {
        // The reads of requests 0 to 5. The count before each is 0, 0, 1,
        // 1, 2 and 4, so their input is that of those fields. Request 4
        // holds field 2's input for two reads, and the script gives the
        // second one, read 3, other buttons: one late read. Request 5
        // completes read 4, which is the last before the end at 5.
        let reads = [0, 1, 0, 1, 2, 1];
        let (buttons, runner) = follow_reads(route(READ_ROUTE), &[None; 9], &reads);
        assert_eq!(buttons, [1, 1, 1, 1, 2, 4]);
        assert_eq!(runner.stop, Some(Stop::Ended));
        let report = runner.report(6, 1000, false);
        assert_eq!(
            report.json(),
            serde_json::json!({
                "sha256": "digest",
                "grid": "2x1",
                "status": "completed",
                "actions": [],
                "reads": {"segments": 1, "counted": 5, "late": 1},
            })
        );
        assert_eq!(
            report.lines(),
            [
                "Route completed grid 2x1 SHA-256 digest",
                "Route reads segments 1 counted 5 late 1",
            ]
        );
        assert_eq!(report.problems(), [""; 0]);

        // One read a request: each field is one request, as without
        // `count reads`, and no read is late.
        let (buttons, runner) = follow(route(READ_ROUTE), &[None; 9]);
        assert_eq!(buttons, [1, 1, 2, 4, 4]);
        assert_eq!(
            report_reads(&runner),
            Some(Reads {
                segments: 1,
                counted: 5,
                late: 0
            })
        );

        // Three reads a request. Request 0 begins at 0 and holds field 0's
        // input for reads 0 to 2: read 2 is late. Request 1 begins at 3
        // and takes the count to 6, past the end, with reads 3 to 5 all
        // of one input.
        let (buttons, runner) = follow_reads(route(READ_ROUTE), &[None; 9], &[3, 3]);
        assert_eq!(buttons, [1, 4]);
        assert_eq!(runner.stop, Some(Stop::Ended));
        assert_eq!(
            report_reads(&runner),
            Some(Reads {
                segments: 1,
                counted: 6,
                late: 1
            })
        );
    }

    fn report_reads(runner: &Runner) -> Option<Reads> {
        runner.report(0, 1000, false).reads
    }

    #[test]
    fn reads_that_step_over_a_field_arm_its_actions_at_the_next_request() {
        let lines = "\
            count reads\n\
            1 mark light picture 2x1:c8c8 tol 0.50 max 9\n\
            3 wait door picture 2x1:6464 tol 0.50 hold 2 max 4\n\
            0 0x8000 0 0\n\
            end 1\n";
        const LIGHT: (u8, u8) = (200, 200);
        // Two reads a request: the count before requests 0 to 3 is 0, 2,
        // 4 and 6. The mark at field 1 is armed at request 1 and the wait
        // at field 3 at request 2, the first requests that begin at or
        // past them. The door of requests 0 and 1 is before the wait is
        // armed. Its row of two is requests 3 and 4, and the second
        // segment, which counts requests, is request 5 alone.
        let pictures = [
            shown(DOOR, 2),
            shown(DARK, 1),
            shown(DOOR, 2),
            shown(LIGHT, 3),
        ]
        .concat();
        let (buttons, runner) = follow_reads(route(lines), &pictures, &[2; 8]);
        assert_eq!(buttons, [0, 0, 0, 0, 0, 0x8000]);
        assert_eq!(runner.stop, Some(Stop::Ended));
        assert_eq!(
            report(&runner, 6),
            serde_json::json!({
                "sha256": "digest",
                "grid": "2x1",
                "status": "completed",
                "actions": [{
                    "name": "light",
                    "kind": "mark",
                    "status": "matched",
                    "armed_request": 1,
                    "request": 5,
                    "ticks": 1050,
                    "distance": 0,
                    "last_request": 5,
                    "best": {"request": 5, "distance": 0},
                }, {
                    "name": "door",
                    "kind": "wait",
                    "status": "matched",
                    "armed_request": 2,
                    "request": 3,
                    "ticks": 1030,
                    "distance": 0,
                    "last_request": 4,
                    "best": {"request": 3, "distance": 0},
                }],
                // Requests 0 to 4 are the first segment's.
                "reads": {"segments": 1, "counted": 10, "late": 0},
            })
        );

        // `max` stays in requests: armed at request 2, the wait is
        // compared for requests 2 to 5 whatever they read, and stops the
        // run after the last of them.
        let (buttons, runner) = follow_reads(route(lines), &shown(DARK, 9), &[2; 9]);
        assert_eq!(buttons.len(), 6);
        assert_eq!(runner.stop, Some(Stop::TimedOut));
        let report = runner.report(6, 1000, false);
        assert_eq!(
            report.problems(),
            [
                "--route: wait_timed_out: wait door was armed at request 2 and not matched within 4 requests"
            ]
        );
        assert_eq!(
            report.reads,
            Some(Reads {
                segments: 1,
                counted: 12,
                late: 0
            })
        );
    }

    #[test]
    fn the_last_request_arms_the_marks_its_reads_step_over() {
        let lines = "\
            count reads\n\
            1 mark seen picture 2x1:6464 tol 0.50 max 3\n\
            1 mark unseen picture 2x1:0101 tol 0.50 max 3\n\
            end 2\n";
        // One request holds both reads: it begins before field 1 and is
        // the route's last, so it arms both marks and compares them.
        let (_, runner) = follow_reads(route(lines), &[Some((100, 100))], &[2]);
        assert_eq!(runner.stop, Some(Stop::Ended));
        let report = report(&runner, 1);
        assert_eq!(report["status"], "mark_missed");
        assert_eq!(report["actions"][0]["status"], "matched");
        assert_eq!(report["actions"][0]["armed_request"], 0);
        assert_eq!(report["actions"][0]["request"], 0);
        assert_eq!(report["actions"][1]["status"], "missed");
        assert_eq!(report["actions"][1]["armed_request"], 0);
        // With a read in each of two requests the marks are armed at the
        // second, as before.
        let (_, runner) = follow_reads(route(lines), &[None, Some((100, 100))], &[1, 1]);
        let report = self::report(&runner, 2);
        assert_eq!(report["actions"][0]["armed_request"], 1);
        assert_eq!(report["actions"][0]["status"], "matched");
        assert_eq!(report["actions"][1]["status"], "missed");
    }

    #[test]
    fn a_loop_goes_round_by_reads_in_a_segment_that_counts_them() {
        let lines = "\
            count reads\n\
            0 0x0001 0 0\n\
            1 0x0002 0 0\n\
            2 wait door picture 2x1:6464 tol 0.50 loop 0 max 20\n\
            end 0\n";
        // The count before requests 0 to 6 is 0, 1, 1, 2, 3, 5 and 6. The
        // wait at field 2 is pending from request 3, and fields 0 and 1
        // go round: reads 2, 4 and 6 have field 0's input and reads 3 and
        // 5 have field 1's. Request 4 begins at read 3 and holds its
        // input for read 4 too, which is late.
        let reads = [1, 0, 1, 1, 2, 1, 1];
        let pictures = [shown(DARK, 6), shown(DOOR, 3)].concat();
        let (buttons, runner) = follow_reads(route(lines), &pictures, &reads);
        assert_eq!(buttons, [1, 2, 2, 1, 2, 2, 1]);
        assert_eq!(runner.stop, Some(Stop::Ended));
        let report = report(&runner, 7);
        assert_eq!(report["actions"][0]["armed_request"], 3);
        assert_eq!(report["actions"][0]["request"], 6);
        assert_eq!(
            report["reads"],
            serde_json::json!({"segments": 1, "counted": 7, "late": 1})
        );
        // The same lines by requests go round whatever the requests read.
        let by_requests = lines.replace("count reads\n", "");
        let (buttons, runner) = follow_reads(route(&by_requests), &pictures, &reads);
        assert_eq!(buttons, [1, 2, 1, 2, 1, 2, 1]);
        assert_eq!(self::report(&runner, 7)["actions"][0]["armed_request"], 2);
    }

    #[test]
    fn a_segment_whose_reads_never_come_stays_at_its_first_field() {
        let lines = "\
            count reads\n\
            0 0x0001 0 0\n\
            1 0x0002 0 0\n\
            1 wait door picture 2x1:6464 tol 0.50 max 2\n\
            end 0\n";
        // The door shows, but the wait at field 1 is never armed, so its
        // `max` never starts: only the run's own budget ends the run.
        let (buttons, runner) = follow_reads(route(lines), &shown(DOOR, 8), &[0; 8]);
        assert_eq!(buttons, [1; 8]);
        assert_eq!(runner.stop, None);
        let report = runner.report(8, 8, false);
        assert_eq!(
            report.json(),
            serde_json::json!({
                "sha256": "digest",
                "grid": "2x1",
                "status": "budget_exhausted",
                "actions": [{
                    "name": "door",
                    "kind": "wait",
                    "status": "not_armed",
                    "armed_request": null,
                    "best": null,
                }],
                "reads": {"segments": 1, "counted": 0, "late": 0},
            })
        );
        assert_eq!(
            report.problems(),
            ["--route: budget_exhausted: the requests of --fields ended before the route's end"]
        );
        assert_eq!(
            report.lines(),
            [
                "Route budget_exhausted grid 2x1 SHA-256 digest",
                "Action door wait not_armed",
                "Route reads segments 1 counted 0 late 0",
            ]
        );
        // Neither does an `end` come that counts reads.
        let (buttons, runner) = follow_reads(route(READ_ROUTE), &[None; 8], &[0; 8]);
        assert_eq!(buttons, [1; 8]);
        assert_eq!(runner.stop, None);
    }

    #[test]
    fn a_read_is_late_when_the_script_gives_it_other_controllers() {
        let lines = "\
            count reads\n\
            1 port 2 0x0002 0 0\n\
            3 0x0001 0 0\n\
            end 6\n";
        let mut runner = Runner::new(route(lines));
        let pad = |buttons| {
            Some(ControllerState {
                buttons,
                x: 0,
                y: 0,
            })
        };
        // Request 0 holds controller 1 alone for reads 0 and 1, and the
        // script plugs controller 2 in at read 1: late, though controller
        // 1's own input is the same.
        assert_eq!(runner.ports(0), [pad(0), None, None, None]);
        runner.observe(0, 0, None, 2);
        // Request 1 holds reads 2, 3 and 4. Controller 1 has other
        // buttons from read 3 on: two late reads.
        assert_eq!(runner.ports(1), [pad(0), pad(2), None, None]);
        runner.observe(1, 0, None, 3);
        // Request 2 holds read 5 alone, the last before the end.
        assert_eq!(runner.ports(2), [pad(1), pad(2), None, None]);
        assert_eq!(runner.stop, None);
        runner.observe(2, 0, None, 1);
        assert_eq!(runner.stop, Some(Stop::Ended));
        assert_eq!(
            report_reads(&runner),
            Some(Reads {
                segments: 1,
                counted: 6,
                late: 3
            })
        );
        // A read at or past `end` is no field of the script: not late.
        let mut runner = Runner::new(route(
            "count reads\n0 0x0001 0 0\n2 0x0002 0 0\n3 0x0004 0 0\nend 5\n",
        ));
        runner.observe(0, 0, None, 2);
        runner.observe(1, 0, None, 5);
        assert_eq!(runner.stop, Some(Stop::Ended));
        assert_eq!(
            report_reads(&runner),
            Some(Reads {
                segments: 1,
                counted: 7,
                late: 2
            })
        );
        // Reads of one input are not late, however many a request holds.
        let (buttons, runner) = follow_reads(route("count reads\nend 9\n"), &[None; 4], &[4; 4]);
        assert_eq!(buttons, [0, 0, 0]);
        assert_eq!(
            report_reads(&runner),
            Some(Reads {
                segments: 1,
                counted: 12,
                late: 0
            })
        );
    }

    #[test]
    fn each_segment_counts_requests_unless_it_says_reads() {
        const LIGHT: (u8, u8) = (200, 200);
        let lines = "\
            1 0x0001 0 0\n\
            2 wait door picture 2x1:6464 tol 0.50 max 20\n\
            count reads # the play\n\
            0 0x0002 0 0\n\
            1 0x0004 0 0\n\
            2 wait gate picture 2x1:c8c8 tol 0.50 max 20\n\
            0 0x0008 0 0\n\
            1 0x0010 0 0\n\
            end 2\n";
        let route = route(lines);
        let counting: Vec<bool> = route.segments.iter().map(|segment| segment.reads).collect();
        assert_eq!(counting, [false, true, false]);
        // The first segment is requests 0 to 3, whatever they read: the
        // door shows at request 3. The second begins at request 4 with a
        // count of 0, which is 1, 1 and 2 before requests 5, 6 and 7: its
        // wait at field 2 is armed at request 7, where the light shows.
        // The third is requests 8 and 9, whatever they read.
        let reads = [2, 2, 2, 0, 1, 0, 1, 2, 2, 2];
        let pictures = [
            shown(DARK, 3),
            shown(DOOR, 1),
            shown(DARK, 3),
            shown(LIGHT, 1),
            shown(DARK, 4),
        ]
        .concat();
        let (buttons, runner) = follow_reads(route, &pictures, &reads);
        assert_eq!(buttons, [0, 1, 1, 1, 2, 4, 4, 4, 8, 0x10]);
        assert_eq!(runner.stop, Some(Stop::Ended));
        let report = report(&runner, 10);
        assert_eq!(report["status"], "completed");
        let action = |index: usize| {
            let action = &report["actions"][index];
            (
                action["armed_request"].as_u64(),
                action["request"].as_u64(),
                action["last_request"].as_u64(),
            )
        };
        assert_eq!(action(0), (Some(2), Some(3), Some(3)));
        assert_eq!(action(1), (Some(7), Some(7), Some(7)));
        // Requests 4 to 7 read once, never, once and twice.
        assert_eq!(
            report["reads"],
            serde_json::json!({"segments": 1, "counted": 4, "late": 0})
        );

        // Two segments that count reads each count from their own first
        // request: the three reads of request 0 are the first segment's.
        let lines = "\
            count reads\n\
            1 wait door picture 2x1:6464 tol 0.50 max 20\n\
            count\treads\n\
            0 0x0001 0 0\n\
            1 0x0002 0 0\n\
            end 2\n";
        let (buttons, runner) = follow_reads(self::route(lines), &shown(DOOR, 6), &[3, 1, 1, 1]);
        assert_eq!(buttons, [0, 0, 1, 2]);
        assert_eq!(runner.stop, Some(Stop::Ended));
        let report = self::report(&runner, 4);
        assert_eq!(report["actions"][0]["armed_request"], 1);
        assert_eq!(
            report["reads"],
            serde_json::json!({"segments": 2, "counted": 6, "late": 0})
        );
        // A run that stops in the first has entered one.
        let (_, runner) = follow_reads(self::route(lines), &shown(DARK, 2), &[1, 1]);
        assert_eq!(
            report_reads(&runner),
            Some(Reads {
                segments: 1,
                counted: 2,
                late: 0
            })
        );
    }

    #[test]
    fn a_route_without_count_reads_is_as_it_was_whatever_its_requests_read() {
        const LIGHT: (u8, u8) = (200, 200);
        let marked = [
            shown(DARK, 3),
            shown(LIGHT, 1),
            shown(DARK, 1),
            shown(DOOR, 1),
            shown(DARK, 1),
            shown(LIGHT, 3),
            shown(DARK, 4),
        ]
        .concat();
        let door = [shown(DARK, 6), shown(DOOR, 10)].concat();
        let taps = [shown(DARK, 9), shown(DOOR, 6)].concat();
        // No read, several, and far more than a request can hold.
        let uneven = [0, 2, 5, 1, 0, 3, 0, 0, 7, 1, u64::MAX, 2, 0, 4, 1, 9];
        for (lines, pictures) in [
            (DOOR_ROUTE, &door),
            (MARKED_ROUTE, &marked),
            (TAPS, &taps),
            ("1 0x0010 0 0\nend 3\n", &door),
        ] {
            let (expected, once) = follow(route(lines), pictures);
            let ran = expected.len() as u32;
            for reads in [&uneven[..], &[0; 16]] {
                let (buttons, runner) = follow_reads(route(lines), pictures, reads);
                assert_eq!(buttons, expected, "{lines}");
                assert_eq!(runner.reads, None, "{lines}");
                let (report, same) = (
                    runner.report(ran, 1000, false),
                    once.report(ran, 1000, false),
                );
                // The whole report, as the command prints it.
                assert_eq!(
                    serde_json::to_string(&report.json()).unwrap(),
                    serde_json::to_string(&same.json()).unwrap(),
                    "{lines}"
                );
                assert!(report.json().get("reads").is_none(), "{lines}");
                assert_eq!(report.lines(), same.lines(), "{lines}");
                assert!(
                    !report.lines().iter().any(|line| line.contains("reads")),
                    "{lines}"
                );
                assert_eq!(report.problems(), same.problems(), "{lines}");
            }
        }
    }

    #[test]
    fn count_reads_is_the_first_line_of_a_segment_with_controller_1() {
        let wait = "wait door picture 2x1:6464 tol 0.50 max 9";
        let first = "`count reads` comes before the other lines of its segment";
        let twice = "`count reads` is given twice in the segment";
        let alone = "expected `count reads` alone, as the first line of its segment";
        let plugged =
            "controller 1 stays plugged in while a segment counts its reads (`count reads`)";
        // Each case is the lines after the route's `grid` line, which is
        // line 3, the line refused and why.
        let cases: Vec<(String, usize, &str)> = vec![
            ("0 0x0 0 0\ncount reads\nend 9\n".into(), 5, first),
            (
                "2 mark a picture 2x1:6464 tol 0.50 max 9\ncount reads\nend 9\n".into(),
                5,
                first,
            ),
            (
                format!("0 {wait}\n1 0x0 0 0\ncount reads\nend 9\n"),
                6,
                first,
            ),
            ("count reads\ncount reads\nend 9\n".into(), 5, twice),
            (
                format!("0 {wait}\ncount reads\n\ncount reads\nend 9\n"),
                7,
                twice,
            ),
            ("count\nend 9\n".into(), 4, alone),
            ("count reads now\nend 9\n".into(), 4, alone),
            ("count reads 2\nend 9\n".into(), 4, alone),
            ("count polls\nend 9\n".into(), 4, alone),
            ("count Reads\nend 9\n".into(), 4, alone),
            ("count reads\ncount requests\nend 9\n".into(), 5, alone),
            ("0 count reads\nend 9\n".into(), 4, SCRIPT_LINE),
            // Controller 1 is what is read.
            ("count reads\n0 none\nend 9\n".into(), 5, plugged),
            (
                format!("0 none\n0 {wait}\ncount reads\n1 0x0 0 0\n3\tnone # out\nend 9\n"),
                8,
                plugged,
            ),
            // Where no segment line goes, it does not go either.
            ("end 9\ncount reads\n".into(), 5, "nothing may follow `end`"),
            (
                "count reads\ngrid 2x1\nend 9\n".into(),
                5,
                "`program` and `grid` come before the first segment",
            ),
            (
                "count reads\nend 0\n".into(),
                5,
                "the route would run no request",
            ),
        ];
        for (lines, number, reason) in cases {
            assert_eq!(
                refusal(&text(&lines)),
                format!("line {number}: {reason}"),
                "{lines}"
            );
        }
        assert_eq!(
            refusal(&text("count reads\n")),
            "the route has no `end FIELD` line, which ends its last segment"
        );
        // The other controllers come and go, and controller 1 does in a
        // segment that counts requests.
        let lines = format!(
            "0 none\n1 0x0 0 0\n1 {wait}\n  count reads  # by the game's frames\n0 port 2 0x0 0 0\n1 port 2 none\nend 3\n"
        );
        let route = route(&lines);
        assert!(!route.segments[0].reads && route.segments[1].reads);
    }

    #[test]
    fn a_route_defaults_to_the_grid_of_reports() {
        let picture = format!("32x24:{}", "64".repeat(32 * 24));
        let text = format!(
            "{TAG} 1\n# For the test program.\nprogram {PROGRAM}\n\n3 mark flat picture {picture} region 2,1,10,4 tol 8.00 max 30\nend 9\n"
        );
        let route = Route::parse(&text, String::new()).unwrap();
        assert_eq!(route.grid, Grid::DEFAULT);
        assert_eq!(route.program, PROGRAM);
        assert_eq!(route.actions[0].tolerance, 800);
        assert_eq!(
            route.actions[0].region,
            Region::new(Grid::DEFAULT, [2, 1, 10, 4]).unwrap()
        );
        assert_eq!((route.actions[0].hold, route.actions[0].max), (1, 30));
        // A picture of another grid than the route's.
        let other = text.replace("\n\n", "\ngrid 2x1\n");
        assert_eq!(
            refusal(&other),
            "line 5: the picture's grid is 32x24, but the route's is 2x1"
        );
    }

    #[test]
    fn other_files_and_versions_are_refused() {
        for file in [
            "",
            "pinch64-route",
            "pinch64-route one\n",
            "pinch64-route +1\n",
            "pinch64-routes 1\n",
            " pinch64-route 1\n",
            "# a comment\npinch64-route 1\n",
            "poll-input-v1\nprogram 00\n",
            "0 0x0000 0 0\nend 3\n",
        ] {
            assert_eq!(refusal(file), "not a Pinch64 route file", "{file:?}");
        }
        // A version has one spelling.
        for file in [
            "pinch64-route 01\n",
            "pinch64-route 1 \n",
            "pinch64-route 1.0\n",
        ] {
            assert_eq!(refusal(file), "not a Pinch64 route file", "{file:?}");
        }
        assert_eq!(
            refusal("pinch64-route 2\nanything"),
            "route version 2, but this build reads version 1"
        );
    }

    #[test]
    fn a_loop_is_a_part_of_a_wait_between_hold_and_max() {
        let lines = "\
            1 0x8000 0 0\n\
            2 0x0000 0 0\n\
            3 mark light picture 2x1:c8c8 tol 0.50 max 9\n\
            3 wait door picture 2x1:6464 region 0,0,1,1 tol 0.50 hold 2 loop 1 max 9\n\
            4 wait gate picture 2x1:6464 tol 0.50 max 9\n\
            end 2\n";
        let route = route(lines);
        let exits: Vec<_> = route
            .segments
            .iter()
            .map(|segment| match segment.exit {
                Exit::Wait {
                    field, repeat_from, ..
                } => (field, repeat_from),
                Exit::End(end) => (end, None),
            })
            .collect();
        assert_eq!(exits, [(3, Some(1)), (4, None), (2, None)]);
        assert_eq!(route.actions[1].hold, 2);
    }

    /// The cells of a picture no refusal may repeat.
    const SECRET: &str = "a1b2c3d4e5f60718293a4b5c6d7e8f90";

    #[test]
    fn no_refusal_repeats_a_line_or_a_picture() {
        let picture = format!("16x1:{SECRET}");
        let good = format!("wait door picture {picture} tol 1.00 max 9");
        // Each case is the lines after `program`, of a route with no
        // `grid` line unless the case has one.
        let cases = [
            // The kind misspelt, so that the line is taken for a script's.
            format!("grid 16x1\n3 Wait door picture {picture} tol 1.00 max 9\nend 9\n"),
            format!("grid 16x1\n3 wait: door picture {picture} tol 1.00 max 9\nend 9\n"),
            format!("grid 16x1\n3 port 2 {SECRET} 0 0\nend 9\n"),
            format!("grid 16x1\n3 0x{SECRET} 0 0\nend 9\n"),
            // Words out of place.
            format!("grid 16x1\n{picture} {good}\nend 9\n"),
            format!("grid 16x1\n3 wait {SECRET}00 picture {picture} tol 1.00 max 9\nend 9\n"),
            format!("grid 16x1\n3 wait door {picture} tol 1.00 max 9\nend 9\n"),
            format!("grid 16x1\n3 wait door picture {picture} {picture} tol 1.00 max 9\nend 9\n"),
            format!("grid 16x1\n3 wait door picture {picture} tol {SECRET} max 9\nend 9\n"),
            format!(
                "grid 16x1\n3 wait door picture {picture} region {SECRET} tol 1.00 max 9\nend 9\n"
            ),
            format!(
                "grid 16x1\n3 wait door picture {picture} tol 1.00 hold {SECRET} max 9\nend 9\n"
            ),
            format!(
                "grid 16x1\n3 wait door picture {picture} tol 1.00 loop {SECRET} max 9\nend 9\n"
            ),
            format!("grid 16x1\n3 wait door picture {picture} tol 1.00 max {SECRET}\nend 9\n"),
            format!("grid 16x1\n3 mark door picture {picture} tol 1.00 loop 1 max 9\nend 9\n"),
            // The picture itself: its grid, its cells and its length.
            format!("3 {good}\nend 9\n"),
            format!("grid 4x4\n3 {good}\nend 9\n"),
            format!(
                "grid 16x1\n3 wait door picture 16x1:{}G tol 1.00 max 9\nend 9\n",
                &SECRET[..31]
            ),
            format!("grid 16x1\n3 wait door picture 16x1:{SECRET}00 tol 1.00 max 9\nend 9\n"),
            format!("grid 16x1\n3 wait door picture 99x1:{SECRET} tol 1.00 max 9\nend 9\n"),
            format!("grid 16x1\n3 wait door picture {SECRET} tol 1.00 max 9\nend 9\n"),
            // Lines that are right alone and wrong together.
            format!("grid 16x1\n3 {good}\n3 {good}\nend 9\n"),
            format!("grid 16x1\n5 0x8000 0 0\n3 {good}\nend 9\n"),
            format!("grid 16x1\n3 {good}\nend {SECRET}\n"),
            format!("grid 16x1\n3 {good}\nend 9\n3 {good}\n"),
            format!("grid 16x1\n3 {good}\ngrid {picture}\nend 9\n"),
            format!("grid {picture}\n3 {good}\nend 9\n"),
            format!("grid 16x1\n3 {good}\n"),
            // `count reads`: with other words, out of place and unplugged.
            format!("grid 16x1\ncount reads {SECRET}\n3 {good}\nend 9\n"),
            format!("grid 16x1\ncount {picture}\n3 {good}\nend 9\n"),
            format!(
                "grid 16x1\n3 mark door picture {picture} tol 1.00 max 9\ncount reads\nend 9\n"
            ),
            format!("grid 16x1\n3 {good}\ncount reads\ncount reads # {picture}\nend 9\n"),
            format!("grid 16x1\ncount reads\n2 none # {SECRET}\n3 {good}\nend 9\n"),
        ];
        for lines in cases {
            let text = format!("{TAG} 1\nprogram {PROGRAM}\n{lines}");
            let refused = refusal(&text);
            // Not the cells, and no run of them that a line holds.
            for window in SECRET.as_bytes().windows(6) {
                let part = std::str::from_utf8(window).unwrap();
                assert!(!refused.contains(part), "{lines}: {refused}");
            }
            assert!(!refused.contains("16x1:"), "{lines}: {refused}");
        }
        // A first line that is no route's is not repeated either.
        for text in [format!("{TAG} {SECRET}\n"), format!("{picture}\n")] {
            assert_eq!(refusal(&text), "not a Pinch64 route file");
        }
    }

    #[test]
    fn a_number_of_the_route_has_one_spelling() {
        // Every number the route parser reads, as it is written.
        let lines = "\
            0 0x0001 0 0\n\
            9 0x0002 0 0\n\
            10 mark light picture 2x1:c8c8 region 0,0,1,1 tol 0.05 hold 1 max 10\n\
            10 wait door picture 2x1:6464 region 1,0,2,1 tol 10.50 hold 2 loop 0 max 20\n\
            end 100\n";
        let route = route(lines);
        assert_eq!(route.actions[0].tolerance, 5);
        assert_eq!(route.actions[1].tolerance, 1050);
        // The same route with one number spelt another way. The line of
        // each is counted from the file's first, which is line 1.
        let number = FIELD_NUMBER;
        let zeros = format!("{}9 0x0002", "0".repeat(900));
        for (canonical, other, line, reason) in [
            ("0 0x0001", "00 0x0001", 4, number),
            ("0 0x0001", "+0 0x0001", 4, "expected `program SHA256`"),
            ("9 0x0002", "09 0x0002", 5, number),
            ("9 0x0002", zeros.as_str(), 5, number),
            ("10 mark", "010 mark", 6, number),
            ("10 mark", "1_0 mark", 6, number),
            ("10 wait", "0010 wait", 7, number),
            ("end 100", "end 0100", 8, number),
            ("end 100", "end +100", 8, number),
            ("end 100", "end 1e2", 8, number),
            ("region 0,0,1,1", "region 00,0,1,1", 6, "expected `region"),
            ("region 0,0,1,1", "region 0,0,01,1", 6, "expected `region"),
            ("region 1,0,2,1", "region 1,0,2,+1", 7, "expected `region"),
            ("tol 0.05", "tol 00.05", 6, "expected `tol`"),
            ("tol 10.50", "tol 010.50", 7, "expected `tol`"),
            ("tol 10.50", "tol 10.5", 7, "expected `tol`"),
            ("tol 10.50", "tol 10.+5", 7, "expected `tol`"),
            ("hold 1 max", "hold 01 max", 6, "expected `hold`"),
            ("hold 2", "hold 02", 7, "expected `hold`"),
            ("loop 0", "loop 00", 7, "expected `loop`"),
            ("loop 0", "loop -0", 7, "expected `loop`"),
            ("max 10", "max 010", 6, "expected `max`"),
            ("max 20", "max 020", 7, "expected `max`"),
            ("max 20", "max 0x14", 7, "expected `max`"),
        ] {
            assert_eq!(lines.matches(canonical).count(), 1, "{canonical}");
            let refused = refusal(&text(&lines.replace(canonical, other)));
            assert!(
                refused.starts_with(&format!("line {line}: {reason}")),
                "{other}: {refused}"
            );
        }
        // The grid, and the version of the first line.
        let other = text(lines).replace("grid 2x1", "grid 02x1");
        assert!(refusal(&other).starts_with("line 3: expected `grid"));
        let other = text(lines).replace("grid 2x1", "grid 2x01");
        assert!(refusal(&other).starts_with("line 3: expected `grid"));
        let other = text(lines).replace("pinch64-route 1", "pinch64-route 01");
        assert_eq!(refusal(&other), "not a Pinch64 route file");
        // The other words of a script line are the shared parser's.
        let shared = lines.replace("9 0x0002 0 0", "9 0x2 +0 -0");
        let route = Route::parse(&text(&shared), String::new()).unwrap();
        assert_eq!(route.actions.len(), 2);
    }

    #[test]
    fn a_malformed_route_names_its_line() {
        let wait = "wait door picture 2x1:6464 tol 0.50 max 9";
        let usage = |kind: &str| {
            let repeat = if kind == "wait" { "[loop L] " } else { "" };
            format!(
                "expected `FIELD {kind} NAME picture SIG [region X0,Y0,X1,Y1] tol T [hold K] {repeat}max N`"
            )
        };
        let line = "expected `program SHA256`, `grid COLUMNSxROWS`, `count reads`, a script line such as `FIELD 0xBUTTONS X Y`, `FIELD wait|mark NAME picture ...` or `end FIELD`";
        let number = FIELD_NUMBER;
        let repeat = |field: u32| {
            format!(
                "expected `loop` as a field of the segment before the wait's field {field}, without a leading zero"
            )
        };
        let region = "expected `region X0,Y0,X1,Y1` with X0 below X1 and Y0 below Y1, inside the 2x1 grid, each without a leading zero";
        let tolerance = "expected `tol` as a decimal with two places, from 0.00 to 255.00, without a leading zero";
        let hold =
            "expected `hold` as a count of requests, from 1 to `max`, without a leading zero";
        let max = "expected `max` as a count of requests, from 1, without a leading zero";
        let name = "a name is 1 to 32 of the characters a-z, 0-9, `_` and `-`";
        let order = |field, latest| {
            format!(
                "field {field} comes before an earlier line's field {latest}: a segment's lines come in field order, and its wait is its last line"
            )
        };
        // Each case is the lines after the route's `grid` line, which is
        // line 3, the line refused and why.
        let cases: Vec<(String, usize, String)> = vec![
            (format!("0 {wait}\n"), 0, "the route has no `end FIELD` line, which ends its last segment".into()),
            ("".into(), 0, "the route has no `end FIELD` line, which ends its last segment".into()),
            ("end 0\n".into(), 4, "the route would run no request".into()),
            ("end 3\nend 3\n".into(), 5, "nothing may follow `end`".into()),
            ("end 3\n0 0x0 0 0\n".into(), 5, "nothing may follow `end`".into()),
            ("end\n".into(), 4, line.into()),
            ("end 3 4\n".into(), 4, line.into()),
            ("end x\n".into(), 4, number.into()),
            ("end -3\n".into(), 4, number.into()),
            ("end 4294967296\n".into(), 4, number.into()),
            ("start fresh\nend 3\n".into(), 4, line.into()),
            ("wait door\nend 3\n".into(), 4, line.into()),
            ("x wait door\nend 3\n".into(), 4, number.into()),
            ("5 0x0 0 0\n\nend 5\n".into(), 6, "the end precedes an earlier line's field".into()),
            ("5 mark a picture 2x1:6464 tol 0.50 max 9\nend 5\n".into(), 5, "the end precedes an earlier line's field".into()),
            // Script lines after the segment's wait field, and other
            // lines out of field order.
            (format!("7 0x1000 0 0\n6 {wait}\nend 3\n"), 5, order(6, 7)),
            (format!("7 mark a picture 2x1:6464 tol 0.50 max 9\n6 {wait}\nend 3\n"), 5, order(6, 7)),
            ("7 mark a picture 2x1:6464 tol 0.50 max 9\n6 0x1000 0 0\nend 9\n".into(), 5, order(6, 7)),
            (format!("0 {wait}\n3 0x1000 0 0\n2 mark a picture 2x1:6464 tol 0.50 max 9\nend 9\n"), 6, order(2, 3)),
            // What the shared parser refuses, at the route's line and
            // without the line.
            (format!("0 {wait}\n# press\n2 0x1000 0\nend 9\n"), 6, SCRIPT_LINE.into()),
            // One controller twice at a field, at the second line and
            // before a later line that is wrong too.
            (format!("0 {wait}\n2 0x1000 0 0\n2 0x2000 0 0\nend 9\n"), 6, "controller 1 is given twice at field 2".into()),
            ("2 0x1 0 0\n2 0x2 0 0\n3 wait door picture 2x1:6464 tol 6 max 9\nend 9\n".into(), 5, "controller 1 is given twice at field 2".into()),
            ("2 port 3 0x1 0 0\n2 0x2 0 0\n2 port 3 none\nend 9\n".into(), 6, "controller 3 is given twice at field 2".into()),
            ("2 none\n2 port 2 none\n2 port 4 0x0 0 0\n2\tnone\nend 9\n".into(), 7, "controller 1 is given twice at field 2".into()),
            ("0 port 5 0x0 0 0\nend 9\n".into(), 4, SCRIPT_LINE.into()),
            ("0 8000 0 0\nend 9\n".into(), 4, SCRIPT_LINE.into()),
            ("99999999999 0x0 0 0\nend 9\n".into(), 4, number.into()),
            // An action whose kind is misspelt is no script line.
            ("0 Wait door picture 2x1:6464 tol 0.50 max 9\nend 9\n".into(), 4, SCRIPT_LINE.into()),
            ("0 wait: door picture 2x1:6464 tol 0.50 max 9\nend 9\n".into(), 4, SCRIPT_LINE.into()),
            ("0 marks door picture 2x1:6464 tol 0.50 max 9\nend 9\n".into(), 4, SCRIPT_LINE.into()),
            // The first line that is wrong, not the first action.
            ("1 0x1000 0\n2 wait door picture 2x1:64 tol 0.50 max 9\nend 9\n".into(), 4, SCRIPT_LINE.into()),
            // A loop: of a wait, from a field before the wait's own.
            ("3 wait door picture 2x1:6464 tol 0.50 loop 3 max 9\nend 9\n".into(), 4, repeat(3)),
            ("3 wait door picture 2x1:6464 tol 0.50 loop 4 max 9\nend 9\n".into(), 4, repeat(3)),
            ("0 wait door picture 2x1:6464 tol 0.50 loop 0 max 9\nend 9\n".into(), 4, repeat(0)),
            ("3 wait door picture 2x1:6464 tol 0.50 loop x max 9\nend 9\n".into(), 4, repeat(3)),
            ("3 wait door picture 2x1:6464 tol 0.50 loop -1 max 9\nend 9\n".into(), 4, repeat(3)),
            ("3 wait door picture 2x1:6464 tol 0.50 loop max 9\nend 9\n".into(), 4, usage("wait")),
            ("3 wait door picture 2x1:6464 tol 0.50 loop 1 hold 2 max 9\nend 9\n".into(), 4, usage("wait")),
            ("3 wait door picture 2x1:6464 tol 0.50 max 9 loop 1\nend 9\n".into(), 4, usage("wait")),
            ("3 mark door picture 2x1:6464 tol 0.50 loop 1 max 9\nend 9\n".into(), 4, "`loop` goes with a `wait`: a mark steers no input".into()),
            ("1 0x1000 0 0\n3 0x0000 0 0\n3 wait door picture 2x1:6464 tol 0.50 loop 1 max 9\nend 9\n".into(), 6, "a script line at the wait's field 3 never applies under `loop`, which repeats the fields before it".into()),
            // Names.
            (format!("0 {wait}\n0 {wait}\nend 9\n"), 5, "the name door is given twice".into()),
            (format!("0 mark door picture 2x1:6464 tol 0.50 max 9\n0 {wait}\nend 9\n"), 5, "the name door is given twice".into()),
            ("0 wait Door picture 2x1:6464 tol 0.50 max 9\nend 9\n".into(), 4, name.into()),
            ("0 wait a.b picture 2x1:6464 tol 0.50 max 9\nend 9\n".into(), 4, name.into()),
            (format!("0 wait {} picture 2x1:6464 tol 0.50 max 9\nend 9\n", "a".repeat(33)), 4, name.into()),
            // The parts of an action, in their order.
            ("0 wait door\nend 9\n".into(), 4, usage("wait")),
            ("0 mark door 2x1:6464 tol 0.50 max 9\nend 9\n".into(), 4, usage("mark")),
            ("0 wait door picture 2x1:6464 max 9\nend 9\n".into(), 4, usage("wait")),
            ("0 wait door picture 2x1:6464 tol 0.50\nend 9\n".into(), 4, usage("wait")),
            ("0 wait door picture 2x1:6464 tol 0.50 max 9 hold 2\nend 9\n".into(), 4, usage("wait")),
            ("0 wait door picture 2x1:6464 tol 0.50 region 0,0,1,1 max 9\nend 9\n".into(), 4, usage("wait")),
            ("0 wait door picture 2x1:6464 tol 0.50 max 9 9\nend 9\n".into(), 4, usage("wait")),
            ("0 wait door picture 2x1:64 tol 0.50 max 9\nend 9\n".into(), 4, "picture: expected two lowercase hexadecimal digits for each cell of the grid".into()),
            ("0 wait door picture 6464 tol 0.50 max 9\nend 9\n".into(), 4, "picture: expected COLUMNSxROWS:HEX with sides from 1 to 64".into()),
            ("0 wait door picture 1x2:6464 tol 0.50 max 9\nend 9\n".into(), 4, "the picture's grid is 1x2, but the route's is 2x1".into()),
            ("0 wait door picture 2x1:6464 region 0,0,3,1 tol 0.50 max 9\nend 9\n".into(), 4, region.into()),
            ("0 wait door picture 2x1:6464 region 1,0,1,1 tol 0.50 max 9\nend 9\n".into(), 4, region.into()),
            ("0 wait door picture 2x1:6464 region 0,0,1 tol 0.50 max 9\nend 9\n".into(), 4, region.into()),
            ("0 wait door picture 2x1:6464 region 0,0,1,1,1 tol 0.50 max 9\nend 9\n".into(), 4, region.into()),
            ("0 wait door picture 2x1:6464 region 0,0,-1,1 tol 0.50 max 9\nend 9\n".into(), 4, region.into()),
            ("0 wait door picture 2x1:6464 tol 6 max 9\nend 9\n".into(), 4, tolerance.into()),
            ("0 wait door picture 2x1:6464 tol 6.0 max 9\nend 9\n".into(), 4, tolerance.into()),
            ("0 wait door picture 2x1:6464 tol 6.000 max 9\nend 9\n".into(), 4, tolerance.into()),
            ("0 wait door picture 2x1:6464 tol .50 max 9\nend 9\n".into(), 4, tolerance.into()),
            ("0 wait door picture 2x1:6464 tol -1.00 max 9\nend 9\n".into(), 4, tolerance.into()),
            ("0 wait door picture 2x1:6464 tol 255.01 max 9\nend 9\n".into(), 4, tolerance.into()),
            ("0 wait door picture 2x1:6464 tol 42949672.96 max 9\nend 9\n".into(), 4, tolerance.into()),
            ("0 wait door picture 2x1:6464 tol 0.50 max 0\nend 9\n".into(), 4, max.into()),
            ("0 wait door picture 2x1:6464 tol 0.50 max x\nend 9\n".into(), 4, max.into()),
            ("0 wait door picture 2x1:6464 tol 0.50 hold 0 max 9\nend 9\n".into(), 4, hold.into()),
            ("0 wait door picture 2x1:6464 tol 0.50 hold 10 max 9\nend 9\n".into(), 4, hold.into()),
            // Identity lines.
            (format!("program {PROGRAM}\nend 9\n"), 4, "expected one `program SHA256` and at most one `grid COLUMNSxROWS`".into()),
            ("grid 2x1\nend 9\n".into(), 4, "expected one `program SHA256` and at most one `grid COLUMNSxROWS`".into()),
            ("0 0x0 0 0\ngrid 2x1\nend 9\n".into(), 5, "`program` and `grid` come before the first segment".into()),
        ];
        for (lines, number, reason) in cases {
            let expected = match number {
                0 => reason,
                number => format!("line {number}: {reason}"),
            };
            assert_eq!(refusal(&text(&lines)), expected, "{lines}");
        }
        let header = |lines: &str| format!("{TAG} 1\n{lines}");
        assert_eq!(
            refusal(&header("end 9\n")),
            "the route has no `program SHA256` line"
        );
        assert_eq!(
            refusal(&header("grid 2x1\nend 9\n")),
            "the route has no `program SHA256` line"
        );
        for program in [
            "program",
            "program abc",
            &format!("program {}", PROGRAM.to_uppercase()),
        ] {
            let refused = refusal(&header(&format!("{program}\nend 9\n")));
            assert!(
                refused.starts_with("line 2: expected"),
                "{program}: {refused}"
            );
        }
        for grid in ["grid", "grid 2", "grid 0x1", "grid 65x1", "grid 2x1 3"] {
            let refused = refusal(&header(&format!("program {PROGRAM}\n{grid}\nend 9\n")));
            assert!(refused.starts_with("line 3: expected"), "{grid}: {refused}");
        }
    }
}
