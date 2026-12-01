//! Commands in the activity list, drawn as a highlighted shell block: the
//! command in a dark panel (One Dark colours), its output below in grey.
//!
//! Codex sends `/bin/bash -lc "<script>"`; the wrapper is dropped and the script
//! unquoted so the highlighting sees the real commands.

use super::{BG, Buf, text};
use slint::Rgb8Pixel;
use std::collections::HashMap;
use std::sync::{Mutex, OnceLock};

const S: usize = 2;
const PANEL: [u8; 3] = [0x15, 0x18, 0x1e];
const FG: [u8; 3] = [0xd4, 0xd7, 0xdd];
const COMMAND: [u8; 3] = [0x61, 0xaf, 0xef];
const KEYWORD: [u8; 3] = [0xc6, 0x78, 0xdd];
const STRING: [u8; 3] = [0x98, 0xc3, 0x79];
const VAR: [u8; 3] = [0xe0, 0x6c, 0x75];
const FLAG: [u8; 3] = [0xd1, 0x9a, 0x66];
const OP: [u8; 3] = [0x56, 0xb6, 0xc2];
const COMMENT: [u8; 3] = [0x7f, 0x84, 0x8e];
const HEREDOC: [u8; 3] = [0xab, 0xb2, 0xbf];
const OUTPUT: [u8; 3] = [0x8a, 0x8f, 0x98];
/// Code is 13 logical px, like the Terminal module.
const SIZE: f32 = 13.0 * S as f32;
/// Detail rows sit 18 px in; the panel pads 12 px each side.
const CODE_W: usize = super::ASSISTANT_W - 18 * S - 24 * S;
const OUTPUT_LINES: usize = 12;

const KEYWORDS: &[&str] = &[
    "if", "then", "else", "elif", "fi", "for", "while", "until", "do", "done", "case", "esac", "in",
    "function", "select", "time", "!", "{", "}", "[[", "]]",
];
/// Commands that run the next word as a command (`sudo systemctl …`).
const PREFIXES: &[&str] = &[
    "sudo", "doas", "env", "timeout", "nice", "nohup", "exec", "command", "xargs", "stdbuf", "ionice", "watch", "time",
];

type Spans = Vec<(String, [u8; 3])>;

fn push(out: &mut Spans, text: &str, color: [u8; 3]) {
    if text.is_empty() {
        return;
    }
    match out.last_mut() {
        Some((t, c)) if *c == color => t.push_str(text),
        _ => out.push((text.to_owned(), color)),
    }
}

/// The script inside `bash -lc '<script>'` (any sh/bash/zsh/dash and `-c` flag
/// group), when the command is nothing but that wrapper.
pub fn unwrap_shell(command: &str) -> Option<String> {
    let command = command.trim();
    let (shell, rest) = command.split_once(char::is_whitespace)?;
    let name = shell.rsplit('/').next()?;
    if !matches!(name, "sh" | "bash" | "zsh" | "dash") {
        return None;
    }
    let (flags, rest) = rest.trim_start().split_once(char::is_whitespace)?;
    let flags = flags.strip_prefix('-')?;
    if !flags.contains('c') || !flags.chars().all(|c| c.is_ascii_alphabetic()) {
        return None;
    }
    let (script, after) = shell_word(rest.trim_start())?;
    after.trim().is_empty().then_some(script)
}

/// One shell word, unquoted, and the text after it.
fn shell_word(s: &str) -> Option<(String, &str)> {
    let mut word = String::new();
    let mut chars = s.char_indices().peekable();
    while let Some((i, c)) = chars.next() {
        match c {
            c if c.is_whitespace() => return Some((word, &s[i..])),
            '\'' => loop {
                match chars.next()? {
                    (_, '\'') => break,
                    (_, c) => word.push(c),
                }
            },
            '"' => loop {
                match chars.next()? {
                    (_, '"') => break,
                    (_, '\\') => match chars.next()? {
                        (_, c @ ('$' | '`' | '"' | '\\')) => word.push(c),
                        (_, '\n') => {}
                        (_, c) => {
                            word.push('\\');
                            word.push(c);
                        }
                    },
                    (_, c) => word.push(c),
                }
            },
            '\\' => {
                if let Some((_, c)) = chars.next() {
                    word.push(c);
                }
            }
            c => word.push(c),
        }
    }
    Some((word, ""))
}

