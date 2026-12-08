use devdeck_terminal::{Engine, Launch, SessionKind};
use tokio::time::{Duration, timeout};

fn shell() -> Launch {
    Launch::shell(std::env::current_dir().unwrap(), "/bin/sh".into())
}

fn raw_shell() -> Launch {
    Launch {
        executable: "/bin/sh".into(),
        args: vec![
            "-c".into(),
            "stty raw -echo 2>/dev/null; echo READY; exec cat".into(),
        ],
        cwd: std::env::current_dir().unwrap(),
        kind: SessionKind::Shell,
        project_id: None,
        agent_id: None,
    }
}

/// Reads output from `offset` until `needle` appears, returning everything read so far.
async fn wait_for(engine: &Engine, id: &str, needle: &[u8]) -> Vec<u8> {
    timeout(Duration::from_secs(8), async {
        let mut offset = 0;
        let mut output = Vec::new();
        loop {
            let chunk = engine.read(id, offset).await.unwrap();
            offset = chunk.offset + chunk.bytes.len() as u64;
            output.extend(chunk.bytes);
            if output.windows(needle.len()).any(|window| window == needle) {
                return output;
            }
            assert!(!chunk.finished, "session finished before {needle:?}");
        }
    })
    .await
    .expect("expected output was not produced")
}

/// Input submitted without waiting for earlier acknowledgements is queued and delivered in order.
#[tokio::test]
async fn deferred_writes_are_delivered_in_order() {
    let (engine, _) = Engine::new(vec![]);
    let session = engine.register("deferred", raw_shell()).unwrap();
    engine.start(&session.id).unwrap();
    wait_for(&engine, &session.id, b"READY").await;

    let (first, second, third) = tokio::join!(
        engine.input(&session.id, b"alpha-".to_vec()),
        engine.input(&session.id, b"beta-".to_vec()),
        engine.input(&session.id, b"gamma\n".to_vec()),
    );
    first.unwrap();
    second.unwrap();
    third.unwrap();

    let output = wait_for(&engine, &session.id, b"alpha-beta-gamma").await;
    assert!(String::from_utf8_lossy(&output).contains("alpha-beta-gamma"));
    engine.stop(&session.id).await.unwrap();
    engine.join(&session.id).await.unwrap();
}

/// A multi-byte UTF-8 character split across two input calls reaches the child byte-for-byte.
#[tokio::test]
async fn utf8_sequence_split_across_inputs_is_preserved() {
    let (engine, _) = Engine::new(vec![]);
    let session = engine.register("utf8", raw_shell()).unwrap();
    engine.start(&session.id).unwrap();
    wait_for(&engine, &session.id, b"READY").await;

    // "€" is E2 82 AC; split after its first byte.
    let euro = "€\n".as_bytes();
    engine.input(&session.id, euro[..1].to_vec()).await.unwrap();
    engine.input(&session.id, euro[1..].to_vec()).await.unwrap();

    let output = wait_for(&engine, &session.id, "€".as_bytes()).await;
    assert!(output.windows(3).any(|window| window == [0xE2, 0x82, 0xAC]));
    engine.stop(&session.id).await.unwrap();
    engine.join(&session.id).await.unwrap();
}

/// A paste larger than one input frame is delivered completely, without loss or reordering.
#[tokio::test]
async fn large_paste_is_delivered_completely() {
    const PASTE: usize = 200 * 1024;
    let (engine, _) = Engine::new(vec![]);
    let session = engine.register("paste", raw_shell()).unwrap();
    engine.start(&session.id).unwrap();
    wait_for(&engine, &session.id, b"READY").await;

    let mut payload = Vec::with_capacity(PASTE + 2);
    for index in 0..PASTE {
        payload.push(b'a' + (index % 26) as u8);
    }
    payload.extend_from_slice(b"\n");
    // The frontend sends pastes in 8 KiB frames; mirror that here.
    for frame in payload.chunks(8192) {
        engine.input(&session.id, frame.to_vec()).await.unwrap();
    }

    let expected: Vec<u8> = payload[..PASTE].to_vec();
    let output = wait_for(&engine, &session.id, &expected).await;
    assert!(
        output
            .windows(PASTE)
            .any(|window| window == expected.as_slice())
    );
    engine.stop(&session.id).await.unwrap();
    engine.join(&session.id).await.unwrap();
}

