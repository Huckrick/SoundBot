// SPDX-License-Identifier: GPL-3.0-or-later
//! SQLite connections for the snapshot reader and the native application.
//! SQLite is public domain. See https://www.sqlite.org/copyright.html.

use std::ffi::{CStr, CString, c_char, c_int, c_uchar, c_void};
use std::ops::Deref;
use std::path::{Path, PathBuf};
use std::ptr::{self, NonNull};
use std::sync::{Arc, Mutex};

use anyhow::{Result, bail, ensure};

const OK: c_int = 0;
const ROW: c_int = 100;
const DONE: c_int = 101;
const OPEN_READONLY: c_int = 1;
const OPEN_READWRITE: c_int = 2;
const OPEN_CREATE: c_int = 4;
const UTF8_DETERMINISTIC: c_int = 1 | 0x800;

enum Sqlite {}
enum Statement {}
enum Context {}
enum Value {}

type Destructor = Option<unsafe extern "C" fn(*mut c_void)>;

macro_rules! sqlite_api {
    ($(fn $name:ident($($argument:ident: $parameter:ty),* $(,)?) -> $output:ty;)*) => {
        #[cfg(not(windows))]
        #[link(name = "sqlite3")]
        unsafe extern "C" {
            $(fn $name($($argument: $parameter),*) -> $output;)*
        }

        #[cfg(windows)]
        mod windows_api {
            use super::*;
            use libloading::os::windows::{
                Library, LOAD_LIBRARY_SEARCH_DLL_LOAD_DIR, LOAD_LIBRARY_SEARCH_SYSTEM32,
            };
            use std::sync::OnceLock;

            struct SqliteApi {
                $( $name: unsafe extern "C" fn($($parameter),*) -> $output, )*
                _library: Library,
            }

            static API: OnceLock<SqliteApi> = OnceLock::new();

            pub(super) fn load() -> Result<()> {
                if API.get().is_some() {
                    return Ok(());
                }
                // The integrated worker uses the SQLite DLL from its Python
                // host even when the system SQLite lacks FTS5.
                let library = unsafe {
                    match std::env::var_os("SOUNDBOT_SQLITE_DLL") {
                        Some(path) => {
                            let path = Path::new(&path);
                            ensure!(path.is_absolute(), "Expected an absolute SQLite DLL path");
                            let load_path = crate::library::display_path(path)?;
                            Library::load_with_flags(load_path, LOAD_LIBRARY_SEARCH_DLL_LOAD_DIR | LOAD_LIBRARY_SEARCH_SYSTEM32)?
                        }
                        None => {
                            let adjacent = std::env::current_exe()?.with_file_name("sqlite3.dll");
                            if adjacent.is_file() {
                                let load_path = crate::library::display_path(&adjacent)?;
                                Library::load_with_flags(load_path, LOAD_LIBRARY_SEARCH_DLL_LOAD_DIR | LOAD_LIBRARY_SEARCH_SYSTEM32)?
                            } else {
                                Library::load_with_flags("winsqlite3.dll", LOAD_LIBRARY_SEARCH_SYSTEM32)?
                            }
                        }
                    }
                };
                let api = SqliteApi {
                    $( $name: unsafe { *library.get(concat!(stringify!($name), "\0").as_bytes())? }, )*
                    _library: library,
                };
                let _ = API.set(api);
                Ok(())
            }

            $(
                pub(super) unsafe fn $name($($argument: $parameter),*) -> $output {
                    let api = API.get().expect("SQLite loaded before opening a connection");
                    unsafe { (api.$name)($($argument),*) }
                }
            )*
        }
        #[cfg(windows)]
        use windows_api::*;
    };
}

