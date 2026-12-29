use std::{
    ffi::{CStr, CString, c_char, c_double, c_int, c_void},
    path::Path,
    ptr::{self, NonNull},
};

use libloading::Library;
use thermocoil_core::geometry::Material;

use crate::{Error, Result};

type Handle = *mut c_void;
type Destructor = Option<unsafe extern "C" fn(*mut c_void)>;
const OK: c_int = 0;
const ROW: c_int = 100;
const DONE: c_int = 101;

struct Sqlite {
    _library: Library,
    open: unsafe extern "C" fn(*const c_char, *mut Handle, c_int, *const c_char) -> c_int,
    close: unsafe extern "C" fn(Handle) -> c_int,
    errmsg: unsafe extern "C" fn(Handle) -> *const c_char,
    busy_timeout: unsafe extern "C" fn(Handle, c_int) -> c_int,
    prepare: unsafe extern "C" fn(
        Handle,
        *const c_char,
        c_int,
        *mut Handle,
        *mut *const c_char,
    ) -> c_int,
    step: unsafe extern "C" fn(Handle) -> c_int,
    finalize: unsafe extern "C" fn(Handle) -> c_int,
    bind_text: unsafe extern "C" fn(Handle, c_int, *const c_char, c_int, Destructor) -> c_int,
    bind_double: unsafe extern "C" fn(Handle, c_int, c_double) -> c_int,
    column_text: unsafe extern "C" fn(Handle, c_int) -> *const c_char,
    column_double: unsafe extern "C" fn(Handle, c_int) -> c_double,
}

impl Sqlite {
    fn load() -> Result<Self> {
        #[cfg(target_os = "windows")]
        let library = {
            use libloading::os::windows::{
                LOAD_LIBRARY_SEARCH_SYSTEM32, Library as WindowsLibrary,
            };
            // SAFETY: this flag loads Windows' own SQLite module exclusively from System32.
            unsafe {
                WindowsLibrary::load_with_flags("winsqlite3.dll", LOAD_LIBRARY_SEARCH_SYSTEM32)
            }
            .map(Library::from)
        };
        #[cfg(target_os = "linux")]
        // SAFETY: the platform resolves the installed SQLite system shared library.
        let library = unsafe { Library::new("libsqlite3.so.0") };
        #[cfg(target_os = "macos")]
        // SAFETY: the absolute path locates the operating-system SQLite module.
        let library = unsafe { Library::new("/usr/lib/libsqlite3.dylib") };
        let library = library.map_err(|error| Error::Sqlite(error.to_string()))?;
        macro_rules! symbol {
            ($name:literal) => {
                *library
                    .get(concat!($name, "\0").as_bytes())
                    .map_err(|error| Error::Sqlite(error.to_string()))?
            };
        }
        // SAFETY: the signatures are the public SQLite C API. Every pointer is tied to this library.
        Ok(unsafe {
            Self {
                open: symbol!("sqlite3_open_v2"),
                close: symbol!("sqlite3_close"),
                errmsg: symbol!("sqlite3_errmsg"),
                busy_timeout: symbol!("sqlite3_busy_timeout"),
                prepare: symbol!("sqlite3_prepare_v2"),
                step: symbol!("sqlite3_step"),
                finalize: symbol!("sqlite3_finalize"),
                bind_text: symbol!("sqlite3_bind_text"),
                bind_double: symbol!("sqlite3_bind_double"),
                column_text: symbol!("sqlite3_column_text"),
                column_double: symbol!("sqlite3_column_double"),
                _library: library,
            }
        })
    }
}

pub struct Catalog {
    db: NonNull<c_void>,
    api: Sqlite,
}

impl Catalog {
    pub fn open(path: &Path) -> Result<Self> {
        let text = path
            .to_str()
            .ok_or_else(|| Error::Sqlite("catalog path must be valid UTF-8".into()))?;
        let path = CString::new(text).map_err(|error| Error::Sqlite(error.to_string()))?;
        let api = Sqlite::load()?;
        let mut db = ptr::null_mut();
        // SAFETY: SQLite reads the NUL-terminated filename and writes one database handle.
        let status = unsafe { (api.open)(path.as_ptr(), &mut db, 0x02 | 0x04, ptr::null()) };
        let catalog = Self {
            db: NonNull::new(db)
                .ok_or_else(|| Error::Sqlite(format!("cannot open catalog (code {status})")))?,
            api,
        };
        catalog.check(status, OK)?;
        // SAFETY: the connection lives through this call.
        catalog.check(unsafe { (catalog.api.busy_timeout)(db, 2000) }, OK)?;
        let init = catalog.prepare(c"CREATE TABLE IF NOT EXISTS materials (
            id TEXT PRIMARY KEY, name TEXT NOT NULL, density_kg_m3 REAL NOT NULL CHECK(density_kg_m3 > 0),
            conductivity_w_mk REAL NOT NULL CHECK(conductivity_w_mk > 0), source TEXT NOT NULL)")?;
        init.execute()?;
        drop(init);
        for material in [Material::copper(), Material::aluminum()] {
            catalog.write(&material, false)?;
        }
        Ok(catalog)
    }

    pub fn upsert(&self, material: &Material) -> Result<()> {
        self.write(material, true)
    }

