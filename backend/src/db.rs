use rusqlite::{Connection, Result};
use std::path::PathBuf;

pub fn db_path() -> PathBuf {
    let local = PathBuf::from("../timetable.db");
    if local.exists() {
        return local;
    }
    PathBuf::from("timetable.db")
}

pub fn get_connection() -> Result<Connection> {
    let conn = Connection::open(db_path())?;
    conn.execute_batch("PRAGMA foreign_keys = ON;")?;
    Ok(conn)
}

pub fn target_classes_for_credits(credits: i64) -> i64 {
    if credits >= 3 {
        45
    } else {
        30
    }
}

pub fn init_db() -> Result<()> {
    let conn = get_connection()?;

    conn.execute_batch(
        "
        CREATE TABLE IF NOT EXISTS courses (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            code TEXT NOT NULL UNIQUE,
            name TEXT NOT NULL,
            duration_years INTEGER NOT NULL,
            shifts TEXT NOT NULL
        );

        CREATE TABLE IF NOT EXISTS rooms (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            room_code TEXT NOT NULL UNIQUE,
            building TEXT NOT NULL,
            floor TEXT NOT NULL,
            room_type TEXT NOT NULL DEFAULT 'CLASSROOM',
            capacity INTEGER NOT NULL DEFAULT 60,
            status TEXT NOT NULL DEFAULT 'ACTIVE'
        );

        CREATE TABLE IF NOT EXISTS faculty (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            faculty_code TEXT NOT NULL UNIQUE,
            full_name TEXT NOT NULL,
            department TEXT NOT NULL DEFAULT 'General',
            max_lectures_per_day INTEGER NOT NULL DEFAULT 4
        );

        CREATE TABLE IF NOT EXISTS sections (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            course_id INTEGER NOT NULL REFERENCES courses(id) ON DELETE CASCADE,
            year_number INTEGER NOT NULL,
            shift TEXT NOT NULL,
            section_code TEXT NOT NULL,
            capacity INTEGER NOT NULL DEFAULT 60,
            primary_room_id INTEGER REFERENCES rooms(id) ON DELETE SET NULL,
            UNIQUE(course_id, year_number, shift, section_code)
        );

        CREATE TABLE IF NOT EXISTS students (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            erp_id TEXT NOT NULL UNIQUE,
            full_name TEXT NOT NULL,
            section_id INTEGER NOT NULL REFERENCES sections(id) ON DELETE CASCADE,
            roll_no INTEGER NOT NULL
        );

        CREATE TABLE IF NOT EXISTS subjects (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            course_id INTEGER NOT NULL REFERENCES courses(id) ON DELETE CASCADE,
            year_number INTEGER NOT NULL,
            subject_code TEXT NOT NULL,
            subject_name TEXT NOT NULL,
            requires_lab INTEGER NOT NULL DEFAULT 0,
            credits INTEGER NOT NULL DEFAULT 3,
            lectures_per_week INTEGER NOT NULL DEFAULT 4,
            faculty_id INTEGER REFERENCES faculty(id) ON DELETE SET NULL,
            UNIQUE(course_id, year_number, subject_code)
        );

        CREATE TABLE IF NOT EXISTS teacher_subjects (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            faculty_id INTEGER NOT NULL REFERENCES faculty(id) ON DELETE CASCADE,
            subject_id INTEGER NOT NULL REFERENCES subjects(id) ON DELETE CASCADE,
            UNIQUE(faculty_id, subject_id)
        );

        CREATE TABLE IF NOT EXISTS teacher_availability (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            faculty_id INTEGER NOT NULL REFERENCES faculty(id) ON DELETE CASCADE,
            start_date TEXT NOT NULL,
            end_date TEXT NOT NULL,
            shift TEXT NOT NULL DEFAULT 'ALL',
            reason TEXT NOT NULL DEFAULT ''
        );

        CREATE TABLE IF NOT EXISTS academic_events (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            event_type TEXT NOT NULL,
            title TEXT NOT NULL,
            start_date TEXT NOT NULL,
            end_date TEXT NOT NULL
        );

        CREATE TABLE IF NOT EXISTS timetable_entries (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            allocation_category TEXT NOT NULL DEFAULT 'COURSE',
            section_id INTEGER REFERENCES sections(id) ON DELETE CASCADE,
            day_of_week TEXT NOT NULL,
            shift TEXT NOT NULL,
            slot_index INTEGER NOT NULL,
            start_time TEXT NOT NULL,
            end_time TEXT NOT NULL,
            subject_id INTEGER REFERENCES subjects(id) ON DELETE CASCADE,
            faculty_id INTEGER REFERENCES faculty(id) ON DELETE SET NULL,
            room_id INTEGER NOT NULL REFERENCES rooms(id) ON DELETE CASCADE,
            custom_title TEXT NOT NULL DEFAULT '',
            assignment_mode TEXT NOT NULL DEFAULT 'MANUAL',
            validity_type TEXT NOT NULL DEFAULT 'LIFETIME',
            effective_from TEXT,
            effective_to TEXT,
            reason TEXT NOT NULL DEFAULT '',
            created_at TIMESTAMP DEFAULT CURRENT_TIMESTAMP
        );
        ",
    )?;

    // Safe migration: ensure `credits` column exists on `subjects` in existing timetable.db
    let mut stmt = conn.prepare("PRAGMA table_info(subjects)")?;
    let cols: Vec<String> = stmt
        .query_map([], |row| row.get::<_, String>(1))?
        .filter_map(|r| r.ok())
        .collect();

    if !cols.iter().any(|c| c == "credits") {
        conn.execute(
            "ALTER TABLE subjects ADD COLUMN credits INTEGER NOT NULL DEFAULT 3",
            [],
        )?;
        // Subjects with <= 2 lectures/week (e.g. Yoga, electives) default to 2 credits (30 classes)
        conn.execute(
            "UPDATE subjects SET credits = 2 WHERE lectures_per_week <= 2",
            [],
        )?;
    }

    Ok(())
}
