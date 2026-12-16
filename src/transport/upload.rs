//! Ait binary attachments are separate from JSON message chunking. Each
//! frame consumes one acknowledgement before the next is put on the wire.
use super::*;
use crate::model::LocalFile;
use std::sync::atomic::Ordering;

const PIECE: usize = 128 * 1024;
const BEGIN: u8 = 0x10;
const CHUNK: u8 = 0x11;
const END: u8 = 0x12;

pub(super) struct FileUpload {
    file: LocalFile,
    id: String,
    offset: usize,
    waiting: u8,
}

impl FileUpload {
    fn new(id: u64, file: LocalFile) -> Self {
        file.acknowledged.store(0, Ordering::Relaxed);
        Self {
            file,
            id: id.to_string(),
            offset: 0,
            waiting: BEGIN,
        }
    }

    fn frame(&self, opcode: u8) -> Vec<u8> {
        // The acknowledged variants are 0x40 through 0x42. The host
        // acknowledges the original opcode (0x10 through 0x12).
        let mut frame = vec![opcode + 0x30, self.id.len() as u8];
        frame.extend_from_slice(self.id.as_bytes());
        frame
    }

    fn begin(&self) -> Result<(Value, Vec<u8>)> {
        let modified = chrono::Utc::now().to_rfc3339();
        let size = self.file.bytes.len();
        let params = json!({"fileName":self.file.name,"mimeType":self.file.mime,
            "size":size,"modifiedAt":modified});
        let entry = json!({"mime":self.file.mime,"size":size,"encoding":"binary",
            "modifiedAt":modified,"fileName":self.file.name});
        let mut start = self.frame(BEGIN);
        let meta = serde_json::to_vec(&entry)?;
        start.extend_from_slice(&u16::try_from(meta.len())?.to_be_bytes());
        start.extend_from_slice(&meta);
        Ok((params, start))
    }

    fn acknowledge(&mut self, ack: &Value) -> Result<Option<Vec<u8>>> {
        ensure!(
            ack["requestId"] == self.id && ack["opcode"] == self.waiting,
            "Unexpected file upload acknowledgement"
        );
        self.file.acknowledged.store(self.offset, Ordering::Relaxed);
        if self.waiting == END {
            return Ok(None);
        }
        if self.offset == self.file.bytes.len() {
            self.waiting = END;
            return Ok(Some(self.frame(END)));
        }
        let end = (self.offset + PIECE).min(self.file.bytes.len());
        let mut frame = self.frame(CHUNK);
        frame.extend_from_slice(&self.file.bytes[self.offset..end]);
        self.offset = end;
        self.waiting = CHUNK;
        Ok(Some(frame))
    }
}

impl Client {
    pub fn upload(&mut self, file: LocalFile) -> Result<u64> {
        self.serial += 1;
        self.send(Outbound::Upload(self.serial, file))?;
        Ok(self.serial)
    }
}

impl Session {
    pub(super) async fn begin_file(&mut self, id: u64, file: LocalFile) -> Result<()> {
        let state = FileUpload::new(id, file);
        let (params, start) = state.begin()?;
        self.request(id, "file.upload", params).await?;
        if let Some(pending) = self.pending.get_mut(&id) {
            pending.upload = Some(state);
            self.send(Message::binary(start)).await?;
        }
        Ok(())
    }

    pub(super) async fn ack_file(&mut self, ack: &Value) -> Result<()> {
        let id: u64 = ack["requestId"]
            .as_str()
            .context("Upload acknowledgement missing request ID")?
            .parse()?;
        // A completed upload response or an inline error may precede its
        // last ACK. No file transfer state survives a response or reconnect.
        let Some(pending) = self.pending.get_mut(&id) else {
            return Ok(());
        };
        let state = pending
            .upload
            .as_mut()
            .context("No upload on this request")?;
        pending.deadline = Instant::now() + Duration::from_secs(60);
        if let Some(frame) = state.acknowledge(ack)? {
            self.send(Message::binary(frame)).await?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn bounded_binary_frames_progress_only_on_matching_acknowledgements() {
        let file = LocalFile::new(
            "test ☀.bin".into(),
            "application/octet-stream",
            vec![0xfe; PIECE + 1],
        )
        .unwrap();
        let mut upload = FileUpload::new(12, file);
        let (params, mut first) = upload.begin().unwrap();
        assert_eq!(params["size"], PIECE + 1);
        first[0] -= 0x30;
        let Frame::Begin(12, meta) = frames::parse(&first).unwrap() else {
            panic!()
        };
        assert_eq!(meta["fileName"], "test ☀.bin");
        let ack = |opcode: u8| json!({"requestId":"12","opcode":opcode});
        assert!(upload.acknowledge(&ack(CHUNK)).is_err());
        assert!(
            upload
                .acknowledge(&json!({"requestId":"13","opcode":BEGIN}))
                .is_err()
        );
        let piece = upload.acknowledge(&ack(BEGIN)).unwrap().unwrap();
        assert_eq!(piece.len(), PIECE + 4);
        assert_eq!(piece[0], 0x41);
        assert_eq!(
            upload.acknowledge(&ack(CHUNK)).unwrap().unwrap(),
            [0x41, 2, b'1', b'2', 0xfe]
        );
        assert_eq!(
            upload.acknowledge(&ack(CHUNK)).unwrap().unwrap(),
            [0x42, 2, b'1', b'2']
        );
        assert!(upload.acknowledge(&ack(END)).unwrap().is_none());
        assert_eq!(upload.file.acknowledged.load(Ordering::Relaxed), PIECE + 1);
    }
}