fn is_name(s: &str) -> bool {
    let mut c = s.chars();
    c.next().is_some_and(|c| c.is_ascii_alphabetic() || c == '_') && c.all(|c| c.is_ascii_alphanumeric() || c == '_')
}

/// Length of a `$…` expansion at `i` (`$x`, `${…}`, `$1`, `$?`), 0 if none.
/// `$(` is not one: callers handle command substitution.
fn var_len(chars: &[char], i: usize) -> usize {
    if chars.get(i) != Some(&'$') {
        return 0;
    }
    match chars.get(i + 1) {
        Some('{') => chars[i..].iter().position(|&c| c == '}').map_or(chars.len() - i, |p| p + 1),
        Some(c) if c.is_ascii_alphabetic() || *c == '_' => {
            1 + chars[i + 1..].iter().take_while(|c| c.is_ascii_alphanumeric() || **c == '_').count()
        }
        Some(c) if c.is_ascii_digit() || "?@*#$!-".contains(*c) => 2,
        _ => 0,
    }
}

/// Split a shell script into coloured spans.
pub fn highlight(src: &str) -> Spans {
    let chars: Vec<char> = src.chars().collect();
    let n = chars.len();
    let mut out = Spans::new();
    let mut i = 0;
    let mut cmd = true; // the next word names a command
    let mut prefix = false; // after sudo/env/timeout: flags, numbers and NAME=x stay arguments
    let mut expect_in = 0u8; // `for x in`, `case x in`
    let mut redirect = false; // the next word is a redirect target
    let mut backtick = false;
    let mut heredocs: Vec<(String, bool)> = Vec::new();
    let is_op = |c: char| "|&;()<>`".contains(c);
    while i < n {
        let c = chars[i];
        if c == '\n' {
            push(&mut out, "\n", FG);
            i += 1;
            cmd = true;
            prefix = false;
            for (delim, strip_tabs) in std::mem::take(&mut heredocs) {
                while i < n {
                    let end = chars[i..].iter().position(|&c| c == '\n').map_or(n, |p| i + p);
                    let line: String = chars[i..end].iter().collect();
                    let done = if strip_tabs { line.trim_start_matches('\t') == delim } else { line == delim };
                    push(&mut out, &line, if done { OP } else { HEREDOC });
                    i = end;
                    if i < n {
                        push(&mut out, "\n", FG);
                        i += 1;
                    }
                    if done {
                        break;
                    }
                }
            }
            continue;
        }
        if c == ' ' || c == '\t' || c == '\r' {
            push(&mut out, &c.to_string(), FG);
            i += 1;
            continue;
        }
        if c == '#' {
            let end = chars[i..].iter().position(|&c| c == '\n').map_or(n, |p| i + p);
            push(&mut out, &chars[i..end].iter().collect::<String>(), COMMENT);
            i = end;
            continue;
        }
        // Redirections: [n]> >> < <<< <& >&n &> 2>&1, and here-documents.
        let digits = chars[i..].iter().take_while(|c| c.is_ascii_digit()).count();
        if matches!(chars.get(i + digits), Some('<' | '>')) || (c == '&' && chars.get(i + 1) == Some(&'>')) {
            let start = i;
            i += digits;
            if c == '&' {
                i += 1;
            }
            let arrows = chars[i..].iter().take_while(|c| matches!(c, '<' | '>')).count().min(3);
            let heredoc = arrows == 2 && chars[i] == '<';
            i += arrows;
            let mut target = true;
            if chars.get(i) == Some(&'&') {
                i += 1;
                let fd = chars[i..].iter().take_while(|c| c.is_ascii_digit() || **c == '-').count();
                i += fd;
                target = fd == 0;
            }
            let strip_tabs = heredoc && chars.get(i) == Some(&'-');
            if strip_tabs {
                i += 1;
            }
            push(&mut out, &chars[start..i].iter().collect::<String>(), OP);
            if heredoc {
                let spaces = chars[i..].iter().take_while(|c| **c == ' ').count();
                push(&mut out, &" ".repeat(spaces), FG);
                i += spaces;
                let end = chars[i..].iter().position(|&c| c.is_whitespace() || is_op(c)).map_or(n, |p| i + p);
                let raw: String = chars[i..end].iter().collect();
                if let Some((delim, _)) = shell_word(&raw).filter(|(d, _)| !d.is_empty()) {
                    heredocs.push((delim, strip_tabs));
                }
                push(&mut out, &raw, OP);
                i = end;
            } else {
                redirect = target;
            }
            continue;
        }
        if is_op(c) {
            let two: String = chars[i..(i + 2).min(n)].iter().collect();
            let op = if matches!(two.as_str(), "||" | "&&" | ";;" | "|&") { two } else { c.to_string() };
            i += op.chars().count();
            if c == '`' {
                backtick = !backtick;
                cmd = backtick;
            } else {
                cmd = c != ')';
            }
            prefix = false;
            push(&mut out, &op, OP);
            continue;
        }

        // A word: plain text (None) and coloured parts.
        let mut word: Vec<(String, Option<[u8; 3]>)> = Vec::new();
        let mut plain = String::new();
        let mut subst = false;
        let flush = |plain: &mut String, word: &mut Vec<(String, Option<[u8; 3]>)>| {
            if !plain.is_empty() {
                word.push((std::mem::take(plain), None));
            }
        };
        while i < n {
            let c = chars[i];
            if c.is_whitespace() || is_op(c) {
                break;
            }
            match c {
                '\'' => {
                    flush(&mut plain, &mut word);
                    let end = chars[i + 1..].iter().position(|&c| c == '\'').map_or(n, |p| i + 2 + p);
                    word.push((chars[i..end].iter().collect(), Some(STRING)));
                    i = end;
                }
                '"' => {
                    flush(&mut plain, &mut word);
                    let mut s = String::from('"');
                    i += 1;
                    let mut depth = 0;
                    while i < n {
                        let c = chars[i];
                        if c == '\\' && i + 1 < n {
                            s.push(c);
                            s.push(chars[i + 1]);
                            i += 2;
                            continue;
                        }
                        if c == '$' && chars.get(i + 1) == Some(&'(') {
                            depth += 1;
                        } else if c == ')' && depth > 0 {
                            depth -= 1;
                        } else if c == '"' && depth == 0 {
                            s.push(c);
                            i += 1;
                            break;
                        }
                        let len = if depth == 0 { var_len(&chars, i) } else { 0 };
                        if len > 0 {
                            word.push((std::mem::take(&mut s), Some(STRING)));
                            word.push((chars[i..i + len].iter().collect(), Some(VAR)));
                            i += len;
                            continue;
                        }
                        s.push(c);
                        i += 1;
                    }
                    word.push((s, Some(STRING)));
                }
                '$' if chars.get(i + 1) == Some(&'(') => {
                    flush(&mut plain, &mut word);
                    word.push(("$(".into(), Some(OP)));
                    i += 2;
                    subst = true;
                    break;
                }
                '$' if var_len(&chars, i) > 0 => {
                    flush(&mut plain, &mut word);
                    let len = var_len(&chars, i);
                    word.push((chars[i..i + len].iter().collect(), Some(VAR)));
                    i += len;
                }
                '\\' => {
                    plain.push(c);
                    if let Some(&next) = chars.get(i + 1) {
                        plain.push(next);
                    }
                    i += 2;
                }
                c => {
                    plain.push(c);
                    i += 1;
                }
            }
        }
        flush(&mut plain, &mut word);
        let text: String = word.iter().map(|(t, _)| t.as_str()).collect();
        let first_plain = word.first().and_then(|(t, c)| c.is_none().then_some(t.as_str()));
        let all_plain = word.iter().all(|(_, c)| c.is_none());
        let was_in = expect_in;
        expect_in = expect_in.saturating_sub(1);
        // Colour for this word's plain parts; NAME=value is split out first.
        let mut assign = None;
        let color = if redirect {
            redirect = false;
            FG
        } else if cmd && first_plain.is_some_and(|t| t.split_once('=').is_some_and(|(k, _)| is_name(k))) {
            assign = first_plain.and_then(|t| t.find('='));
            FG
        } else if cmd && all_plain && KEYWORDS.contains(&text.as_str()) {
            match text.as_str() {
                "for" | "case" | "select" => {
                    expect_in = 2;
                    cmd = false;
                }
                "function" | "fi" | "done" | "esac" | "}" | "]]" => cmd = false,
                _ => {}
            }
            KEYWORD
        } else if !cmd && was_in == 1 && text == "in" {
            cmd = false;
            KEYWORD
        } else if cmd && !(prefix && (text.starts_with('-') || text.chars().all(|c| c.is_ascii_digit()))) && first_plain.is_some() {
            let name = text.rsplit('/').next().unwrap_or(&text);
            prefix = PREFIXES.contains(&name);
            cmd = prefix;
            COMMAND
        } else if text.starts_with('-') && first_plain.is_some() {
            FLAG
        } else if all_plain && !text.is_empty() && text.chars().all(|c| c.is_ascii_digit() || c == '.') {
            FLAG
        } else {
            if cmd && !prefix {
                cmd = false;
            }
            FG
        };
        for (k, (part, part_color)) in word.into_iter().enumerate() {
            match (k, assign, part_color) {
                (0, Some(eq), None) => {
                    push(&mut out, &part[..eq], VAR);
                    push(&mut out, "=", OP);
                    push(&mut out, &part[eq + 1..], FG);
                }
                (0, None, None) if color == FLAG => {
                    // --flag=value: only the flag is coloured.
                    let (flag, value) = part.split_at(part.find('=').unwrap_or(part.len()));
                    push(&mut out, flag, FLAG);
                    push(&mut out, value, FG);
                }
                (_, _, None) => push(&mut out, &part, if color == FLAG { FG } else { color }),
                (_, _, Some(c)) => push(&mut out, &part, c),
            }
        }
        if subst {
            cmd = true;
            prefix = false;
        }
    }
    out
}

