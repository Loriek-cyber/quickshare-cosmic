//! Hardware-accelerated, zero-allocation cryptographic and protobuf framing
//! primitives for Quick Share's UKEY2 SecureMessage data plane.
//!
//! Uses RustCrypto's `aes` crate (runtime AES-NI / ARMv8 Crypto autodetection)
//! and `hmac`/`sha2` (runtime SHA-NI autodetection) with pre-expanded key
//! schedules and pre-keyed HMAC templates.

use std::ops::Range;

use aes::cipher::generic_array::GenericArray;
use aes::cipher::{BlockDecrypt, BlockEncrypt, KeyInit};
use aes::Aes256;
use anyhow::anyhow;
use hmac::{Hmac, Mac};
use prost::encoding::{encode_varint, encoded_len_varint};
use prost::Message;
use rand::RngCore;
use sha2::Sha256;

use crate::location_nearby_connections::OfflineFrame;

pub type HmacSha256 = Hmac<Sha256>;

/// Pre-encoded `GcmMetadata { type: DEVICE_TO_DEVICE_MESSAGE (13), version: Some(1) }`.
const GCM_METADATA_D2D_V1: [u8; 4] = [0x08, 0x0D, 0x10, 0x01];

/// Pre-expanded AES-256 ciphers and pre-keyed HMAC-SHA256 templates derived
/// once at UKEY2 key-exchange completion.
#[derive(Clone)]
pub struct SessionCrypto {
    encrypt_aes: Aes256,
    decrypt_aes: Aes256,
    send_hmac: HmacSha256,
    recv_hmac: HmacSha256,
}

impl std::fmt::Debug for SessionCrypto {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SessionCrypto").finish_non_exhaustive()
    }
}

impl SessionCrypto {
    pub fn new(
        encrypt_key: &[u8],
        send_hmac_key: &[u8],
        decrypt_key: &[u8],
        recv_hmac_key: &[u8],
    ) -> Result<Self, anyhow::Error> {
        let encrypt_aes = Aes256::new_from_slice(encrypt_key)
            .map_err(|e| anyhow!("invalid AES-256 encrypt key: {e}"))?;
        let decrypt_aes = Aes256::new_from_slice(decrypt_key)
            .map_err(|e| anyhow!("invalid AES-256 decrypt key: {e}"))?;
        let send_hmac = <HmacSha256 as Mac>::new_from_slice(send_hmac_key)
            .map_err(|e| anyhow!("invalid HMAC send key: {e}"))?;
        let recv_hmac = <HmacSha256 as Mac>::new_from_slice(recv_hmac_key)
            .map_err(|e| anyhow!("invalid HMAC recv key: {e}"))?;

        Ok(Self {
            encrypt_aes,
            decrypt_aes,
            send_hmac,
            recv_hmac,
        })
    }

    /// PKCS#7-pad and encrypt `buf` in place using AES-256-CBC with hardware AES-NI.
    pub fn encrypt_cbc_pkcs7_in_place(&self, iv: &[u8; 16], buf: &mut Vec<u8>) {
        let pad_len = 16 - (buf.len() % 16);
        buf.resize(buf.len() + pad_len, pad_len as u8);

        #[cfg(any(target_arch = "x86", target_arch = "x86_64"))]
        if std::arch::is_x86_feature_detected!("aes") {
            // SAFETY: Runtime CPUID check above confirms AES-NI support.
            // Marking the loop `#[target_feature(enable = "aes")]` allows LLVM
            // to inline `Aes256::encrypt_block` directly into the CBC loop,
            // eliminating 4,096 non-inlined calls per 64 KiB chunk.
            unsafe {
                self.encrypt_cbc_loop_aesni(iv, buf);
            }
            return;
        }

        self.encrypt_cbc_loop_generic(iv, buf);
    }

    #[cfg(any(target_arch = "x86", target_arch = "x86_64"))]
    #[target_feature(enable = "aes")]
    unsafe fn encrypt_cbc_loop_aesni(&self, iv: &[u8; 16], buf: &mut [u8]) {
        let mut prev = u128::from_ne_bytes(*iv);
        for chunk in buf.chunks_exact_mut(16) {
            let cur = u128::from_ne_bytes(chunk.try_into().unwrap()) ^ prev;
            chunk.copy_from_slice(&cur.to_ne_bytes());
            let block = GenericArray::from_mut_slice(chunk);
            self.encrypt_aes.encrypt_block(block);
            prev = u128::from_ne_bytes(chunk.try_into().unwrap());
        }
    }

    fn encrypt_cbc_loop_generic(&self, iv: &[u8; 16], buf: &mut [u8]) {
        let mut prev = u128::from_ne_bytes(*iv);
        for chunk in buf.chunks_exact_mut(16) {
            let cur = u128::from_ne_bytes(chunk.try_into().unwrap()) ^ prev;
            chunk.copy_from_slice(&cur.to_ne_bytes());
            let block = GenericArray::from_mut_slice(chunk);
            self.encrypt_aes.encrypt_block(block);
            prev = u128::from_ne_bytes(chunk.try_into().unwrap());
        }
    }

