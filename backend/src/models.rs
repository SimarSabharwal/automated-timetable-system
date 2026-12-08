use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Course {
    pub id: i64,
    pub code: String,
    pub name: String,
    pub duration_years: i64,
    pub shifts: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Room {
    pub id: i64,
    pub room_code: String,
    pub building: String,
    pub floor: String,
    pub room_type: String,
    pub capacity: i64,
    pub status: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Faculty {
    pub id: i64,
    pub faculty_code: String,
    pub full_name: String,
    pub department: String,
    pub max_lectures_per_day: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Section {
    pub id: i64,
    pub course_id: i64,
    pub course_code: Option<String>,
    pub course_name: Option<String>,
    pub year_number: i64,
    pub shift: String,
    pub section_code: String,
    pub capacity: i64,
    pub primary_room_id: Option<i64>,
    pub primary_room_code: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Subject {
    pub id: i64,
    pub course_id: i64,
    pub course_code: Option<String>,
    pub year_number: i64,
    pub subject_code: String,
    pub subject_name: String,
    pub requires_lab: i64,
    pub credits: i64,
    pub target_classes: i64,
    pub lectures_per_week: i64,
    pub faculty_id: Option<i64>,
    pub faculty_name: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TeacherSubject {
    pub id: i64,
    pub faculty_id: i64,
    pub subject_id: i64,
    pub faculty_name: Option<String>,
    pub faculty_code: Option<String>,
    pub subject_code: Option<String>,
    pub subject_name: Option<String>,
    pub course_code: Option<String>,
    pub year_number: Option<i64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TeacherAvailability {
    pub id: i64,
    pub faculty_id: i64,
    pub faculty_name: Option<String>,
    pub start_date: String,
    pub end_date: String,
    pub shift: String,
    pub reason: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AcademicEvent {
    pub id: i64,
    pub event_type: String,
    pub title: String,
    pub start_date: String,
    pub end_date: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Student {
    pub id: i64,
    pub erp_id: String,
    pub full_name: String,
    pub section_id: i64,
    pub roll_no: i64,
    pub course_code: Option<String>,
    pub year_number: Option<i64>,
    pub shift: Option<String>,
    pub section_code: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TimetableEntry {
    pub id: i64,
    pub allocation_category: String,
    pub section_id: Option<i64>,
    pub course_id: Option<i64>,
    pub course_code: Option<String>,
    pub course_name: Option<String>,
    pub year_number: Option<i64>,
    pub section_code: Option<String>,
    pub day_of_week: String,
    pub shift: String,
    pub slot_index: i64,
    pub start_time: String,
    pub end_time: String,
    pub subject_id: Option<i64>,
    pub subject_code: Option<String>,
    pub subject_name: Option<String>,
    pub requires_lab: Option<i64>,
    pub credits: Option<i64>,
    pub faculty_id: Option<i64>,
    pub faculty_code: Option<String>,
    pub faculty_name: Option<String>,
    pub room_id: i64,
    pub room_code: Option<String>,
    pub room_type: Option<String>,
    pub building: Option<String>,
    pub floor: Option<String>,
    pub custom_title: String,
    pub assignment_mode: String,
    pub validity_type: String,
    pub effective_from: Option<String>,
    pub effective_to: Option<String>,
    pub reason: String,
}
