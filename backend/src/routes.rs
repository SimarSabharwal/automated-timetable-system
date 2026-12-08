use axum::{
    extract::{Path, Query},
    http::StatusCode,
    response::{IntoResponse, Response},
    routing::{delete, get, patch, post},
    Json, Router,
};
use rusqlite::{params, OptionalExtension};
use serde::Deserialize;
use serde_json::{json, Value};
use std::collections::HashMap;

use crate::db::{get_connection, target_classes_for_credits};
use crate::models::*;
use crate::scheduler::{
    check_slot_conflict, compute_shift_slots, run_smart_automation, AutomateRequest,
    SlotCheckInput, WEEKDAYS,
};

pub fn api_router() -> Router {
    Router::new()
        .route("/api/v1/health", get(health))
        .route("/api/v1/bootstrap", get(bootstrap))
        .route(
            "/api/v1/sections/:section_id/primary-room",
            post(set_primary_room),
        )
        .route(
            "/api/v1/sections/auto-assign-primary-rooms",
            post(auto_assign_primary_rooms),
        )
        .route("/api/v1/timetable", get(list_timetable))
        .route("/api/v1/timetable/manual", post(create_manual_entry))
        .route("/api/v1/timetable/:entry_id", delete(delete_timetable_entry))
        .route("/api/v1/timetable/clear", post(clear_timetable))
        .route("/api/v1/timetable/automate", post(automate_timetable))
        .route("/api/v1/rooms/availability", get(room_availability))
        .route("/api/v1/rooms", post(create_room))
        .route("/api/v1/rooms/:room_id", patch(update_room).delete(delete_room))
        .route("/api/v1/subjects", post(create_subject))
        .route("/api/v1/subjects/:subject_id", delete(delete_subject))
        .route("/api/v1/faculty", post(create_faculty))
        .route("/api/v1/teacher-subjects", post(create_teacher_subject))
        .route(
            "/api/v1/teacher-subjects/:qual_id",
            delete(delete_teacher_subject),
        )
        .route(
            "/api/v1/teacher-availability",
            post(create_teacher_availability),
        )
        .route(
            "/api/v1/teacher-availability/:avail_id",
            delete(delete_teacher_availability),
        )
        .route("/api/v1/academic-events", post(create_academic_event))
        .route(
            "/api/v1/academic-events/:event_id",
            delete(delete_academic_event),
        )
        .route("/api/v1/students", get(list_students))
        .route("/api/v1/portal/teacher/:faculty_id", get(teacher_portal))
        .route("/api/v1/portal/student/:student_id", get(student_portal))
        .route("/api/v1/export/timetable", get(export_timetable))
}

fn err_resp(status: StatusCode, msg: impl Into<String>) -> Response {
    (status, Json(json!({ "error": msg.into() }))).into_response()
}

fn db_err(e: impl std::fmt::Display) -> Response {
    err_resp(StatusCode::INTERNAL_SERVER_ERROR, e.to_string())
}

async fn health() -> Json<Value> {
    Json(json!({ "status": "ok", "engine": "rust" }))
}

