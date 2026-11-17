use serde_json::Value;

use super::{payload, peak_during, tree_peak, SplitMix64, MIB};
use crate::limits::MAX_TREE_ESTIMATE_BYTES;
use crate::tree_cost::{check, estimate, scan, Frame};
use crate::Error;

#[test]
#[rustfmt::skip]
fn the_estimate_of_tiny_texts_is_the_hand_computed_tree_cost() {
    let cases: [(&str, u64); 37] = [
        ("", 0),
        (" \n", 0),
        ("123", 0),
        ("\"abc\"", 3),
        ("[]", 0),
        ("{ }", 0),
        ("[ \n\t\r]", 0),
        ("[1]", 128),
        ("[1,2,3,4]", 128),
        ("[1,2,3,4,5]", 256),
        ("[1,2,3,4,5,6,7,8,9]", 512),
        ("[[],{},[ ]]", 128),
        ("[[1],[2,3]]", 384),
        ("{\"a\":1}", 633),
        ("[{\"a\":[1]}]", 889),
        ("{\"a\":0,\"b\":0,\"c\":0,\"d\":0,\"e\":0,\"f\":0,\"g\":0,\"h\":0,\"i\":0,\"j\":0,\"k\":0}", 643),
        ("{\"a\":0,\"b\":0,\"c\":0,\"d\":0,\"e\":0,\"f\":0,\"g\":0,\"h\":0,\"i\":0,\"j\":0,\"k\":0,\"l\":0}", 2_272),
        ("[\"[{,:\\\"]\"]", 128 + 7 + 14),
        ("[\"a\\\\\",\"b\"]", 128 + 3 + 1 + 8),
        ("[1234567890123456789]", 128),
        ("[12345678901234567890]", 128 + 40 + 4_096),
        ("[12345678901234567890123]", 128 + 46 + 4_096),
        ("[0.123456789012345678901]", 128 + 46 + 4_096),
        ("[-1234567890123456789.5e+3]", 128 + 50 + 4_096),
        ("[1234567890123456789E5]", 128 + 42 + 4_096),
        ("[1234567890123456789,1234567890123456789]", 128),
        ("[[1],[]]", 128 + 128),
        ("[{\"a\":1},{}]", 128 + 633),
        ("[12345678901234567890123,12345678901234567890]", 128 + 46 + 4_096),
        ("[\"a\\n\\n\\n\\n\",\"b\\n\"]", 128 + 9 + 3 + 18),
        ("[0.5]", 128 + 4_096),
        ("[1e5]", 128 + 4_096),
        ("[1E5]", 128 + 4_096),
        ("[1.5555555555555555E-7]", 128 + 42 + 4_096),
        ("[7.6E-308]", 128 + 4_096),
        ("[true,false,null]", 128),
        ("[-5,7]", 128),
    ];
    for (text, expected) in cases {
        assert_eq!(estimate(text), expected, "{text}");
    }
}

fn nested_objects_text(objects: u64, string_bytes: usize) -> String {
    let filler = "x".repeat(string_bytes);
    let items = vec!["{\"\":0}"; objects as usize].join(",");
    format!("[\"{filler}\",{items}]")
}

fn objects_cost(objects: u64) -> u64 {
    32 * (objects + 1).next_power_of_two() + 632 * objects
}

#[test]
fn check_refuses_exactly_the_texts_whose_estimate_is_over_the_limit() {
    let limit = MAX_TREE_ESTIMATE_BYTES;
    let mut objects = limit / 700;
    while objects_cost(objects + 1) <= limit {
        objects += 1;
    }
    let filler = (limit - objects_cost(objects)) as usize;
    let at_limit = nested_objects_text(objects, filler);
    assert_eq!(estimate(&at_limit), limit);
    assert!(check(&at_limit).is_ok());
    let over = nested_objects_text(objects, filler + 1);
    assert_eq!(estimate(&over), limit + 1);
    let error = check(&over).unwrap_err();
    assert!(
        matches!(error, Error::LimitExceeded("file tree")),
        "{error:?}"
    );
}

#[test]
fn a_text_of_commas_is_over_the_limit_by_its_element_count() {
    let text = format!("[{}]", ",".repeat(32 * MIB));
    assert_eq!(estimate(&text), 32 << 26);
    assert!(matches!(
        check(&text),
        Err(Error::LimitExceeded("file tree"))
    ));
}

#[test]
fn frames_saturate_instead_of_overflowing() {
    for object in [false, true] {
        let frame = Frame {
            object,
            children: u64::MAX,
        };
        assert_eq!(frame.bytes(), u64::MAX, "object {object}");
    }
}

