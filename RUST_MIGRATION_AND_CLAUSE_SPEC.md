# Automated Timetable Generator — Rust Migration, Fixed Clauses & UI Restructure Spec

> **Living Reference Document**: This file is the single source of truth for restructuring the Automated Timetable & Venue Allotment System, fixing all scheduling clauses, simplifying the UI (zero repetition), adding the Primary Room + Graph Drag-and-Drop Smart Automation builder, and migrating the entire backend & constraint engine from Python to Rust.

---

## 1. Core Architecture & Restructure Goals

1. **Complete Frontend / Backend Separation**:
   - `frontend/`: Standalone static web application (`index.html`, `app.js`, `styles.css`, plus modular JS views if needed) with a configurable `API_BASE_URL` (default `http://127.0.0.1:8080/api/v1` for the Rust server). Zero Flask/Jinja coupling.
   - `backend/`: Pure Rust (`axum` + `tokio` + `rusqlite` + `serde` + `tower-http` CORS) connected directly to `timetable.db`.
   - `legacy_python/`: Existing Python files (`app.py`, `db.py`, `scheduler.py`, `test_scheduler.py`) preserved temporarily for reference/parity checking until Step 7 verification passes.

---

## 2. Fixed & Formalized Clauses (All 3 Modes)

### A. Self-Assigned (Manual) Clauses
A manual slot assignment must satisfy **all** of the following fixed rules:
1. **Course-Scoped Selection**: Only subjects belonging to the selected course & year, and only teachers qualified (`teacher_subjects`) for that subject, may be selected.
2. **Calendar Exclusion (Holiday / Exam)**: Dated entries (or lifetime entries checked on specific dates) cannot fall on `HOLIDAY` or `EXAM` windows in `academic_events`.
3. **Room Uniqueness & Status**: Room must be `ACTIVE` (not `MAINTENANCE`), cannot be a Co-Curricular-only venue (`AMPHITHEATER`, `AUDITORIUM`) for regular classes, and cannot overlap any existing academic or co-curricular booking in the same day + time window + validity range.
4. **Lab & Moot Court Enforcement**:
   - Computer/Lab subjects (`requires_lab = 1` or BCA core IT subjects) **must** use a `COMPUTER_LAB` room.
   - Law practical/moot/advocacy/drafting subjects (`LLB`) **must** use a `MOOT_COURT` room (if available/designated) or follow course room rules.
5. **Teacher Qualification Lock**: Faculty must be mapped to the subject in `teacher_subjects` (no generic substitutes).
6. **Teacher Double-Booking & Unavailability**: Faculty cannot be booked in two rooms at overlapping times, nor during `teacher_availability` unavailability windows, nor exceed `max_lectures_per_day`.
7. **Section Slot Uniqueness & Repeat/Quota Clauses**:
   - A section cannot have two lectures in the same `(day_of_week, slot_index)` with overlapping validity.
   - No consecutive back-to-back lectures by the same teacher for the same section (`slot_index - 1` or `slot_index + 1`).
   - Max 2 lectures of the same subject per day for a section.
8. **Mandatory Reason**: Every manual assignment requires a non-empty `reason`.

### B. Automation (Smart) Clauses
Smart automation must follow a **set, deterministic pattern**:
1. **Multi-Course / Batch / Section Selection**: Admin can select one or multiple courses, then check/uncheck specific batches (years) and sections via checkboxes.
2. **Single Timing Configuration**: Timing (shift start, lecture duration, break duration, days/date range, validity type) is configured once per automation run.
3. **Credit-Based Class Quota**:
   - Each subject has a `credits` value (`1`, `2`, or `3` credits; default derived/configurable).
   - **3-credit subjects** target **45 total classes** across the term/run.
   - **1-credit or 2-credit subjects** target **30 total classes** across the term/run.
   - Weekly quota is derived cleanly from total target classes and run duration (or explicit weekly cap) so subjects hit their 45 / 30 class targets evenly.
4. **Primary Room Priority**:
   - Every section can be allotted a **Primary Room** via the Primary Room System.
   - During Smart Automation, theory/classroom lectures prioritize the section's `primary_room_id` first; if occupied or if the subject requires a Lab / Moot Court, it falls back to compatible active rooms.