async fn bootstrap() -> Response {
    let conn = match get_connection() {
        Ok(c) => c,
        Err(e) => return db_err(e),
    };

    let courses: Vec<Course> = conn
        .prepare("SELECT id, code, name, duration_years, shifts FROM courses ORDER BY id")
        .and_then(|mut s| {
            s.query_map([], |r| {
                Ok(Course {
                    id: r.get(0)?,
                    code: r.get(1)?,
                    name: r.get(2)?,
                    duration_years: r.get(3)?,
                    shifts: r.get(4)?,
                })
            })
            .map(|rows| rows.filter_map(|r| r.ok()).collect())
        })
        .unwrap_or_default();

    let rooms: Vec<Room> = conn
        .prepare("SELECT id, room_code, building, floor, room_type, capacity, status FROM rooms ORDER BY room_code")
        .and_then(|mut s| {
            s.query_map([], |r| {
                Ok(Room {
                    id: r.get(0)?,
                    room_code: r.get(1)?,
                    building: r.get(2)?,
                    floor: r.get(3)?,
                    room_type: r.get(4)?,
                    capacity: r.get(5)?,
                    status: r.get(6)?,
                })
            })
            .map(|rows| rows.filter_map(|r| r.ok()).collect())
        })
        .unwrap_or_default();

    let faculty: Vec<Faculty> = conn
        .prepare("SELECT id, faculty_code, full_name, department, max_lectures_per_day FROM faculty ORDER BY full_name")
        .and_then(|mut s| {
            s.query_map([], |r| {
                Ok(Faculty {
                    id: r.get(0)?,
                    faculty_code: r.get(1)?,
                    full_name: r.get(2)?,
                    department: r.get(3)?,
                    max_lectures_per_day: r.get(4)?,
                })
            })
            .map(|rows| rows.filter_map(|r| r.ok()).collect())
        })
        .unwrap_or_default();

    let sections: Vec<Section> = conn
        .prepare(
            "SELECT s.id, s.course_id, c.code, c.name, s.year_number, s.shift, s.section_code,
                    s.capacity, s.primary_room_id, r.room_code
             FROM sections s
             JOIN courses c ON c.id = s.course_id
             LEFT JOIN rooms r ON r.id = s.primary_room_id
             ORDER BY c.id, s.year_number, s.shift DESC, s.section_code",
        )
        .and_then(|mut s| {
            s.query_map([], |r| {
                Ok(Section {
                    id: r.get(0)?,
                    course_id: r.get(1)?,
                    course_code: r.get(2)?,
                    course_name: r.get(3)?,
                    year_number: r.get(4)?,
                    shift: r.get(5)?,
                    section_code: r.get(6)?,
                    capacity: r.get(7)?,
                    primary_room_id: r.get(8)?,
                    primary_room_code: r.get(9)?,
                })
            })
            .map(|rows| rows.filter_map(|r| r.ok()).collect())
        })
        .unwrap_or_default();

    let subjects: Vec<Subject> = conn
        .prepare(
            "SELECT sub.id, sub.course_id, c.code, sub.year_number, sub.subject_code, sub.subject_name,
                    sub.requires_lab, sub.credits, sub.lectures_per_week, sub.faculty_id, f.full_name
             FROM subjects sub
             JOIN courses c ON c.id = sub.course_id
             LEFT JOIN faculty f ON f.id = sub.faculty_id
             ORDER BY c.id, sub.year_number, sub.subject_code",
        )
        .and_then(|mut s| {
            s.query_map([], |r| {
                let credits: i64 = r.get(7)?;
                Ok(Subject {
                    id: r.get(0)?,
                    course_id: r.get(1)?,
                    course_code: r.get(2)?,
                    year_number: r.get(3)?,
                    subject_code: r.get(4)?,
                    subject_name: r.get(5)?,
                    requires_lab: r.get(6)?,
                    credits,
                    target_classes: target_classes_for_credits(credits),
                    lectures_per_week: r.get(8)?,
                    faculty_id: r.get(9)?,
                    faculty_name: r.get(10)?,
                })
            })
            .map(|rows| rows.filter_map(|r| r.ok()).collect())
        })
        .unwrap_or_default();

    let teacher_subjects: Vec<TeacherSubject> = conn
        .prepare(
            "SELECT ts.id, ts.faculty_id, ts.subject_id, f.full_name, f.faculty_code,
                    sub.subject_code, sub.subject_name, c.code, sub.year_number
             FROM teacher_subjects ts
             JOIN faculty f ON f.id = ts.faculty_id
             JOIN subjects sub ON sub.id = ts.subject_id
             JOIN courses c ON c.id = sub.course_id
             ORDER BY f.full_name, c.code, sub.year_number, sub.subject_code",
        )
        .and_then(|mut s| {
            s.query_map([], |r| {
                Ok(TeacherSubject {
                    id: r.get(0)?,
                    faculty_id: r.get(1)?,
                    subject_id: r.get(2)?,
                    faculty_name: r.get(3)?,
                    faculty_code: r.get(4)?,
                    subject_code: r.get(5)?,
                    subject_name: r.get(6)?,
                    course_code: r.get(7)?,
                    year_number: r.get(8)?,
                })
            })
            .map(|rows| rows.filter_map(|r| r.ok()).collect())
        })
        .unwrap_or_default();

    let teacher_availability: Vec<TeacherAvailability> = conn
        .prepare(
            "SELECT ta.id, ta.faculty_id, f.full_name, ta.start_date, ta.end_date, ta.shift, ta.reason
             FROM teacher_availability ta
             JOIN faculty f ON f.id = ta.faculty_id
             ORDER BY ta.start_date DESC",
        )
        .and_then(|mut s| {
            s.query_map([], |r| {
                Ok(TeacherAvailability {
                    id: r.get(0)?,
                    faculty_id: r.get(1)?,
                    faculty_name: r.get(2)?,
                    start_date: r.get(3)?,
                    end_date: r.get(4)?,
                    shift: r.get(5)?,
                    reason: r.get(6)?,
                })
            })
            .map(|rows| rows.filter_map(|r| r.ok()).collect())
        })
        .unwrap_or_default();

    let academic_events: Vec<AcademicEvent> = conn
        .prepare("SELECT id, event_type, title, start_date, end_date FROM academic_events ORDER BY start_date")
        .and_then(|mut s| {
            s.query_map([], |r| {
                Ok(AcademicEvent {
                    id: r.get(0)?,
                    event_type: r.get(1)?,
                    title: r.get(2)?,
                    start_date: r.get(3)?,
                    end_date: r.get(4)?,
                })
            })
            .map(|rows| rows.filter_map(|r| r.ok()).collect())
        })
        .unwrap_or_default();

    let slots = json!({
        "MORNING": compute_shift_slots("MORNING", None),
        "AFTERNOON": compute_shift_slots("AFTERNOON", None),
    });

    Json(json!({
        "courses": courses,
        "rooms": rooms,
        "faculty": faculty,
        "sections": sections,
        "subjects": subjects,
        "teacher_subjects": teacher_subjects,
        "teacher_availability": teacher_availability,
        "academic_events": academic_events,
        "weekdays": WEEKDAYS,
        "slots": slots,
    }))
    .into_response()
}

#[derive(Deserialize)]
struct PrimaryRoomPayload {
    room_id: Option<i64>,
}

