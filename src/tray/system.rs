use crate::system_info::Readings;
use std::io;
use tray_icon::{Icon, TrayIcon, TrayIconBuilder};

pub struct SystemIcon {
    icon: TrayIcon,
    values: [Option<u8>; 3],
}

impl SystemIcon {
    pub fn new(readings: &Readings) -> io::Result<Self> {
        let values = [readings.cpu, readings.gpu, readings.ram];
        let icon = TrayIconBuilder::new()
            .with_icon(system_icon(values)?)
            .with_tooltip(system_tooltip(values))
            .build()
            .map_err(|error| io::Error::other(error.to_string()))?;
        Ok(Self { icon, values })
    }

    pub fn update(&mut self, readings: &Readings) {
        let values = [readings.cpu, readings.gpu, readings.ram];
        if values != self.values
            && let Ok(icon) = system_icon(values)
            && self.icon.set_icon(Some(icon)).is_ok()
            && self.icon.set_tooltip(Some(system_tooltip(values))).is_ok()
        {
            self.values = values;
        }
    }
}

fn system_tooltip(values: [Option<u8>; 3]) -> String {
    let labels = ["CPU", "GPU", "RAM"];
    labels
        .into_iter()
        .zip(values)
        .map(|(label, value)| {
            let value = value.map_or_else(|| "—".to_owned(), |value| format!("{value} %"));
            format!("{label} {value}")
        })
        .collect::<Vec<_>>()
        .join(" · ")
}

fn system_icon(values: [Option<u8>; 3]) -> io::Result<Icon> {
    const SIZE: usize = 32;
    let mut rgba = vec![0; SIZE * SIZE * 4];
    let colors = [
        [96, 165, 250, 255],
        [192, 132, 252, 255],
        [52, 211, 153, 255],
    ];
    for (column, (value, color)) in values.into_iter().zip(colors).enumerate() {
        let height = (usize::from(value.unwrap_or_default().min(100)) * 24).div_ceil(100);
        for y in 4..28 {
            for x in (3 + column * 9)..(11 + column * 9) {
                let offset = (y * SIZE + x) * 4;
                let pixel = if y >= 28 - height {
                    color
                } else {
                    [58, 64, 77, 255]
                };
                rgba[offset..offset + 4].copy_from_slice(&pixel);
            }
        }
    }
    Icon::from_rgba(rgba, SIZE as u32, SIZE as u32)
        .map_err(|error| io::Error::other(error.to_string()))
}