sqlite_api! {
    fn sqlite3_open_v2(
        path: *const c_char,
        db: *mut *mut Sqlite,
        flags: c_int,
        vfs: *const c_char,
    ) -> c_int;
    fn sqlite3_close(db: *mut Sqlite) -> c_int;
    fn sqlite3_busy_timeout(db: *mut Sqlite, milliseconds: c_int) -> c_int;
    fn sqlite3_exec(
        db: *mut Sqlite,
        sql: *const c_char,
        callback: Option<unsafe extern "C" fn(*mut c_void, c_int, *mut *mut c_char, *mut *mut c_char) -> c_int>,
        argument: *mut c_void,
        error: *mut *mut c_char,
    ) -> c_int;
    fn sqlite3_errmsg(db: *mut Sqlite) -> *const c_char;
    fn sqlite3_prepare_v2(
        db: *mut Sqlite,
        sql: *const c_char,
        size: c_int,
        statement: *mut *mut Statement,
        tail: *mut *const c_char,
    ) -> c_int;
    fn sqlite3_finalize(statement: *mut Statement) -> c_int;
    fn sqlite3_bind_text(
        statement: *mut Statement,
        index: c_int,
        text: *const c_char,
        size: c_int,
        destructor: Destructor,
    ) -> c_int;
    fn sqlite3_bind_int64(statement: *mut Statement, index: c_int, value: i64) -> c_int;
    fn sqlite3_bind_double(statement: *mut Statement, index: c_int, value: f64) -> c_int;
    fn sqlite3_bind_null(statement: *mut Statement, index: c_int) -> c_int;
    fn sqlite3_step(statement: *mut Statement) -> c_int;
    fn sqlite3_column_text(statement: *mut Statement, index: c_int) -> *const c_uchar;
    fn sqlite3_column_bytes(statement: *mut Statement, index: c_int) -> c_int;
    fn sqlite3_column_int64(statement: *mut Statement, index: c_int) -> i64;
    fn sqlite3_column_double(statement: *mut Statement, index: c_int) -> f64;
    fn sqlite3_column_type(statement: *mut Statement, index: c_int) -> c_int;
    fn sqlite3_get_autocommit(db: *mut Sqlite) -> c_int;
    fn sqlite3_create_function_v2(
        db: *mut Sqlite,
        name: *const c_char,
        arguments: c_int,
        flags: c_int,
        user: *mut c_void,
        function: Option<unsafe extern "C" fn(*mut Context, c_int, *mut *mut Value)>,
        step: Option<unsafe extern "C" fn(*mut Context, c_int, *mut *mut Value)>,
        finish: Option<unsafe extern "C" fn(*mut Context)>,
        destroy: Destructor,
    ) -> c_int;
    fn sqlite3_value_text(value: *mut Value) -> *const c_uchar;
    fn sqlite3_value_bytes(value: *mut Value) -> c_int;
    fn sqlite3_result_text(
        context: *mut Context,
        text: *const c_char,
        size: c_int,
        destructor: Destructor,
    ) -> ();
}

#[derive(Clone, Copy)]
pub enum Parameter<'a> {
    Text(&'a str),
    Integer(i64),
    Real(f64),
    Null,
}

pub struct Connection(NonNull<Sqlite>);

// SAFETY: A `Connection` exclusively owns its `sqlite3*` handle and never holds
// live `sqlite3_stmt*` instances across calls. Both macOS system SQLite and
// Windows SQLite are compiled with thread-safety enabled, so transferring an
// idle handle between threads under a mutex is supported by SQLite.
unsafe impl Send for Connection {}

struct Prepared(NonNull<Statement>);

pub struct Row<'a>(&'a Prepared);

impl Row<'_> {
    pub fn text(&self, index: c_int) -> Result<String> {
        let statement = self.0.0.as_ptr();
        let data = unsafe { sqlite3_column_text(statement, index) };
        ensure!(!data.is_null(), "Unexpected NULL in SQLite result");
        let len = usize::try_from(unsafe { sqlite3_column_bytes(statement, index) })?;
        // SQLite owns the value until the next conversion or step.
        Ok(std::str::from_utf8(unsafe { std::slice::from_raw_parts(data, len) })?.to_owned())
    }

    pub fn optional_text(&self, index: c_int) -> Result<Option<String>> {
        const SQLITE_NULL: c_int = 5;
        let statement = self.0.0.as_ptr();
        if unsafe { sqlite3_column_type(statement, index) } == SQLITE_NULL {
            return Ok(None);
        }
        self.text(index).map(Some)
    }

    pub fn integer(&self, index: c_int) -> Option<i64> {
        const SQLITE_NULL: c_int = 5;
        let statement = self.0.0.as_ptr();
        unsafe {
            (sqlite3_column_type(statement, index) != SQLITE_NULL)
                .then(|| sqlite3_column_int64(statement, index))
        }
    }

    pub fn real(&self, index: c_int) -> Option<f64> {
        const SQLITE_NULL: c_int = 5;
        let statement = self.0.0.as_ptr();
        unsafe {
            (sqlite3_column_type(statement, index) != SQLITE_NULL)
                .then(|| sqlite3_column_double(statement, index))
        }
    }
}