async fn set_primary_room(
    Path(section_id): Path<i64>,
    Json(payload): Json<PrimaryRoomPayload>,
) -> Response {
    let conn = match get_connection() {
        Ok(c) => c,
        Err(e) => return db_err(e),
    };
    if let Err(e) = conn.execute(
        "UPDATE sections SET primary_room_id = ?1 WHERE id = ?2",
        params![payload.room_id, section_id],
    ) {
        return db_err(e);
    }
    Json(json!({ "ok": true })).into_response()
}

async fn auto_assign_primary_rooms() -> Response {
    let conn = match get_connection() {
        Ok(c) => c,
        Err(e) => return db_err(e),
    };

    let classrooms: Vec<i64> = conn
        .prepare("SELECT id FROM rooms WHERE status = 'ACTIVE' AND room_type = 'CLASSROOM' ORDER BY room_code")
        .and_then(|mut s| {
            s.query_map([], |r| r.get(0))
                .map(|rows| rows.filter_map(|r| r.ok()).collect())
        })
        .unwrap_or_default();

    if classrooms.is_empty() {
        return err_resp(StatusCode::BAD_REQUEST, "No active CLASSROOM rooms available.");
    }

    let sections: Vec<(i64, String)> = conn
        .prepare("SELECT id, shift FROM sections ORDER BY course_id, year_number, shift DESC, section_code")
        .and_then(|mut s| {
            s.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))
                .map(|rows| rows.filter_map(|r| r.ok()).collect())
        })
        .unwrap_or_default();

    let mut shift_idx: HashMap<String, usize> = HashMap::new();
    let mut updated = 0usize;
    for (sid, shift) in sections {
        let idx = shift_idx.entry(shift).or_insert(0);
        let rid = classrooms[*idx % classrooms.len()];
        *idx += 1;
        if conn
            .execute("UPDATE sections SET primary_room_id = ?1 WHERE id = ?2", params![rid, sid])
            .is_ok()
        {
            updated += 1;
        }
    }

    Json(json!({ "ok": true, "updated_sections": updated })).into_response()
}

#[derive(Deserialize)]
struct TimetableQuery {
    course_id: Option<i64>,
    section_id: Option<i64>,
    faculty_id: Option<i64>,
    room_id: Option<i64>,
    allocation_category: Option<String>,
}

fn query_timetable(conn: &rusqlite::Connection, q: &TimetableQuery) -> Vec<TimetableEntry> {
    let mut sql = String::from(
        "SELECT te.id, te.allocation_category, te.section_id, s.course_id, c.code, c.name,
                s.year_number, s.section_code, te.day_of_week, te.shift, te.slot_index,
                te.start_time, te.end_time, te.subject_id, sub.subject_code, sub.subject_name,
                sub.requires_lab, sub.credits, te.faculty_id, f.faculty_code, f.full_name,
                te.room_id, r.room_code, r.room_type, r.building, r.floor,
                te.custom_title, te.assignment_mode, te.validity_type,
                te.effective_from, te.effective_to, te.reason
         FROM timetable_entries te
         LEFT JOIN sections s ON s.id = te.section_id
         LEFT JOIN courses c ON c.id = s.course_id
         LEFT JOIN subjects sub ON sub.id = te.subject_id
         LEFT JOIN faculty f ON f.id = te.faculty_id
         JOIN rooms r ON r.id = te.room_id
         WHERE 1=1",
    );

    if let Some(cid) = q.course_id {
        sql.push_str(&format!(" AND s.course_id = {cid}"));
    }
    if let Some(sid) = q.section_id {
        sql.push_str(&format!(" AND te.section_id = {sid}"));
    }
    if let Some(fid) = q.faculty_id {
        sql.push_str(&format!(" AND te.faculty_id = {fid}"));
    }
    if let Some(rid) = q.room_id {
        sql.push_str(&format!(" AND te.room_id = {rid}"));
    }
    if let Some(cat) = &q.allocation_category {
        let clean = cat.replace('\'', "");
        sql.push_str(&format!(" AND te.allocation_category = '{clean}'"));
    }

    sql.push_str(" ORDER BY te.day_of_week, te.start_time, te.slot_index");

    conn.prepare(&sql)
        .and_then(|mut stmt| {
            stmt.query_map([], |r| {
                Ok(TimetableEntry {
                    id: r.get(0)?,
                    allocation_category: r.get(1)?,
                    section_id: r.get(2)?,
                    course_id: r.get(3)?,
                    course_code: r.get(4)?,
                    course_name: r.get(5)?,
                    year_number: r.get(6)?,
                    section_code: r.get(7)?,
                    day_of_week: r.get(8)?,
                    shift: r.get(9)?,
                    slot_index: r.get(10)?,
                    start_time: r.get(11)?,
                    end_time: r.get(12)?,
                    subject_id: r.get(13)?,
                    subject_code: r.get(14)?,
                    subject_name: r.get(15)?,
                    requires_lab: r.get(16)?,
                    credits: r.get(17)?,
                    faculty_id: r.get(18)?,
                    faculty_code: r.get(19)?,
                    faculty_name: r.get(20)?,
                    room_id: r.get(21)?,
                    room_code: r.get(22)?,
                    room_type: r.get(23)?,
                    building: r.get(24)?,
                    floor: r.get(25)?,
                    custom_title: r.get(26)?,
                    assignment_mode: r.get(27)?,
                    validity_type: r.get(28)?,
                    effective_from: r.get(29)?,
                    effective_to: r.get(30)?,
                    reason: r.get(31)?,
                })
            })
            .map(|rows| rows.filter_map(|r| r.ok()).collect())
        })
        .unwrap_or_default()
}

