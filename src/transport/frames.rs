//! Ait v1 multiplexes PTY output, file downloads and acknowledged JSON uploads.
use anyhow::{Result, bail, ensure};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use serde_json::{Value, json};
use std::time::{Duration, Instant};

pub const FRAME_BYTES: usize = 1024 * 1024;
const CHUNK_BYTES: usize = 256 * 1024;
const MAX_UPLOAD: usize = 64 * FRAME_BYTES;
pub const MAX_FILE: usize = 16 * FRAME_BYTES;

pub struct Chunks {
    bytes: Vec<u8>,
    id: u32,
    offset: usize,
    deadline: Instant,
}

impl Chunks {
    pub fn new(id: u32, bytes: Vec<u8>) -> Result<Self> {
        ensure!(
            !bytes.is_empty() && bytes.len() <= MAX_UPLOAD,
            "Ait messages cannot exceed 64 MiB."
        );
        Ok(Self {
            bytes,
            id,
            offset: 0,
            deadline: Instant::now(),
        })
    }

    pub fn next(&mut self) -> Vec<u8> {
        let end = (self.offset + CHUNK_BYTES).min(self.bytes.len());
        let mut result = Vec::with_capacity(13 + end - self.offset);
        result.push(0x30);
        for number in [self.id, self.bytes.len() as u32, self.offset as u32] {
            result.extend_from_slice(&number.to_be_bytes());
        }
        result.extend_from_slice(&self.bytes[self.offset..end]);
        self.offset = end;
        self.deadline = Instant::now() + Duration::from_secs(15);
        result
    }

    pub fn acknowledge(&mut self, params: &Value) -> Result<Option<Vec<u8>>> {
        ensure!(
            params["id"] == self.id && params["offset"] == self.offset,
            "Invalid Ait upload acknowledgement"
        );
        Ok((self.bytes.len() > self.offset).then(|| self.next()))
    }
    pub fn expired(&self) -> bool {
        self.deadline <= Instant::now()
    }
}

pub enum Frame<'a> {
    Terminal {
        slot: u8,
        restore: bool,
        data: &'a [u8],
    },
    Resize {
        slot: u8,
        rows: u16,
        cols: u16,
    },
    Begin(u64, Value),
    Chunk(u64, &'a [u8]),
    End(u64),
}

pub fn parse(packet: &[u8]) -> Result<Frame<'_>> {
    let [opcode, tag, rest @ ..] = packet else {
        bail!("Short Ait frame")
    };
    if matches!(opcode, 1 | 5) {
        return Ok(Frame::Terminal {
            slot: *tag,
            restore: *opcode == 5,
            data: rest,
        });
    }
    if *opcode == 3 {
        #[derive(serde::Deserialize)]
        struct Size {
            rows: u16,
            cols: u16,
        }
        let Size { rows, cols } = serde_json::from_slice(rest)?;
        ensure!(
            (1..=200).contains(&rows)
                && (1..=500).contains(&cols)
                && u32::from(rows) * u32::from(cols) <= 50_000,
            "Invalid terminal size"
        );
        return Ok(Frame::Resize {
            slot: *tag,
            rows,
            cols,
        });
    }
    ensure!(
        *tag > 0 && rest.len() >= *tag as usize,
        "Malformed download ID"
    );
    let (id, data) = rest.split_at(*tag as usize);
    let id = std::str::from_utf8(id)?.parse()?;
    match opcode {
        0x10 => {
            let [a, b, meta @ ..] = data else {
                bail!("Missing file metadata")
            };
            ensure!(
                u16::from_be_bytes([*a, *b]) as usize == meta.len(),
                "Malformed file metadata"
            );
            Ok(Frame::Begin(id, serde_json::from_slice(meta)?))
        }
        0x11 => Ok(Frame::Chunk(id, data)),
        0x12 if data.is_empty() => Ok(Frame::End(id)),
        _ => bail!("Unexpected Ait frame"),
    }
}