    /// Decrypt AES-256-CBC ciphertext in place using 64-block batched
    /// `decrypt_blocks` (8-way AES-NI pipelining) and validate PKCS#7 padding.
    /// Returns the plaintext length (prefix of `buf`).
    pub fn decrypt_cbc_pkcs7_in_place(
        &self,
        iv: &[u8; 16],
        buf: &mut [u8],
    ) -> Result<usize, anyhow::Error> {
        if buf.is_empty() || buf.len() % 16 != 0 {
            return Err(anyhow!("invalid AES-CBC ciphertext length: {}", buf.len()));
        }

        const BATCH_BLOCKS: usize = 64; // 1 KiB stack scratch, pipelines 8 blocks on AES-NI
        let mut prev_iv = u128::from_ne_bytes(*iv);
        let mut saved_ct = [0u128; BATCH_BLOCKS];
        let mut ga_batch = [*GenericArray::from_slice(&[0u8; 16]); BATCH_BLOCKS];

        for batch in buf.chunks_mut(BATCH_BLOCKS * 16) {
            let n_blocks = batch.len() / 16;
            for i in 0..n_blocks {
                let slice = &batch[i * 16..(i + 1) * 16];
                saved_ct[i] = u128::from_ne_bytes(slice.try_into().unwrap());
                ga_batch[i].copy_from_slice(slice);
            }

            self.decrypt_aes.decrypt_blocks(&mut ga_batch[..n_blocks]);

            for i in 0..n_blocks {
                let xor_src = if i == 0 { prev_iv } else { saved_ct[i - 1] };
                let dec = u128::from_ne_bytes(ga_batch[i].as_slice().try_into().unwrap());
                batch[i * 16..(i + 1) * 16].copy_from_slice(&(dec ^ xor_src).to_ne_bytes());
            }
            prev_iv = saved_ct[n_blocks - 1];
        }

        let pad_len = *buf.last().unwrap() as usize;
        if pad_len == 0 || pad_len > 16 || pad_len > buf.len() {
            return Err(anyhow!("invalid PKCS#7 padding length: {pad_len}"));
        }
        let mut pad_diff = 0u8;
        for &b in &buf[buf.len() - pad_len..] {
            pad_diff |= b ^ (pad_len as u8);
        }
        if pad_diff != 0 {
            return Err(anyhow!("invalid PKCS#7 padding bytes"));
        }

        Ok(buf.len() - pad_len)
    }

    #[inline]
    pub fn sign_hmac(&self, data: &[u8]) -> [u8; 32] {
        let mut mac = self.send_hmac.clone();
        mac.update(data);
        mac.finalize().into_bytes().into()
    }

    #[inline]
    pub fn verify_hmac(&self, data: &[u8], signature: &[u8]) -> Result<(), anyhow::Error> {
        let mut mac = self.recv_hmac.clone();
        mac.update(data);
        mac.verify_slice(signature)
            .map_err(|_| anyhow!("hmac!=signature"))
    }

    /// Wrap ciphertext already stored in `ciphertext` into a complete length-prefixed
    /// `[4-byte BE len][SecureMessage(HeaderAndBody, HMAC-SHA256)]` wire frame
    /// directly inside `wire` (clearing and reusing `wire`'s allocation).
    pub fn write_secure_message_wire_from_ciphertext(
        &self,
        iv: &[u8; 16],
        ciphertext: &[u8],
        wire: &mut Vec<u8>,
    ) {
        // Header:
        //   field 1 (signature_scheme = 1 HMAC_SHA256): [0x08, 0x01] (2 bytes)
        //   field 2 (encryption_scheme = 2 AES_256_CBC): [0x10, 0x02] (2 bytes)
        //   field 5 (iv, 16 bytes): [0x2A, 0x10, iv..16] (18 bytes)
        //   field 6 (public_metadata, 4 bytes): [0x32, 0x04, 0x08, 0x0D, 0x10, 0x01] (6 bytes)
        // Total Header = 28 bytes.
        const HEADER_LEN: usize = 28;
        // HeaderAndBody:
        //   field 1 (header): [0x0A, 28, header..28] = 30 bytes
        //   field 2 (body): [0x12, varint(ct.len()), ct..]
        let ct_len = ciphertext.len();
        let hb_len = 2 + HEADER_LEN + 1 + encoded_len_varint(ct_len as u64) + ct_len;
        // SecureMessage:
        //   field 1 (header_and_body): [0x0A, varint(hb_len), hb..]
        //   field 2 (signature): [0x12, 0x20, sig..32] = 34 bytes
        let smsg_len = 1 + encoded_len_varint(hb_len as u64) + hb_len + 34;

        wire.clear();
        wire.reserve(4 + smsg_len);

        // 4-byte length prefix
        wire.extend_from_slice(&(smsg_len as u32).to_be_bytes());
        // SecureMessage.header_and_body tag + len
        wire.push(0x0A);
        encode_varint(hb_len as u64, wire);

        let hb_start = wire.len();
        // HeaderAndBody.header
        wire.push(0x0A);
        wire.push(HEADER_LEN as u8);
        wire.extend_from_slice(&[0x08, 0x01, 0x10, 0x02, 0x2A, 0x10]);
        wire.extend_from_slice(iv);
        wire.extend_from_slice(&[0x32, 0x04]);
        wire.extend_from_slice(&GCM_METADATA_D2D_V1);
        // HeaderAndBody.body
        wire.push(0x12);
        encode_varint(ct_len as u64, wire);
        wire.extend_from_slice(ciphertext);

        debug_assert_eq!(wire.len() - hb_start, hb_len);

        // Compute HMAC-SHA256 directly over the written HeaderAndBody slice
        let sig = self.sign_hmac(&wire[hb_start..]);
        // SecureMessage.signature
        wire.push(0x12);
        wire.push(32);
        wire.extend_from_slice(&sig);

        debug_assert_eq!(wire.len(), 4 + smsg_len);
    }