async fn list_timetable(Query(q): Query<TimetableQuery>) -> Response {
    let conn = match get_connection() {
        Ok(c) => c,
        Err(e) => return db_err(e),
    };
    let entries = query_timetable(&conn, &q);
    Json(json!({ "entries": entries })).into_response()
}

#[derive(Deserialize)]
struct ManualPayload {
    #[serde(default = "default_cat")]
    allocation_category: String,
    section_id: Option<i64>,
    day_of_week: String,
    #[serde(default = "default_shift")]
    shift: String,
    #[serde(default = "default_slot")]
    slot_index: i64,
    start_time: Option<String>,
    end_time: Option<String>,
    subject_id: Option<i64>,
    faculty_id: Option<i64>,
    room_id: i64,
    #[serde(default)]
    custom_title: String,
    #[serde(default = "default_val")]
    validity_type: String,
    effective_from: Option<String>,
    effective_to: Option<String>,
    #[serde(default)]
    reason: String,
}

fn default_cat() -> String { "COURSE".to_string() }
fn default_shift() -> String { "MORNING".to_string() }
fn default_slot() -> i64 { 1 }
fn default_val() -> String { "LIFETIME".to_string() }

async fn create_manual_entry(Json(p): Json<ManualPayload>) -> Response {
    let is_club = p.allocation_category == "CLUB_EXTRACURRICULAR";
    if !is_club && p.reason.trim().is_empty() {
        return err_resp(StatusCode::BAD_REQUEST, "A reason is required for manual allotment.");
    }
    if is_club && p.custom_title.trim().is_empty() {
        return err_resp(StatusCode::BAD_REQUEST, "Event / Society title is required for Co-Curricular booking.");
    }

    let conn = match get_connection() {
        Ok(c) => c,
        Err(e) => return db_err(e),
    };

    let check = SlotCheckInput {
        section_id: p.section_id,
        day_of_week: &p.day_of_week,
        shift: &p.shift,
        slot_index: p.slot_index,
        room_id: p.room_id,
        faculty_id: p.faculty_id,
        subject_id: p.subject_id,
        start_time: p.start_time.as_deref(),
        end_time: p.end_time.as_deref(),
        allocation_category: &p.allocation_category,
        validity_type: &p.validity_type,
        effective_from: p.effective_from.as_deref(),
        effective_to: p.effective_to.as_deref(),
        exclude_entry_id: None,
        skip_calendar_block: false,
    };

    match check_slot_conflict(&conn, &check) {
        Ok(conflicts) if !conflicts.is_empty() => {
            return (
                StatusCode::CONFLICT,
                Json(json!({ "error": conflicts[0], "conflicts": conflicts })),
            )
                .into_response();
        }
        Err(e) => return err_resp(StatusCode::BAD_REQUEST, e),
        Ok(_) => {}
    }

    let (st, et) = match (&p.start_time, &p.end_time) {
        (Some(s), Some(e)) if !s.is_empty() && !e.is_empty() => (s.clone(), e.clone()),
        _ => {
            let slots = compute_shift_slots(&p.shift, None);
            let slot_info = slots.into_iter().find(|s| s.slot_index == p.slot_index).unwrap();
            (slot_info.start_time, slot_info.end_time)
        }
    };

    let mode = if is_club { "CO_CURRICULAR" } else { "MANUAL" };
    if let Err(e) = conn.execute(
        "INSERT INTO timetable_entries
         (allocation_category, section_id, day_of_week, shift, slot_index,
          start_time, end_time, subject_id, faculty_id, room_id, custom_title,
          assignment_mode, validity_type, effective_from, effective_to, reason)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16)",
        params![
            p.allocation_category,
            p.section_id,
            p.day_of_week,
            p.shift,
            p.slot_index,
            st,
            et,
            p.subject_id,
            p.faculty_id,
            p.room_id,
            p.custom_title.trim(),
            mode,
            p.validity_type,
            p.effective_from,
            p.effective_to,
            p.reason.trim()
        ],
    ) {
        return db_err(e);
    }

    Json(json!({ "ok": true, "id": conn.last_insert_rowid() })).into_response()
}

async fn delete_timetable_entry(Path(entry_id): Path<i64>) -> Response {
    let conn = match get_connection() {
        Ok(c) => c,
        Err(e) => return db_err(e),
    };
    if let Err(e) = conn.execute("DELETE FROM timetable_entries WHERE id = ?1", [entry_id]) {
        return db_err(e);
    }
    Json(json!({ "ok": true })).into_response()
}

#[derive(Deserialize)]
struct ClearPayload {
    section_id: Option<i64>,
    #[serde(default)]
    section_ids: Vec<i64>,
    #[serde(default)]
    keep_manual: bool,
    mode: Option<String>,
}

