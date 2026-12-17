/// Compact elapsed time for command summaries and activity labels.
pub fn format_duration_ms(ms: u64) -> String {
    if ms < 1_000 {
        return format!("{ms}ms");
    }
    if ms < 59_950 {
        let tenths = (ms + 50) / 100;
        return if tenths % 10 == 0 {
            format!("{}s", tenths / 10)
        } else {
            format!("{}.{}s", tenths / 10, tenths % 10)
        };
    }
    let seconds = ms / 1_000 + u64::from(ms % 1_000 >= 500);
    let (hours, minutes, seconds) = (seconds / 3600, seconds / 60 % 60, seconds % 60);
    if hours == 0 {
        format!("{minutes}m {seconds}s")
    } else {
        format!("{hours}h {minutes}m {seconds}s")
    }
}

#[test]
fn elapsed_labels_round_across_unit_boundaries() {
    for (ms, expected) in [
        (0, "0ms"),
        (999, "999ms"),
        (1_000, "1s"),
        (25_582, "25.6s"),
        (59_949, "59.9s"),
        (59_950, "1m 0s"),
        (65_000, "1m 5s"),
        (3_599_500, "1h 0m 0s"),
        (3_661_000, "1h 1m 1s"),
    ] {
        assert_eq!(format_duration_ms(ms), expected, "{ms}ms");
    }
}