    /// Encode an `OfflineFrame` into a complete length-prefixed encrypted wire
    /// frame inside `wire`, reusing `d2d_scratch` with zero heap allocations
    /// once both buffers are warmed up.
    pub fn encode_offline_frame_wire(
        &self,
        seq: i32,
        frame: &OfflineFrame,
        d2d_scratch: &mut Vec<u8>,
        wire: &mut Vec<u8>,
    ) -> Result<(), anyhow::Error> {
        let offline_len = frame.encoded_len();
        d2d_scratch.clear();
        d2d_scratch.reserve(1 + encoded_len_varint(offline_len as u64) + offline_len + 16 + 16);

        // DeviceToDeviceMessage.message (field 1, bytes)
        d2d_scratch.push(0x0A);
        encode_varint(offline_len as u64, d2d_scratch);
        frame.encode(d2d_scratch)?;
        // DeviceToDeviceMessage.sequence_number (field 2, int32)
        d2d_scratch.push(0x10);
        encode_varint(seq as i64 as u64, d2d_scratch);

        let mut iv = [0u8; 16];
        rand::rng().fill_bytes(&mut iv);
        self.encrypt_cbc_pkcs7_in_place(&iv, d2d_scratch);
        self.write_secure_message_wire_from_ciphertext(&iv, d2d_scratch, wire);
        Ok(())
    }

    /// Verify HMAC-SHA256, decrypt AES-256-CBC **in place** inside `frame_buf`,
    /// check `sequence_number == expected_seq`, and return the byte range of the
    /// inner `OfflineFrame` inside `frame_buf`. Zero allocations, zero copies.
    pub fn decrypt_secure_message_in_place(
        &self,
        frame_buf: &mut [u8],
        expected_seq: i32,
    ) -> Result<Range<usize>, anyhow::Error> {
        // 1. Parse SecureMessage { 1: header_and_body, 2: signature }
        let (hb_range, sig_range) = parse_secure_message_ranges(frame_buf)?;

        // 2. Verify HMAC-SHA256 directly over frame_buf[hb_range]
        self.verify_hmac(&frame_buf[hb_range.clone()], &frame_buf[sig_range])?;

        // 3. Parse HeaderAndBody { 1: header (with 5: iv), 2: body }
        let (iv, rel_body) = parse_header_and_body_ranges(&frame_buf[hb_range.clone()])?;
        let body_start = hb_range.start + rel_body.start;
        let body_end = hb_range.start + rel_body.end;

        // 4. Decrypt body in place using 8-way pipelined AES-NI
        let pt_len = self.decrypt_cbc_pkcs7_in_place(&iv, &mut frame_buf[body_start..body_end])?;

        // 5. Parse DeviceToDeviceMessage { 1: message, 2: sequence_number }
        let (seq, rel_msg) =
            parse_d2d_message_ranges(&frame_buf[body_start..body_start + pt_len])?;
        if seq != expected_seq {
            return Err(anyhow!(
                "Error d2d_msg.sequence_number invalid ({seq} vs {expected_seq})"
            ));
        }

        Ok((body_start + rel_msg.start)..(body_start + rel_msg.end))
    }
}

/// Pre-encode a `PayloadHeader` once per file so the outbound file loop never
/// rebuilds or reallocates file names / strings per 64 KiB chunk.
pub fn preencode_file_payload_header(
    file_id: i64,
    total_size: i64,
    file_name: Option<&str>,
) -> Vec<u8> {
    use crate::location_nearby_connections::payload_transfer_frame::{
        payload_header, PayloadHeader,
    };
    let hdr = PayloadHeader {
        id: Some(file_id),
        r#type: Some(payload_header::PayloadType::File.into()),
        total_size: Some(total_size),
        is_sensitive: Some(false),
        file_name: file_name.map(|s| s.to_owned()),
        parent_folder: Some(String::new()),
        ..Default::default()
    };
    hdr.encode_to_vec()
}

/// Directly encode a `PayloadTransfer(DATA, FILE)` `OfflineFrame` directly from
/// a pre-encoded `PayloadHeader` and a raw `&[u8]` chunk slice into `out`
/// (zero intermediate structs or `Vec<u8>` allocations).
pub fn append_file_chunk_offline_frame(
    preencoded_header: &[u8],
    offset: i64,
    flags: i32,
    index: i32,
    body: &[u8],
    out: &mut Vec<u8>,
) {
    // PayloadChunk:
    //   field 1 (flags, int32): 0x08 + varint(flags)
    //   field 2 (offset, int64): 0x10 + varint(offset)
    //   field 3 (body, bytes): 0x1A + varint(body.len()) + body
    //   field 4 (index, int32): 0x20 + varint(index)
    let chunk_len = (1 + encoded_len_varint(flags as i64 as u64))
        + (1 + encoded_len_varint(offset as u64))
        + (1 + encoded_len_varint(body.len() as u64) + body.len())
        + (1 + encoded_len_varint(index as i64 as u64));

    // PayloadTransferFrame:
    //   field 1 (packet_type = DATA = 1): [0x08, 0x01] (2 bytes)
    //   field 2 (payload_header): 0x12 + varint(hdr.len()) + hdr
    //   field 3 (payload_chunk): 0x1A + varint(chunk_len) + chunk
    let pt_len = 2
        + (1 + encoded_len_varint(preencoded_header.len() as u64) + preencoded_header.len())
        + (1 + encoded_len_varint(chunk_len as u64) + chunk_len);

    // V1Frame:
    //   field 1 (type = PAYLOAD_TRANSFER = 3): [0x08, 0x03] (2 bytes)
    //   field 4 (payload_transfer): 0x22 + varint(pt_len) + pt
    let v1_len = 2 + (1 + encoded_len_varint(pt_len as u64) + pt_len);

    // OfflineFrame:
    //   field 1 (version = V1 = 1): [0x08, 0x01] (2 bytes)
    //   field 2 (v1): 0x12 + varint(v1_len) + v1
    let offline_len = 2 + (1 + encoded_len_varint(v1_len as u64) + v1_len);

    out.reserve(offline_len);

    // OfflineFrame
    out.extend_from_slice(&[0x08, 0x01, 0x12]);
    encode_varint(v1_len as u64, out);
    // V1Frame
    out.extend_from_slice(&[0x08, 0x03, 0x22]);
    encode_varint(pt_len as u64, out);
    // PayloadTransferFrame
    out.extend_from_slice(&[0x08, 0x01, 0x12]);
    encode_varint(preencoded_header.len() as u64, out);
    out.extend_from_slice(preencoded_header);
    out.push(0x1A);
    encode_varint(chunk_len as u64, out);
    // PayloadChunk
    out.push(0x08);
    encode_varint(flags as i64 as u64, out);
    out.push(0x10);
    encode_varint(offset as u64, out);
    out.push(0x1A);
    encode_varint(body.len() as u64, out);
    out.extend_from_slice(body);
    out.push(0x20);
    encode_varint(index as i64 as u64, out);
}