async fn clear_timetable(Json(p): Json<ClearPayload>) -> Response {
    let conn = match get_connection() {
        Ok(c) => c,
        Err(e) => return db_err(e),
    };

    let only_auto = p.keep_manual || p.mode.as_deref() == Some("AUTO");

    let mut targets = p.section_ids.clone();
    if let Some(sid) = p.section_id {
        if !targets.contains(&sid) {
            targets.push(sid);
        }
    }

    let mut deleted = 0usize;
    if targets.is_empty() {
        let sql = if only_auto {
            "DELETE FROM timetable_entries WHERE assignment_mode != 'MANUAL'"
        } else {
            "DELETE FROM timetable_entries"
        };
        deleted = conn.execute(sql, []).unwrap_or(0);
    } else {
        for sid in targets {
            let sql = if only_auto {
                "DELETE FROM timetable_entries WHERE section_id = ?1 AND assignment_mode != 'MANUAL'"
            } else {
                "DELETE FROM timetable_entries WHERE section_id = ?1"
            };
            deleted += conn.execute(sql, [sid]).unwrap_or(0);
        }
    }

    Json(json!({ "ok": true, "deleted": deleted, "deleted_count": deleted })).into_response()
}

async fn automate_timetable(Json(p): Json<AutomateRequest>) -> Response {
    let mut conn = match get_connection() {
        Ok(c) => c,
        Err(e) => return db_err(e),
    };
    match run_smart_automation(&mut conn, &p) {
        Ok(res) => Json(json!({ "ok": true, "result": res })).into_response(),
        Err(e) => err_resp(StatusCode::BAD_REQUEST, e),
    }
}

#[derive(Deserialize)]
struct RoomAvailQuery {
    day: Option<String>,
    day_of_week: Option<String>,
    shift: Option<String>,
    slot_index: Option<i64>,
    start_time: Option<String>,
    end_time: Option<String>,
    target_date: Option<String>,
}

async fn room_availability(Query(q): Query<RoomAvailQuery>) -> Response {
    let conn = match get_connection() {
        Ok(c) => c,
        Err(e) => return db_err(e),
    };
    let day = q.day_of_week.or(q.day).unwrap_or_else(|| "Monday".to_string());
    let shift = q.shift.unwrap_or_else(|| "MORNING".to_string());
    let slot_idx = q.slot_index.unwrap_or(1);

    let (st, et) = match (q.start_time, q.end_time) {
        (Some(s), Some(e)) if !s.is_empty() && !e.is_empty() => (s, e),
        _ => {
            let slots = compute_shift_slots(&shift, None);
            let si = slots.into_iter().find(|s| s.slot_index == slot_idx).unwrap();
            (si.start_time, si.end_time)
        }
    };

    let rooms: Vec<Room> = conn
        .prepare("SELECT id, room_code, building, floor, room_type, capacity, status FROM rooms ORDER BY room_code")
        .and_then(|mut s| {
            s.query_map([], |r| {
                Ok(Room {
                    id: r.get(0)?,
                    room_code: r.get(1)?,
                    building: r.get(2)?,
                    floor: r.get(3)?,
                    room_type: r.get(4)?,
                    capacity: r.get(5)?,
                    status: r.get(6)?,
                })
            })
            .map(|rows| rows.filter_map(|r| r.ok()).collect())
        })
        .unwrap_or_default();

    let (ov_t, ov_d) = match q.target_date.as_deref() {
        Some(td) if !td.is_empty() => ("DATED", td.to_string()),
        _ => ("LIFETIME", "9999-12-31".to_string()),
    };

    let mut out = Vec::with_capacity(rooms.len());
    for rm in rooms {
        let booking: Option<(String, String, String, Option<String>, Option<String>, Option<i64>, Option<String>, String, String)> = conn
            .query_row(
                "SELECT te.allocation_category, te.custom_title, COALESCE(sub.subject_name, ''),
                        sub.subject_code, c.code, s.year_number, s.section_code, te.start_time, te.end_time
                 FROM timetable_entries te
                 LEFT JOIN subjects sub ON sub.id = te.subject_id
                 LEFT JOIN sections s ON s.id = te.section_id
                 LEFT JOIN courses c ON c.id = s.course_id
                 WHERE te.room_id = ?1 AND te.day_of_week = ?2 AND te.start_time < ?3 AND ?4 < te.end_time
                   AND (?5 = 'LIFETIME' OR te.validity_type = 'LIFETIME' OR (te.effective_from <= ?6 AND ?6 <= te.effective_to))
                 LIMIT 1",
                params![rm.id, day, et, st, ov_t, ov_d],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?, r.get(6)?, r.get(7)?, r.get(8)?)),
            )
            .optional()
            .unwrap_or(None);

        let availability = if rm.status != "ACTIVE" {
            "MAINTENANCE"
        } else if booking.is_some() {
            "BOOKED"
        } else {
            "FREE"
        };
        let is_available = availability == "FREE";
        let booking_json = booking.as_ref().map(|(cat, title, sub, scode, cc, yr, sc, bst, bet)| {
            json!({
                "allocation_category": cat,
                "custom_title": title,
                "subject_name": sub,
                "subject_code": scode,
                "course_code": cc,
                "year_number": yr,
                "section_code": sc,
                "start_time": bst,
                "end_time": bet,
            })
        });
        let booked_by = booking.map(|(cat, title, sub, _, _, _, _, _, _)| {
            if cat == "CLUB_EXTRACURRICULAR" { title } else { sub }
        });

        out.push(json!({
            "id": rm.id,
            "room_code": rm.room_code,
            "building": rm.building,
            "floor": rm.floor,
            "room_type": rm.room_type,
            "capacity": rm.capacity,
            "status": rm.status,
            "availability": availability,
            "available": is_available,
            "booking": booking_json,
            "booked_by": booked_by,
        }));
    }

    Json(json!({ "rooms": out })).into_response()
}