    pub fn list(&self) -> Result<Vec<Material>> {
        let statement = self.prepare(
            c"SELECT id, name, density_kg_m3, conductivity_w_mk, source FROM materials ORDER BY id",
        )?;
        let mut rows = Vec::new();
        loop {
            // SAFETY: the prepared statement and its connection are alive.
            let status = unsafe { (self.api.step)(statement.handle()) };
            if status == DONE {
                break;
            }
            self.check(status, ROW)?;
            let read = |column| {
                // SAFETY: SQLite keeps data for this row valid until next step or finalize.
                let pointer = unsafe { (self.api.column_text)(statement.handle(), column) };
                if pointer.is_null() {
                    return Err(Error::Sqlite("unexpected NULL material field".into()));
                }
                Ok(unsafe { CStr::from_ptr(pointer) }
                    .to_string_lossy()
                    .into_owned())
            };
            // SAFETY: the query above fixes both numeric columns and the current row is valid.
            let material = Material {
                id: read(0)?,
                name: read(1)?,
                density_kg_m3: unsafe { (self.api.column_double)(statement.handle(), 2) },
                conductivity_w_mk: unsafe { (self.api.column_double)(statement.handle(), 3) },
                source: read(4)?,
            };
            material.validate()?;
            rows.push(material);
        }
        Ok(rows)
    }

    fn write(&self, material: &Material, replace: bool) -> Result<()> {
        material.validate()?;
        let string =
            |text: &str| CString::new(text).map_err(|error| Error::Sqlite(error.to_string()));
        let fields = [
            string(&material.id)?,
            string(&material.name)?,
            string(&material.source)?,
        ];
        let sql = if replace {
            c"INSERT INTO materials VALUES (?1, ?2, ?3, ?4, ?5)
                ON CONFLICT(id) DO UPDATE SET name=excluded.name, density_kg_m3=excluded.density_kg_m3,
                conductivity_w_mk=excluded.conductivity_w_mk, source=excluded.source"
        } else {
            c"INSERT OR IGNORE INTO materials VALUES (?1, ?2, ?3, ?4, ?5)"
        };
        let statement = self.prepare(sql)?;
        let handle = statement.handle();
        for (index, text) in [1, 2, 5].into_iter().zip(&fields) {
            // SAFETY: with SQLITE_STATIC, fields must live through statement drop, which precedes theirs.
            self.check(
                unsafe { (self.api.bind_text)(handle, index, text.as_ptr(), -1, None) },
                OK,
            )?;
        }
        // SAFETY: handle is valid and the bind positions are defined by the SQL.
        self.check(
            unsafe { (self.api.bind_double)(handle, 3, material.density_kg_m3) },
            OK,
        )?;
        self.check(
            unsafe { (self.api.bind_double)(handle, 4, material.conductivity_w_mk) },
            OK,
        )?;
        statement.execute()
    }

    fn prepare(&self, sql: &CStr) -> Result<Statement<'_>> {
        let mut handle = ptr::null_mut();
        // SAFETY: sql is NUL-terminated and the database and output pointer are valid.
        self.check(
            unsafe {
                (self.api.prepare)(
                    self.db.as_ptr(),
                    sql.as_ptr(),
                    -1,
                    &mut handle,
                    ptr::null_mut(),
                )
            },
            OK,
        )?;
        Ok(Statement {
            stmt: NonNull::new(handle).ok_or_else(|| Error::Sqlite("empty statement".into()))?,
            catalog: self,
        })
    }

    fn check(&self, status: c_int, expected: c_int) -> Result<()> {
        if status == expected {
            return Ok(());
        }
        // SAFETY: SQLite owns the terminated message for this live connection.
        let message = unsafe { CStr::from_ptr((self.api.errmsg)(self.db.as_ptr())) };
        Err(Error::Sqlite(format!(
            "{} (code {status})",
            message.to_string_lossy()
        )))
    }
}

impl Drop for Catalog {
    fn drop(&mut self) {
        // SAFETY: statements cannot outlive this connection, which is closed exactly once.
        unsafe {
            (self.api.close)(self.db.as_ptr());
        }
    }
}

struct Statement<'a> {
    stmt: NonNull<c_void>,
    catalog: &'a Catalog,
}

impl Statement<'_> {
    fn handle(&self) -> Handle {
        self.stmt.as_ptr()
    }

    fn execute(&self) -> Result<()> {
        // SAFETY: the statement is live and belongs to the borrowed connection.
        self.catalog
            .check(unsafe { (self.catalog.api.step)(self.handle()) }, DONE)
    }
}

impl Drop for Statement<'_> {
    fn drop(&mut self) {
        // SAFETY: the statement is finalized exactly once while its connection lives.
        unsafe {
            (self.catalog.api.finalize)(self.handle());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn analytical_seed_and_edit_native_catalog() {
        let catalog = Catalog::open(Path::new(":memory:")).unwrap();
        assert_eq!(catalog.list().unwrap().len(), 2);
        let mut copper = Material::copper();
        copper.source = "Supplier's test report".into();
        copper.conductivity_w_mk = 322.0;
        catalog.upsert(&copper).unwrap();
        assert!(catalog.list().unwrap().contains(&copper));
    }
}
