/// Convert days since 2200.01.01 into Stellaris date string `YYYY.MM.DD`
/// (360 days/year, 12 months * 30 days). Matches `datamodel.days_to_date`.
pub fn days_to_date(days: i64) -> String {
    let year_offset = days.div_euclid(360);
    let year = 2200 + year_offset;
    let rem = days.rem_euclid(360);
    let month_offset = rem / 30;
    let day = rem - 30 * month_offset + 1;
    format!("{:04}.{:02}.{:02}", year, 1 + month_offset, day)
}

/// Convert `YYYY.MM.DD` into days since 2200.01.01.
pub fn date_to_days(date: &str) -> i64 {
    let mut parts = date.split('.');
    let year: i64 = parts.next().and_then(|s| s.parse().ok()).unwrap_or(2200);
    let month: i64 = parts.next().and_then(|s| s.parse().ok()).unwrap_or(1);
    let day: i64 = parts.next().and_then(|s| s.parse().ok()).unwrap_or(1);
    (year - 2200) * 360 + (month - 1) * 30 + (day - 1)
}

/// Ledger year for a day count (pre-game dates map to 2200).
pub fn year_of(days: i64) -> i64 {
    (days.div_euclid(360) + 2200).max(2200)
}

/// First day (inclusive) of a calendar year in Stellaris days.
pub fn year_start_days(year: i64) -> i64 {
    (year - 2200) * 360
}

/// Compact number formatting matching `overview._compact`.
pub fn format_compact(value: f64) -> String {
    let v = value.abs();
    if v >= 1e8 {
        format!("{:.0}M", v / 1e6)
    } else if v >= 1e6 {
        format!("{:.1}M", v / 1e6)
    } else if v >= 1e5 {
        format!("{:.0}K", v / 1e3)
    } else if v >= 1e4 {
        format!("{:.1}K", v / 1e3)
    } else if v >= 100.0 || v == v.trunc() {
        format_with_commas(v.round() as i64)
    } else {
        format!("{:.1}", v)
    }
}

/// Short preview sparkline compact format matching `entity_preview._compact`.
pub fn format_compact_short(value: f64) -> String {
    if value.abs() >= 1e6 {
        format!("{:.1}M", value / 1e6)
    } else if value.abs() >= 1e3 {
        format!("{:.1}k", value / 1e3)
    } else {
        format!("{:.0}", value)
    }
}

pub fn format_with_commas(n: i64) -> String {
    let neg = n < 0;
    let s = n.unsigned_abs().to_string();
    let mut out = String::with_capacity(s.len() + s.len() / 3 + 1);
    if neg {
        out.push('-');
    }
    let len = s.len();
    for (i, ch) in s.chars().enumerate() {
        if i > 0 && (len - i) % 3 == 0 {
            out.push(',');
        }
        out.push(ch);
    }
    out
}

/// Overview KPI value formatting matching `overview.format_value`.
pub fn format_kpi_value(value: f64, style: &str) -> String {
    if style == "rank" {
        return format!("#{}", value as i64);
    }
    let text = format_compact(value);
    if text == "0" || text == "0.0" {
        return "0".into();
    }
    if value < 0.0 {
        format!("−{}", text)
    } else if style == "income" {
        format!("+{}", text)
    } else {
        text
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn date_round_trip() {
        assert_eq!(days_to_date(0), "2200.01.01");
        assert_eq!(days_to_date(30), "2200.02.01");
        assert_eq!(days_to_date(359), "2200.12.30");
        assert_eq!(days_to_date(360), "2201.01.01");
        assert_eq!(date_to_days("2201.01.01"), 360);
        assert_eq!(date_to_days("2250.06.15"), 50 * 360 + 5 * 30 + 14);
        assert_eq!(year_of(-50), 2200);
        assert_eq!(year_of(0), 2200);
        assert_eq!(year_of(360), 2201);
        assert_eq!(year_of(719), 2201);
    }

    #[test]
    fn compact_formatting() {
        assert_eq!(format_kpi_value(0.0, "income"), "0");
        assert_eq!(format_kpi_value(12.34, "income"), "+12.3");
        assert_eq!(format_kpi_value(-5.6, "income"), "−5.6");
        assert_eq!(format_kpi_value(3.0, "rank"), "#3");
        assert_eq!(format_kpi_value(12900.0, "count"), "12.9K");
        assert_eq!(format_kpi_value(1234.0, "count"), "1,234");
        assert_eq!(format_kpi_value(2_500_000.0, "count"), "2.5M");
    }
}