#[derive(Deserialize)]
struct CreateRoomPayload {
    room_code: String,
    building: String,
    floor: String,
    room_type: String,
    capacity: i64,
}

async fn create_room(Json(p): Json<CreateRoomPayload>) -> Response {
    let conn = match get_connection() {
        Ok(c) => c,
        Err(e) => return db_err(e),
    };
    if let Err(e) = conn.execute(
        "INSERT INTO rooms (room_code, building, floor, room_type, capacity, status) VALUES (?1, ?2, ?3, ?4, ?5, 'ACTIVE')",
        params![p.room_code.trim(), p.building.trim(), p.floor.trim(), p.room_type, p.capacity],
    ) {
        return db_err(e);
    }
    Json(json!({ "ok": true, "id": conn.last_insert_rowid() })).into_response()
}

#[derive(Deserialize)]
struct UpdateRoomPayload {
    status: Option<String>,
    room_type: Option<String>,
    capacity: Option<i64>,
}

async fn update_room(Path(room_id): Path<i64>, Json(p): Json<UpdateRoomPayload>) -> Response {
    let conn = match get_connection() {
        Ok(c) => c,
        Err(e) => return db_err(e),
    };
    if let Some(st) = p.status {
        let _ = conn.execute("UPDATE rooms SET status = ?1 WHERE id = ?2", params![st, room_id]);
    }
    if let Some(rt) = p.room_type {
        let _ = conn.execute("UPDATE rooms SET room_type = ?1 WHERE id = ?2", params![rt, room_id]);
    }
    if let Some(cap) = p.capacity {
        let _ = conn.execute("UPDATE rooms SET capacity = ?1 WHERE id = ?2", params![cap, room_id]);
    }
    Json(json!({ "ok": true })).into_response()
}

async fn delete_room(Path(room_id): Path<i64>) -> Response {
    let conn = match get_connection() {
        Ok(c) => c,
        Err(e) => return db_err(e),
    };
    if let Err(e) = conn.execute("DELETE FROM rooms WHERE id = ?1", [room_id]) {
        return db_err(e);
    }
    Json(json!({ "ok": true })).into_response()
}

#[derive(Deserialize)]
struct CreateSubjectPayload {
    course_id: i64,
    year_number: i64,
    subject_code: String,
    subject_name: String,
    #[serde(default)]
    requires_lab: i64,
    #[serde(default = "default_credits")]
    credits: i64,
    #[serde(default = "default_lpw")]
    lectures_per_week: i64,
    faculty_id: Option<i64>,
}

fn default_credits() -> i64 { 3 }
fn default_lpw() -> i64 { 4 }

async fn create_subject(Json(p): Json<CreateSubjectPayload>) -> Response {
    let conn = match get_connection() {
        Ok(c) => c,
        Err(e) => return db_err(e),
    };
    if let Err(e) = conn.execute(
        "INSERT INTO subjects (course_id, year_number, subject_code, subject_name, requires_lab, credits, lectures_per_week, faculty_id)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
        params![
            p.course_id,
            p.year_number,
            p.subject_code.trim(),
            p.subject_name.trim(),
            p.requires_lab,
            p.credits.clamp(1, 4),
            p.lectures_per_week,
            p.faculty_id
        ],
    ) {
        return db_err(e);
    }
    let sub_id = conn.last_insert_rowid();
    if let Some(fid) = p.faculty_id {
        let _ = conn.execute(
            "INSERT OR IGNORE INTO teacher_subjects (faculty_id, subject_id) VALUES (?1, ?2)",
            params![fid, sub_id],
        );
    }
    Json(json!({ "ok": true, "id": sub_id })).into_response()
}

async fn delete_subject(Path(subject_id): Path<i64>) -> Response {
    let conn = match get_connection() {
        Ok(c) => c,
        Err(e) => return db_err(e),
    };
    let _ = conn.execute("DELETE FROM subjects WHERE id = ?1", [subject_id]);
    Json(json!({ "ok": true })).into_response()
}

#[derive(Deserialize)]
struct CreateFacultyPayload {
    faculty_code: String,
    full_name: String,
    #[serde(default = "default_dept")]
    department: String,
    #[serde(default = "default_max_lec")]
    max_lectures_per_day: i64,
}
fn default_dept() -> String { "General".to_string() }
fn default_max_lec() -> i64 { 4 }

async fn create_faculty(Json(p): Json<CreateFacultyPayload>) -> Response {
    let conn = match get_connection() {
        Ok(c) => c,
        Err(e) => return db_err(e),
    };
    if let Err(e) = conn.execute(
        "INSERT INTO faculty (faculty_code, full_name, department, max_lectures_per_day) VALUES (?1, ?2, ?3, ?4)",
        params![p.faculty_code.trim(), p.full_name.trim(), p.department.trim(), p.max_lectures_per_day],
    ) {
        return db_err(e);
    }
    Json(json!({ "ok": true, "id": conn.last_insert_rowid() })).into_response()
}

#[derive(Deserialize)]
struct TeacherSubjectPayload {
    faculty_id: i64,
    subject_id: i64,
}

