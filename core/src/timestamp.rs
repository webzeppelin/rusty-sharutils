//! UTC timestamp formatting for portable `touch -t` commands.

/// Formats Unix seconds as a UTC `touch -t` timestamp.
///
/// Returns `None` when the year does not fit the four-digit format.
///
/// ```
/// use sharutils_core::timestamp::format_touch_utc;
/// assert_eq!(format_touch_utc(0).as_deref(), Some("197001010000.00"));
/// ```
pub fn format_touch_utc(seconds: i64) -> Option<String> {
    let days = seconds.div_euclid(86_400);
    let time = seconds.rem_euclid(86_400);
    let shifted = days + 719_468;
    let era = shifted.div_euclid(146_097);
    let day_of_era = shifted - era * 146_097;
    let year_of_era =
        (day_of_era - day_of_era / 1_460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
    let mut year = year_of_era + era * 400;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let month_index = (5 * day_of_year + 2) / 153;
    let day = day_of_year - (153 * month_index + 2) / 5 + 1;
    let month = month_index + if month_index < 10 { 3 } else { -9 };
    year += i64::from(month <= 2);
    if !(0..=9999).contains(&year) {
        return None;
    }
    let hour = time / 3600;
    let minute = time % 3600 / 60;
    let second = time % 60;
    Some(format!(
        "{year:04}{month:02}{day:02}{hour:02}{minute:02}.{second:02}"
    ))
}
