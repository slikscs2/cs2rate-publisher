use crate::Settings;
use anyhow::{Context, Result, ensure};
use chrono::{DateTime, Datelike, Local, NaiveTime, TimeDelta, TimeZone};

pub struct Window {
    weekdays: Vec<u8>,
    hours: Option<(NaiveTime, NaiveTime)>,
}

impl Window {
    pub fn parse(settings: &Settings) -> Result<Self> {
        ensure!(
            !settings.weekdays.is_empty() && settings.weekdays.iter().all(|day| *day < 7),
            "Выберите хотя бы один день недели."
        );
        let hours = match (settings.window_from.trim(), settings.window_to.trim()) {
            ("", "") => None,
            (from, to) => {
                let from = NaiveTime::parse_from_str(from, "%H:%M")
                    .context("Укажите начало и конец окна в формате ЧЧ:ММ.")?;
                let to = NaiveTime::parse_from_str(to, "%H:%M")
                    .context("Укажите начало и конец окна в формате ЧЧ:ММ.")?;
                ensure!(
                    from < to,
                    "Конец окна должен быть позже начала в тот же день."
                );
                Some((from, to))
            }
        };
        Ok(Self {
            weekdays: settings.weekdays.clone(),
            hours,
        })
    }

    pub fn allows(&self, moment: DateTime<Local>) -> bool {
        self.weekdays
            .contains(&(moment.weekday().num_days_from_monday() as u8))
            && self
                .hours
                .is_none_or(|(from, to)| (from..to).contains(&moment.time()))
    }

    pub fn next(&self, moment: DateTime<Local>) -> Result<DateTime<Local>> {
        if self.allows(moment) {
            return Ok(moment);
        }
        let start = self.hours.map(|(from, _)| from).unwrap_or_default();
        for offset in 0..8 {
            let date = moment.date_naive() + TimeDelta::days(offset);
            if !self
                .weekdays
                .contains(&(date.weekday().num_days_from_monday() as u8))
            {
                continue;
            }
            let mut slot = date.and_time(start);
            if slot <= moment.naive_local() {
                continue;
            }
            while slot.date() == date {
                if let Some(candidate) = Local.from_local_datetime(&slot).earliest() {
                    if candidate >= moment && self.allows(candidate) {
                        return Ok(candidate);
                    }
                    break;
                }
                slot += TimeDelta::minutes(1);
            }
        }
        anyhow::bail!("Не удалось вычислить следующий доступный запуск.")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn moves_a_weekend_cycle_to_the_allowed_monday() {
        let config = Settings {
            weekdays: vec![0],
            window_from: "09:00".into(),
            window_to: "12:00".into(),
            ..Default::default()
        };
        let window = Window::parse(&config).unwrap();
        let saturday = Local.with_ymd_and_hms(2026, 12, 19, 11, 0, 0).unwrap();
        let monday = Local.with_ymd_and_hms(2026, 12, 21, 9, 0, 0).unwrap();
        assert_eq!(window.next(saturday).unwrap(), monday);
        assert!(window.allows(monday));
        assert!(!window.allows(monday + TimeDelta::hours(3)));
    }
}