/// Encode a file chunk directly into a length-prefixed wire frame (`wire`),
/// supporting both encrypted (`crypto = Some(...)`) and plaintext channels,
/// with zero heap allocations in steady state.
#[allow(clippy::too_many_arguments)]
pub fn encode_file_chunk_wire_into(
    crypto: Option<&SessionCrypto>,
    seq: i32,
    preencoded_header: &[u8],
    offset: i64,
    flags: i32,
    index: i32,
    body: &[u8],
    d2d_scratch: &mut Vec<u8>,
    wire: &mut Vec<u8>,
) {
    if let Some(crypto) = crypto {
        // Compute exact OfflineFrame length to write DeviceToDeviceMessage in one pass
        let chunk_len = (1 + encoded_len_varint(flags as i64 as u64))
            + (1 + encoded_len_varint(offset as u64))
            + (1 + encoded_len_varint(body.len() as u64) + body.len())
            + (1 + encoded_len_varint(index as i64 as u64));
        let pt_len = 2
            + (1 + encoded_len_varint(preencoded_header.len() as u64) + preencoded_header.len())
            + (1 + encoded_len_varint(chunk_len as u64) + chunk_len);
        let v1_len = 2 + (1 + encoded_len_varint(pt_len as u64) + pt_len);
        let offline_len = 2 + (1 + encoded_len_varint(v1_len as u64) + v1_len);

        d2d_scratch.clear();
        d2d_scratch.reserve(1 + encoded_len_varint(offline_len as u64) + offline_len + 32);
        d2d_scratch.push(0x0A);
        encode_varint(offline_len as u64, d2d_scratch);
        let start = d2d_scratch.len();
        append_file_chunk_offline_frame(
            preencoded_header,
            offset,
            flags,
            index,
            body,
            d2d_scratch,
        );
        debug_assert_eq!(d2d_scratch.len() - start, offline_len);
        d2d_scratch.push(0x10);
        encode_varint(seq as i64 as u64, d2d_scratch);

        let mut iv = [0u8; 16];
        rand::rng().fill_bytes(&mut iv);
        crypto.encrypt_cbc_pkcs7_in_place(&iv, d2d_scratch);
        crypto.write_secure_message_wire_from_ciphertext(&iv, d2d_scratch, wire);
    } else {
        wire.clear();
        wire.extend_from_slice(&[0u8; 4]);
        append_file_chunk_offline_frame(preencoded_header, offset, flags, index, body, wire);
        let len = (wire.len() - 4) as u32;
        wire[..4].copy_from_slice(&len.to_be_bytes());
    }
}

/// Zero-copy borrowed view of an inbound `PayloadTransfer(DATA, FILE)` frame.
#[derive(Debug, Clone)]
pub struct FileChunkSlice {
    pub payload_id: i64,
    pub offset: i64,
    pub flags: i32,
    pub body_range: Range<usize>,
}

/// Zero-copy scanner for `OfflineFrame` bytes: returns `Some(FileChunkSlice)`
/// (with `body_range` relative to `offline_bytes`) if and only if this frame is
/// a `V1 / PAYLOAD_TRANSFER / DATA / FILE` chunk. Any other frame type returns
/// `None` so the caller can fall back to `OfflineFrame::decode`.
pub fn parse_file_data_chunk_ranges(offline_bytes: &[u8]) -> Option<FileChunkSlice> {
    let mut pos = 0;
    let mut v1_range: Option<Range<usize>> = None;
    while pos < offline_bytes.len() {
        let (field, wt) = read_tag(offline_bytes, &mut pos)?;
        match (field, wt) {
            (2, 2) => v1_range = Some(read_bytes_range(offline_bytes, &mut pos)?),
            _ => skip_field(offline_bytes, wt, &mut pos)?,
        }
    }
    let v1_range = v1_range?;
    let v1 = &offline_bytes[v1_range.clone()];

    let mut pos = 0;
    let mut frame_type: i32 = 0;
    let mut pt_rel: Option<Range<usize>> = None;
    while pos < v1.len() {
        let (field, wt) = read_tag(v1, &mut pos)?;
        match (field, wt) {
            (1, 0) => frame_type = read_varint(v1, &mut pos)? as i32,
            (4, 2) => pt_rel = Some(read_bytes_range(v1, &mut pos)?),
            _ => skip_field(v1, wt, &mut pos)?,
        }
    }
    if frame_type != 3 {
        // Not FrameType::PayloadTransfer
        return None;
    }
    let pt_rel = pt_rel?;
    let pt_base = v1_range.start + pt_rel.start;
    let pt = &offline_bytes[pt_base..v1_range.start + pt_rel.end];

    let mut pos = 0;
    let mut packet_type: i32 = 0;
    let mut hdr_rel: Option<Range<usize>> = None;
    let mut chk_rel: Option<Range<usize>> = None;
    while pos < pt.len() {
        let (field, wt) = read_tag(pt, &mut pos)?;
        match (field, wt) {
            (1, 0) => packet_type = read_varint(pt, &mut pos)? as i32,
            (2, 2) => hdr_rel = Some(read_bytes_range(pt, &mut pos)?),
            (3, 2) => chk_rel = Some(read_bytes_range(pt, &mut pos)?),
            _ => skip_field(pt, wt, &mut pos)?,
        }
    }
    if packet_type != 1 {
        // Not PacketType::Data (e.g. Control)
        return None;
    }
    let hdr = &pt[hdr_rel?];
    let chk_rel = chk_rel?;
    let chk_base = pt_base + chk_rel.start;
    let chk = &offline_bytes[chk_base..pt_base + chk_rel.end];

    let mut pos = 0;
    let mut payload_id: i64 = 0;
    let mut payload_type: i32 = 0;
    while pos < hdr.len() {
        let (field, wt) = read_tag(hdr, &mut pos)?;
        match (field, wt) {
            (1, 0) => payload_id = read_varint(hdr, &mut pos)? as i64,
            (2, 0) => payload_type = read_varint(hdr, &mut pos)? as i32,
            _ => skip_field(hdr, wt, &mut pos)?,
        }
    }
    if payload_type != 2 {
        // Not PayloadType::File
        return None;
    }

    let mut pos = 0;
    let mut flags: i32 = 0;
    let mut offset: i64 = 0;
    let mut body_rel: Range<usize> = 0..0;
    while pos < chk.len() {
        let (field, wt) = read_tag(chk, &mut pos)?;
        match (field, wt) {
            (1, 0) => flags = read_varint(chk, &mut pos)? as i32,
            (2, 0) => offset = read_varint(chk, &mut pos)? as i64,
            (3, 2) => body_rel = read_bytes_range(chk, &mut pos)?,
            _ => skip_field(chk, wt, &mut pos)?,
        }
    }

    Some(FileChunkSlice {
        payload_id,
        offset,
        flags,
        body_range: (chk_base + body_rel.start)..(chk_base + body_rel.end),
    })
}

