// Copyright (C) 2026 Ilton Salvador
//
// This file is part of nestor.
//
// nestor is free software: you can redistribute it and/or modify
// it under the terms of the GNU General Public License as published by
// the Free Software Foundation, either version 3 of the License, or
// (at your option) any later version.
//
// nestor is distributed in the hope that it will be useful,
// but WITHOUT ANY WARRANTY; without even the implied warranty of
// MERCHANTABILITY or FITNESS FOR A PARTICULAR PURPOSE.  See the
// GNU General Public License for more details.
//
// You should have received a copy of the GNU General Public License
// along with nestor.  If not, see <https://www.gnu.org/licenses/>.

//! Journal append-only multi-abas de recuperação (`.recovery.oplog` v3, `.eda` v7).
//!
//! Grava efeitos concretos (`WorkbookReplayEffect`) com `SheetId`, CRC32 por quadro e
//! vínculo estrito a `(document_id, base_revision)` do `.eda` base ou do snapshot `.recovery`.
//! Quadros parciais ou corrompidos no final do arquivo são truncados sem perder os
//! quadros íntegros anteriores (`proposta-abas.md` §2.4.3).

use crate::StoreError;
use nestor_core::{Operation, SheetId, WorkbookReplayEffect};
use std::fs::{self, OpenOptions};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

const OPLOG_MAGIC: &[u8; 4] = b"EDAL";
const OPLOG_VERSION: u16 = 3;
const OPLOG_HEADER_LEN: usize = 4 + 2 + 16 + 8 + 8; // 38 bytes
const OPLOG_FRAME_HEADER_LEN: usize = 8 + 4 + 4; // seq + len + crc32 = 16 bytes
pub const MAX_FRAME_PAYLOAD_BYTES: usize = 32 * 1024 * 1024;

/// Identidade estável de um arquivo `.eda` (ou snapshot `.recovery`) para vincular o `.recovery.oplog`.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct DocumentIdentity {
    pub document_id: [u8; 16],
    pub revision: u64,
}

/// Cabeçalho fixo do arquivo `.recovery.oplog`.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct OplogHeader {
    pub version: u16,
    pub identity: DocumentIdentity,
    pub created_at_ms: u64,
}

/// Resultado da leitura de um `.recovery.oplog` multi-abas.
#[derive(Clone, Debug)]
pub struct OplogReadResult {
    pub header: OplogHeader,
    pub effects: Vec<WorkbookReplayEffect>,
    /// `true` quando o último quadro estava parcial/corrompido (ex.: queda de energia) e foi descartado.
    pub truncated_tail: bool,
}