impl Connection {
    pub fn open(path: &Path) -> Result<Self> {
        let connection = Self::connect(path, OPEN_READONLY)?;
        connection.exec("PRAGMA query_only=ON")?;
        connection.exec("PRAGMA temp_store=MEMORY")?;
        #[cfg(not(windows))]
        {
            let _ = connection.exec("PRAGMA cache_size=-16384");
            let _ = connection.exec("PRAGMA mmap_size=268435456");
        }
        #[cfg(windows)]
        {
            let _ = connection.exec("PRAGMA cache_size=-24576");
        }
        Ok(connection)
    }

    fn open_sentinel(path: &Path) -> Result<Self> {
        let connection = Self::connect(path, OPEN_READONLY)?;
        connection.exec("PRAGMA query_only=ON")?;
        let _ = connection.exec("PRAGMA cache_size=-256");
        Ok(connection)
    }

    pub fn open_writer(path: &Path) -> Result<Self> {
        let connection = Self::connect(path, OPEN_READWRITE | OPEN_CREATE)?;
        connection.exec("PRAGMA foreign_keys=ON")?;
        connection.exec("PRAGMA synchronous=NORMAL")?;
        connection.exec("PRAGMA temp_store=MEMORY")?;
        let _ = connection.exec("PRAGMA cache_size=-16384");
        let _ = connection.exec("PRAGMA journal_size_limit=67108864");
        Ok(connection)
    }

    pub fn is_autocommit(&self) -> bool {
        unsafe { sqlite3_get_autocommit(self.0.as_ptr()) != 0 }
    }

    pub fn data_version(&self) -> Result<i64> {
        let versions = self.query_map("PRAGMA data_version", &[], |row| {
            Ok(row.integer(0).unwrap_or(0))
        })?;
        Ok(versions.into_iter().next().unwrap_or(0))
    }

    fn connect(path: &Path, flags: c_int) -> Result<Self> {
        #[cfg(windows)]
        windows_api::load()?;
        let path = path
            .to_str()
            .ok_or_else(|| anyhow::anyhow!("SQLite path must be Unicode"))?;
        let path = CString::new(path)?;
        let mut raw = ptr::null_mut();
        // SQLite always takes a UTF-8 filename, including on Windows.
        let status = unsafe { sqlite3_open_v2(path.as_ptr(), &mut raw, flags, ptr::null()) };
        let connection =
            Self(NonNull::new(raw).ok_or_else(|| anyhow::anyhow!("No SQLite handle"))?);
        connection.check(status)?;
        connection.check(unsafe { sqlite3_busy_timeout(connection.0.as_ptr(), 5_000) })?;
        for (name, callback) in [
            (c"soundbot_parent", parent as TextFunction),
            (c"soundbot_terms", terms as TextFunction),
            (c"soundbot_filename_category", category as TextFunction),
        ] {
            connection.register_text_function(name, callback)?;
        }
        Ok(connection)
    }

    fn register_text_function(&self, name: &CStr, function: TextFunction) -> Result<()> {
        self.check(unsafe {
            sqlite3_create_function_v2(
                self.0.as_ptr(),
                name.as_ptr(),
                1,
                UTF8_DETERMINISTIC,
                ptr::null_mut(),
                Some(function),
                None,
                None,
                None,
            )
        })
    }