fn cache() -> &'static Mutex<HashMap<String, Option<Buf>>> {
    static C: OnceLock<Mutex<HashMap<String, Option<Buf>>>> = OnceLock::new();
    C.get_or_init(|| Mutex::new(HashMap::new()))
}

/// "•  Command" over a rounded panel with the highlighted command and the
/// start of its output.
pub fn render_command(title: &str, command: &str, output: &str) -> Option<Buf> {
    let key = format!("{title}\u{0}{command}\u{0}{output}");
    if let Some(b) = cache().lock().unwrap().get(&key) {
        return b.clone();
    }
    let built = build(title, command, output);
    let mut c = cache().lock().unwrap();
    if c.len() > 200 {
        c.clear();
    }
    c.insert(key, built.clone());
    built
}

fn build(title: &str, command: &str, output: &str) -> Option<Buf> {
    let script = unwrap_shell(command).unwrap_or_else(|| command.trim().to_owned());
    let code = text::render_code(&highlight(&script), PANEL, CODE_W, SIZE)?;
    let output = output.trim_end_matches(char::is_whitespace).trim_start_matches('\n');
    let lines: Vec<&str> = output.lines().collect();
    let mut out_spans = vec![(lines.iter().take(OUTPUT_LINES).copied().collect::<Vec<_>>().join("\n"), OUTPUT)];
    if lines.len() > OUTPUT_LINES {
        out_spans.push((format!("\n… {} more lines", lines.len() - OUTPUT_LINES), COMMENT));
    }
    let out = text::render_code(&out_spans, PANEL, CODE_W, SIZE);
    let head = super::render_message(false, &format!("•  {title}"))?;

    let (pad_x, pad_y, gap) = (12 * S, 9 * S, 8 * S);
    let inner_w = code.width().max(out.as_ref().map_or(0, |o| o.width())) as usize;
    let pw = inner_w + 2 * pad_x;
    let ph = pad_y * 2 + code.height() as usize + out.as_ref().map_or(0, |o| gap + o.height() as usize);
    let top = head.height() as usize + 4 * S;
    let w = (head.width() as usize).max(pw);
    let h = top + ph;
    let mut buf = Buf::new(w as u32, h as u32);
    let px = buf.make_mut_slice();
    px.fill(rgb8(BG));
    blit(px, w, 0, 0, &head);
    rounded_rect(px, w, 0, top, pw, ph, 8.0 * S as f32, PANEL);
    blit(px, w, pad_x, top + pad_y, &code);
    if let Some(o) = &out {
        blit(px, w, pad_x, top + pad_y + code.height() as usize + gap, o);
    }
    Some(buf)
}