#[test]
#[rustfmt::skip]
fn hostile_texts_are_scanned_in_one_pass_without_allocating() {
    let small = ["[", "{", "\"", "\\", "[\"a\\", "{\"a\":", "[1,", "[\"\\u12", "}]}]", "[\"a\0b\",\0,\"\0\"]", "é[é\"é\"é]"];
    let mut texts: Vec<(&str, String)> = small.iter().map(|text| ("small", text.to_string())).collect();
    texts.extend([
        ("ten million braces", "{".repeat(10_000_000)),
        ("32 MiB of brackets", "[".repeat(32 * MIB)),
        ("a 32 MiB string with escapes", format!("\"{}\"", "\\n".repeat(16 * MIB))),
        ("32 MiB of quotes", "\"".repeat(32 * MIB)),
        ("32 MiB of commas in an array", format!("[{}]", ",".repeat(32 * MIB))),
        ("16 MiB of closers", "]}".repeat(8 * MIB)),
        ("32 MiB of digits", "9".repeat(32 * MIB)),
        ("300 levels", format!("{}1{}", "[".repeat(300), "]".repeat(300))),
        ("32 MiB of blob keys opening objects", "{\"blob\":".repeat(4 * MIB)),
        ("16 MiB of blob keys", "\"blob\":".repeat(16 * MIB / 7)),
    ]);
    for (name, text) in texts {
        let mut visited = 0u64;
        let (peak, _) = peak_during(|| scan(text.bytes().inspect(|_| visited += 1)));
        assert_eq!((peak, visited), (0, text.len() as u64), "{name}: {text:.20}");
    }
}

#[test]
fn an_unclosed_run_of_containers_costs_at_most_the_frames_the_recursion_limit_allows() {
    assert_eq!(estimate(&"{".repeat(10_000_000)), 128 * 632);
    assert_eq!(estimate(&"[".repeat(32 * MIB)), 128 * 128);
    assert_eq!(
        estimate(&format!("{}1{}", "[".repeat(300), "]".repeat(300))),
        128 * 128
    );
}

#[test]
fn a_valid_text_deeper_than_the_recursion_limit_stays_under_its_estimate() {
    let rows = payload("[1,2,3,4,5]", MIB);
    let body = &rows[1..rows.len() - 1];
    for (open, close) in [("[", "]"), ("{\"\":", "}")] {
        let text = format!("[{body},{}0{}]", open.repeat(200), close.repeat(200));
        let (peak, refused) = peak_during(|| serde_json::from_str::<Value>(&text).is_err());
        let estimated = estimate(&text);
        assert!(refused, "{open}");
        assert!(
            estimated >= peak,
            "{open}: estimate {estimated} under peak {peak}"
        );
        assert!(
            estimated * 100 <= peak * 101,
            "{open}: estimate {estimated} over peak {peak}"
        );
    }
}

#[test]
fn ordinary_shapes_at_the_byte_bounds_stay_under_the_limit_and_nested_objects_do_not() {
    let record = "{\"id\":1,\"track\":2,\"start\":0,\"length\":960}";
    for unit in ["0", "[1,2,3,4,5]", record] {
        let estimated = estimate(&payload(unit, 32 * MIB));
        assert!(estimated <= MAX_TREE_ESTIMATE_BYTES, "{unit}: {estimated}");
    }
    for (unit, bytes) in [("{\"\":0}", 32 * MIB), ("{\"\":{\"\":0}}", 12 * MIB)] {
        let estimated = estimate(&payload(unit, bytes));
        assert!(estimated > MAX_TREE_ESTIMATE_BYTES, "{unit}: {estimated}");
    }
}

#[test]
fn numbers_that_reach_the_slow_path_of_the_float_parser_stay_under_their_estimate() {
    let mut random = SplitMix64(0xF10A_7001);
    let mut tokens: Vec<String> = [
        "1.5555555555555555E-7",
        "7.6E-308",
        "9007199254740993.0",
        "0.1",
        "1e22",
    ]
    .iter()
    .map(|token| (*token).to_owned())
    .collect();
    for _ in 0..1_500 {
        let digits: String = (0..2 + random.below(39))
            .map(|_| char::from(b'0' + random.below(10) as u8))
            .collect();
        let exponent = random.below(630) as i64 - 330;
        tokens.push(format!("{}.{}e{exponent}", &digits[..1], &digits[1..]));
    }
    for count in [20, 100, 400, 767, 768, 800, 1_000] {
        tokens.push(format!("0.{}", "7".repeat(count)));
        tokens.push(format!("0.{}e-300", "7".repeat(count)));
    }
    for token in tokens {
        let text = format!("[{token}]");
        let (real, estimated) = (tree_peak(&text), estimate(&text));
        let scratch = if token.len() > 19 {
            2 * token.len() as u64
        } else {
            0
        };
        assert!(
            estimated >= real,
            "{token:.40}: estimate {estimated} under peak {real}"
        );
        assert!(
            real <= 128 + scratch + 2_048,
            "{token:.40}: peak {real} over its tree, scratch and 2 KiB"
        );
    }
}
