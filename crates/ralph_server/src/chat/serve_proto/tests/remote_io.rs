use super::super::{
    decode_frame, encode_frame, EventSeq, ServeId, ServerMsg, SessionMeta, VERSION,
};
use ralph_core::chat_socket::{StoreKey, MAX_FRAME_BYTES};
use ralph_core::serve_remote::{
    chunk_bytes, chunk_utf8, reassemble_bytes, reassemble_utf8, BlobChunk, RemotePath, Sha256Hex,
};

#[test]
fn remote_path_has_no_local_path_conversion() {
    let valid = RemotePath::parse("/hostA/store").unwrap();
    assert_eq!(valid.as_str(), "/hostA/store");
    let json = serde_json::to_string(&valid).unwrap();
    assert_eq!(json, "\"/hostA/store\"");
    let back: RemotePath = serde_json::from_str(&json).unwrap();
    assert_eq!(back, valid);
    assert!(serde_json::from_str::<RemotePath>("\"\"").is_err());
    assert!(serde_json::from_str::<RemotePath>("\"bad\\u001bpath\"").is_err());
    assert!(RemotePath::parse("   ").is_err());
    let meta = SessionMeta {
        store: valid.clone(),
        store_key: StoreKey::of(std::path::Path::new("/hostA/store")),
        config_path: RemotePath::parse("/hostA/.config/ralph/config.toml").unwrap(),
        skills: vec!["release".to_string()],
    };
    let line = encode_frame(
        1,
        &ServerMsg::Hello {
            proto: VERSION,
            meta: Some(meta.clone()),
            serve_id: ServeId::default(),
            head_seq: EventSeq::ZERO,
        },
    );
    let ServerMsg::Hello {
        proto, meta: got, ..
    } = decode_frame::<ServerMsg>(line.trim_end()).unwrap().body
    else {
        panic!("expected hello");
    };
    assert_eq!(proto, VERSION);
    assert_eq!(got, Some(meta));
}

#[test]
fn sha256_hex_accepts_64_lowercase_hex_and_rejects_malformed() {
    let digest = Sha256Hex::of_bytes(b"ralph");
    assert_eq!(digest.as_str().len(), 64);
    let json = serde_json::to_string(&digest).unwrap();
    let back: Sha256Hex = serde_json::from_str(&json).unwrap();
    assert_eq!(back, digest);
    for bad in [
        "",
        "abc",
        &"a".repeat(63),
        &"a".repeat(65),
        &"A".repeat(64),
        &format!("{}g", "0".repeat(63)),
    ] {
        let encoded = serde_json::to_string(bad).unwrap();
        assert!(
            serde_json::from_str::<Sha256Hex>(&encoded).is_err(),
            "accepted bad digest {bad:?}"
        );
    }
}

#[test]
fn blob_chunks_round_trip_over_frame_cap() {
    let big_text = "é".repeat(MAX_FRAME_BYTES);
    let text_chunks = chunk_utf8(&big_text);
    assert!(text_chunks.len() > 2);
    for chunk in &text_chunks {
        assert!(matches!(chunk, BlobChunk::Utf8(_)));
        let line = encode_frame(7, &ServerMsg::BlobChunk(chunk.clone()));
        assert!(line.len() <= MAX_FRAME_BYTES, "len={}", line.len());
        let ServerMsg::BlobChunk(back) = decode_frame::<ServerMsg>(line.trim_end()).unwrap().body
        else {
            panic!("expected blob chunk");
        };
        assert_eq!(back, *chunk);
    }
    assert_eq!(reassemble_utf8(&text_chunks).unwrap(), big_text);

    let big_bytes: Vec<u8> = (0..(MAX_FRAME_BYTES + 12345))
        .map(|i| (i % 251) as u8)
        .collect();
    let bin_chunks = chunk_bytes(&big_bytes);
    assert!(bin_chunks.len() > 3);
    for chunk in &bin_chunks {
        assert!(matches!(chunk, BlobChunk::Base64(_)));
        let line = encode_frame(8, &ServerMsg::BlobChunk(chunk.clone()));
        assert!(line.len() <= MAX_FRAME_BYTES, "len={}", line.len());
    }
    assert_eq!(reassemble_bytes(&bin_chunks).unwrap(), big_bytes);
}

#[test]
fn session_meta_without_skills_still_parses() {
    let old = serde_json::json!({
        "store": "/hostA/store",
        "store_key": StoreKey::of(std::path::Path::new("/hostA/store")),
        "config_path": "/hostA/config.toml",
    });
    let meta: SessionMeta = serde_json::from_value(old).unwrap();
    assert_eq!(meta.skills, Vec::<String>::new());
}