async fn create_teacher_subject(Json(p): Json<TeacherSubjectPayload>) -> Response {
    let conn = match get_connection() {
        Ok(c) => c,
        Err(e) => return db_err(e),
    };
    if let Err(e) = conn.execute(
        "INSERT OR IGNORE INTO teacher_subjects (faculty_id, subject_id) VALUES (?1, ?2)",
        params![p.faculty_id, p.subject_id],
    ) {
        return db_err(e);
    }
    Json(json!({ "ok": true })).into_response()
}

async fn delete_teacher_subject(Path(qual_id): Path<i64>) -> Response {
    let conn = match get_connection() {
        Ok(c) => c,
        Err(e) => return db_err(e),
    };
    let _ = conn.execute("DELETE FROM teacher_subjects WHERE id = ?1", [qual_id]);
    Json(json!({ "ok": true })).into_response()
}

#[derive(Deserialize)]
struct TeacherAvailPayload {
    faculty_id: i64,
    start_date: String,
    end_date: String,
    #[serde(default = "default_all")]
    shift: String,
    #[serde(default)]
    reason: String,
}
fn default_all() -> String { "ALL".to_string() }

async fn create_teacher_availability(Json(p): Json<TeacherAvailPayload>) -> Response {
    let conn = match get_connection() {
        Ok(c) => c,
        Err(e) => return db_err(e),
    };
    if let Err(e) = conn.execute(
        "INSERT INTO teacher_availability (faculty_id, start_date, end_date, shift, reason) VALUES (?1, ?2, ?3, ?4, ?5)",
        params![p.faculty_id, p.start_date, p.end_date, p.shift, p.reason],
    ) {
        return db_err(e);
    }
    Json(json!({ "ok": true })).into_response()
}

async fn delete_teacher_availability(Path(avail_id): Path<i64>) -> Response {
    let conn = match get_connection() {
        Ok(c) => c,
        Err(e) => return db_err(e),
    };
    let _ = conn.execute("DELETE FROM teacher_availability WHERE id = ?1", [avail_id]);
    Json(json!({ "ok": true })).into_response()
}

#[derive(Deserialize)]
struct AcademicEventPayload {
    event_type: String,
    title: String,
    start_date: String,
    end_date: String,
}

async fn create_academic_event(Json(p): Json<AcademicEventPayload>) -> Response {
    let conn = match get_connection() {
        Ok(c) => c,
        Err(e) => return db_err(e),
    };
    if let Err(e) = conn.execute(
        "INSERT INTO academic_events (event_type, title, start_date, end_date) VALUES (?1, ?2, ?3, ?4)",
        params![p.event_type, p.title.trim(), p.start_date, p.end_date],
    ) {
        return db_err(e);
    }
    Json(json!({ "ok": true })).into_response()
}

async fn delete_academic_event(Path(event_id): Path<i64>) -> Response {
    let conn = match get_connection() {
        Ok(c) => c,
        Err(e) => return db_err(e),
    };
    let _ = conn.execute("DELETE FROM academic_events WHERE id = ?1", [event_id]);
    Json(json!({ "ok": true })).into_response()
}

#[derive(Deserialize)]
struct StudentQuery {
    section_id: Option<i64>,
}

async fn list_students(Query(q): Query<StudentQuery>) -> Response {
    let conn = match get_connection() {
        Ok(c) => c,
        Err(e) => return db_err(e),
    };
    let mut sql = String::from(
        "SELECT st.id, st.erp_id, st.full_name, st.section_id, st.roll_no,
                c.code, s.year_number, s.shift, s.section_code
         FROM students st
         JOIN sections s ON s.id = st.section_id
         JOIN courses c ON c.id = s.course_id",
    );
    if let Some(sid) = q.section_id {
        sql.push_str(&format!(" WHERE st.section_id = {sid}"));
    }
    sql.push_str(" ORDER BY st.section_id, st.roll_no LIMIT 500");

    let students: Vec<Student> = conn
        .prepare(&sql)
        .and_then(|mut s| {
            s.query_map([], |r| {
                Ok(Student {
                    id: r.get(0)?,
                    erp_id: r.get(1)?,
                    full_name: r.get(2)?,
                    section_id: r.get(3)?,
                    roll_no: r.get(4)?,
                    course_code: r.get(5)?,
                    year_number: r.get(6)?,
                    shift: r.get(7)?,
                    section_code: r.get(8)?,
                })
            })
            .map(|rows| rows.filter_map(|r| r.ok()).collect())
        })
        .unwrap_or_default();

    Json(json!({ "students": students })).into_response()
}