fn rgb8(c: [u8; 3]) -> Rgb8Pixel {
    Rgb8Pixel { r: c[0], g: c[1], b: c[2] }
}

/// Copy `src` into the row-major buffer `dst` (width `w`) at (x, y).
fn blit(dst: &mut [Rgb8Pixel], w: usize, x: usize, y: usize, src: &Buf) {
    let (sw, sh) = (src.width() as usize, src.height() as usize);
    let h = dst.len() / w;
    for row in 0..sh.min(h.saturating_sub(y)) {
        let n = sw.min(w.saturating_sub(x));
        dst[(y + row) * w + x..][..n].copy_from_slice(&src.as_slice()[row * sw..][..n]);
    }
}

/// Fill a rounded rectangle, antialiased against whatever is underneath.
fn rounded_rect(dst: &mut [Rgb8Pixel], w: usize, x0: usize, y0: usize, rw: usize, rh: usize, r: f32, color: [u8; 3]) {
    let r = r.min(rw as f32 / 2.0).min(rh as f32 / 2.0);
    for y in 0..rh {
        for x in 0..rw {
            let (fx, fy) = (x as f32 + 0.5, y as f32 + 0.5);
            let cx = fx.clamp(r, rw as f32 - r);
            let cy = fy.clamp(r, rh as f32 - r);
            let d = ((fx - cx).powi(2) + (fy - cy).powi(2)).sqrt();
            let cover = (r - d + 0.5).clamp(0.0, 1.0);
            if cover <= 0.0 {
                continue;
            }
            let p = &mut dst[(y0 + y) * w + x0 + x];
            let mix = |a: u8, b: u8| (a as f32 * cover + b as f32 * (1.0 - cover)).round() as u8;
            *p = Rgb8Pixel { r: mix(color[0], p.r), g: mix(color[1], p.g), b: mix(color[2], p.b) };
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The colour of every character of the first `needle` in `src`.
    fn color(src: &str, needle: &str) -> [u8; 3] {
        let spans = highlight(src);
        assert_eq!(spans.iter().map(|(t, _)| t.as_str()).collect::<String>(), src, "spans lose text");
        let start = src[..src.find(needle).unwrap_or_else(|| panic!("{needle:?} not in source"))].chars().count();
        let colors: Vec<[u8; 3]> = spans.iter().flat_map(|(t, c)| t.chars().map(move |_| *c)).collect();
        let part = &colors[start..start + needle.chars().count()];
        assert!(part.iter().all(|c| *c == part[0]), "{needle:?} has mixed colours in {spans:?}");
        part[0]
    }

    #[test]
    fn unwraps_codex_shell() {
        assert_eq!(unwrap_shell(r#"/bin/bash -lc "tail -5 /tmp/x.log; echo \"hi\"""#).unwrap(), r#"tail -5 /tmp/x.log; echo "hi""#);
        assert_eq!(unwrap_shell(r#"/bin/bash -lc 'echo '"'"'a'"'"' $HOME'"#).unwrap(), "echo 'a' $HOME");
        assert_eq!(unwrap_shell("bash -c ls").unwrap(), "ls");
        assert!(unwrap_shell("ls -la /tmp").is_none());
        assert!(unwrap_shell("bash -lc 'a' extra").is_none());
    }

    #[test]
    fn highlights_commands_flags_strings_and_operators() {
        let s = r#"cd /src && sudo -n timeout 25 systemctl restart app | grep -E "x $HOME" > /dev/null 2>&1 # done"#;
        assert_eq!(color(s, "cd"), COMMAND);
        assert_eq!(color(s, "/src"), FG);
        assert_eq!(color(s, "&&"), OP);
        assert_eq!(color(s, "sudo"), COMMAND);
        assert_eq!(color(s, "-n"), FLAG);
        assert_eq!(color(s, "timeout"), COMMAND);
        assert_eq!(color(s, "25"), FLAG);
        assert_eq!(color(s, "systemctl"), COMMAND);
        assert_eq!(color(s, "restart"), FG);
        assert_eq!(color(s, "grep"), COMMAND);
        assert_eq!(color(s, "\"x "), STRING);
        assert_eq!(color(s, "$HOME"), VAR);
        assert_eq!(color(s, ">"), OP);
        assert_eq!(color(s, "/dev/null"), FG);
        assert_eq!(color(s, "2>&1"), OP);
        assert_eq!(color(s, "# done"), COMMENT);
        let e = "env HOME=/tmp/p /tmp/assistant preview --out=/x";
        assert_eq!(color(e, "HOME"), VAR);
        assert_eq!(color(e, "/tmp/assistant"), COMMAND);
        assert_eq!(color(e, "--out"), FLAG);
        assert_eq!(color(e, "=/x"), FG);
    }

    #[test]
    fn highlights_keywords_assignments_and_heredocs() {
        let s = "set -eu\nX=1\nfor f in a b; do echo $f; done\npython3 - <<'PY'\nimport os\nPY\nls";
        assert_eq!(color(s, "set"), COMMAND);
        assert_eq!(color(s, "X"), VAR);
        assert_eq!(color(s, "for"), KEYWORD);
        assert_eq!(color(s, "in"), KEYWORD);
        assert_eq!(color(s, "a b"), FG);
        assert_eq!(color(s, "do"), KEYWORD);
        assert_eq!(color(s, "done"), KEYWORD);
        assert_eq!(color(s, "echo"), COMMAND);
        assert_eq!(color(s, "$f"), VAR);
        assert_eq!(color(s, "import os"), HEREDOC);
        assert_eq!(color(s, "ls"), COMMAND);
        let t = "v=$(cat /tmp/x) ; echo `date`";
        assert_eq!(color(t, "cat"), COMMAND);
        assert_eq!(color(t, "date"), COMMAND);
        assert_eq!(color(t, "$("), OP);
    }

    #[test]
    fn renders_a_panel() {
        let b = render_command("Command", "/bin/bash -lc 'ls -la'", "a\nb").unwrap();
        assert!(b.width() > 100 && b.height() > 60);
        assert!(b.as_slice().contains(&rgb8(PANEL)));
    }
}