5. **Preserve Manual Entries**: Existing `MANUAL` / self-assigned entries are never overwritten; automation fills remaining open slots conflict-free.
6. **Strict Hard Constraints**: Every auto-placed slot obeys all uniqueness, qualification, lab/moot-court, unavailability, holiday/exam, repeat, and daily-quota clauses.

### C. Co-Curricular Clauses
Co-curricular / Club / Society bookings follow a **fixed venue & interval pattern**:
1. **Rough Time Interval**: Uses explicit `start_time` → `end_time` (`HH:MM`, `start_time < end_time`), independent of course lecture slots.
2. **Venue Eligibility**: Supports `AMPHITHEATER`, `AUDITORIUM`, or `ACTIVE` classrooms/labs (if free).
3. **Zero Time-Overlap**: Rejects any booking overlapping another co-curricular or academic timetable entry in the same room on the same day + validity range.
4. **Optional Teacher In-Charge Guard**: If a teacher is assigned, checks teacher double-booking and `teacher_availability` windows.
5. **Holiday/Exam Exclusion**: Dated co-curricular bookings cannot overlap `HOLIDAY` or `EXAM` calendar events (unless explicitly flagged/excluded per policy).

---

## 3. UI/UX Requirements (Simple, Zero Repetition, Graph View)

1. **Zero Repetition**: Remove duplicate panels, redundant forms, and repeated course/teacher dropdowns.
2. **Course-Scoped Cascading Filters**: Selecting a Course (and Year) immediately filters Subjects and Teachers to only those belonging to that Course/Subject.
3. **Dedicated Primary Room System**: Clean interface to view, assign, and auto-assign primary rooms per Course → Batch (Year) → Shift → Section.
4. **Smart Automation Wizard + Interactive Drag-and-Drop Graph View**:
   - **Left/Side Inspector Panel**: Shows selected courses, Morning/Evening/Afternoon shifts, checked batches & sections, subject credit targets (3-cr = 45 classes, 1/2-cr = 30 classes), duration (number of days / date range), and assigned Primary Rooms.
   - **Interactive Graph / Visual Builder**: Drag-and-drop nodes/cards (Courses, Batches, Sections, Subjects, Primary Rooms) onto the visual schedule/allocation graph to compose and inspect the full structure before running Smart Automation.

---

## 4. 7-Step Implementation Roadmap

| Step | Title | Scope & Deliverables | Status |
|---|---|---|---|
| **Step 1** | **Project Restructure & Frontend Separation** | Move `templates/index.html`, `static/app.js`, `static/styles.css` into standalone `frontend/`; create `backend/` directory; configure `API_BASE_URL` cleanly. | `DONE` |
| **Step 2** | **Rust Backend Foundation & DBMS Layer** | Initialize Cargo project in `backend/` (`axum`, `tokio`, `rusqlite`, `serde`, `tower-http`); connect to `timetable.db`; add `credits` column to `subjects` (migrating safely); define Rust DB models & seeding. | `DONE` |
| **Step 3** | **Fixed Clause Engine in Rust** | Port & fix all Self-Assigned, Smart Automation (including 3-cr=45 / 1-2-cr=30 class targets & Primary Room priority), and Co-Curricular clauses in `backend/src/scheduler.rs` with Rust unit tests. | `DONE` |
| **Step 4** | **Rust REST API Parity & CORS** | Implement all `/api/v1/*` endpoints in `backend/src/routes/` with CORS enabled for `frontend/` and course-scoped query filters. | `DONE` |
| **Step 5** | **UI/UX Simplification & Primary Room System** | Refactor `frontend/` to remove repetition, enforce course-scoped Subject/Teacher filtering, and build the clean Primary Room assignment system. | `DONE` |
| **Step 6** | **Smart Automation Multi-Select + Drag-and-Drop Graph View** | Build multi-course/batch/section checkbox selector, single timing configurator, credit-based class counters (45 / 30), and the interactive drag-and-drop Graph View with live side summary. | `DONE` |
| **Step 7** | **Full-Stack Verification & Tests** | Run `cargo test`, verify all API endpoints, start standalone `frontend/` + Rust `backend/`, and test end-to-end flows in the browser. | `DONE` |