// ---------------------------------------------------------------------------
// Minimal zero-copy protobuf wire-format primitives
// ---------------------------------------------------------------------------

#[inline]
fn read_varint(buf: &[u8], pos: &mut usize) -> Option<u64> {
    let mut result = 0u64;
    let mut shift = 0u32;
    while *pos < buf.len() {
        let byte = buf[*pos];
        *pos += 1;
        result |= ((byte & 0x7F) as u64) << shift;
        if byte & 0x80 == 0 {
            return Some(result);
        }
        shift += 7;
        if shift >= 64 {
            return None;
        }
    }
    None
}

#[inline]
fn read_tag(buf: &[u8], pos: &mut usize) -> Option<(u32, u32)> {
    let tag = read_varint(buf, pos)?;
    Some(((tag >> 3) as u32, (tag & 0x07) as u32))
}

#[inline]
fn read_bytes_range(buf: &[u8], pos: &mut usize) -> Option<Range<usize>> {
    let len = read_varint(buf, pos)? as usize;
    let start = *pos;
    let end = start.checked_add(len)?;
    if end > buf.len() {
        return None;
    }
    *pos = end;
    Some(start..end)
}

#[inline]
fn skip_field(buf: &[u8], wt: u32, pos: &mut usize) -> Option<()> {
    match wt {
        0 => {
            read_varint(buf, pos)?;
            Some(())
        }
        1 => {
            *pos = pos.checked_add(8)?;
            (*pos <= buf.len()).then_some(())
        }
        2 => {
            read_bytes_range(buf, pos)?;
            Some(())
        }
        5 => {
            *pos = pos.checked_add(4)?;
            (*pos <= buf.len()).then_some(())
        }
        _ => None,
    }
}

fn parse_secure_message_ranges(buf: &[u8]) -> Result<(Range<usize>, Range<usize>), anyhow::Error> {
    let mut pos = 0;
    let mut hb: Option<Range<usize>> = None;
    let mut sig: Option<Range<usize>> = None;
    while pos < buf.len() {
        let (field, wt) =
            read_tag(buf, &mut pos).ok_or_else(|| anyhow!("malformed SecureMessage tag"))?;
        match (field, wt) {
            (1, 2) => {
                hb = Some(
                    read_bytes_range(buf, &mut pos)
                        .ok_or_else(|| anyhow!("malformed SecureMessage.header_and_body"))?,
                );
            }
            (2, 2) => {
                sig = Some(
                    read_bytes_range(buf, &mut pos)
                        .ok_or_else(|| anyhow!("malformed SecureMessage.signature"))?,
                );
            }
            _ => {
                skip_field(buf, wt, &mut pos)
                    .ok_or_else(|| anyhow!("malformed SecureMessage field"))?;
            }
        }
    }
    Ok((
        hb.ok_or_else(|| anyhow!("missing SecureMessage.header_and_body"))?,
        sig.ok_or_else(|| anyhow!("missing SecureMessage.signature"))?,
    ))
}

fn parse_header_and_body_ranges(buf: &[u8]) -> Result<([u8; 16], Range<usize>), anyhow::Error> {
    let mut pos = 0;
    let mut header_range: Option<Range<usize>> = None;
    let mut body_range: Option<Range<usize>> = None;
    while pos < buf.len() {
        let (field, wt) =
            read_tag(buf, &mut pos).ok_or_else(|| anyhow!("malformed HeaderAndBody tag"))?;
        match (field, wt) {
            (1, 2) => {
                header_range = Some(
                    read_bytes_range(buf, &mut pos)
                        .ok_or_else(|| anyhow!("malformed HeaderAndBody.header"))?,
                );
            }
            (2, 2) => {
                body_range = Some(
                    read_bytes_range(buf, &mut pos)
                        .ok_or_else(|| anyhow!("malformed HeaderAndBody.body"))?,
                );
            }
            _ => {
                skip_field(buf, wt, &mut pos)
                    .ok_or_else(|| anyhow!("malformed HeaderAndBody field"))?;
            }
        }
    }
    let header_slice =
        &buf[header_range.ok_or_else(|| anyhow!("missing HeaderAndBody.header"))?];
    let mut hpos = 0;
    let mut iv: Option<[u8; 16]> = None;
    while hpos < header_slice.len() {
        let (field, wt) =
            read_tag(header_slice, &mut hpos).ok_or_else(|| anyhow!("malformed Header tag"))?;
        match (field, wt) {
            (5, 2) => {
                let r = read_bytes_range(header_slice, &mut hpos)
                    .ok_or_else(|| anyhow!("malformed Header.iv"))?;
                let iv_slice = &header_slice[r];
                iv = Some(
                    iv_slice
                        .try_into()
                        .map_err(|_| anyhow!("invalid IV length: {}", iv_slice.len()))?,
                );
            }
            _ => {
                skip_field(header_slice, wt, &mut hpos)
                    .ok_or_else(|| anyhow!("malformed Header field"))?;
            }
        }
    }
    Ok((
        iv.ok_or_else(|| anyhow!("missing Header.iv"))?,
        body_range.ok_or_else(|| anyhow!("missing HeaderAndBody.body"))?,
    ))
}

