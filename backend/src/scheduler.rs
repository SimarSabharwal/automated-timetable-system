use chrono::{Datelike, NaiveDate};
use rusqlite::{params, Connection, OptionalExtension};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;

use crate::db::target_classes_for_credits;

pub const WEEKDAYS: [&str; 6] = [
    "Monday",
    "Tuesday",
    "Wednesday",
    "Thursday",
    "Friday",
    "Saturday",
];

pub fn weekday_index(name: &str) -> Option<u32> {
    WEEKDAYS.iter().position(|&d| d.eq_ignore_ascii_case(name)).map(|i| i as u32)
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ShiftTiming {
    pub start: String,
    pub lecture_minutes: i64,
    pub break_minutes: i64,
    pub break_after_slot: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SlotInfo {
    pub slot_index: i64,
    pub start_time: String,
    pub end_time: String,
}

pub fn default_shift_config(shift: &str) -> ShiftTiming {
    if shift.eq_ignore_ascii_case("AFTERNOON") {
        ShiftTiming {
            start: "13:30".to_string(),
            lecture_minutes: 40,
            break_minutes: 5,
            break_after_slot: 2,
        }
    } else {
        ShiftTiming {
            start: "09:10".to_string(),
            lecture_minutes: 55,
            break_minutes: 10,
            break_after_slot: 2,
        }
    }
}

fn to_minutes(hhmm: &str) -> Option<i64> {
    let parts: Vec<&str> = hhmm.split(':').collect();
    if parts.len() != 2 {
        return None;
    }
    let h: i64 = parts[0].parse().ok()?;
    let m: i64 = parts[1].parse().ok()?;
    Some(h * 60 + m)
}

fn to_hhmm(total_minutes: i64) -> String {
    let h = (total_minutes / 60) % 24;
    let m = total_minutes % 60;
    format!("{h:02}:{m:02}")
}

pub fn compute_shift_slots(shift: &str, custom: Option<&ShiftTiming>) -> Vec<SlotInfo> {
    let cfg = custom.cloned().unwrap_or_else(|| default_shift_config(shift));
    let mut cur = to_minutes(&cfg.start).unwrap_or(550);
    let mut slots = Vec::with_capacity(4);
    for idx in 1..=4 {
        let s_str = to_hhmm(cur);
        let e_str = to_hhmm(cur + cfg.lecture_minutes);
        slots.push(SlotInfo {
            slot_index: idx,
            start_time: s_str,
            end_time: e_str,
        });
        cur += cfg.lecture_minutes;
        cur += if idx == cfg.break_after_slot {
            cfg.break_minutes
        } else {
            5
        };
    }
    slots
}

pub fn is_computer_subject(subject_code: &str, subject_name: &str, course_code: &str, requires_lab: i64) -> bool {
    if requires_lab != 0 {
        return true;
    }
    if course_code != "BCA" {
        return false;
    }
    let nl = subject_name.to_lowercase();
    let cl = subject_code.to_lowercase();
    let non_comp = [
        "statistics",
        "stat",
        "management",
        "sum",
        "yoga",
        "digital electronics",
        "environmental",
        "economics",
    ];
    !non_comp.iter().any(|k| nl.contains(k) || cl.contains(k))
}

pub fn is_moot_court_subject(subject_name: &str, course_code: &str) -> bool {
    if course_code != "LLB" {
        return false;
    }
    let nl = subject_name.to_lowercase();
    nl.contains("moot") || nl.contains("trial advocacy") || nl.contains("drafting")
}

fn overlap_params(
    validity_type: &str,
    effective_from: Option<&str>,
    effective_to: Option<&str>,
) -> (String, String, String) {
    if validity_type == "LIFETIME" {
        (
            "LIFETIME".to_string(),
            "9999-12-31".to_string(),
            "0001-01-01".to_string(),
        )
    } else {
        let ef = effective_from.unwrap_or("0001-01-01").to_string();
        let et = effective_to
            .or(effective_from)
            .unwrap_or("9999-12-31")
            .to_string();
        ("DATED".to_string(), et, ef)
    }
}

const OVERLAP_PREDICATE: &str =
    "(? = 'LIFETIME' OR te.validity_type = 'LIFETIME' OR (te.effective_from <= ? AND ? <= te.effective_to))";

#[derive(Debug, Clone)]
pub struct SlotCheckInput<'a> {
    pub section_id: Option<i64>,
    pub day_of_week: &'a str,
    pub shift: &'a str,
    pub slot_index: i64,
    pub room_id: i64,
    pub faculty_id: Option<i64>,
    pub subject_id: Option<i64>,
    pub start_time: Option<&'a str>,
    pub end_time: Option<&'a str>,
    pub allocation_category: &'a str,
    pub validity_type: &'a str,
    pub effective_from: Option<&'a str>,
    pub effective_to: Option<&'a str>,
    pub exclude_entry_id: Option<i64>,
    pub skip_calendar_block: bool,
}

pub fn check_slot_conflict(conn: &Connection, input: &SlotCheckInput<'_>) -> Result<Vec<String>, String> {
    let mut conflicts = Vec::new();
    let is_club = input.allocation_category == "CLUB_EXTRACURRICULAR";

    let (start_time, end_time) = match (input.start_time, input.end_time) {
        (Some(s), Some(e)) if !s.is_empty() && !e.is_empty() => (s.to_string(), e.to_string()),
        _ => {
            let slots = compute_shift_slots(input.shift, None);
            let slot_info = slots
                .into_iter()
                .find(|s| s.slot_index == input.slot_index)
                .ok_or_else(|| "Invalid slot index or timing.".to_string())?;
            (slot_info.start_time, slot_info.end_time)
        }
    };

    if start_time >= end_time {
        return Ok(vec!["Start time must be before End time.".to_string()]);
    }

    if input.validity_type == "DATED" {
        match (input.effective_from, input.effective_to) {
            (Some(ef), Some(et)) if !ef.is_empty() && !et.is_empty() => {
                if ef > et {
                    return Ok(vec![
                        "Effective From date cannot be after Effective To date.".to_string(),
                    ]);
                }
            }
            _ => {
                return Ok(vec![
                    "Dated allotment requires both Effective From and Effective To dates."
                        .to_string(),
                ]);
            }
        }
    }

    // Load section if COURSE allocation
    let mut sec_course_id = 0i64;
    let mut sec_year = 0i64;
    let mut sec_cap = 0i64;
    let mut sec_course_code = String::new();
    let mut sec_code = String::new();

    if !is_club {
        let sid = input
            .section_id
            .ok_or_else(|| "Selected section not found.".to_string())?;
        let row: Option<(i64, i64, i64, String, String)> = conn
            .query_row(
                "SELECT s.course_id, s.year_number, s.capacity, c.code, s.section_code
                 FROM sections s JOIN courses c ON c.id = s.course_id WHERE s.id = ?1",
                [sid],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
            )
            .optional()
            .map_err(|e| e.to_string())?;

        match row {
            Some((cid, yr, cap, cc, sc)) => {
                sec_course_id = cid;
                sec_year = yr;
                sec_cap = cap;
                sec_course_code = cc;
                sec_code = sc;
            }
            None => return Ok(vec!["Selected section not found.".to_string()]),
        }
    }

    // Load room
    let room: Option<(String, String, i64, String)> = conn
        .query_row(
            "SELECT room_code, room_type, capacity, status FROM rooms WHERE id = ?1",
            [input.room_id],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
        )
        .optional()
        .map_err(|e| e.to_string())?;

    let (room_code, room_type, room_cap, room_status) = match room {
        Some(r) => r,
        None => return Ok(vec!["Selected room not found.".to_string()]),
    };

    if room_status != "ACTIVE" {
        conflicts.push(format!(
            "Room {room_code} is currently marked as {room_status} and cannot be allotted."
        ));
    }

    if !is_club && (room_type == "AMPHITHEATER" || room_type == "AUDITORIUM") {
        conflicts.push(format!(
            "Venue Clause: {room_code} ({room_type}) is reserved exclusively for Co-Curricular / Society events."
        ));
    }

    if !is_club && room_cap < sec_cap {
        conflicts.push(format!(
            "Room {room_code} capacity ({room_cap}) is smaller than section capacity ({sec_cap})."
        ));
    }

    // Load subject if COURSE allocation
    let mut sub_name = String::new();
    if !is_club {
        let sub_id = input
            .subject_id
            .ok_or_else(|| "Selected subject not found.".to_string())?;
        let sub_row: Option<(i64, i64, String, String, i64)> = conn
            .query_row(
                "SELECT course_id, year_number, subject_code, subject_name, requires_lab
                 FROM subjects WHERE id = ?1",
                [sub_id],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
            )
            .optional()
            .map_err(|e| e.to_string())?;

        let (sub_cid, sub_yr, sub_code, sname, req_lab) = match sub_row {
            Some(s) => s,
            None => return Ok(vec!["Selected subject not found.".to_string()]),
        };
        sub_name = sname.clone();

        if sub_cid != sec_course_id || sub_yr != sec_year {
            conflicts.push(format!(
                "Course-Subject Clause: '{sname}' does not belong to {sec_course_code} Year {sec_year}."
            ));
        }

        if is_computer_subject(&sub_code, &sname, &sec_course_code, req_lab)
            && room_type != "COMPUTER_LAB"
        {
            conflicts.push(format!(
                "Lab Clause: Subject '{sname}' requires a COMPUTER_LAB, but {room_code} is {room_type}."
            ));
        } else if is_moot_court_subject(&sname, &sec_course_code) && room_type != "MOOT_COURT" {
            // Check if a MOOT_COURT room exists in DB
            let has_moot: i64 = conn
                .query_row(
                    "SELECT COUNT(*) FROM rooms WHERE room_type = 'MOOT_COURT' AND status = 'ACTIVE'",
                    [],
                    |r| r.get(0),
                )
                .unwrap_or(0);
            if has_moot > 0 {
                conflicts.push(format!(
                    "Moot Court Clause: Law practical subject '{sname}' must be scheduled in MOOT_COURT, not {room_code}."
                ));
            }
        }
    }

    // Holiday / Exam Exclusion for DATED allotments (single-day / manual bookings)
    if input.validity_type == "DATED" && !input.skip_calendar_block {
        if let (Some(ef), Some(et)) = (input.effective_from, input.effective_to) {
            if let (Ok(d_start), Ok(d_end)) = (
                NaiveDate::parse_from_str(ef, "%Y-%m-%d"),
                NaiveDate::parse_from_str(et, "%Y-%m-%d"),
            ) {
                let target_wd = weekday_index(input.day_of_week);
                let mut stmt = conn
                    .prepare(
                        "SELECT event_type, title, start_date, end_date
                         FROM academic_events WHERE start_date <= ?1 AND ?2 <= end_date",
                    )
                    .map_err(|e| e.to_string())?;
                let events = stmt
                    .query_map(params![et, ef], |r| {
                        Ok((
                            r.get::<_, String>(0)?,
                            r.get::<_, String>(1)?,
                            r.get::<_, String>(2)?,
                            r.get::<_, String>(3)?,
                        ))
                    })
                    .map_err(|e| e.to_string())?;

                for ev in events.flatten() {
                    if let (Ok(es), Ok(ee)) = (
                        NaiveDate::parse_from_str(&ev.2, "%Y-%m-%d"),
                        NaiveDate::parse_from_str(&ev.3, "%Y-%m-%d"),
                    ) {
                        let mut cur = d_start.max(es);
                        let end = d_end.min(ee);
                        while cur <= end {
                            let wd = cur.weekday().num_days_from_monday();
                            if d_start == d_end || target_wd.map(|t| t == wd).unwrap_or(true) {
                                conflicts.push(format!(
                                    "Holiday/Exam Clause: Cannot assign on {} — marked as {} '{}'.",
                                    cur.format("%Y-%m-%d"),
                                    ev.0,
                                    ev.1
                                ));
                                break;
                            }
                            cur = match cur.succ_opt() {
                                Some(next) => next,
                                None => break,
                            };
                        }
                    }
                }
            }
        }
    }

    // Teacher Qualification & Unavailability
    if let Some(fid) = input.faculty_id {
        let fac: Option<(String, i64)> = conn
            .query_row(
                "SELECT full_name, max_lectures_per_day FROM faculty WHERE id = ?1",
                [fid],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()
            .map_err(|e| e.to_string())?;

        let (fac_name, _max_lec) = match fac {
            Some(f) => f,
            None => return Ok(vec!["Selected faculty not found.".to_string()]),
        };

        if !is_club {
            if let Some(sub_id) = input.subject_id {
                let qual: Option<i64> = conn
                    .query_row(
                        "SELECT 1 FROM teacher_subjects WHERE faculty_id = ?1 AND subject_id = ?2",
                        params![fid, sub_id],
                        |r| r.get(0),
                    )
                    .optional()
                    .map_err(|e| e.to_string())?;

                if qual.is_none() {
                    conflicts.push(format!(
                        "Qualification Clause: {fac_name} is not qualified/mapped to teach '{sub_name}'."
                    ));
                }
            }
        }

        // Unavailability window
        if input.validity_type == "DATED" {
            if let (Some(ef), Some(et)) = (input.effective_from, input.effective_to) {
                let unavail: Option<(String, String, String)> = conn
                    .query_row(
                        "SELECT start_date, end_date, reason FROM teacher_availability
                         WHERE faculty_id = ?1 AND (shift = 'ALL' OR shift = ?2)
                           AND start_date <= ?3 AND ?4 <= end_date LIMIT 1",
                        params![fid, input.shift, et, ef],
                        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
                    )
                    .optional()
                    .map_err(|e| e.to_string())?;
                if let Some((sd, ed, rsn)) = unavail {
                    conflicts.push(format!(
                        "Availability Clause: {fac_name} is UNAVAILABLE ({sd} to {ed}, Reason: {rsn})."
                    ));
                }
            }
        } else {
            let unavail: Option<(String, String)> = conn
                .query_row(
                    "SELECT start_date, end_date FROM teacher_availability
                     WHERE faculty_id = ?1 AND (shift = 'ALL' OR shift = ?2) LIMIT 1",
                    params![fid, input.shift],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )
                .optional()
                .map_err(|e| e.to_string())?;
            if let Some((sd, ed)) = unavail {
                conflicts.push(format!(
                    "Availability Clause: {fac_name} has an unavailability window ({sd} to {ed}). Use a non-overlapping Dated allotment."
                ));
            }
        }
    }

    let (ov_t, ov_e1, ov_e2) =
        overlap_params(input.validity_type, input.effective_from, input.effective_to);
    let excl = input.exclude_entry_id.unwrap_or(-1);

    // 1. Room time-interval double-booking (across COURSE and Co-Curricular)
    let room_sql = format!(
        "SELECT te.allocation_category, te.custom_title, te.start_time, te.end_time
         FROM timetable_entries te
         WHERE te.room_id = ?1 AND te.day_of_week = ?2
           AND te.start_time < ?3 AND ?4 < te.end_time
           AND te.id != ?5
           AND {OVERLAP_PREDICATE}
         LIMIT 1"
    );
    let booked_room: Option<(String, String, String, String)> = conn
        .query_row(
            &room_sql,
            params![
                input.room_id,
                input.day_of_week,
                end_time,
                start_time,
                excl,
                ov_t,
                ov_e1,
                ov_e2
            ],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
        )
        .optional()
        .map_err(|e| e.to_string())?;

    if let Some((cat, title, st, et)) = booked_room {
        let lbl = if cat == "CLUB_EXTRACURRICULAR" {
            format!("Co-Curricular '{title}'")
        } else {
            "an existing class".to_string()
        };
        conflicts.push(format!(
            "Room {room_code} is ALREADY BOOKED on {} ({st}–{et}) by {lbl}.",
            input.day_of_week
        ));
    }

    // 2. Section double-booking & Max 2 lectures/day of same subject
    if !is_club {
        if let (Some(sid), Some(sub_id)) = (input.section_id, input.subject_id) {
            let sec_sql = format!(
                "SELECT sub.subject_name, r.room_code
                 FROM timetable_entries te
                 JOIN subjects sub ON sub.id = te.subject_id
                 JOIN rooms r ON r.id = te.room_id
                 WHERE te.section_id = ?1 AND te.day_of_week = ?2 AND te.slot_index = ?3
                   AND te.id != ?4 AND {OVERLAP_PREDICATE}
                 LIMIT 1"
            );
            let booked_sec: Option<(String, String)> = conn
                .query_row(
                    &sec_sql,
                    params![
                        sid,
                        input.day_of_week,
                        input.slot_index,
                        excl,
                        ov_t,
                        ov_e1,
                        ov_e2
                    ],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )
                .optional()
                .map_err(|e| e.to_string())?;
            if let Some((sn, rc)) = booked_sec {
                conflicts.push(format!(
                    "{sec_course_code} Year {sec_year} Sec {sec_code} already has '{sn}' in Room {rc} at this slot."
                ));
            }

            let quota_sql = format!(
                "SELECT COUNT(*) FROM timetable_entries te
                 WHERE te.section_id = ?1 AND te.day_of_week = ?2 AND te.subject_id = ?3
                   AND te.id != ?4 AND {OVERLAP_PREDICATE}"
            );
            let same_sub_cnt: i64 = conn
                .query_row(
                    &quota_sql,
                    params![sid, input.day_of_week, sub_id, excl, ov_t, ov_e1, ov_e2],
                    |r| r.get(0),
                )
                .unwrap_or(0);
            if same_sub_cnt >= 2 {
                conflicts.push(format!(
                    "Uniqueness Clause: '{sub_name}' already has 2 lectures on {} for this section (max 2 allowed).",
                    input.day_of_week
                ));
            }
        }
    }

    // 3. Faculty double-booking, consecutive repeat & daily workload
    if let Some(fid) = input.faculty_id {
        let fac_sql = format!(
            "SELECT f.full_name, r.room_code
             FROM timetable_entries te
             JOIN faculty f ON f.id = te.faculty_id
             JOIN rooms r ON r.id = te.room_id
             WHERE te.faculty_id = ?1 AND te.day_of_week = ?2
               AND te.start_time < ?3 AND ?4 < te.end_time
               AND te.id != ?5 AND {OVERLAP_PREDICATE}
             LIMIT 1"
        );
        let booked_fac: Option<(String, String)> = conn
            .query_row(
                &fac_sql,
                params![fid, input.day_of_week, end_time, start_time, excl, ov_t, ov_e1, ov_e2],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()
            .map_err(|e| e.to_string())?;
        if let Some((fnm, rc)) = booked_fac {
            conflicts.push(format!(
                "Faculty {fnm} is already booked in Room {rc} at this time on {}.",
                input.day_of_week
            ));
        }

        if !is_club {
            if let Some(sid) = input.section_id {
                let adj_sql = format!(
                    "SELECT te.slot_index, f.full_name
                     FROM timetable_entries te
                     JOIN faculty f ON f.id = te.faculty_id
                     WHERE te.section_id = ?1 AND te.day_of_week = ?2 AND te.faculty_id = ?3
                       AND te.slot_index IN (?4, ?5) AND te.id != ?6 AND {OVERLAP_PREDICATE}
                     LIMIT 1"
                );
                let adj: Option<(i64, String)> = conn
                    .query_row(
                        &adj_sql,
                        params![
                            sid,
                            input.day_of_week,
                            fid,
                            input.slot_index - 1,
                            input.slot_index + 1,
                            excl,
                            ov_t,
                            ov_e1,
                            ov_e2
                        ],
                        |r| Ok((r.get(0)?, r.get(1)?)),
                    )
                    .optional()
                    .map_err(|e| e.to_string())?;
                if let Some((aslot, fnm)) = adj {
                    conflicts.push(format!(
                        "Teacher Repeat Clause: {fnm} is already teaching this section in adjacent Slot {aslot}."
                    ));
                }
            }
        }

        let max_lec: i64 = conn
            .query_row(
                "SELECT max_lectures_per_day FROM faculty WHERE id = ?1",
                [fid],
                |r| r.get(0),
            )
            .unwrap_or(4);
        let wl_sql = format!(
            "SELECT COUNT(*) FROM timetable_entries te
             WHERE te.faculty_id = ?1 AND te.day_of_week = ?2 AND te.id != ?3 AND {OVERLAP_PREDICATE}"
        );
        let day_load: i64 = conn
            .query_row(
                &wl_sql,
                params![fid, input.day_of_week, excl, ov_t, ov_e1, ov_e2],
                |r| r.get(0),
            )
            .unwrap_or(0);
        if day_load >= max_lec {
            conflicts.push(format!(
                "Workload Clause: Faculty has reached daily limit of {max_lec} lectures on {}.",
                input.day_of_week
            ));
        }
    }

    Ok(conflicts)
}

#[derive(Debug, Clone, Deserialize)]
pub struct AutomateRequest {
    pub section_ids: Vec<i64>,
    #[serde(default)]
    pub weekdays: Vec<String>,
    #[serde(default = "default_validity")]
    pub validity_type: String,
    pub effective_from: Option<String>,
    pub effective_to: Option<String>,
    #[serde(default)]
    pub preserve_manual: bool,
    pub duration_days: Option<i64>,
    pub morning_config: Option<ShiftTiming>,
    pub afternoon_config: Option<ShiftTiming>,
}

fn default_validity() -> String {
    "LIFETIME".to_string()
}

#[derive(Debug, Clone, Serialize)]
pub struct AutomateResult {
    pub created_count: usize,
    pub skipped_slots: usize,
    pub sections_processed: usize,
    pub subject_targets: Vec<SubjectTargetSummary>,
    pub warnings: Vec<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct SubjectTargetSummary {
    pub subject_code: String,
    pub subject_name: String,
    pub credits: i64,
    pub target_total_classes: i64,
    pub weekly_slots_placed: i64,
}

pub fn run_smart_automation(
    conn: &mut Connection,
    req: &AutomateRequest,
) -> Result<AutomateResult, String> {
    if req.section_ids.is_empty() {
        return Err("Select at least one section or batch to automate.".to_string());
    }

    let days: Vec<String> = if req.weekdays.is_empty() {
        WEEKDAYS.iter().map(|s| s.to_string()).collect()
    } else {
        req.weekdays.clone()
    };

    let duration_days = req.duration_days.unwrap_or(90).max(6);
    let total_weeks = ((duration_days as f64) / 6.0).ceil().max(1.0) as i64;

    let mut created_count = 0usize;
    let mut skipped_slots = 0usize;
    let mut warnings = Vec::new();
    if req.validity_type == "DATED" {
        let ef = req.effective_from.as_deref().unwrap_or("").trim();
        let et = req.effective_to.as_deref().unwrap_or("").trim();
        if ef.is_empty() || et.is_empty() {
            return Err(
                "For Dated Semester / Range, please select both Effective From and Effective To dates."
                    .to_string(),
            );
        }
        if ef > et {
            return Err("Effective From date cannot be after Effective To date.".to_string());
        }
        if let Ok(mut stmt) = conn.prepare(
            "SELECT event_type, title, start_date, end_date
             FROM academic_events WHERE start_date <= ?1 AND ?2 <= end_date",
        ) {
            if let Ok(rows) = stmt.query_map(params![et, ef], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, String>(3)?,
                ))
            }) {
                for ev in rows.flatten() {
                    warnings.push(format!(
                        "Calendar note: {} '{}' ({} to {}) falls in this range and will be excluded on those dates.",
                        ev.0, ev.1, ev.2, ev.3
                    ));
                }
            }
        }
    }
    let mut summary_map: HashMap<i64, SubjectTargetSummary> = HashMap::new();

    for &sec_id in &req.section_ids {
        let sec_row: Option<(i64, i64, String, String, Option<i64>, String)> = conn
            .query_row(
                "SELECT s.course_id, s.year_number, s.shift, s.section_code, s.primary_room_id, c.code
                 FROM sections s JOIN courses c ON c.id = s.course_id WHERE s.id = ?1",
                [sec_id],
                |r| {
                    Ok((
                        r.get(0)?,
                        r.get(1)?,
                        r.get(2)?,
                        r.get(3)?,
                        r.get(4)?,
                        r.get(5)?,
                    ))
                },
            )
            .optional()
            .map_err(|e| e.to_string())?;

        let (course_id, year_number, shift, section_code, primary_room_id, course_code) =
            match sec_row {
                Some(r) => r,
                None => {
                    warnings.push(format!("Section ID {sec_id} not found; skipped."));
                    continue;
                }
            };

        if !req.preserve_manual {
            conn.execute(
                "DELETE FROM timetable_entries WHERE section_id = ?1 AND assignment_mode != 'MANUAL'",
                [sec_id],
            )
            .map_err(|e| e.to_string())?;
        }

        // Load subjects for this course + year
        let mut sub_stmt = conn
            .prepare(
                "SELECT id, subject_code, subject_name, requires_lab, credits, lectures_per_week, faculty_id
                 FROM subjects WHERE course_id = ?1 AND year_number = ?2 ORDER BY id",
            )
            .map_err(|e| e.to_string())?;

        let subjects: Vec<(i64, String, String, i64, i64, i64, Option<i64>)> = sub_stmt
            .query_map(params![course_id, year_number], |r| {
                Ok((
                    r.get(0)?,
                    r.get(1)?,
                    r.get(2)?,
                    r.get(3)?,
                    r.get(4)?,
                    r.get(5)?,
                    r.get(6)?,
                ))
            })
            .map_err(|e| e.to_string())?
            .filter_map(|r| r.ok())
            .collect();

        if subjects.is_empty() {
            warnings.push(format!(
                "No subjects found for {course_code} Year {year_number} Sec {section_code}."
            ));
            continue;
        }

        // Load active rooms
        let mut room_stmt = conn
            .prepare(
                "SELECT id, room_code, room_type FROM rooms
                 WHERE status = 'ACTIVE' AND room_type NOT IN ('AMPHITHEATER', 'AUDITORIUM')
                 ORDER BY room_code",
            )
            .map_err(|e| e.to_string())?;
        let rooms: Vec<(i64, String, String)> = room_stmt
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
            .map_err(|e| e.to_string())?
            .filter_map(|r| r.ok())
            .collect();

        let shift_cfg = if shift.eq_ignore_ascii_case("AFTERNOON") {
            req.afternoon_config.as_ref()
        } else {
            req.morning_config.as_ref()
        };
        let slots = compute_shift_slots(&shift, shift_cfg);

        // Compute weekly needed slots based on credits (3 cr = 45 classes, 1/2 cr = 30 classes)
        let mut subject_weekly_need: HashMap<i64, i64> = HashMap::new();
        for (sub_id, scode, sname, _rlab, credits, _lpw, _fid) in &subjects {
            let target_total = target_classes_for_credits(*credits);
            let weekly_need = ((target_total as f64) / (total_weeks as f64)).ceil().clamp(2.0, 5.0) as i64;
            subject_weekly_need.insert(*sub_id, weekly_need);
            summary_map.entry(*sub_id).or_insert(SubjectTargetSummary {
                subject_code: scode.clone(),
                subject_name: sname.clone(),
                credits: *credits,
                target_total_classes: target_total,
                weekly_slots_placed: 0,
            });
        }

        let mut placed_this_week: HashMap<i64, i64> = HashMap::new();
        let mut round_idx = 0usize;

        for day in &days {
            for slot in &slots {
                // Pick subject with highest remaining weekly need
                let mut ordered_subs = subjects.clone();
                ordered_subs.sort_by_key(|s| {
                    let need = subject_weekly_need.get(&s.0).copied().unwrap_or(3);
                    let done = placed_this_week.get(&s.0).copied().unwrap_or(0);
                    -(need - done)
                });

                let mut placed = false;
                for i in 0..ordered_subs.len() {
                    let sub = &ordered_subs[(i + round_idx) % ordered_subs.len()];
                    let (sub_id, scode, sname, rlab, _credits, _lpw, default_fid) = sub;
                    let need = subject_weekly_need.get(sub_id).copied().unwrap_or(3);
                    let done = placed_this_week.get(sub_id).copied().unwrap_or(0);
                    if done >= need {
                        continue;
                    }

                    // Find qualified teachers
                    let mut fac_stmt = conn
                        .prepare("SELECT faculty_id FROM teacher_subjects WHERE subject_id = ?1")
                        .map_err(|e| e.to_string())?;
                    let mut fac_ids: Vec<i64> = fac_stmt
                        .query_map([sub_id], |r| r.get(0))
                        .map_err(|e| e.to_string())?
                        .filter_map(|r| r.ok())
                        .collect();
                    if let Some(df) = default_fid {
                        if !fac_ids.contains(df) {
                            fac_ids.insert(0, *df);
                        }
                    }

                    // Order candidate rooms: primary_room_id first for theory, lab/moot for practical
                    let needs_comp = is_computer_subject(scode, sname, &course_code, *rlab);
                    let needs_moot = is_moot_court_subject(sname, &course_code);

                    let mut candidate_rooms: Vec<i64> = Vec::new();
                    if let Some(pr) = primary_room_id {
                        if let Some((_, _, pr_type)) = rooms.iter().find(|(rid, _, _)| *rid == pr) {
                            let pr_ok = if needs_comp {
                                pr_type == "COMPUTER_LAB"
                            } else if needs_moot {
                                pr_type == "MOOT_COURT"
                            } else {
                                true
                            };
                            if pr_ok {
                                candidate_rooms.push(pr);
                            }
                        }
                    }
                    for (rid, _rc, rtype) in &rooms {
                        if needs_comp && rtype != "COMPUTER_LAB" {
                            continue;
                        }
                        if needs_moot && rtype != "MOOT_COURT" {
                            continue;
                        }
                        if !candidate_rooms.contains(rid) {
                            candidate_rooms.push(*rid);
                        }
                    }

                    for &fid in &fac_ids {
                        for &rid in &candidate_rooms {
                            let check = SlotCheckInput {
                                section_id: Some(sec_id),
                                day_of_week: day,
                                shift: &shift,
                                slot_index: slot.slot_index,
                                room_id: rid,
                                faculty_id: Some(fid),
                                subject_id: Some(*sub_id),
                                start_time: Some(&slot.start_time),
                                end_time: Some(&slot.end_time),
                                allocation_category: "COURSE",
                                validity_type: &req.validity_type,
                                effective_from: req.effective_from.as_deref(),
                                effective_to: req.effective_to.as_deref(),
                                exclude_entry_id: None,
                                skip_calendar_block: true,
                            };

                            if let Ok(conflicts) = check_slot_conflict(conn, &check) {
                                if conflicts.is_empty() {
                                    conn.execute(
                                        "INSERT INTO timetable_entries
                                         (allocation_category, section_id, day_of_week, shift, slot_index,
                                          start_time, end_time, subject_id, faculty_id, room_id,
                                          assignment_mode, validity_type, effective_from, effective_to, reason)
                                         VALUES ('COURSE', ?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9,
                                                 'AUTOMATED', ?10, ?11, ?12, 'Smart Automation')",
                                        params![
                                            sec_id,
                                            day,
                                            shift,
                                            slot.slot_index,
                                            slot.start_time,
                                            slot.end_time,
                                            sub_id,
                                            fid,
                                            rid,
                                            req.validity_type,
                                            req.effective_from,
                                            req.effective_to
                                        ],
                                    )
                                    .map_err(|e| e.to_string())?;
                                    created_count += 1;
                                    *placed_this_week.entry(*sub_id).or_insert(0) += 1;
                                    if let Some(sum) = summary_map.get_mut(sub_id) {
                                        sum.weekly_slots_placed += 1;
                                    }
                                    placed = true;
                                    break;
                                }
                            }
                        }
                        if placed {
                            break;
                        }
                    }
                    if placed {
                        break;
                    }
                }

                if !placed {
                    skipped_slots += 1;
                }
                round_idx += 1;
            }
        }
    }

    Ok(AutomateResult {
        created_count,
        skipped_slots,
        sections_processed: req.section_ids.len(),
        subject_targets: summary_map.into_values().collect(),
        warnings,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn credit_target_classes_rule() {
        assert_eq!(target_classes_for_credits(3), 45);
        assert_eq!(target_classes_for_credits(2), 30);
        assert_eq!(target_classes_for_credits(1), 30);
    }

    #[test]
    fn shift_slots_morning_and_afternoon() {
        let m = compute_shift_slots("MORNING", None);
        assert_eq!(m.len(), 4);
        assert_eq!(m[0].start_time, "09:10");
        assert_eq!(m[0].end_time, "10:05");

        let a = compute_shift_slots("AFTERNOON", None);
        assert_eq!(a.len(), 4);
        assert_eq!(a[0].start_time, "13:30");
        assert_eq!(a[0].end_time, "14:10");
    }

    #[test]
    fn course_and_lab_clauses_in_memory_db() {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch(
            "
            CREATE TABLE courses (id INTEGER PRIMARY KEY, code TEXT, name TEXT, duration_years INT, shifts TEXT);
            CREATE TABLE rooms (id INTEGER PRIMARY KEY, room_code TEXT, building TEXT, floor TEXT, room_type TEXT, capacity INT, status TEXT);
            CREATE TABLE faculty (id INTEGER PRIMARY KEY, faculty_code TEXT, full_name TEXT, department TEXT, max_lectures_per_day INT);
            CREATE TABLE sections (id INTEGER PRIMARY KEY, course_id INT, year_number INT, shift TEXT, section_code TEXT, capacity INT, primary_room_id INT);
            CREATE TABLE subjects (id INTEGER PRIMARY KEY, course_id INT, year_number INT, subject_code TEXT, subject_name TEXT, requires_lab INT, credits INT, lectures_per_week INT, faculty_id INT);
            CREATE TABLE teacher_subjects (id INTEGER PRIMARY KEY, faculty_id INT, subject_id INT);
            CREATE TABLE teacher_availability (id INTEGER PRIMARY KEY, faculty_id INT, start_date TEXT, end_date TEXT, shift TEXT, reason TEXT);
            CREATE TABLE academic_events (id INTEGER PRIMARY KEY, event_type TEXT, title TEXT, start_date TEXT, end_date TEXT);
            CREATE TABLE timetable_entries (id INTEGER PRIMARY KEY, allocation_category TEXT, section_id INT, day_of_week TEXT, shift TEXT, slot_index INT, start_time TEXT, end_time TEXT, subject_id INT, faculty_id INT, room_id INT, custom_title TEXT, assignment_mode TEXT, validity_type TEXT, effective_from TEXT, effective_to TEXT, reason TEXT);

            INSERT INTO courses VALUES (1, 'BCA', 'BCA', 3, 'MORNING');
            INSERT INTO rooms VALUES (1, '101', 'Main', 'First', 'CLASSROOM', 65, 'ACTIVE');
            INSERT INTO rooms VALUES (2, '104', 'Main', 'First', 'COMPUTER_LAB', 60, 'ACTIVE');
            INSERT INTO rooms VALUES (3, 'AUDITORIUM', 'Main', 'Ground', 'AUDITORIUM', 500, 'ACTIVE');
            INSERT INTO faculty VALUES (1, 'F01', 'Dr. Sharma', 'CS', 4);
            INSERT INTO sections VALUES (1, 1, 1, 'MORNING', 'M1', 30, 1);
            INSERT INTO subjects VALUES (1, 1, 1, 'BCA101', 'Python Lab', 1, 3, 4, 1);
            INSERT INTO teacher_subjects VALUES (1, 1, 1);
            ",
        )
        .unwrap();

        // Lab subject in normal classroom -> conflict
        let c1 = check_slot_conflict(
            &conn,
            &SlotCheckInput {
                section_id: Some(1),
                day_of_week: "Monday",
                shift: "MORNING",
                slot_index: 1,
                room_id: 1,
                faculty_id: Some(1),
                subject_id: Some(1),
                start_time: None,
                end_time: None,
                allocation_category: "COURSE",
                validity_type: "LIFETIME",
                effective_from: None,
                effective_to: None,
                exclude_entry_id: None,
                skip_calendar_block: false,
            },
        )
        .unwrap();
        assert!(!c1.is_empty());

        // Lab subject in COMPUTER_LAB -> zero conflicts
        let c2 = check_slot_conflict(
            &conn,
            &SlotCheckInput {
                section_id: Some(1),
                day_of_week: "Monday",
                shift: "MORNING",
                slot_index: 1,
                room_id: 2,
                faculty_id: Some(1),
                subject_id: Some(1),
                start_time: None,
                end_time: None,
                allocation_category: "COURSE",
                validity_type: "LIFETIME",
                effective_from: None,
                effective_to: None,
                exclude_entry_id: None,
                skip_calendar_block: false,
            },
        )
        .unwrap();
        assert!(c2.is_empty());
    }
}
