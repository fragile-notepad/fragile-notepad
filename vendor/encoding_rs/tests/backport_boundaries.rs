use encoding_rs::{
    CoderResult, DecoderResult, EncoderResult, GB18030, IBM866, ISO_2022_JP, SHIFT_JIS, UTF_16LE,
    WINDOWS_1252,
};

#[test]
fn legacy_encoder_reserves_complete_character() {
    for (encoding, text, capacity) in [(SHIFT_JIS, "abc一", 4), (GB18030, "abc\u{FF00}", 6)] {
        let mut output = vec![0; capacity];
        let mut encoder = encoding.new_encoder();
        assert_eq!(
            encoder.encode_from_utf8_without_replacement(text, &mut output, false),
            (EncoderResult::OutputFull, 3, 3)
        );
        let prefix = output[..3].to_vec();
        let mut remainder = [0; 16];
        let (result, read, written) =
            encoder.encode_from_utf8_without_replacement(&text[3..], &mut remainder, true);
        assert_eq!(result, EncoderResult::InputEmpty);
        assert_eq!(read, text.len() - 3);
        let mut complete = prefix;
        complete.extend_from_slice(&remainder[..written]);
        let mut reference = [0; 16];
        let (result, _, reference_written) = encoding
            .new_encoder()
            .encode_from_utf8_without_replacement(text, &mut reference, true);
        assert_eq!(result, EncoderResult::InputEmpty);
        assert_eq!(complete, &reference[..reference_written]);
        let utf16: Vec<u16> = text.encode_utf16().collect();
        let mut encoder = encoding.new_encoder();
        assert_eq!(
            encoder.encode_from_utf16_without_replacement(&utf16, &mut output, false),
            (EncoderResult::OutputFull, 3, 3)
        );
        let (result, read, _) =
            encoder.encode_from_utf16_without_replacement(&utf16[3..], &mut remainder, true);
        assert_eq!(result, EncoderResult::InputEmpty);
        assert_eq!(read, utf16.len() - 3);
    }
}

#[test]
fn single_byte_encoder_reports_whole_surrogate_pair_at_output_limit() {
    for (second, expected, read) in [(0xDE00, '😀', 3), (0x0062, '\u{FFFD}', 2)] {
        let src = [0x0061, 0xD83D, second];
        let mut dst = [0; 2];
        let mut encoder = WINDOWS_1252.new_encoder();
        assert_eq!(
            encoder.encode_from_utf16_without_replacement(&src, &mut dst, true),
            (EncoderResult::Unmappable(expected), read, 1)
        );
        assert_eq!(dst[0], b'a');
    }
}

#[test]
fn iso_2022_jp_retries_incomplete_escape_after_a_truncated_character() {
    let mut decoder = ISO_2022_JP.new_decoder_without_bom_handling();
    let mut dst = [0; 4];
    assert_eq!(
        decoder.decode_to_utf8(b"\x1B$B9\x1B", &mut dst, true),
        (CoderResult::OutputFull, 5, 3, true)
    );
    assert_eq!(&dst[..3], "\u{FFFD}".as_bytes());
    dst.fill(0);
    assert_eq!(
        decoder.decode_to_utf8(b"", &mut dst, true),
        (CoderResult::InputEmpty, 0, 3, true)
    );
    assert_eq!(&dst[..3], "\u{FFFD}".as_bytes());
}

#[test]
fn split_bom_prefix_replays_as_text_across_short_output_buffers() {
    for (encoding, expected, errors) in [
        (IBM866, "\u{044F}\u{2557}ab", false),
        (ISO_2022_JP, "\u{FFFD}\u{FFFD}ab", true),
    ] {
        let mut decoder = encoding.new_decoder();
        let mut dst = [0; 4];
        assert_eq!(
            decoder.decode_to_utf8(b"\xEF\xBB", &mut dst, false),
            (CoderResult::InputEmpty, 2, 0, false)
        );
        let (result, read, written, had_errors) = decoder.decode_to_utf8(b"ab", &mut dst, true);
        assert_eq!(
            (result, read, had_errors),
            (CoderResult::OutputFull, 0, errors)
        );
        let mut output = dst[..written].to_vec();
        let mut rest = [0; 8];
        let (result, read, written, had_errors) = decoder.decode_to_utf8(b"ab", &mut rest, true);
        assert_eq!(
            (result, read, had_errors),
            (CoderResult::InputEmpty, 2, errors)
        );
        output.extend_from_slice(&rest[..written]);
        assert_eq!(output, expected.as_bytes());
    }
}

#[test]
fn utf16_size_includes_pending_nul_after_an_unpaired_surrogate() {
    let mut decoder = UTF_16LE.new_decoder_without_bom_handling();
    let mut dst = [0; 16];
    assert_eq!(
        decoder.decode_to_utf8_without_replacement(b"\x00\xD8", &mut dst, false),
        (DecoderResult::InputEmpty, 2, 0)
    );
    let next = b"\x00\x00\x00\x4E\x00\x4E";
    assert_eq!(
        decoder.decode_to_utf8_without_replacement(next, &mut dst, false),
        (DecoderResult::Malformed(2, 2), 2, 0)
    );
    let rest = &next[2..];
    let max = decoder
        .max_utf8_buffer_length_without_replacement(rest.len())
        .unwrap();
    let (result, read, written) =
        decoder.decode_to_utf8_without_replacement(rest, &mut dst[..max], true);
    assert_eq!((result, read), (DecoderResult::InputEmpty, rest.len()));
    assert_eq!(&dst[..written], "\0一一".as_bytes());
}
