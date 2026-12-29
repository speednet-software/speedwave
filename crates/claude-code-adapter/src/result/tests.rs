use super::*;

#[test]
fn utilization_fraction_bounds_map_to_zero_and_one_hundred_percent() {
    assert_eq!(utilization_fraction_to_percent(0.0), Some(0.0));
    assert_eq!(utilization_fraction_to_percent(1.0), Some(100.0));
    assert_eq!(utilization_fraction_to_percent(f64::NAN), None);
}
