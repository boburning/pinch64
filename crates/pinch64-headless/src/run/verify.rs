//! Check a run against a recorded replay trace, one request at a time.

use std::path::Path;

/// The columns of a [`pinch64_host::trace_line`], after the request number.
const COLUMNS: [&str; 3] = ["state", "video", "audio"];
/// A trace line is at most about 230 bytes. This bounds the file by the run.
const LINE_LIMIT: u64 = 256;

/// The first request whose trace line differs from the recording.
struct Divergence {
    request: u32,
    columns: Vec<&'static str>,
    expected: String,
    actual: String,
}

/// A recorded trace with exactly one line per requested field.
pub(super) struct Verifier {
    lines: Vec<String>,
    matched: u32,
    divergence: Option<Divergence>,
}

impl Verifier {
    /// Read and check the whole trace before boot. It must name requests
    /// `0..fields` in order, so that a complete match covers the whole run.
    pub(super) fn read(path: &Path, fields: u32) -> Result<Self, String> {
        let limit = u64::from(fields) * LINE_LIMIT;
        let bytes = crate::case::read_bounded(path, limit, "--verify-trace")
            .map_err(|error| error.to_string())?;
        let text = String::from_utf8(bytes)
            .map_err(|_| "--verify-trace: the trace is not UTF-8 text".to_owned())?;
        let lines: Vec<String> = text.lines().map(str::to_owned).collect();
        if lines.len() != fields as usize {
            return Err(format!(
                "--verify-trace: the trace has {} lines, but --fields asks for {fields}",
                lines.len()
            ));
        }
        for (index, line) in lines.iter().enumerate() {
            check_line(index, line)
                .map_err(|problem| format!("--verify-trace: line {}: {problem}", index + 1))?;
        }
        Ok(Self {
            lines,
            matched: 0,
            divergence: None,
        })
    }

    /// Compare one request's line. Returns true when it differs, which
    /// ends the run: later requests continue from another state.
    pub(super) fn check(&mut self, request: u32, actual: &str) -> bool {
        let expected = &self.lines[request as usize];
        if expected == actual {
            self.matched += 1;
            return false;
        }
        let columns = expected
            .split(' ')
            .zip(actual.split(' '))
            .skip(1)
            .zip(COLUMNS)
            .filter_map(|((want, got), column)| (want != got).then_some(column))
            .collect();
        self.divergence = Some(Divergence {
            request,
            columns,
            expected: expected.clone(),
            actual: actual.to_owned(),
        });
        true
    }

    fn result(&self) -> &'static str {
        if self.divergence.is_some() {
            "diverged"
        } else if self.matched as usize == self.lines.len() {
            "complete"
        } else {
            "stopped"
        }
    }

    /// Why the run fails, if it does not match the whole trace.
    pub(super) fn problem(&self) -> Option<String> {
        match self.result() {
            "complete" => None,
            "diverged" => {
                let divergence = self.divergence.as_ref().expect("diverged");
                Some(format!(
                    "--verify-trace: request {} differs in {}",
                    divergence.request,
                    divergence.columns.join(", ")
                ))
            }
            _ => Some(format!(
                "--verify-trace: the run stopped after {} of {} requests",
                self.matched,
                self.lines.len()
            )),
        }
    }

    pub(super) fn text(&self) -> String {
        let mut text = format!(
            "Verify {} {} of {} requests matched",
            self.result(),
            self.matched,
            self.lines.len()
        );
        if let Some(divergence) = &self.divergence {
            text += &format!(
                "\nVerify request {} differs in {}\nVerify expected {}\nVerify actual {}",
                divergence.request,
                divergence.columns.join(" "),
                divergence.expected,
                divergence.actual
            );
        }
        text
    }

    pub(super) fn json(&self) -> serde_json::Value {
        serde_json::json!({
            "result": self.result(),
            "requests": self.lines.len(),
            "matched": self.matched,
            "divergence": self.divergence.as_ref().map(|divergence| serde_json::json!({
                "request": divergence.request,
                "columns": divergence.columns,
                "expected": divergence.expected,
                "actual": divergence.actual,
            })),
        })
    }
}

/// `FIELD DIGEST VIDEO AUDIO`, as [`pinch64_host::trace_line`] writes it.
fn check_line(index: usize, line: &str) -> Result<(), String> {
    let tokens: Vec<&str> = line.split(' ').collect();
    let [field, digest, video, audio] = tokens[..] else {
        return Err("expected FIELD DIGEST VIDEO AUDIO".to_owned());
    };
    if field != index.to_string() {
        return Err(format!("expected request {index}, found {field:?}"));
    }
    if !is_sha256(digest) {
        return Err("the state digest is not 64 lowercase hexadecimal digits".to_owned());
    }
    if !(video == "-" || counted(video, true)) {
        return Err("the video column is not - or WxH:SHA256".to_owned());
    }
    if !(audio == "-" || counted(audio, false)) {
        return Err("the audio column is not - or FRAMES:SHA256".to_owned());
    }
    Ok(())
}

/// `FRAMES:SHA256`, or `WxH:SHA256` for video.
fn counted(token: &str, video: bool) -> bool {
    let Some((count, digest)) = token.split_once(':') else {
        return false;
    };
    let number = |n: &str| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit());
    let count_ok = if video {
        count
            .split_once('x')
            .is_some_and(|(width, height)| number(width) && number(height))
    } else {
        number(count)
    };
    count_ok && is_sha256(digest)
}

fn is_sha256(text: &str) -> bool {
    text.len() == 64 && text.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

#[cfg(test)]
mod tests {
    use super::*;

    const DIGEST: &str = "87dbc3d1060a5c16d8dfaf64ff2043d93ecdc05b828d05b96052b4cf96daad99";

    #[test]
    fn lines_follow_the_trace_format() {
        assert!(check_line(0, &format!("0 {DIGEST} - -")).is_ok());
        assert!(check_line(3, &format!("3 {DIGEST} 640x480:{DIGEST} 735:{DIGEST}")).is_ok());
        for bad in [
            format!("1 {DIGEST} - -"),
            format!("0 {DIGEST} -"),
            format!("0 {DIGEST} - - extra"),
            format!("0 {} - -", DIGEST.to_uppercase()),
            format!("0 {DIGEST} 640:{DIGEST} -"),
            format!("0 {DIGEST} - x:{DIGEST}"),
            format!("0 {DIGEST}  -"),
        ] {
            assert!(check_line(0, &bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn divergence_names_the_first_request_and_its_columns() {
        let other = DIGEST.replace('8', "9");
        let mut verifier = Verifier {
            lines: vec![
                format!("0 {DIGEST} - -"),
                format!("1 {DIGEST} 2x2:{DIGEST} -"),
            ],
            matched: 0,
            divergence: None,
        };
        assert!(!verifier.check(0, &format!("0 {DIGEST} - -")));
        assert!(verifier.check(1, &format!("1 {other} 2x2:{DIGEST} 4:{DIGEST}")));
        let json = verifier.json();
        assert_eq!(json["result"], "diverged");
        assert_eq!(json["matched"], 1);
        assert_eq!(json["divergence"]["request"], 1);
        assert_eq!(
            json["divergence"]["columns"],
            serde_json::json!(["state", "audio"])
        );
    }
}