/// A resize while the session is running is visible to the child on its next query.
#[tokio::test]
async fn resize_while_running_updates_child_geometry() {
    let (engine, _) = Engine::new(vec![]);
    let session = engine.register("resize", shell()).unwrap();
    engine.start(&session.id).unwrap();
    engine.resize(&session.id, 80, 24).await.unwrap();
    engine
        .input(
            &session.id,
            b"test -t 0 && stty size && printf 'GEOM-%s\\n' A\n".to_vec(),
        )
        .await
        .unwrap();
    let initial = wait_for(&engine, &session.id, b"GEOM-A").await;
    let initial_text = String::from_utf8_lossy(&initial);
    assert!(
        initial_text.contains("24 80"),
        "initial geometry missing: {initial_text}"
    );

    engine.resize(&session.id, 132, 50).await.unwrap();
    engine
        .input(
            &session.id,
            b"stty size && printf 'GEOM-%s\\n' B\n".to_vec(),
        )
        .await
        .unwrap();
    let output = wait_for(&engine, &session.id, b"GEOM-B").await;
    let text = String::from_utf8_lossy(&output);
    assert!(text.contains("50 132"), "resized geometry missing: {text}");
    assert!(engine.resize(&session.id, 0, 24).await.is_err());
    assert!(engine.resize(&session.id, 1001, 24).await.is_err());
    assert!(engine.resize(&session.id, 80, 0).await.is_err());
    assert!(engine.resize(&session.id, 80, 1001).await.is_err());
    engine.stop(&session.id).await.unwrap();
    engine.join(&session.id).await.unwrap();
}

/// Concurrent large frames exceeding the kernel PTY buffer defer and arrive intact in order.
#[tokio::test]
async fn concurrent_large_writes_defer_without_loss_or_reordering() {
    let (engine, _) = Engine::new(vec![]);
    let session = engine.register("defer-large", raw_shell()).unwrap();
    engine.start(&session.id).unwrap();
    wait_for(&engine, &session.id, b"READY").await;

    let first = vec![b'A'; 64 * 1024];
    let second = vec![b'B'; 64 * 1024];
    let third = vec![b'C'; 64 * 1024];
    let (r1, r2, r3, r4) = tokio::join!(
        engine.input(&session.id, first.clone()),
        engine.input(&session.id, second.clone()),
        engine.input(&session.id, third.clone()),
        engine.input(&session.id, b"END-DEFER\n".to_vec()),
    );
    r1.unwrap();
    r2.unwrap();
    r3.unwrap();
    r4.unwrap();

    let mut expected = Vec::with_capacity(3 * 64 * 1024 + 9);
    expected.extend_from_slice(&first);
    expected.extend_from_slice(&second);
    expected.extend_from_slice(&third);
    expected.extend_from_slice(b"END-DEFER");

    let output = wait_for(&engine, &session.id, b"END-DEFER").await;
    let intact = output
        .windows(expected.len())
        .any(|window| window == expected.as_slice());
    assert!(intact, "deferred large writes were reordered or truncated");
    engine.stop(&session.id).await.unwrap();
    engine.join(&session.id).await.unwrap();
}

