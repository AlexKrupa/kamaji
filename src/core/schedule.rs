//! The times of the scheduled routes. The time zone is a parameter: the daemon uses the local one.

use std::collections::BTreeMap;
use std::fmt::Display;

use chrono::{DateTime, TimeZone};
use croner::Cron;
use croner::parser::{CronParser, FixedTimeRule, Seconds, Year};
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug)]
pub struct Schedule {
    expression: String,
    cron: Cron,
}

impl Schedule {
    pub fn parse(expression: &str) -> Result<Schedule, String> {
        let parser = CronParser::builder()
            .seconds(Seconds::Disallowed)
            .year(Year::Disallowed)
            // In the hour that a clock change repeats, each time counts only once: the branch of a start
            // has the local time in its name.
            .fixed_time_rule(FixedTimeRule::All)
            .build();
        let cron = parser.parse(expression).map_err(|error| error.to_string())?;
        cron.find_next_occurrence(&DateTime::UNIX_EPOCH, true)
            .map_err(|_| format!("{expression} never matches a time"))?;
        Ok(Schedule {
            expression: expression.to_string(),
            cron,
        })
    }

    /// The last time after `done_until`, and not after `now`.
    fn due<Zone: TimeZone>(&self, done_until: i64, now: &DateTime<Zone>) -> Option<DateTime<Zone>> {
        let last = self.cron.find_previous_occurrence(now, true).ok()?;
        (last.timestamp() > done_until).then_some(last)
    }
}

const DAY_SECONDS: i64 = 24 * 60 * 60;

/// By the name of the route.
pub type Schedules = BTreeMap<String, Schedule>;

/// How far the schedules of a repo are done.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Progress(BTreeMap<String, RouteProgress>);

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
struct RouteProgress {
    cron: String,
    done_until: i64,
}

impl Progress {
    /// A new route, a route with a new expression, and a route whose time is far ahead after a wrong clock
    /// count from `now`.
    pub fn update(&mut self, schedules: &Schedules, now: i64) {
        self.0
            .retain(|name, old| schedules.get(name).is_some_and(|new| new.expression == old.cron));
        self.0.retain(|_, old| old.done_until <= now + DAY_SECONDS);
        for (name, schedule) in schedules {
            self.0.entry(name.clone()).or_insert_with(|| RouteProgress {
                cron: schedule.expression.clone(),
                done_until: now,
            });
        }
    }

    /// The due routes after an `update`, each with its last time. All times up to `now` are done then.
    pub fn take_due<Zone: TimeZone>(
        &mut self,
        schedules: &Schedules,
        now: &DateTime<Zone>,
    ) -> Vec<(String, DateTime<Zone>)> {
        let mut due = Vec::new();
        for (name, route) in &mut self.0 {
            let schedule = schedules.get(name);
            if let Some(time) = schedule.and_then(|schedule| schedule.due(route.done_until, now)) {
                route.done_until = now.timestamp();
                due.push((name.clone(), time));
            }
        }
        due
    }

    /// The next time of each route after an `update`. None: the route is due.
    pub fn next_times<Zone: TimeZone>(
        &self,
        schedules: &Schedules,
        now: &DateTime<Zone>,
    ) -> Vec<(String, Option<DateTime<Zone>>)> {
        let routes = self.0.iter().filter_map(|(name, route)| {
            let schedule = schedules.get(name)?;
            let next = match schedule.due(route.done_until, now) {
                Some(_) => None,
                None => Some(schedule.cron.find_next_occurrence(now, false).ok()?),
            };
            Some((name.clone(), next))
        });
        routes.collect()
    }
}

/// `2027-01-04 09:00`
pub fn minute_text<Zone: TimeZone<Offset: Display>>(time: &DateTime<Zone>) -> String {
    time.format("%Y-%m-%d %H:%M").to_string()
}

#[cfg(test)]
mod tests {
    use chrono_tz::Europe::Warsaw;
    use chrono_tz::Tz;

    use super::*;

    /// The first of the two times in a repeated hour.
    fn at(text: &str) -> DateTime<Tz> {
        let naive = chrono::NaiveDateTime::parse_from_str(text, "%Y-%m-%d %H:%M").unwrap();
        Warsaw.from_local_datetime(&naive).earliest().unwrap()
    }

    fn schedules(expression: &str) -> Schedules {
        BTreeMap::from([("mine".to_string(), Schedule::parse(expression).unwrap())])
    }

    fn done_until(schedules: &Schedules, time: DateTime<Tz>) -> Progress {
        let mut progress = Progress::default();
        progress.update(schedules, time.timestamp());
        progress
    }

    fn take(progress: &mut Progress, schedules: &Schedules, now: DateTime<Tz>) -> Vec<String> {
        progress.update(schedules, now.timestamp());
        let due = progress.take_due(schedules, &now);
        due.iter().map(|(_, time)| minute_text(time)).collect()
    }

    fn next(progress: &Progress, schedules: &Schedules, now: DateTime<Tz>) -> Vec<Option<String>> {
        let times = progress.next_times(schedules, &now).into_iter();
        times.map(|(_, time)| time.as_ref().map(minute_text)).collect()
    }

    /// 2027-01-04 is a Monday.
    const MONDAYS: &str = "0 9 * * 1";

