use serde::{Deserialize, Serialize};
use std::io;

pub const DEFAULT_POINTS: &str = "40:35, 60:60, 80:100";

#[derive(Clone, Serialize, Deserialize)]
pub struct FanCurve {
    pub sensor: Option<String>,
    pub points: Vec<(u8, u8)>,
}

impl FanCurve {
    pub fn parse(sensor: Option<String>, text: &str) -> io::Result<Self> {
        let points = text
            .split(',')
            .map(|point| {
                let (temperature, duty) = point.split_once(':')?;
                Some((temperature.trim().parse().ok()?, duty.trim().parse().ok()?))
            })
            .collect::<Option<Vec<_>>>();
        if let Some(points) = points.filter(|points| valid(points)) {
            return Ok(Self { sensor, points });
        }
        Err(io::Error::other(
            "Kurve als °C:% eingeben, z. B. 40:35, 60:60, 80:100. Temperaturen aufsteigend, Leistung 1–100 %, letzter Punkt 100 % bis spätestens 95 °C.",
        ))
    }

    pub fn points_text(&self) -> String {
        self.points
            .iter()
            .map(|(temp, duty)| format!("{temp}:{duty}"))
            .collect::<Vec<_>>()
            .join(", ")
    }

    pub fn target(&self, temperature: Option<f64>) -> u8 {
        let Some(temperature) = temperature.filter(|v| (-20.0..=125.0).contains(v)) else {
            return 100;
        };
        if !valid(&self.points) {
            return 100;
        }
        let (first_temp, first_duty) = self.points[0];
        if temperature <= f64::from(first_temp) {
            return first_duty;
        }
        for pair in self.points.windows(2) {
            let [(low, low_duty), (high, high_duty)] = [pair[0], pair[1]];
            if temperature <= f64::from(high) {
                let fraction = (temperature - f64::from(low)) / f64::from(high - low);
                return (f64::from(low_duty) + fraction * f64::from(high_duty - low_duty)).round()
                    as u8;
            }
        }
        100
    }
}

fn valid(points: &[(u8, u8)]) -> bool {
    points.len() >= 2
        && points
            .iter()
            .all(|&(temp, duty)| temp <= 110 && (1..=100).contains(&duty))
        && points
            .windows(2)
            .all(|p| p[0].0 < p[1].0 && p[0].1 <= p[1].1)
        && points
            .last()
            .is_some_and(|&(temp, duty)| temp <= 95 && duty == 100)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn interpolates_and_falls_back_to_full_speed() {
        let curve = FanCurve::parse(Some("cpu".into()), DEFAULT_POINTS).unwrap();
        assert_eq!(curve.target(Some(30.0)), 35);
        assert_eq!(curve.target(Some(70.0)), 80);
        assert_eq!(curve.target(Some(95.0)), 100);
        assert_eq!(curve.target(None), 100);
        assert_eq!(curve.target(Some(f64::NAN)), 100);
        for invalid in [
            "40:0,80:100",
            "40:35,40:100",
            "40:80,60:60,80:100",
            "40:35,80:90",
        ] {
            assert!(FanCurve::parse(None, invalid).is_err());
        }
    }
}
