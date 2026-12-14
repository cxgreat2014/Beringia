// SPDX-License-Identifier: GPL-2.0-only
//! The few SQLite statements the image patches need (macOS's TCC database), through libsqlite3-sys: a database that
//! exists, a statement with text parameters, its rows as text.
use libsqlite3_sys as ffi;
use std::ffi::{c_int, CStr, CString};
use std::path::Path;
use std::ptr;

pub struct Db(*mut ffi::sqlite3);

impl Drop for Db {
    fn drop(&mut self) {
        // SAFETY: the connection this owns, closed once
        unsafe { ffi::sqlite3_close(self.0) };
    }
}

fn cstr(s: &str) -> Result<CString, String> {
    CString::new(s).map_err(|_| format!("a NUL in {s:?}"))
}

impl Db {
    /// The database at `path`; `create` makes it when it is not there (a test's).
    pub fn open(path: &Path, create: bool) -> Result<Db, String> {
        let p = cstr(&path.to_string_lossy())?;
        let mut flags = ffi::SQLITE_OPEN_READWRITE;
        if create {
            flags |= ffi::SQLITE_OPEN_CREATE;
        }
        let mut db = ptr::null_mut();
        // SAFETY: a NUL-terminated path; the handle is closed by Drop even when the open failed
        let rc = unsafe { ffi::sqlite3_open_v2(p.as_ptr(), &mut db, flags, ptr::null()) };
        let d = Db(db);
        if rc != ffi::SQLITE_OK {
            return Err(format!("{}: {}", path.display(), d.error()));
        }
        Ok(d)
    }

    fn error(&self) -> String {
        if self.0.is_null() {
            return "out of memory".into();
        }
        // SAFETY: the connection's last message, a NUL-terminated string it owns
        unsafe { CStr::from_ptr(ffi::sqlite3_errmsg(self.0)) }
            .to_string_lossy()
            .into_owned()
    }

    /// `sql` with `params` bound as text (?1, ?2, ...): its rows, each column as text ("" for NULL).
    pub fn query(&self, sql: &str, params: &[&str]) -> Result<Vec<Vec<String>>, String> {
        let s = cstr(sql)?;
        let mut st = ptr::null_mut();
        // SAFETY: one NUL-terminated statement on this connection
        if unsafe { ffi::sqlite3_prepare_v2(self.0, s.as_ptr(), -1, &mut st, ptr::null_mut()) } != ffi::SQLITE_OK {
            return Err(format!("{sql}: {}", self.error()));
        }
        let out = self.run(st, params);
        // SAFETY: the statement prepared above, finalized once
        unsafe { ffi::sqlite3_finalize(st) };
        out.map_err(|e| format!("{sql}: {e}"))
    }

    fn run(&self, st: *mut ffi::sqlite3_stmt, params: &[&str]) -> Result<Vec<Vec<String>>, String> {
        for (i, p) in params.iter().enumerate() {
            // SAFETY: a text parameter, copied by SQLite (SQLITE_TRANSIENT)
            let rc = unsafe {
                ffi::sqlite3_bind_text(
                    st,
                    i as c_int + 1,
                    p.as_ptr().cast(),
                    p.len() as c_int,
                    ffi::SQLITE_TRANSIENT(),
                )
            };
            if rc != ffi::SQLITE_OK {
                return Err(self.error());
            }
        }
        let mut rows = Vec::new();
        loop {
            // SAFETY: the prepared statement's next row
            match unsafe { ffi::sqlite3_step(st) } {
                ffi::SQLITE_ROW => {
                    // SAFETY: the row's columns, read before the next step
                    let n = unsafe { ffi::sqlite3_column_count(st) };
                    let row = (0..n)
                        .map(|c| unsafe {
                            let t = ffi::sqlite3_column_text(st, c);
                            if t.is_null() {
                                String::new()
                            } else {
                                CStr::from_ptr(t.cast()).to_string_lossy().into_owned()
                            }
                        })
                        .collect();
                    rows.push(row);
                }
                ffi::SQLITE_DONE => return Ok(rows),
                _ => return Err(self.error()),
            }
        }
    }
}