    pub fn exec(&self, sql: &str) -> Result<()> {
        let sql = if sql.contains("\r\n") {
            CString::new(sql.replace("\r\n", "\n"))?
        } else {
            CString::new(sql)?
        };
        self.check(unsafe {
            sqlite3_exec(
                self.0.as_ptr(),
                sql.as_ptr(),
                None,
                ptr::null_mut(),
                ptr::null_mut(),
            )
        })
    }

    pub fn read_transaction<T>(&self, work: impl FnOnce() -> Result<T>) -> Result<T> {
        self.exec("BEGIN")?;
        let result = work().and_then(|value| {
            self.exec("COMMIT")?;
            Ok(value)
        });
        if result.is_err() {
            let _ = self.exec("ROLLBACK");
        }
        result
    }

    pub fn transaction<T>(&self, work: impl FnOnce() -> Result<T>) -> Result<T> {
        self.exec("BEGIN IMMEDIATE")?;
        let result = work().and_then(|value| {
            self.exec("COMMIT")?;
            Ok(value)
        });
        if result.is_err() {
            let _ = self.exec("ROLLBACK");
        }
        result
    }

    pub fn query(&self, sql: &str, parameters: &[Parameter<'_>]) -> Result<Vec<String>> {
        self.query_map(sql, parameters, |row| row.text(0))
    }

    pub fn query_map<T>(
        &self,
        sql: &str,
        parameters: &[Parameter<'_>],
        read: impl Fn(Row<'_>) -> Result<T>,
    ) -> Result<Vec<T>> {
        let sql = CString::new(sql)?;
        let mut raw = ptr::null_mut();
        // SQL is static or constructed from internal fragments. All external
        // values are bound below and never form part of the SQL text.
        self.check(unsafe {
            sqlite3_prepare_v2(self.0.as_ptr(), sql.as_ptr(), -1, &mut raw, ptr::null_mut())
        })?;
        let prepared = Prepared(NonNull::new(raw).ok_or_else(|| anyhow::anyhow!("Empty SQL"))?);
        let statement = prepared.0.as_ptr();
        for (index, parameter) in parameters.iter().enumerate() {
            let position = c_int::try_from(index + 1)?;
            // SQLITE_STATIC is valid here. All borrowed values outlive the
            // prepared statement, which is finalized before query() returns.
            self.check(unsafe {
                match parameter {
                    Parameter::Text(value) => sqlite3_bind_text(
                        statement,
                        position,
                        value.as_ptr().cast(),
                        c_int::try_from(value.len())?,
                        None,
                    ),
                    Parameter::Integer(value) => sqlite3_bind_int64(statement, position, *value),
                    Parameter::Real(value) => sqlite3_bind_double(statement, position, *value),
                    Parameter::Null => sqlite3_bind_null(statement, position),
                }
            })?;
        }
        let mut rows = Vec::new();
        loop {
            match unsafe { sqlite3_step(statement) } {
                DONE => return Ok(rows),
                ROW => rows.push(read(Row(&prepared))?),
                code => self.check(code)?,
            }
        }
    }

    fn check(&self, status: c_int) -> Result<()> {
        if status != OK {
            let message = unsafe { CStr::from_ptr(sqlite3_errmsg(self.0.as_ptr())) };
            bail!("SQLite error {status}: {}", message.to_string_lossy());
        }
        Ok(())
    }
}

type TextFunction = unsafe extern "C" fn(*mut Context, c_int, *mut *mut Value);

unsafe extern "C" fn parent(context: *mut Context, count: c_int, values: *mut *mut Value) {
    unsafe {
        text_function(context, count, values, |text| {
            text.rsplit_once('/')
                .map_or(
                    text,
                    |(prefix, _)| {
                        if prefix.is_empty() { "/" } else { prefix }
                    },
                )
                .to_owned()
        })
    }
}

unsafe extern "C" fn terms(context: *mut Context, count: c_int, values: *mut *mut Value) {
    unsafe { text_function(context, count, values, crate::search_text::terms) }
}

unsafe extern "C" fn category(context: *mut Context, count: c_int, values: *mut *mut Value) {
    unsafe {
        text_function(context, count, values, |text| {
            crate::search_text::category(text).to_owned()
        })
    }
}

unsafe fn text_function(
    context: *mut Context,
    count: c_int,
    values: *mut *mut Value,
    convert: impl FnOnce(&str) -> String,
) {
    if count != 1 || values.is_null() {
        return;
    }
    // SQLite provides the argument for the duration of the callback. The
    // result borrows the argument until SQLite copies it via SQLITE_TRANSIENT.
    unsafe {
        let value = *values;
        let text = sqlite3_value_text(value);
        if text.is_null() {
            return;
        }
        let size = sqlite3_value_bytes(value) as usize;
        let input = String::from_utf8_lossy(std::slice::from_raw_parts(text, size));
        let result = convert(&input);
        // SQLite defines SQLITE_TRANSIENT as a destructor pointer with value -1.
        let transient = std::mem::transmute::<isize, Destructor>(-1);
        sqlite3_result_text(
            context,
            result.as_ptr().cast(),
            result.len() as c_int,
            transient,
        );
    }
}

impl Drop for Connection {
    fn drop(&mut self) {
        unsafe { sqlite3_close(self.0.as_ptr()) };
    }
}

impl Drop for Prepared {
    fn drop(&mut self) {
        unsafe { sqlite3_finalize(self.0.as_ptr()) };
    }
}

const READ_POOL_MAX_IDLE: usize = 6;

struct Sentinel {
    epoch: u64,
    connection: Option<Connection>,
}

struct ReadPoolInner {
    database: PathBuf,
    idle: Mutex<Vec<Connection>>,
    sentinel: Mutex<Sentinel>,
}

/// Bounded read-only SQLite connection pool that keeps page caches warm across
/// catalog/media requests and closes all handles cleanly on drop.
#[derive(Clone)]
pub struct ReadPool(Arc<ReadPoolInner>);

pub struct PooledConnection {
    pool: Arc<ReadPoolInner>,
    connection: Option<Connection>,
}

impl ReadPool {
    pub fn new(database: PathBuf) -> Self {
        Self(Arc::new(ReadPoolInner {
            database,
            idle: Mutex::new(Vec::new()),
            sentinel: Mutex::new(Sentinel {
                epoch: 0,
                connection: None,
            }),
        }))
    }

    pub fn get(&self) -> Result<PooledConnection> {
        let existing = self
            .0
            .idle
            .lock()
            .unwrap_or_else(|poison| poison.into_inner())
            .pop();
        let connection = match existing {
            Some(connection) => connection,
            None => Connection::open(&self.0.database)?,
        };
        Ok(PooledConnection {
            pool: Arc::clone(&self.0),
            connection: Some(connection),
        })
    }

    /// Returns a strictly monotonic `(epoch, data_version)` pair that advances
    /// whenever any other SQLite connection commits a write (including WAL).
    pub fn data_version(&self) -> Result<(u64, i64)> {
        let mut guard = self
            .0
            .sentinel
            .lock()
            .unwrap_or_else(|poison| poison.into_inner());
        if guard.connection.is_none() {
            guard.epoch = guard.epoch.saturating_add(1);
            guard.connection = Some(Connection::open_sentinel(&self.0.database)?);
        }
        let result = guard
            .connection
            .as_ref()
            .expect("sentinel connection initialized")
            .data_version();
        match result {
            Ok(version) => Ok((guard.epoch, version)),
            Err(error) => {
                guard.connection = None;
                Err(error)
            }
        }
    }
}

impl Deref for PooledConnection {
    type Target = Connection;

    fn deref(&self) -> &Self::Target {
        self.connection.as_ref().expect("pooled SQLite connection")
    }
}

impl Drop for PooledConnection {
    fn drop(&mut self) {
        let Some(connection) = self.connection.take() else {
            return;
        };
        if !connection.is_autocommit() {
            return;
        }
        let mut idle = self
            .pool
            .idle
            .lock()
            .unwrap_or_else(|poison| poison.into_inner());
        if idle.len() < READ_POOL_MAX_IDLE {
            idle.push(connection);
        }
    }
}