async fn teacher_portal(Path(faculty_id): Path<i64>) -> Response {
    let conn = match get_connection() {
        Ok(c) => c,
        Err(e) => return db_err(e),
    };
    let fac: Option<Faculty> = conn
        .query_row(
            "SELECT id, faculty_code, full_name, department, max_lectures_per_day FROM faculty WHERE id = ?1",
            [faculty_id],
            |r| {
                Ok(Faculty {
                    id: r.get(0)?,
                    faculty_code: r.get(1)?,
                    full_name: r.get(2)?,
                    department: r.get(3)?,
                    max_lectures_per_day: r.get(4)?,
                })
            },
        )
        .optional()
        .unwrap_or(None);

    let fac = match fac {
        Some(f) => f,
        None => return err_resp(StatusCode::NOT_FOUND, "Faculty not found"),
    };

    let qualifications: Vec<TeacherSubject> = conn
        .prepare(
            "SELECT ts.id, ts.faculty_id, ts.subject_id, f.full_name, f.faculty_code,
                    sub.subject_code, sub.subject_name, c.code, sub.year_number
             FROM teacher_subjects ts
             JOIN faculty f ON f.id = ts.faculty_id
             JOIN subjects sub ON sub.id = ts.subject_id
             JOIN courses c ON c.id = sub.course_id
             WHERE ts.faculty_id = ?1",
        )
        .and_then(|mut s| {
            s.query_map([faculty_id], |r| {
                Ok(TeacherSubject {
                    id: r.get(0)?,
                    faculty_id: r.get(1)?,
                    subject_id: r.get(2)?,
                    faculty_name: r.get(3)?,
                    faculty_code: r.get(4)?,
                    subject_code: r.get(5)?,
                    subject_name: r.get(6)?,
                    course_code: r.get(7)?,
                    year_number: r.get(8)?,
                })
            })
            .map(|rows| rows.filter_map(|r| r.ok()).collect())
        })
        .unwrap_or_default();

    let availability: Vec<TeacherAvailability> = conn
        .prepare(
            "SELECT ta.id, ta.faculty_id, f.full_name, ta.start_date, ta.end_date, ta.shift, ta.reason
             FROM teacher_availability ta
             JOIN faculty f ON f.id = ta.faculty_id
             WHERE ta.faculty_id = ?1 ORDER BY ta.start_date DESC",
        )
        .and_then(|mut s| {
            s.query_map([faculty_id], |r| {
                Ok(TeacherAvailability {
                    id: r.get(0)?,
                    faculty_id: r.get(1)?,
                    faculty_name: r.get(2)?,
                    start_date: r.get(3)?,
                    end_date: r.get(4)?,
                    shift: r.get(5)?,
                    reason: r.get(6)?,
                })
            })
            .map(|rows| rows.filter_map(|r| r.ok()).collect())
        })
        .unwrap_or_default();

    let entries = query_timetable(
        &conn,
        &TimetableQuery {
            course_id: None,
            section_id: None,
            faculty_id: Some(faculty_id),
            room_id: None,
            allocation_category: None,
        },
    );
    Json(json!({
        "faculty": fac,
        "qualifications": qualifications,
        "availability": availability,
        "entries": entries
    }))
    .into_response()
}

async fn student_portal(Path(student_id): Path<i64>) -> Response {
    let conn = match get_connection() {
        Ok(c) => c,
        Err(e) => return db_err(e),
    };
    let st_row: Option<(i64, String, String, i64, i64, String, i64, String, String, Option<String>)> = conn
        .query_row(
            "SELECT st.id, st.erp_id, st.full_name, st.section_id, st.roll_no,
                    c.code, s.year_number, s.shift, s.section_code, r.room_code
             FROM students st
             JOIN sections s ON s.id = st.section_id
             JOIN courses c ON c.id = s.course_id
             LEFT JOIN rooms r ON r.id = s.primary_room_id
             WHERE st.id = ?1",
            [student_id],
            |r| {
                Ok((
                    r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?,
                    r.get(5)?, r.get(6)?, r.get(7)?, r.get(8)?, r.get(9)?,
                ))
            },
        )
        .optional()
        .unwrap_or(None);

    let st = match st_row {
        Some(r) => r,
        None => return err_resp(StatusCode::NOT_FOUND, "Student not found"),
    };

    let classmates: Vec<Student> = conn
        .prepare(
            "SELECT st.id, st.erp_id, st.full_name, st.section_id, st.roll_no,
                    c.code, s.year_number, s.shift, s.section_code
             FROM students st
             JOIN sections s ON s.id = st.section_id
             JOIN courses c ON c.id = s.course_id
             WHERE st.section_id = ?1 ORDER BY st.roll_no",
        )
        .and_then(|mut s| {
            s.query_map([st.3], |r| {
                Ok(Student {
                    id: r.get(0)?,
                    erp_id: r.get(1)?,
                    full_name: r.get(2)?,
                    section_id: r.get(3)?,
                    roll_no: r.get(4)?,
                    course_code: r.get(5)?,
                    year_number: r.get(6)?,
                    shift: r.get(7)?,
                    section_code: r.get(8)?,
                })
            })
            .map(|rows| rows.filter_map(|r| r.ok()).collect())
        })
        .unwrap_or_default();

    let entries = query_timetable(
        &conn,
        &TimetableQuery {
            course_id: None,
            section_id: Some(st.3),
            faculty_id: None,
            room_id: None,
            allocation_category: None,
        },
    );

    Json(json!({
        "student": {
            "id": st.0,
            "erp_id": st.1,
            "full_name": st.2,
            "section_id": st.3,
            "roll_no": st.4,
            "course_code": st.5,
            "year_number": st.6,
            "shift": st.7,
            "section_code": st.8,
            "primary_room_code": st.9,
        },
        "classmates": classmates,
        "entries": entries
    }))
    .into_response()
}

async fn export_timetable() -> Response {
    let conn = match get_connection() {
        Ok(c) => c,
        Err(e) => return db_err(e),
    };
    let entries = query_timetable(
        &conn,
        &TimetableQuery {
            course_id: None,
            section_id: None,
            faculty_id: None,
            room_id: None,
            allocation_category: None,
        },
    );
    Json(json!({ "count": entries.len(), "timetable": entries })).into_response()
}