    #[test]
    fn a_route_is_due_from_its_time_on_and_only_one_time() {
        let schedules = schedules(MONDAYS);
        let mut progress = done_until(&schedules, at("2027-01-01 12:00"));

        assert_eq!(take(&mut progress, &schedules, at("2027-01-04 08:59")), [""; 0]);
        assert_eq!(
            next(&progress, &schedules, at("2027-01-04 08:59")),
            [Some("2027-01-04 09:00".to_string())]
        );
        assert_eq!(next(&progress, &schedules, at("2027-01-04 09:00")), [None]);
        assert_eq!(
            take(&mut progress, &schedules, at("2027-01-04 09:00")),
            ["2027-01-04 09:00"]
        );
        assert_eq!(take(&mut progress, &schedules, at("2027-01-04 09:00")), [""; 0]);
        assert_eq!(
            next(&progress, &schedules, at("2027-01-04 09:00")),
            [Some("2027-01-11 09:00".to_string())]
        );
    }

    #[test]
    fn several_missed_times_are_due_one_time_with_the_last_one() {
        let schedules = schedules(MONDAYS);
        let mut progress = done_until(&schedules, at("2027-01-01 12:00"));

        let first = take(&mut progress, &schedules, at("2027-01-20 10:00"));
        let second = take(&mut progress, &schedules, at("2027-01-20 10:01"));

        assert_eq!(first, ["2027-01-18 09:00"]);
        assert_eq!(second, [""; 0]);
    }

    #[test]
    fn a_new_route_and_a_new_expression_count_from_now() {
        let mondays = schedules(MONDAYS);
        let mut progress = Progress::default();

        let new_route = take(&mut progress, &mondays, at("2027-01-04 10:00"));
        let new_expression = take(&mut progress, &schedules("0 8 * * *"), at("2027-01-12 10:00"));
        let next_day = take(&mut progress, &schedules("0 8 * * *"), at("2027-01-13 10:00"));

        assert_eq!(new_route, [""; 0]);
        assert_eq!(new_expression, [""; 0]);
        assert_eq!(next_day, ["2027-01-13 08:00"]);
    }

    #[test]
    fn a_time_far_ahead_of_the_clock_counts_from_now() {
        let schedules = schedules("0 8 * * *");
        let mut wrong_year = done_until(&schedules, at("2028-01-01 12:00"));
        let mut small_step = done_until(&schedules, at("2027-01-04 08:05"));

        let first = take(&mut wrong_year, &schedules, at("2027-01-04 07:00"));
        let next_day = take(&mut wrong_year, &schedules, at("2027-01-05 08:00"));
        let repeated = take(&mut small_step, &schedules, at("2027-01-04 08:01"));

        assert_eq!(first, [""; 0]);
        assert_eq!(next_day, ["2027-01-05 08:00"]);
        assert_eq!(repeated, [""; 0]);
    }

    #[test]
    fn a_route_that_is_gone_loses_its_time() {
        let mut progress = done_until(&schedules(MONDAYS), at("2027-01-01 12:00"));

        progress.update(&Schedules::new(), at("2027-01-02 12:00").timestamp());

        assert_eq!(progress, Progress::default());
    }

    #[test]
    fn a_time_that_the_clock_skips_is_due_after_the_change() {
        let schedules = schedules("30 2 * * *");
        let mut progress = done_until(&schedules, at("2027-03-27 12:00"));

        let before = take(&mut progress, &schedules, at("2027-03-28 01:59"));
        let after = take(&mut progress, &schedules, at("2027-03-28 03:00"));
        let later = take(&mut progress, &schedules, at("2027-03-28 12:00"));

        assert_eq!(before, [""; 0]);
        assert_eq!(after, ["2027-03-28 03:00"]);
        assert_eq!(later, [""; 0]);
    }

    #[test]
    fn a_time_that_the_clock_repeats_is_due_one_time() {
        for expression in ["30 2 * * *", "30 2,14 * * *", "*/30 * * * *"] {
            let schedules = schedules(expression);
            let mut progress = done_until(&schedules, at("2027-10-30 15:00"));
            let first_pass = at("2027-10-31 02:30");

            let first = take(&mut progress, &schedules, first_pass);
            let next_time = next(&progress, &schedules, first_pass);
            let second = take(&mut progress, &schedules, first_pass + chrono::TimeDelta::hours(1));

            assert_eq!(first, ["2027-10-31 02:30"], "{expression}");
            assert_ne!(next_time, [Some("2027-10-31 02:30".to_string())], "{expression}");
            assert_eq!(second, [""; 0], "{expression}");
        }
    }

    #[test]
    fn an_expression_has_five_fields_or_a_nickname() {
        for valid in ["0 9 * * 1", "*/5 8-18 * * MON-FRI", "@weekly", "0 0 29 2 *"] {
            assert!(Schedule::parse(valid).is_ok(), "{valid}");
        }
        for bad in [
            "",
            "bad",
            "0 9 * *",
            "0 0 9 * * 1",
            "0 0 9 * * 1 2027",
            "60 9 * * *",
            "@reboot",
        ] {
            assert!(Schedule::parse(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn an_expression_that_never_matches_is_an_error() {
        let error = Schedule::parse("0 0 31 2 *").unwrap_err();

        assert_eq!(error, "0 0 31 2 * never matches a time");
    }
}