fn parse_d2d_message_ranges(buf: &[u8]) -> Result<(i32, Range<usize>), anyhow::Error> {
    let mut pos = 0;
    let mut msg: Option<Range<usize>> = None;
    let mut seq: i32 = 0;
    while pos < buf.len() {
        let (field, wt) =
            read_tag(buf, &mut pos).ok_or_else(|| anyhow!("malformed D2DMessage tag"))?;
        match (field, wt) {
            (1, 2) => {
                msg = Some(
                    read_bytes_range(buf, &mut pos)
                        .ok_or_else(|| anyhow!("malformed D2DMessage.message"))?,
                );
            }
            (2, 0) => {
                seq = read_varint(buf, &mut pos)
                    .ok_or_else(|| anyhow!("malformed D2DMessage.sequence_number"))?
                    as i32;
            }
            _ => {
                skip_field(buf, wt, &mut pos)
                    .ok_or_else(|| anyhow!("malformed D2DMessage field"))?;
            }
        }
    }
    Ok((seq, msg.unwrap_or(0..0)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::location_nearby_connections::payload_transfer_frame::{
        payload_header, PacketType, PayloadChunk, PayloadHeader,
    };
    use crate::location_nearby_connections::{self, OfflineFrame, PayloadTransferFrame};
    use crate::securegcm::{DeviceToDeviceMessage, GcmMetadata, Type};
    use crate::securemessage::{EncScheme, Header, HeaderAndBody, SecureMessage, SigScheme};

    #[test]
    fn aes_cbc_matches_libaes_bit_for_bit_all_sizes() {
        let key = [0x42u8; 32];
        let hmac_key = [0x24u8; 32];
        let iv = [0x13u8; 16];
        let crypto = SessionCrypto::new(&key, &hmac_key, &key, &hmac_key).unwrap();
        let mut legacy = libaes::Cipher::new_256(&key);
        legacy.set_auto_padding(true);

        for len in [0usize, 1, 15, 16, 17, 31, 32, 33, 1023, 1024, 1025, 65536] {
            let pt: Vec<u8> = (0..len).map(|i| (i * 31 + 7) as u8).collect();
            let expected_ct = legacy.cbc_encrypt(&iv, &pt);

            let mut buf = pt.clone();
            crypto.encrypt_cbc_pkcs7_in_place(&iv, &mut buf);
            assert_eq!(buf, expected_ct, "ciphertext mismatch for len={len}");

            let dec_len = crypto.decrypt_cbc_pkcs7_in_place(&iv, &mut buf).unwrap();
            assert_eq!(&buf[..dec_len], &pt[..], "plaintext mismatch for len={len}");
        }
    }

    #[test]
    fn zero_copy_file_chunk_roundtrip_matches_prost_decode() {
        let key = [0xABu8; 32];
        let hmac_key = [0xCDu8; 32];
        let crypto = SessionCrypto::new(&key, &hmac_key, &key, &hmac_key).unwrap();

        let pre_hdr = preencode_file_payload_header(987654321, 131072, Some("movie.mkv"));
        let body: Vec<u8> = (0..65536).map(|i| (i & 0xFF) as u8).collect();
        let mut scratch = Vec::new();
        let mut wire = Vec::new();

        encode_file_chunk_wire_into(
            Some(&crypto),
            42,
            &pre_hdr,
            65536,
            0,
            1,
            &body,
            &mut scratch,
            &mut wire,
        );

        let frame_len = u32::from_be_bytes(wire[..4].try_into().unwrap()) as usize;
        assert_eq!(frame_len, wire.len() - 4);

        // Verify prost can decode our wire frame natively
        let smsg = SecureMessage::decode(&wire[4..]).unwrap();
        crypto
            .verify_hmac(&smsg.header_and_body, &smsg.signature)
            .unwrap();
        let hb = HeaderAndBody::decode(&*smsg.header_and_body).unwrap();
        assert_eq!(hb.header.encryption_scheme, EncScheme::Aes256Cbc as i32);
        assert_eq!(hb.header.signature_scheme, SigScheme::HmacSha256 as i32);
        assert_eq!(
            hb.header.public_metadata.as_deref(),
            Some(
                GcmMetadata {
                    r#type: Type::DeviceToDeviceMessage.into(),
                    version: Some(1),
                }
                .encode_to_vec()
                .as_slice()
            )
        );

        // Verify our zero-copy in-place RX path decrypts and parses it identically
        let mut rx_buf = wire[4..].to_vec();
        let offline_range = crypto
            .decrypt_secure_message_in_place(&mut rx_buf, 42)
            .unwrap();
        let parsed = parse_file_data_chunk_ranges(&rx_buf[offline_range.clone()]).unwrap();
        assert_eq!(parsed.payload_id, 987654321);
        assert_eq!(parsed.offset, 65536);
        assert_eq!(parsed.flags, 0);
        assert_eq!(
            &rx_buf[offline_range.start + parsed.body_range.start
                ..offline_range.start + parsed.body_range.end],
            &body[..]
        );

        // Also verify prost OfflineFrame::decode on the decrypted range matches
        let decoded = OfflineFrame::decode(&rx_buf[offline_range]).unwrap();
        let pt = decoded.v1.unwrap().payload_transfer.unwrap();
        assert_eq!(pt.packet_type(), PacketType::Data);
        let h = pt.payload_header.unwrap();
        assert_eq!(h.id(), 987654321);
        assert_eq!(h.r#type(), payload_header::PayloadType::File);
        assert_eq!(h.total_size(), 131072);
        assert_eq!(h.file_name(), "movie.mkv");
        let c = pt.payload_chunk.unwrap();
        assert_eq!(c.offset(), 65536);
        assert_eq!(c.flags(), 0);
        assert_eq!(c.index(), 1);
        assert_eq!(c.body(), &body[..]);
    }

    #[test]
    fn prost_encoded_secure_message_decrypts_in_place() {
        let key = [0x11u8; 32];
        let hmac_key = [0x22u8; 32];
        let crypto = SessionCrypto::new(&key, &hmac_key, &key, &hmac_key).unwrap();

        let frame = OfflineFrame {
            version: Some(location_nearby_connections::offline_frame::Version::V1.into()),
            v1: Some(location_nearby_connections::V1Frame {
                r#type: Some(
                    location_nearby_connections::v1_frame::FrameType::PayloadTransfer.into(),
                ),
                payload_transfer: Some(PayloadTransferFrame {
                    packet_type: Some(PacketType::Data.into()),
                    payload_header: Some(PayloadHeader {
                        id: Some(77),
                        r#type: Some(payload_header::PayloadType::File.into()),
                        total_size: Some(100),
                        ..Default::default()
                    }),
                    payload_chunk: Some(PayloadChunk {
                        offset: Some(0),
                        flags: Some(1),
                        body: Some(vec![0x55; 100]),
                        index: Some(0),
                    }),
                    ..Default::default()
                }),
                ..Default::default()
            }),
        };

        let d2d = DeviceToDeviceMessage {
            sequence_number: Some(7),
            message: Some(frame.encode_to_vec()),
        };
        let iv = [0x99u8; 16];
        let mut legacy = libaes::Cipher::new_256(&key);
        legacy.set_auto_padding(true);
        let ct = legacy.cbc_encrypt(&iv, &d2d.encode_to_vec());
        let hb = HeaderAndBody {
            body: ct,
            header: Header {
                encryption_scheme: EncScheme::Aes256Cbc.into(),
                signature_scheme: SigScheme::HmacSha256.into(),
                iv: Some(iv.to_vec()),
                public_metadata: Some(
                    GcmMetadata {
                        r#type: Type::DeviceToDeviceMessage.into(),
                        version: Some(1),
                    }
                    .encode_to_vec(),
                ),
                ..Default::default()
            },
        };
        let hb_bytes = hb.encode_to_vec();
        let sig = crypto.sign_hmac(&hb_bytes);
        let smsg = SecureMessage {
            header_and_body: hb_bytes,
            signature: sig.to_vec(),
        };

        let mut wire = smsg.encode_to_vec();
        let range = crypto.decrypt_secure_message_in_place(&mut wire, 7).unwrap();
        let chunk = parse_file_data_chunk_ranges(&wire[range.clone()]).unwrap();
        assert_eq!(chunk.payload_id, 77);
        assert_eq!(chunk.offset, 0);
        assert_eq!(chunk.flags, 1);
        assert_eq!(
            &wire[range.start + chunk.body_range.start..range.start + chunk.body_range.end],
            &[0x55u8; 100][..]
        );
    }

    /// Release-mode microbenchmark comparing Level 0 (legacy `libaes` + per-chunk
    /// `prost` allocations) vs Level 1 (`SessionCrypto` AES-NI + SHA-NI + zero-alloc
    /// in-place TX & RX) over 256 MiB of 64 KiB chunks.
    ///
    /// Run with:
    /// `cargo test --release --lib hdl::crypto::tests::bench_level0_vs_level1 -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn bench_level0_vs_level1() {
        use std::time::Instant;

        const CHUNK_SIZE: usize = 64 * 1024;
        const CHUNKS: usize = 4096; // 256 MiB
        const TOTAL_MIB: f64 = (CHUNK_SIZE * CHUNKS) as f64 / (1024.0 * 1024.0);

        let key = [0x42u8; 32];
        let hmac_key = [0x24u8; 32];
        let crypto = SessionCrypto::new(&key, &hmac_key, &key, &hmac_key).unwrap();
        let raw_chunk = vec![0xA5u8; CHUNK_SIZE];
        let pre_hdr = preencode_file_payload_header(12345, (CHUNK_SIZE * CHUNKS) as i64, Some("bench.bin"));

        // --- Level 0 TX ---
        let mut sample_wire = Vec::new();
        let t0 = Instant::now();
        for i in 0..CHUNKS {
            let hdr = PayloadHeader {
                id: Some(12345),
                r#type: Some(payload_header::PayloadType::File.into()),
                total_size: Some((CHUNK_SIZE * CHUNKS) as i64),
                is_sensitive: Some(false),
                file_name: Some("bench.bin".to_string()),
                parent_folder: Some(String::new()),
                ..Default::default()
            };
            let wrapper = OfflineFrame {
                version: Some(location_nearby_connections::offline_frame::Version::V1.into()),
                v1: Some(location_nearby_connections::V1Frame {
                    r#type: Some(
                        location_nearby_connections::v1_frame::FrameType::PayloadTransfer.into(),
                    ),
                    payload_transfer: Some(PayloadTransferFrame {
                        packet_type: Some(PacketType::Data.into()),
                        payload_chunk: Some(PayloadChunk {
                            offset: Some((i * CHUNK_SIZE) as i64),
                            flags: Some(0),
                            body: Some(raw_chunk.clone()),
                            index: Some(i as i32),
                        }),
                        payload_header: Some(hdr),
                        ..Default::default()
                    }),
                    ..Default::default()
                }),
            };
            let d2d = DeviceToDeviceMessage {
                sequence_number: Some(i as i32 + 1),
                message: Some(wrapper.encode_to_vec()),
            };
            let msg_data = d2d.encode_to_vec();
            let mut iv = vec![0u8; 16];
            rand::rng().fill_bytes(&mut iv);
            let mut cipher = libaes::Cipher::new_256(&key);
            cipher.set_auto_padding(true);
            let encrypted = cipher.cbc_encrypt(&iv, &msg_data);
            let hb = HeaderAndBody {
                body: encrypted,
                header: Header {
                    encryption_scheme: EncScheme::Aes256Cbc.into(),
                    signature_scheme: SigScheme::HmacSha256.into(),
                    iv: Some(iv),
                    public_metadata: Some(
                        GcmMetadata {
                            r#type: Type::DeviceToDeviceMessage.into(),
                            version: Some(1),
                        }
                        .encode_to_vec(),
                    ),
                    ..Default::default()
                },
            };
            let hb_bytes = hb.encode_to_vec();
            let mut mac = <HmacSha256 as Mac>::new_from_slice(&hmac_key).unwrap();
            mac.update(&hb_bytes);
            let smsg = SecureMessage {
                header_and_body: hb_bytes,
                signature: mac.finalize().into_bytes().to_vec(),
            };
            let payload = smsg.encode_to_vec();
            let mut wire = Vec::with_capacity(4 + payload.len());
            wire.extend_from_slice(&(payload.len() as u32).to_be_bytes());
            wire.extend_from_slice(&payload);
            if i == 0 {
                sample_wire = wire;
            }
        }
        let l0_tx_s = t0.elapsed().as_secs_f64();

        // --- Level 0 RX ---
        let raw_smsg = &sample_wire[4..];
        let t0 = Instant::now();
        let mut sink = 0usize;
        for _ in 0..CHUNKS {
            let smsg = SecureMessage::decode(raw_smsg).unwrap();
            let mut mac = <HmacSha256 as Mac>::new_from_slice(&hmac_key).unwrap();
            mac.update(&smsg.header_and_body);
            mac.verify_slice(&smsg.signature).unwrap();
            let hb = HeaderAndBody::decode(&*smsg.header_and_body).unwrap();
            let mut cipher = libaes::Cipher::new_256(&key);
            cipher.set_auto_padding(true);
            let dec = cipher.cbc_decrypt(hb.header.iv(), &hb.body);
            let d2d = DeviceToDeviceMessage::decode(&*dec).unwrap();
            let offline = OfflineFrame::decode(d2d.message()).unwrap();
            sink ^= offline
                .v1
                .unwrap()
                .payload_transfer
                .unwrap()
                .payload_chunk
                .unwrap()
                .body()
                .len();
        }
        let l0_rx_s = t0.elapsed().as_secs_f64();

        // --- Level 1 TX ---
        let mut scratch = Vec::with_capacity(CHUNK_SIZE + 256);
        let mut wire = Vec::with_capacity(CHUNK_SIZE + 512);
        let t0 = Instant::now();
        for i in 0..CHUNKS {
            encode_file_chunk_wire_into(
                Some(&crypto),
                i as i32 + 1,
                &pre_hdr,
                (i * CHUNK_SIZE) as i64,
                0,
                i as i32,
                &raw_chunk,
                &mut scratch,
                &mut wire,
            );
            sink ^= wire.len();
        }
        let l1_tx_s = t0.elapsed().as_secs_f64();

        // --- Level 1 RX ---
        let mut rx_buf = Vec::with_capacity(raw_smsg.len());
        let t0 = Instant::now();
        for _ in 0..CHUNKS {
            rx_buf.clear();
            rx_buf.extend_from_slice(raw_smsg);
            let off_range = crypto.decrypt_secure_message_in_place(&mut rx_buf, 1).unwrap();
            let chunk = parse_file_data_chunk_ranges(&rx_buf[off_range.clone()]).unwrap();
            sink ^= chunk.body_range.len();
        }
        let l1_rx_s = t0.elapsed().as_secs_f64();

        let l0_tx_mbs = TOTAL_MIB / l0_tx_s;
        let l0_rx_mbs = TOTAL_MIB / l0_rx_s;
        let l1_tx_mbs = TOTAL_MIB / l1_tx_s;
        let l1_rx_mbs = TOTAL_MIB / l1_rx_s;

        println!("\n=== Level 0 vs Level 1 Benchmark ({TOTAL_MIB:.0} MiB, 64 KiB chunks, sink={sink}) ===");
        println!("TX Level 0 (libaes + allocs): {l0_tx_mbs:8.1} MiB/s ({l0_tx_s:.3}s)");
        println!("TX Level 1 (AES-NI zero-alloc): {l1_tx_mbs:6.1} MiB/s ({l1_tx_s:.3}s) -> {:.2}x speedup", l1_tx_mbs / l0_tx_mbs);
        println!("RX Level 0 (libaes + allocs): {l0_rx_mbs:8.1} MiB/s ({l0_rx_s:.3}s)");
        println!("RX Level 1 (8-way AES-NI ZC):   {l1_rx_mbs:6.1} MiB/s ({l1_rx_s:.3}s) -> {:.2}x speedup", l1_rx_mbs / l0_rx_mbs);
    }
}