#[must_use]
pub fn oplog_path_for(doc_path: &Path) -> PathBuf {
    let mut os = doc_path.as_os_str().to_os_string();
    os.push(".recovery.oplog");
    PathBuf::from(os)
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

/// CRC32 IEEE 802.3 puro em Rust (zero dependência externa).
#[must_use]
pub fn crc32_ieee(bytes: &[u8]) -> u32 {
    let mut crc = 0xFFFF_FFFF_u32;
    for &b in bytes {
        crc ^= u32::from(b);
        for _ in 0..8 {
            let mask = (crc & 1).wrapping_neg();
            crc = (crc >> 1) ^ (0xEDB8_8320 & mask);
        }
    }
    !crc
}

fn encode_header(header: OplogHeader) -> [u8; OPLOG_HEADER_LEN] {
    let mut buf = [0u8; OPLOG_HEADER_LEN];
    buf[0..4].copy_from_slice(OPLOG_MAGIC);
    buf[4..6].copy_from_slice(&header.version.to_le_bytes());
    buf[6..22].copy_from_slice(&header.identity.document_id);
    buf[22..30].copy_from_slice(&header.identity.revision.to_le_bytes());
    buf[30..38].copy_from_slice(&header.created_at_ms.to_le_bytes());
    buf
}

fn decode_header(buf: &[u8]) -> Option<OplogHeader> {
    if buf.len() < OPLOG_HEADER_LEN || &buf[0..4] != OPLOG_MAGIC {
        return None;
    }
    let version = u16::from_le_bytes(buf[4..6].try_into().ok()?);
    if version != OPLOG_VERSION {
        return None;
    }
    let mut document_id = [0u8; 16];
    document_id.copy_from_slice(&buf[6..22]);
    let revision = u64::from_le_bytes(buf[22..30].try_into().ok()?);
    let created_at_ms = u64::from_le_bytes(buf[30..38].try_into().ok()?);
    Some(OplogHeader {
        version,
        identity: DocumentIdentity {
            document_id,
            revision,
        },
        created_at_ms,
    })
}

fn header_matches_file(path: &Path, expected: DocumentIdentity) -> bool {
    let Ok(mut f) = fs::File::open(path) else {
        return false;
    };
    let mut hdr = [0u8; OPLOG_HEADER_LEN];
    if f.read_exact(&mut hdr).is_err() {
        return false;
    }
    decode_header(&hdr).is_some_and(|h| h.version == OPLOG_VERSION && h.identity == expected)
}

/// Anexa um efeito concreto multi-abas (`WorkbookReplayEffect`) ao `.recovery.oplog` em $O(\Delta)$.
///
/// Retorna `Err(StoreError::OplogFrameTooLarge)` antes de tocar no arquivo se o payload
/// ultrapassar [`MAX_FRAME_PAYLOAD_BYTES`], permitindo fallback seguro para snapshot atômico
/// sem corromper nem perder quadros anteriores.
pub fn append_oplog_effect(
    doc_path: &Path,
    identity: DocumentIdentity,
    seq: u64,
    effect: &WorkbookReplayEffect,
) -> Result<(), StoreError> {
    let path = oplog_path_for(doc_path);
    let payload = serde_json::to_vec(effect)?;
    if payload.len() > MAX_FRAME_PAYLOAD_BYTES {
        return Err(StoreError::OplogFrameTooLarge {
            bytes: payload.len(),
            limit: MAX_FRAME_PAYLOAD_BYTES,
        });
    }

    let need_new_header = !path.exists() || !header_matches_file(&path, identity);
    let mut file = if need_new_header {
        let mut f = OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .open(&path)?;
        let header = OplogHeader {
            version: OPLOG_VERSION,
            identity,
            created_at_ms: now_ms(),
        };
        f.write_all(&encode_header(header))?;
        f
    } else {
        OpenOptions::new().append(true).open(&path)?
    };

    let mut frame_hdr = [0u8; OPLOG_FRAME_HEADER_LEN];
    frame_hdr[0..8].copy_from_slice(&seq.to_le_bytes());
    frame_hdr[8..12].copy_from_slice(&(payload.len() as u32).to_le_bytes());
    frame_hdr[12..16].copy_from_slice(&crc32_ieee(&payload).to_le_bytes());

    file.write_all(&frame_hdr)?;
    file.write_all(&payload)?;
    file.flush()?;
    Ok(())
}

/// Anexa uma operação `SheetForward` ao `.recovery.oplog` em $O(\Delta)$.
pub fn append_oplog_operation(
    doc_path: &Path,
    identity: DocumentIdentity,
    seq: u64,
    sheet_id: SheetId,
    op: &Operation,
) -> Result<(), StoreError> {
    append_oplog_effect(
        doc_path,
        identity,
        seq,
        &WorkbookReplayEffect::SheetForward {
            sheet_id,
            op: op.clone(),
        },
    )
}

/// Lê os quadros íntegros do `.recovery.oplog`, descartando eventual quadro parcial/corrompido no fim.
pub fn read_oplog(doc_path: &Path) -> Result<Option<OplogReadResult>, StoreError> {
    let path = oplog_path_for(doc_path);
    if !path.exists() {
        return Ok(None);
    }
    let bytes = fs::read(&path)?;
    let Some(header) = decode_header(&bytes) else {
        return Err(StoreError::CorruptedDocument(
            "cabeçalho de .recovery.oplog inválido ou incompatível".into(),
        ));
    };

    let mut pos = OPLOG_HEADER_LEN;
    let mut effects = Vec::new();
    let mut truncated_tail = false;

    while pos < bytes.len() {
        if bytes.len() - pos < OPLOG_FRAME_HEADER_LEN {
            truncated_tail = true;
            break;
        }
        let len = u32::from_le_bytes(bytes[pos + 8..pos + 12].try_into().unwrap()) as usize;
        let expected_crc = u32::from_le_bytes(bytes[pos + 12..pos + 16].try_into().unwrap());
        let payload_start = pos + OPLOG_FRAME_HEADER_LEN;
        if len > MAX_FRAME_PAYLOAD_BYTES || bytes.len() - payload_start < len {
            truncated_tail = true;
            break;
        }
        let payload = &bytes[payload_start..payload_start + len];
        if crc32_ieee(payload) != expected_crc {
            truncated_tail = true;
            break;
        }
        match serde_json::from_slice::<WorkbookReplayEffect>(payload) {
            Ok(effect) => {
                effects.push(effect);
                pos = payload_start + len;
            }
            Err(_) => {
                truncated_tail = true;
                break;
            }
        }
    }

    Ok(Some(OplogReadResult {
        header,
        effects,
        truncated_tail,
    }))
}

pub fn remove_oplog(doc_path: &Path) {
    let path = oplog_path_for(doc_path);
    if path.exists() {
        let _ = fs::remove_file(path);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use nestor_core::{CellAddress, DataOp, FieldId, RecordId, Value};

    fn temp_doc(tag: &str) -> PathBuf {
        let ns = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        std::env::temp_dir().join(format!("nestor_oplog_{tag}_{ns}.eda"))
    }

    #[test]
    fn oplog_roundtrip_1000_ops_truncation_recovery_and_identity_mismatch() {
        let doc = temp_doc("1000");
        let id = DocumentIdentity {
            document_id: [0xAB; 16],
            revision: 3,
        };
        let sid = SheetId::new();
        let rid = RecordId::new();
        let fid = FieldId::new();

        for seq in 1..=1000u64 {
            let op = Operation::Data(DataOp::SetCellValue {
                address: CellAddress::new(rid, fid),
                value: Value::Text(format!("val-{seq}")),
            });
            append_oplog_operation(&doc, id, seq, sid, &op).unwrap();
        }

        let res = read_oplog(&doc).unwrap().unwrap();
        assert_eq!(res.header.identity, id);
        assert_eq!(res.effects.len(), 1000);
        assert!(!res.truncated_tail);

        // Simula queda de energia truncando o último quadro em 5 bytes
        let p = oplog_path_for(&doc);
        let mut raw = fs::read(&p).unwrap();
        raw.truncate(raw.len() - 5);
        fs::write(&p, raw).unwrap();

        let recovered = read_oplog(&doc).unwrap().unwrap();
        assert_eq!(recovered.effects.len(), 999);
        assert!(recovered.truncated_tail);

        // Alterar a revisão base recria o oplog para a nova revisão
        let next_id = DocumentIdentity {
            document_id: [0xAB; 16],
            revision: 4,
        };
        let op_new = Operation::Data(DataOp::ClearCellValue {
            address: CellAddress::new(rid, fid),
        });
        append_oplog_operation(&doc, next_id, 1, sid, &op_new).unwrap();
        let res2 = read_oplog(&doc).unwrap().unwrap();
        assert_eq!(res2.header.identity, next_id);
        assert_eq!(res2.effects.len(), 1);
        assert!(!res2.truncated_tail);

        remove_oplog(&doc);
        assert!(!p.exists());
    }

    #[test]
    fn oplog_rejects_frame_over_32_mib_without_corrupting_existing_frames() {
        let doc = temp_doc("over32");
        let id = DocumentIdentity {
            document_id: [0xCD; 16],
            revision: 1,
        };
        let sid = SheetId::new();
        let rid = RecordId::new();
        let fid = FieldId::new();

        let small = Operation::Data(DataOp::SetCellValue {
            address: CellAddress::new(rid, fid),
            value: Value::Text("integro".into()),
        });
        append_oplog_operation(&doc, id, 1, sid, &small).unwrap();

        let huge = Operation::Data(DataOp::SetCellValue {
            address: CellAddress::new(rid, fid),
            value: Value::Text("X".repeat(MAX_FRAME_PAYLOAD_BYTES + 1024)),
        });
        let err = append_oplog_operation(&doc, id, 2, sid, &huge).unwrap_err();
        assert!(matches!(
            err,
            StoreError::OplogFrameTooLarge { bytes, limit }
                if bytes > MAX_FRAME_PAYLOAD_BYTES && limit == MAX_FRAME_PAYLOAD_BYTES
        ));

        let res = read_oplog(&doc).unwrap().unwrap();
        assert_eq!(res.effects.len(), 1);
        assert!(!res.truncated_tail);

        remove_oplog(&doc);
    }
}
