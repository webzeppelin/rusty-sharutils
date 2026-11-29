use sharutils_core::timestamp::format_touch_utc;

#[test]
fn formats_utc_dates_across_epoch_and_leap_day() {
    for (seconds, expected) in [
        (-1, "196912312359.59"),
        (0, "197001010000.00"),
        (951_782_400, "200002290000.00"),
        (1_700_000_000, "202311142213.20"),
    ] {
        assert_eq!(format_touch_utc(seconds).as_deref(), Some(expected));
    }
}

#[test]
fn rejects_years_outside_four_digit_touch_range() {
    assert_eq!(format_touch_utc(253_402_300_800), None);
}
