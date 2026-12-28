use crate::{Instruction, Pack, Token};
use serde::{Deserialize, Serialize};
use shinki_emu_abi as abi;
use std::{collections::HashMap, ffi::c_void, io::Write};

pub(crate) static PATCH: abi::PatchTransformV1 = abi::PatchTransformV1 {
    header: abi::PatchTransformV1::HEADER,
    transform: Some(transform),
};

// Manager's native Luau buffer limit, for both input and accumulated output.
const MAX_BYTES: usize = 64 * 1024 * 1024;
const INVALID: abi::Status = abi::INVALID_ARGUMENT;
type Result<T, E = abi::Status> = std::result::Result<T, E>;

unsafe extern "C" fn transform(
    operation: abi::Bytes,
    input: abi::Bytes,
    parameters: abi::Bytes,
    context: *mut c_void,
    write: Option<abi::PatchWrite>,
    error: *mut abi::Error,
) -> abi::Status {
    let result = std::panic::catch_unwind(|| {
        let write = write.ok_or(INVALID)?;
        let op = unsafe { operation.as_slice(abi::MAX_PATCH_OPERATION_BYTES)? };
        if op.is_empty() || !op.iter().all(u8::is_ascii_graphic) {
            return Err(INVALID);
        }
        let input = unsafe { input.as_slice(MAX_BYTES)? };
        let params = unsafe { parameters.text(abi::MAX_PATCH_PARAMETERS_BYTES)? };
        let output = run(op, input, params)?;
        match unsafe { write(context, abi::Bytes::new(&output)) } {
            abi::OK => Ok(()),
            status => Err(status),
        }
    });
    let Err(status) = result.unwrap_or(Err(abi::PANICKED)) else {
        return abi::OK;
    };
    if let Some(error) = unsafe { error.as_mut() } {
        let (code, message) = match status {
            abi::UNSUPPORTED => ("sdat.operation", "Unknown Script.sdat operation"),
            abi::NO_MATCH => (
                "sdat.mismatch",
                "Script, command or original text did not match",
            ),
            abi::CAPACITY => ("sdat.limit", "Script transform exceeds its size limit"),
            INVALID => (
                "sdat.invalid",
                "Invalid Script.sdat, parameters or transform arguments",
            ),
            abi::PANICKED => ("sdat.panic", "Script transform panicked"),
            _ => ("sdat.write", "Host rejected transform output"),
        };
        error.set(code, message);
    }
    status
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Extract {
    script: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Replace {
    edits: Vec<Edit>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Edit {
    script: String,
    offset: usize,
    kind: Kind,
    text: String,
    replacement: String,
}

#[derive(Clone, Copy, Deserialize, Serialize, PartialEq)]
#[serde(rename_all = "lowercase")]
enum Kind {
    Dialogue,
    Choice,
}

#[derive(Serialize)]
struct Line<'a> {
    script: &'a str,
    offset: usize,
    kind: Kind,
    text: &'a str,
}

// Offsets identify original instruction boundaries, never arbitrary byte spans.
fn visit(script: &str, code: &[u8], mut emit: impl FnMut(Line<'_>) -> Result<()>) -> Result<()> {
    let mut rest = code;
    while !rest.is_empty() {
        let offset = code.len() - rest.len();
        let op = Instruction::read(&mut rest).map_err(|_| INVALID)?;
        let (kind, token) = match (&op.command, op.args.as_slice()) {
            (token @ Token::Text { .. }, []) => (Kind::Dialogue, token),
            (Token::Symbol(66), [token @ Token::Text { .. }]) => (Kind::Choice, token),
            (Token::Text { .. } | Token::Symbol(66), _) => return Err(INVALID),
            _ => continue,
        };
        emit(Line {
            script,
            offset,
            kind,
            text: token.text().map_err(|_| INVALID)?,
        })?;
    }
    Ok(())
}

/// A read-only transcript for the browser. Reuse the patch parser so choices
/// and dialogue have exactly the same instruction boundaries as translation.
pub(crate) fn transcript(code: &[u8]) -> std::io::Result<Vec<u8>> {
    let mut text = Output::default();
    visit("", code, |line| {
        text.append(line.text.as_bytes())?;
        text.append(b"\n")
    })
    .map_err(|_| crate::invalid())?;
    Ok(text.0)
}

#[derive(Default)]
struct Output(Vec<u8>);

impl Write for Output {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        if bytes.len() > MAX_BYTES - self.0.len() {
            return Err(std::io::ErrorKind::FileTooLarge.into());
        }
        self.0.extend_from_slice(bytes);
        Ok(bytes.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

impl Output {
    fn append(&mut self, bytes: &[u8]) -> Result<()> {
        self.write_all(bytes).map_err(|_| abi::CAPACITY)
    }
}

fn run(op: &[u8], input: &[u8], params: &str) -> Result<Vec<u8>> {
    let mut edits = HashMap::new();
    let filter = match op {
        b"script.extract" | b"script.replace" if !params.trim_start().starts_with('{') => {
            return Err(INVALID);
        }
        b"script.extract" => {
            let request: Extract = serde_json::from_str(params).map_err(|_| INVALID)?;
            request.script
        }
        b"script.replace" => {
            let request: Replace = serde_json::from_str(params).map_err(|_| INVALID)?;
            if request.edits.is_empty() {
                return Err(INVALID);
            }
            for edit in request.edits {
                if edit.replacement.contains('\0') {
                    return Err(INVALID);
                }
                let script = edits.entry(edit.script).or_insert_with(HashMap::new);
                let change = (edit.kind, edit.text, edit.replacement);
                if script.insert(edit.offset, change).is_some() {
                    return Err(INVALID);
                }
            }
            None
        }
        _ => return Err(abi::UNSUPPORTED),
    };
    let pack = Pack::parse(input).map_err(|_| INVALID)?;
    let base = input.as_ptr() as usize;
    let records = pack.records.as_ptr() as usize - base;
    let names = pack.names.as_ptr() as usize - base;
    let header_end = (records + pack.records.len()).max(names + pack.names.len());
    // Bound index work even for aliased filename offsets in untrusted packs.
    if pack.records.len() % 8 != 0 || pack.records.len() / 8 > 65536 {
        return Err(INVALID);
    }
    for &offset in pack
        .names
        .as_chunks::<4>()
        .0
        .iter()
        .take(pack.records.len() / 8)
    {
        let start = u32::from_le_bytes(offset) as usize;
        let name = pack.names.get(start..).ok_or(INVALID)?;
        if !name[..name.len().min(1024)].contains(&0) {
            return Err(INVALID);
        }
    }
    let mut entries = Vec::with_capacity(pack.records.len() / 8);
    for (i, item) in pack.index().enumerate() {
        let (name, start, len) = item.map_err(|_| INVALID)?;
        let end = start
            .checked_add(len)
            .filter(|&n| n <= input.len())
            .ok_or(INVALID)?;
        entries.push((start, end, name, records + i * 8));
    }
    entries.sort_unstable_by_key(|&(start, end, ..)| (start, end));
    let mut previous = header_end;
    for &(start, end, ..) in &entries {
        if start < previous {
            return Err(INVALID);
        }
        previous = end;
    }
    crate::white_album::Scripts::open(input).map_err(|_| INVALID)?;
    if filter.as_ref().is_some_and(|s| {
        !s.ends_with(".mes.bin") || !entries.iter().any(|entry| entry.2 == s.as_bytes())
    }) {
        return Err(abi::NO_MATCH);
    }
    let extracting = edits.is_empty();
    let mut output = Output::default();
    if extracting {
        output.append(b"[")?;
    }
    let mut copied = 0;
    for (start, end, name, record) in entries {
        let code = &input[start..end];
        let script = if name.ends_with(b".mes.bin") {
            Some(std::str::from_utf8(name).map_err(|_| INVALID)?)
        } else {
            None
        };
        if extracting {
            if let Some(script) = script.filter(|&s| filter.as_deref().is_none_or(|f| f == s)) {
                visit(script, code, |line| {
                    if output.0.len() > 1 {
                        output.append(b",")?;
                    }
                    serde_json::to_writer(&mut output, &line).map_err(|_| abi::CAPACITY)
                })?;
            }
            continue;
        }
        output.append(&input[copied..start])?;
        let new_start = output.0.len();
        copied = start;
        if let Some(script) = script {
            let mut changes = edits.remove(script).unwrap_or_default();
            visit(script, code, |line| {
                if let Some((kind, original, replacement)) = changes.remove(&line.offset) {
                    if kind != line.kind || original != line.text {
                        return Err(abi::NO_MATCH);
                    }
                    let pos = line.text.as_ptr() as usize - base;
                    output.append(&input[copied..pos])?;
                    output.append(replacement.as_bytes())?;
                    copied = pos + original.len();
                }
                Ok(())
            })?;
            if !changes.is_empty() {
                return Err(abi::NO_MATCH);
            }
        }
        output.append(&input[copied..end])?;
        copied = end;
        let len = output.0.len() - new_start;
        output.0[record..record + 4].copy_from_slice(&(new_start as u32).to_le_bytes());
        output.0[record + 4..record + 8].copy_from_slice(&(len as u32).to_le_bytes());
        // Preserve all opaque gaps and the original alignment of subsequent entries.
        let padding = (end + 8 - output.0.len() % 8) % 8;
        output.append(&[0; 8][..padding])?;
    }
    if !edits.is_empty() {
        return Err(abi::NO_MATCH);
    }
    output.append(if extracting { b"]" } else { &input[copied..] })?;
    Ok(output.0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn fixture(code: &[u8]) -> Vec<u8> {
        let mut data = b"Filename            ".to_vec();
        let names = b"\x08\0\0\0\x12\0\0\0A.mes.bin\0Script.flag\0";
        data.extend_from_slice(&(24 + names.len() as u32).to_le_bytes());
        data.extend_from_slice(names);
        data.resize(data.len().next_multiple_of(8), 0);
        data.extend_from_slice(b"Pack                ");
        for n in [44u32, 2, 104, code.len() as u32, 104 + code.len() as u32, 3] {
            data.extend_from_slice(&n.to_le_bytes());
        }
        data.resize(104, 0);
        data.extend_from_slice(code);
        data.extend_from_slice(b"abc");
        data
    }

    const MESSAGE: &[u8] = b"\x0f\x01\0\0\0\x02\0\x03old\0\0";
    const CHOICE: &[u8] = b"\x42\x01\x08\x04\0\0\0\x05\0\x06`yes`\0";

    #[test]
    fn replacement_retains_metadata_other_operands_and_flag_data() {
        assert_eq!(transcript(&[MESSAGE, CHOICE].concat()).unwrap(), b"old\n`yes`\n");
        let start = b"\x11\x01\x08\x04\0\0\0\x05\0\x06asset\0";
        let input = fixture(&[MESSAGE, CHOICE, start, &[18, 0]].concat());
        let lines = run(b"script.extract", &input, r#"{"script":"A.mes.bin"}"#).unwrap();
        let mut edits: serde_json::Value = serde_json::from_slice(&lines).unwrap();
        assert_eq!(
            edits,
            json!([
                {"script":"A.mes.bin","offset":0,"kind":"dialogue","text":"old"},
                {"script":"A.mes.bin","offset":13,"kind":"choice","text":"`yes`"}
            ])
        );
        edits[0]["replacement"] = json!("一段新对白\\k");
        edits[1]["replacement"] = json!("`好`");
        let params = json!({"edits": edits}).to_string();
        let output = run(b"script.replace", &input, &params).unwrap();
        let scripts = crate::white_album::Scripts::open(&output).unwrap();
        assert_eq!(scripts.flags, b"abc");
        let expected = [
            &MESSAGE[..8],
            "一段新对白\\k\0\0".as_bytes(),
            &CHOICE[..10],
            "`好`\0".as_bytes(),
            start,
            &[18, 0],
        ]
        .concat();
        assert_eq!(scripts.lookup(b"A").unwrap(), expected);
        assert_eq!(run(b"script.replace", &output, &params), Err(abi::NO_MATCH));
    }

    #[test]
    fn rejects_ambiguous_stale_and_malformed_edits() {
        let input = fixture(MESSAGE);
        let mut edit = json!({
            "script":"A.mes.bin","offset":0,"kind":"dialogue","text":"old","replacement":"new"
        });
        let apply = |edits| {
            run(
                b"script.replace",
                &input,
                &json!({"edits": edits}).to_string(),
            )
        };
        assert_eq!(apply(json!([edit, edit])), Err(INVALID));
        edit["offset"] = json!(8);
        assert_eq!(apply(json!([edit])), Err(abi::NO_MATCH));
        edit["offset"] = json!(0);
        edit["kind"] = json!("choice");
        assert_eq!(apply(json!([edit])), Err(abi::NO_MATCH));
        edit["replacement"] = json!("a\0b");
        assert_eq!(apply(json!([edit])), Err(INVALID));
        for code in [&MESSAGE[..11], &[66, 0], &[66, 1, 0, 0, 0, 0, 0]] {
            assert_eq!(run(b"script.extract", &fixture(code), "{}"), Err(INVALID));
        }
    }

    #[test]
    fn extension_propagates_sink_failure_and_rejects_unknown_operations() {
        unsafe extern "C" fn cancel(_: *mut c_void, _: abi::Bytes) -> abi::Status {
            abi::CANCELLED
        }
        let input = fixture(MESSAGE);
        let call = |op: &[u8]| unsafe {
            PATCH.transform.unwrap()(
                abi::Bytes::new(op),
                abi::Bytes::new(&input),
                abi::Bytes::new(b"{}"),
                std::ptr::null_mut(),
                Some(cancel),
                std::ptr::null_mut(),
            )
        };
        assert_eq!(call(b"script.extract"), abi::CANCELLED);
        assert_eq!(call(b"other"), abi::UNSUPPORTED);
        assert_eq!(call(&[b'a'; abi::MAX_PATCH_OPERATION_BYTES + 1]), INVALID);
    }
}