pub struct FileRead {
    meta: Value,
    size: usize,
    bytes: Vec<u8>,
}

impl FileRead {
    pub fn begin(meta: Value) -> Result<Self> {
        let Some(size) = meta["size"].as_u64() else {
            bail!("File size missing")
        };
        ensure!(size <= MAX_FILE as u64, "File preview exceeds 16 MiB");
        Ok(Self {
            meta,
            size: size as usize,
            bytes: Vec::new(),
        })
    }
    pub fn add(&mut self, data: &[u8]) -> Result<()> {
        ensure!(
            self.bytes.len() + data.len() <= self.size,
            "File exceeded its declared size"
        );
        self.bytes.extend_from_slice(data);
        Ok(())
    }
    pub fn finish(mut self) -> Result<Value> {
        ensure!(self.bytes.len() == self.size, "Incomplete file transfer");
        let text = self.meta["encoding"] == "utf-8";
        self.meta["content"] = Value::String(if text {
            String::from_utf8(self.bytes)?
        } else {
            STANDARD.encode(self.bytes)
        });
        self.meta["kind"] = json!(if text { "text" } else { "binary" });
        self.meta["mimeType"] = self.meta["mime"].take();
        Ok(json!({"file":self.meta}))
    }
}

pub fn pty(slot: u8, resize: bool, data: &[u8]) -> Vec<u8> {
    let mut frame = Vec::with_capacity(data.len() + 2);
    frame.extend_from_slice(&[if resize { 3 } else { 2 }, slot]);
    frame.extend_from_slice(data);
    frame
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn chunks_require_matching_id_and_offset() {
        let mut pending = Chunks::new(9, vec![7; CHUNK_BYTES + 1]).unwrap();
        let packet = pending.next();
        assert_eq!(&packet[..13], &[0x30, 0, 0, 0, 9, 0, 4, 0, 1, 0, 0, 0, 0]);
        assert!(
            pending
                .acknowledge(&json!({"id":8,"offset":CHUNK_BYTES}))
                .is_err()
        );
        assert!(pending.acknowledge(&json!({"id":9,"offset":0})).is_err());
        let last = pending
            .acknowledge(&json!({"id":9,"offset":CHUNK_BYTES}))
            .unwrap()
            .unwrap();
        assert_eq!(last.len(), 14);
        assert_eq!(&last[9..], &[0, 4, 0, 0, 7]);
        assert!(
            pending
                .acknowledge(&json!({"id":9,"offset":CHUNK_BYTES+1}))
                .unwrap()
                .is_none()
        );
    }

    #[test]
    fn observer_resizes_before_restore_even_in_slot_zero() {
        let frame = pty(0, true, br#"{"rows":24,"cols":80}"#);
        assert!(matches!(
            parse(&frame),
            Ok(Frame::Resize {
                slot: 0,
                rows: 24,
                cols: 80
            })
        ));
        assert!(parse(&pty(0, true, br#"{"rows":0,"cols":90}"#)).is_err());
    }

    #[test]
    fn file_bytes_are_validated_before_editing() {
        let mut file =
            FileRead::begin(json!({"size":3,"encoding":"utf-8","revision":"r"})).unwrap();
        file.add(&[0xe4]).unwrap();
        file.add(&[0xb8, 0xad]).unwrap();
        assert!(file.add(&[0]).is_err());
        let value = file.finish().unwrap();
        assert_eq!(value["file"]["content"], "中");
        assert_eq!(value["file"]["revision"], "r");
        assert!(
            FileRead::begin(json!({"size":1}))
                .unwrap()
                .finish()
                .is_err()
        );
        assert!(FileRead::begin(json!({"size":MAX_FILE+1})).is_err());
        assert!(parse(&[0x10, 9, b'0']).is_err());
        assert!(parse(&[0x10, 1, b'0', 0, 3, 0]).is_err());
        assert!(matches!(
            parse(&[0x11, 2, b'4', b'2', 0x31]),
            Ok(Frame::Chunk(42, [0x31]))
        ));
    }
}