/// A multi-byte UTF-8 sequence straddling a 64 KiB read chunk boundary survives intact.
#[tokio::test]
async fn utf8_sequence_split_across_read_chunks_is_preserved() {
    let script = "stty raw -echo 2>/dev/null; printf 'READY\\n'; head -c 1 >/dev/null; head -c 65528 /dev/zero | tr '\\0' 'x'; printf '\\360\\237\\246\\200\\n'";
    let (engine, _) = Engine::new(vec![]);
    let launch = Launch {
        executable: "/bin/sh".into(),
        args: vec!["-c".into(), script.into()],
        cwd: std::env::current_dir().unwrap(),
        kind: SessionKind::Shell,
        project_id: None,
        agent_id: None,
    };
    let session = engine.register("utf8-read", launch).unwrap();
    engine.start(&session.id).unwrap();
    let ready = wait_for(&engine, &session.id, b"READY\n").await;
    assert_eq!(ready, b"READY\n");
    engine.input(&session.id, b"x".to_vec()).await.unwrap();
    timeout(Duration::from_secs(8), engine.join(&session.id))
        .await
        .expect("utf8 read session timed out")
        .unwrap();

    let first = engine.read(&session.id, 0).await.unwrap();
    assert_eq!(first.offset, 0);
    assert_eq!(first.bytes.len(), 65536);
    assert!(!first.finished);
    assert_eq!(&first.bytes[65534..], [0xF0, 0x9F].as_slice());

    let second = engine.read(&session.id, 65536).await.unwrap();
    assert_eq!(second.offset, 65536);
    assert_eq!(second.bytes, vec![0xA6, 0x80, b'\n']);
    assert!(second.finished);

    let combined = [first.bytes, second.bytes].concat();
    let text = std::str::from_utf8(&combined).unwrap();
    assert!(text.ends_with("🦀\n"));
}

/// Real PTY output exceeding 512 KiB evicts only the oldest bytes and advances the read offset.
#[tokio::test]
async fn pty_output_eviction_advances_read_offset_to_newest_tail() {
    const OUTPUT_LIMIT: usize = 512 * 1024;
    let script = "stty raw -echo 2>/dev/null; printf 'READY\\n'; head -c 1 >/dev/null; head -c 614400 /dev/zero | tr '\\0' 'x'; printf 'EVICT-TAIL\\n'";
    let (engine, _) = Engine::new(vec![]);
    let launch = Launch {
        executable: "/bin/sh".into(),
        args: vec!["-c".into(), script.into()],
        cwd: std::env::current_dir().unwrap(),
        kind: SessionKind::Shell,
        project_id: None,
        agent_id: None,
    };
    let session = engine.register("evict-pty", launch).unwrap();
    engine.start(&session.id).unwrap();
    let ready = wait_for(&engine, &session.id, b"READY\n").await;
    assert_eq!(ready, b"READY\n");
    engine.input(&session.id, b"x".to_vec()).await.unwrap();
    timeout(Duration::from_secs(8), engine.join(&session.id))
        .await
        .expect("eviction session timed out")
        .unwrap();

    let first = engine.read(&session.id, 0).await.unwrap();
    let total = ready.len() + 614_400 + b"EVICT-TAIL\n".len();
    let expected_offset = (total - OUTPUT_LIMIT) as u64;
    assert_eq!(first.offset, expected_offset);
    let mut offset = first.offset + first.bytes.len() as u64;
    let mut retained = first.bytes;
    let mut finished = first.finished;
    while !finished {
        let chunk = engine.read(&session.id, offset).await.unwrap();
        assert_eq!(chunk.offset, offset);
        offset = chunk.offset + chunk.bytes.len() as u64;
        retained.extend(chunk.bytes);
        finished = chunk.finished;
    }
    assert_eq!(retained.len(), OUTPUT_LIMIT);
    assert!(retained.ends_with(b"EVICT-TAIL\n"));
}

/// Oversized input frames are rejected without disturbing the session.
#[tokio::test]
async fn oversized_input_frame_is_rejected() {
    let (engine, _) = Engine::new(vec![]);
    let session = engine.register("oversized", shell()).unwrap();
    engine.start(&session.id).unwrap();
    let error = engine
        .input(&session.id, vec![b'x'; 64 * 1024 + 1])
        .await
        .unwrap_err();
    assert!(error.to_string().contains("64 KiB"));
    engine.stop(&session.id).await.unwrap();
    engine.join(&session.id).await.unwrap();
}
