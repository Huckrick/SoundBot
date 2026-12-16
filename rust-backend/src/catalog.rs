// SPDX-License-Identifier: GPL-3.0-or-later

use std::collections::HashMap;
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use anyhow::{Context, Result, ensure};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::search_text::{is_cjk, is_word, normalize};
use crate::sqlite::{Connection, Parameter::*, PooledConnection, ReadPool};

const CACHE_MAX_PROJECTS: usize = 16;

#[derive(Default)]
struct CatalogCache {
    version: Option<(u64, i64)>,
    projects: Option<Value>,
    facets: HashMap<String, Value>,
    root_folders: HashMap<String, Value>,
}

impl CatalogCache {
    fn sync_version(&mut self, version: (u64, i64)) -> bool {
        if self.version.is_none_or(|current| version > current) {
            self.version = Some(version);
            self.projects = None;
            self.facets.clear();
            self.root_folders.clear();
        }
        self.version == Some(version)
    }
}

#[derive(Clone)]
pub struct Catalog {
    pool: ReadPool,
    audio_root: Option<PathBuf>,
    ucs: Arc<crate::ucs::Workbook>,
    cache: Arc<Mutex<CatalogCache>>,
}

#[derive(Clone, Default, Deserialize)]
pub struct Search {
    #[serde(default)]
    pub q: String,
    pub folder: Option<String>,
    pub group: Option<String>,
    pub tag: Option<String>,
    pub ucs: Option<String>,
    pub format: Option<String>,
    pub filename_category: Option<String>,
    pub favorite: Option<bool>,
    pub channels: Option<i64>,
    pub sample_rate: Option<i64>,
    pub min_duration: Option<f64>,
    pub max_duration: Option<f64>,
    pub sort: Option<String>,
    pub limit: Option<i64>,
    pub cursor: Option<String>,
    pub include_total: Option<bool>,
}

#[derive(Deserialize)]
struct CatalogRequest {
    project: String,
    expression: String,
    file_id: Option<String>,
    offset: u32,
    search: Search,
}

#[derive(Deserialize)]
#[serde(untagged)]
enum CatalogOperation {
    Search(Box<CatalogRequest>),
    View {
        project: String,
        #[serde(flatten)]
        view: View,
    },
}

#[derive(Deserialize)]
#[serde(tag = "view", rename_all = "snake_case")]
enum View {
    Sources,
    Folders { folder: Option<String> },
    Groups { file_id: String },
}

const FILE: &str = "json_object(
    'row_id',f.id,'id',f.file_uuid,'filename',f.filename,'path',f.path,'format',f.format,
    'title',coalesce(f.user_title,f.title),'description',coalesce(f.user_description,f.description),
    'keywords',f.keywords,'library_name',f.library_name,'ucs',f.ucs,'sample_rate',f.sample_rate,
    'channels',f.channels,'size',f.file_size,'tags',json(coalesce(nullif(f.tags,''),'[]')),
    'favorite',json(CASE WHEN f.favorite THEN 'true' ELSE 'false' END),
    'missing',json(CASE WHEN f.missing THEN 'true' ELSE 'false' END),
    'probe_error',f.probe_error,'created_at',f.created_at,'source_fingerprint',f.source_fingerprint,
    'waveform_fingerprint',f.waveform_fingerprint,
    'folder_key',soundbot_parent(f.canonical_path))";

pub fn worker_search(database: &Path) -> Result<()> {
    let mut input = Vec::new();
    let limit = 128 * 1024;
    io::stdin().take(limit + 1).read_to_end(&mut input)?;
    ensure!(input.len() as u64 <= limit, "Catalog request too large");
    let request: CatalogOperation = serde_json::from_slice(&input)?;
    let db = Connection::open(database)?;
    ensure!(
        db.query(
            "SELECT value FROM schema_meta WHERE key='schema_version'",
            &[]
        )? == ["9"],
        "The catalog reader requires SoundBot schema v9"
    );
    let result = match request {
        CatalogOperation::Search(request) => find(&db, &request)?,
        CatalogOperation::View { project, view } => catalog_view(&db, &project, view)?,
    };
    println!("{result}");
    Ok(())
}

impl Catalog {
    pub fn open(database: &Path, audio_root: &Path) -> Result<Self> {
        let database = database
            .canonicalize()
            .context("Resolve the SQLite snapshot")?;
        let audio_root = audio_root
            .canonicalize()
            .context("Resolve the permitted audio directory")?;
        ensure!(
            database.is_file() && audio_root.is_dir(),
            "Expected a snapshot and an audio directory"
        );
        let catalog = Self {
            pool: ReadPool::new(database),
            audio_root: Some(audio_root),
            ucs: Arc::default(),
            cache: Arc::default(),
        };
        let db = catalog.connect()?;
        let version = db.query(
            "SELECT value FROM schema_meta WHERE key='schema_version'",
            &[],
        )?;
        ensure!(
            version == ["9"],
            "The probe requires a SoundBot schema v9 snapshot"
        );
        db.query(
            "SELECT json_object('id',rowid) FROM library_search LIMIT 1",
            &[],
        )
        .context("Check SQLite FTS5 and JSON support")?;
        Ok(catalog)
    }

    pub fn live(database: &Path, ucs: Arc<crate::ucs::Workbook>) -> Self {
        Self {
            pool: ReadPool::new(database.to_owned()),
            audio_root: None,
            ucs,
            cache: Arc::default(),
        }
    }

    pub(crate) fn connect(&self) -> Result<PooledConnection> {
        self.pool.get()
    }

    pub fn projects(&self) -> Result<Value> {
        if let Ok(version) = self.pool.data_version() {
            let mut cache = self
                .cache
                .lock()
                .unwrap_or_else(|poison| poison.into_inner());
            cache.sync_version(version);
            if let Some(cached) = &cache.projects {
                return Ok(cached.clone());
            }
        }
        let db = self.connect()?;
        let version = self.pool.data_version().ok();
        let projects = rows(db.query(
            "SELECT json_object('id',p.id,'name',p.name,'description',p.description,
              'created_at',p.created_at,'updated_at',p.updated_at,
              'file_count',(SELECT count(*) FROM files f WHERE f.project_id=p.id))
             FROM projects p ORDER BY p.updated_at DESC",
            &[],
        )?)?;
        let payload = json!({"total":projects.len(),"projects":projects});
        if let Some(version) = version {
            let mut cache = self
                .cache
                .lock()
                .unwrap_or_else(|poison| poison.into_inner());
            if cache.sync_version(version) {
                cache.projects = Some(payload.clone());
            }
        }
        Ok(payload)
    }

    pub fn project_exists(&self, project: &str) -> Result<bool> {
        Ok(!self
            .connect()?
            .query("SELECT id FROM projects WHERE id=?", &[Text(project)])?
            .is_empty())
    }

    pub fn find(&self, project: &str, search: &Search) -> Result<Value> {
        self.find_page(project, search, 0)
    }

    pub fn find_page(&self, project: &str, search: &Search, offset: u32) -> Result<Value> {
        let db = self.connect()?;
        let original = keyword_expression(&search.q);
        let expression = if search.q.chars().any(is_cjk) {
            let mut expressions = vec![original];
            for term in self.ucs.expand(&search.q) {
                let alternative = keyword_expression(&term);
                if !alternative.is_empty() && !expressions.contains(&alternative) {
                    expressions.push(alternative);
                }
            }
            expressions
                .into_iter()
                .filter(|expression| !expression.is_empty())
                .map(|expression| format!("({expression})"))
                .collect::<Vec<_>>()
                .join(" OR ")
        } else {
            original
        };
        let mut search = search.clone();
        if let Some(folder) = &mut search.folder {
            *folder = folder.replace('\\', "/");
        }
        if search.cursor.is_some() {
            search.include_total = Some(false);
        }
        find(
            &db,
            &CatalogRequest {
                project: project.into(),
                expression,
                file_id: None,
                offset,
                search,
            },
        )
    }

    pub fn folders(&self, project: &str, folder: Option<String>) -> Result<Value> {
        if folder.is_none()
            && let Ok(version) = self.pool.data_version()
        {
            let mut cache = self
                .cache
                .lock()
                .unwrap_or_else(|poison| poison.into_inner());
            cache.sync_version(version);
            if let Some(cached) = cache.root_folders.get(project) {
                return Ok(cached.clone());
            }
        }
        let is_root = folder.is_none();
        let version = if is_root {
            self.pool.data_version().ok()
        } else {
            None
        };
        let db = self.connect()?;
        let result = catalog_view(&db, project, View::Folders { folder })?;
        if let Some(version) = version {
            let mut cache = self
                .cache
                .lock()
                .unwrap_or_else(|poison| poison.into_inner());
            if cache.sync_version(version) {
                if cache.root_folders.len() >= CACHE_MAX_PROJECTS {
                    cache.root_folders.clear();
                }
                cache
                    .root_folders
                    .insert(project.to_owned(), result.clone());
            }
        }
        Ok(result)
    }

    pub fn search_folders(&self, project: &str, query: &str) -> Result<Value> {
        let needle = query.trim().to_lowercase();
        if needle.is_empty() {
            return self.folders(project, None);
        }
        let db = self.connect()?;
        db.read_transaction(|| {
            let registered = sources(&db, project)?;
            let root_keys: Vec<String> = registered
                .iter()
                .map(|(key, _)| key.trim_end_matches('/').to_owned())
                .collect();
            let leaf_counts: Vec<(String, i64)> = db.query_map(
                "SELECT soundbot_parent(canonical_path) AS folder, count(*)
                 FROM files
                 WHERE project_id = ?
                 GROUP BY soundbot_parent(canonical_path)",
                &[Text(project)],
                |row| Ok((row.text(0)?, row.integer(1).unwrap_or(0))),
            )?;
            let mut totals: HashMap<String, i64> = HashMap::new();
            for (folder, count) in leaf_counts {
                let normalized = folder.trim_end_matches('/');
                if normalized.is_empty() {
                    continue;
                }
                let root_limit = root_keys
                    .iter()
                    .filter(|root| {
                        normalized == root.as_str()
                            || normalized
                                .strip_prefix(root.as_str())
                                .is_some_and(|rest| rest.starts_with('/'))
                    })
                    .map(String::len)
                    .max();
                let mut current = normalized;
                loop {
                    *totals.entry(current.to_owned()).or_insert(0) += count;
                    let Some(min_len) = root_limit else {
                        break;
                    };
                    if current.len() <= min_len {
                        break;
                    }
                    let Some(slash) = current.rfind('/') else {
                        break;
                    };
                    let parent = &current[..slash];
                    if parent.len() < min_len {
                        break;
                    }
                    current = parent;
                }
            }
            for (key, source) in &registered {
                let normalized = key.trim_end_matches('/');
                if let Some(count) = source["count"].as_i64() {
                    totals.entry(normalized.to_owned()).or_insert(count);
                }
            }
            let match_path = needle.contains('/') || needle.contains('\\');
            let path_needle = needle.replace('\\', "/");
            let mut matches: Vec<(u8, i64, String)> = Vec::new();
            for (path, count) in totals {
                let leaf = path.rsplit('/').next().unwrap_or(&path);
                let leaf_lower = leaf.to_lowercase();
                let rank = if leaf_lower == needle {
                    0
                } else if leaf_lower.starts_with(&needle) {
                    1
                } else if leaf_lower.contains(&needle) {
                    2
                } else if match_path && path.to_lowercase().contains(&path_needle) {
                    3
                } else {
                    continue;
                };
                matches.push((rank, count, path));
            }
            matches.sort_by(|a, b| {
                a.0.cmp(&b.0)
                    .then_with(|| b.1.cmp(&a.1))
                    .then_with(|| a.2.to_lowercase().cmp(&b.2.to_lowercase()))
            });
            matches.truncate(80);
            Ok(Value::Array(
                matches
                    .into_iter()
                    .map(|(_, count, path)| json!({"path": path, "count": count}))
                    .collect(),
            ))
        })
    }

    pub fn sources(&self, project: &str) -> Result<Value> {
        let db = self.connect()?;
        catalog_view(&db, project, View::Sources)
    }

    pub fn asset_groups(&self, project: &str, file_id: &str) -> Result<Value> {
        let db = self.connect()?;
        catalog_view(
            &db,
            project,
            View::Groups {
                file_id: file_id.to_owned(),
            },
        )
    }

    pub fn facets(&self, project: &str) -> Result<Value> {
        if let Ok(version) = self.pool.data_version() {
            let mut cache = self
                .cache
                .lock()
                .unwrap_or_else(|poison| poison.into_inner());
            cache.sync_version(version);
            if let Some(cached) = cache.facets.get(project) {
                return Ok(cached.clone());
            }
        }
        let db = self.connect()?;
        let version = self.pool.data_version().ok();
        let result = db.read_transaction(|| {
            let tags = rows(db.query("WITH tags AS (
                SELECT t.value AS name,count(*) AS count
                FROM files f,json_each(f.tags) t WHERE f.project_id=? AND f.tags IS NOT NULL AND f.tags<>'[]' AND f.tags<>'' GROUP BY t.value
            ), placed AS (
                SELECT tags.name,tags.count,a.folder_id FROM tags
                LEFT JOIN library_tag_folder_tags a ON a.project_id=? AND a.tag=tags.name
            ), visible AS (
                SELECT * FROM (SELECT * FROM placed WHERE folder_id IS NULL ORDER BY count DESC,name LIMIT 1000)
                UNION ALL SELECT * FROM placed WHERE folder_id IS NOT NULL
            ) SELECT json_object('name',name,'count',count,'folder_id',folder_id) FROM visible",
                &[Text(project),Text(project)])?)?;
            let tag_folders = rows(db.query(
                "SELECT json_object('id',id,'name',name)
                FROM library_tag_folders WHERE project_id=? ORDER BY name_key",
                &[Text(project)],
            )?)?;
            let categories = rows(db.query("WITH categorized AS (
                SELECT soundbot_filename_category(filename) AS name FROM files WHERE project_id=?
            ) SELECT json_object('name',name,'count',count(*))
                FROM categorized WHERE name<>'' GROUP BY name ORDER BY name", &[Text(project)])?)?;
            let ucs = rows(db.query(
                "SELECT json_object('name',ucs,'count',count(*))
                FROM files WHERE project_id=? AND ucs<>'' GROUP BY ucs ORDER BY ucs",
                &[Text(project)],
            )?)?;
            let groups = rows(db.query("SELECT json_object('id',id,'project_id',project_id,'name',name,
                'description',description,'color',color,'sort_order',sort_order,'created_at',created_at,'updated_at',updated_at)
                FROM user_folders WHERE project_id=? ORDER BY sort_order,created_at", &[Text(project)])?)?;
            Ok(
                json!({"tags":tags,"groups":groups,"tag_folders":tag_folders,"ucs":ucs,"filename_categories":categories}),
            )
        })?;
        if let Some(version) = version {
            let mut cache = self
                .cache
                .lock()
                .unwrap_or_else(|poison| poison.into_inner());
            if cache.sync_version(version) {
                if cache.facets.len() >= CACHE_MAX_PROJECTS {
                    cache.facets.clear();
                }
                cache.facets.insert(project.to_owned(), result.clone());
            }
        }
        Ok(result)
    }

    pub fn item(&self, project: &str, asset: &str) -> Result<Option<Value>> {
        let db = self.connect()?;
        let page = find(
            &db,
            &CatalogRequest {
                project: project.to_owned(),
                expression: String::new(),
                file_id: Some(asset.to_owned()),
                offset: 0,
                search: Search {
                    limit: Some(1),
                    ..Search::default()
                },
            },
        )?;
        Ok(page["files"]
            .as_array()
            .and_then(|files| files.first())
            .cloned())
    }

    pub fn wav_path(&self, project: &str, id: &str) -> Result<Option<PathBuf>> {
        Ok(self.asset_path(project, id)?.filter(|path| {
            path.extension()
                .is_some_and(|ext| ext.eq_ignore_ascii_case("wav"))
        }))
    }

    pub fn asset_path(&self, project: &str, id: &str) -> Result<Option<PathBuf>> {
        let result = self.connect()?.query_map(
            "SELECT path,canonical_path FROM files WHERE project_id=? AND file_uuid=? AND missing=0",
            &[Text(project), Text(id)],
            |row| Ok((row.text(0)?, row.text(1)?)),
        )?;
        let Some((raw, identity)) = result.first() else {
            return Ok(None);
        };
        self.resolve_allowed_path(raw, identity)
    }

    pub(crate) fn resolve_allowed_path(&self, raw: &str, identity: &str) -> Result<Option<PathBuf>> {
        let Ok(path) = Path::new(raw).canonicalize() else {
            return Ok(None);
        };
        let allowed = match &self.audio_root {
            Some(root) => path.starts_with(root),
            None => crate::library::path_key(&path)? == *identity,
        };
        Ok(
            (allowed && path.is_file() && crate::import::supported_extension(&path))
                .then_some(path),
        )
    }
}

fn catalog_view(db: &Connection, project: &str, view: View) -> Result<Value> {
    let results = match view {
        View::Sources => sources(db, project)?
            .into_iter()
            .map(|(_, source)| source)
            .collect(),
        View::Groups { file_id } => rows(db.query(
            "SELECT json_object('id',uf.id,'name',uf.name,'member',EXISTS (
                SELECT 1 FROM library_group_files gf JOIN files f ON f.id=gf.file_id
                WHERE gf.folder_id=uf.id AND f.project_id=uf.project_id AND f.file_uuid=?
            )) FROM user_folders uf WHERE uf.project_id=? ORDER BY uf.sort_order,uf.created_at",
            &[Text(&file_id), Text(project)],
        )?)?,
        View::Folders {
            folder: Some(folder),
        } => {
            let (low, high) = folder_bounds(&folder);
            rows(db.query(
                "WITH paths AS (
                    SELECT substr(canonical_path,?) AS relative FROM files
                    WHERE project_id=? AND canonical_path>=? AND canonical_path<?
                )
                SELECT json_object('path',?||substr(relative,1,instr(relative,'/')-1),'count',count(*))
                FROM paths WHERE instr(relative,'/')>0 GROUP BY substr(relative,1,instr(relative,'/')-1)
                ORDER BY substr(relative,1,instr(relative,'/')-1) COLLATE NOCASE",
                &[Integer(low.chars().count() as i64 + 1), Text(project), Text(&low),
                  Text(&high), Text(&low)],
            )?)?
        }
        View::Folders { folder: None } => root_folders(db, project)?,
    };
    Ok(Value::Array(results))
}

fn sources(db: &Connection, project: &str) -> Result<Vec<(String, Value)>> {
    db.query_map(
        "SELECT s.canonical_path,
            json_object('id',s.id,'path',s.path,'recursive',s.recursive,'count',count(f.file_id))
         FROM library_sources s LEFT JOIN source_files f ON f.source_id=s.id
         WHERE s.project_id=? GROUP BY s.id ORDER BY s.path COLLATE NOCASE",
        &[Text(project)],
        |row| Ok((row.text(0)?, serde_json::from_str(&row.text(1)?)?)),
    )
}

fn root_folders(db: &Connection, project: &str) -> Result<Vec<Value>> {
    db.read_transaction(|| {
        let sources = sources(db, project)?;
        let registered: HashMap<_, _> = sources
            .iter()
            .map(|(key, source)| {
                (
                    key.trim_end_matches('/'),
                    source["recursive"].as_i64() == Some(1),
                )
            })
            .collect();
        let mut roots: Vec<_> = sources.iter().map(|(_, source)| source.clone()).collect();
        let loose = rows(db.query(
            "SELECT json_object('path',soundbot_parent(canonical_path),'count',count(*))
             FROM files f WHERE project_id=? AND NOT EXISTS (
                 SELECT 1 FROM source_files sf WHERE sf.file_id=f.id
             ) GROUP BY soundbot_parent(canonical_path) ORDER BY soundbot_parent(canonical_path)",
            &[Text(project)],
        )?)?;
        for mut item in loose {
            let path = item["path"].as_str().context("Invalid folder path")?;
            let key = path.trim_end_matches('/');
            let covered = key
                .match_indices('/')
                .any(|(end, _)| registered.get(&key[..end]) == Some(&true));
            if !registered.contains_key(key) && !covered {
                if matches!(path.as_bytes(), [b'a'..=b'z', b':']) {
                    item["path"] = json!(format!("{path}/"));
                }
                roots.push(item);
            }
        }
        Ok(roots)
    })
}

fn find(db: &Connection, request: &CatalogRequest) -> Result<Value> {
    let search = &request.search;
    let expression = request.expression.as_str();
    if !search.q.trim().is_empty() && expression.is_empty() {
        return Ok(json!({"files":[],"total":0,"next_cursor":null}));
    }
    // Count and page from one read snapshot, even while an import commits.
    db.read_transaction(|| find_in_snapshot(db, request))
}

fn find_in_snapshot(db: &Connection, request: &CatalogRequest) -> Result<Value> {
    let search = &request.search;
    let expression = request.expression.as_str();
    let limit = search.limit.unwrap_or(100).clamp(1, 200);
    let mut predicates = vec!["f.project_id=?"];
    let mut parameters = vec![Text(&request.project)];
    if let Some(file_id) = &request.file_id {
        predicates.push("f.file_uuid=?");
        parameters.push(Text(file_id));
    }
    let (source, score) = if expression.is_empty() {
        ("files f", "0.0")
    } else {
        predicates.push("library_search MATCH ?");
        parameters.push(Text(expression));
        (
            "files f JOIN library_search ON library_search.rowid=f.id",
            "bm25(library_search,10,3,6,8,9,3,1)",
        )
    };
    let bounds = search
        .folder
        .as_ref()
        .filter(|value| !value.is_empty())
        .map(|value| folder_bounds(value));
    if let Some((low, high)) = &bounds {
        predicates.push("f.canonical_path>=? AND f.canonical_path<?");
        parameters.push(Text(low));
        parameters.push(Text(high));
    }
    for (value, sql) in [
        (
            &search.group,
            "EXISTS (SELECT 1 FROM library_group_files g WHERE g.file_id=f.id AND g.folder_id=?)",
        ),
        (
            &search.tag,
            "EXISTS (SELECT 1 FROM json_each(f.tags) WHERE value=?)",
        ),
        (&search.ucs, "f.ucs=?"),
        (&search.format, "f.format=?"),
        (
            &search.filename_category,
            "soundbot_filename_category(f.filename)=?",
        ),
    ] {
        if let Some(value) = value {
            predicates.push(sql);
            parameters.push(Text(value));
        }
    }
    if search.favorite == Some(true) {
        predicates.push("f.favorite=1");
    }
    for (value, sql) in [
        (search.channels, "f.channels=?"),
        (search.sample_rate, "f.sample_rate=?"),
    ] {
        if let Some(value) = value {
            predicates.push(sql);
            parameters.push(Integer(value));
        }
    }
    for (value, sql) in [
        (search.min_duration, "f.duration>=?"),
        (search.max_duration, "f.duration<=?"),
    ] {
        if let Some(value) = value {
            ensure!(value.is_finite() && value >= 0.0, "Invalid duration filter");
            predicates.push(sql);
            parameters.push(Real(value));
        }
    }

    let (key, direction) = if expression.is_empty() {
        match search.sort.as_deref() {
            Some("name") => ("f.filename", "ASC"),
            Some("name_desc") => ("f.filename", "DESC"),
            Some("duration") => ("f.duration", "ASC"),
            Some("duration_desc") => ("f.duration", "DESC"),
            Some("folder") => ("soundbot_parent(f.canonical_path)", "ASC"),
            _ => ("f.id", "DESC"),
        }
    } else {
        (score, "ASC")
    };
    let predicate = predicates.join(" AND ");
    let cursor = search
        .cursor
        .as_ref()
        .map(|raw| serde_json::from_str::<(Value, i64)>(raw))
        .transpose()?;
    let total = if search.include_total.unwrap_or(true) {
        let sql = format!("SELECT count(*) FROM {source} WHERE {predicate}");
        db.query(&sql, &parameters)?
            .first()
            .map(|count| count.parse::<u64>())
            .transpose()?
    } else {
        None
    };
    let compare = if direction == "ASC" { ">" } else { "<" };
    let collation = if key == "f.filename" {
        " COLLATE NOCASE"
    } else {
        ""
    };
    let cursor_param = if let Some((value, row_id)) = &cursor {
        let parameter = match value {
            Value::String(value)
                if !collation.is_empty()
                    || search.sort.as_deref() == Some("folder") && expression.is_empty() =>
            {
                Text(value)
            }
            Value::Number(value) if key == "f.id" => {
                Integer(value.as_i64().context("Invalid row cursor")?)
            }
            Value::Number(value) if key == score || key == "f.duration" => {
                Real(value.as_f64().context("Invalid numeric cursor")?)
            }
            _ => anyhow::bail!("Invalid catalog cursor"),
        };
        Some((parameter, *row_id))
    } else {
        None
    };

    // Defer building the 20-field JSON row payload until AFTER sorting and
    // LIMIT/OFFSET so large libraries never allocate JSON for discarded rows.
    let sql = if expression.is_empty() {
        let mut page_predicates = predicates;
        let inclusive = if direction == "ASC" { ">=" } else { "<=" };
        let cursor_clause = if let Some((parameter, row_id)) = cursor_param {
            if key == "f.id"
                && matches!(parameter, Integer(val) if val == row_id)
            {
                parameters.push(Integer(row_id));
                Some(format!("f.id {compare} ?"))
            } else {
                // Adding the inclusive leading-column bound lets SQLite perform an
                // O(log N) covering index seek for COLLATE NOCASE and expression indexes.
                parameters.push(parameter);
                parameters.push(parameter);
                parameters.push(Integer(row_id));
                Some(format!(
                    "{key}{collation} {inclusive} ? AND ({key}{collation}, f.id) {compare} (?, ?)"
                ))
            }
        } else {
            None
        };
        if let Some(clause) = cursor_clause.as_deref() {
            page_predicates.push(clause);
        }
        let page_predicate = page_predicates.join(" AND ");
        format!(
            "SELECT {FILE} AS item, 0.0 AS rank, f.duration AS duration FROM (
                SELECT f.id AS row_id, {key} AS page_key
                FROM {source} WHERE {page_predicate}
                ORDER BY {key}{collation} {direction}, f.id {direction}
                LIMIT ? OFFSET ?
            ) page
            JOIN files f ON f.id = page.row_id
            ORDER BY page.page_key{collation} {direction}, page.row_id {direction}"
        )
    } else if let Some((parameter, row_id)) = cursor_param {
        parameters.push(parameter);
        parameters.push(Integer(row_id));
        format!(
            "SELECT {FILE} AS item, page.page_key AS rank, f.duration AS duration FROM (
                SELECT row_id, page_key FROM (
                    SELECT f.id AS row_id, {score} AS page_key
                    FROM {source} WHERE {predicate}
                ) WHERE (page_key, row_id) {compare} (?, ?)
                ORDER BY page_key {direction}, row_id {direction}
                LIMIT ? OFFSET ?
            ) page
            JOIN files f ON f.id = page.row_id
            ORDER BY page.page_key {direction}, page.row_id {direction}"
        )
    } else {
        format!(
            "SELECT {FILE} AS item, page.page_key AS rank, f.duration AS duration FROM (
                SELECT f.id AS row_id, {score} AS page_key
                FROM {source} WHERE {predicate}
                ORDER BY page_key {direction}, row_id {direction}
                LIMIT ? OFFSET ?
            ) page
            JOIN files f ON f.id = page.row_id
            ORDER BY page.page_key {direction}, page.row_id {direction}"
        )
    };
    parameters.push(Integer(limit + 1));
    parameters.push(Integer(i64::from(request.offset)));
    // Keep the exact SQLite double values for response and cursor comparisons.
    let mut files = db.query_map(&sql, &parameters, |row| {
        let mut item: Value = serde_json::from_str(&row.text(0)?)?;
        item["rank"] = json!(row.real(1));
        item["duration"] = json!(row.real(2));
        Ok(item)
    })?;
    let next_cursor = if files.len() > limit as usize {
        files.pop();
        let field = match key {
            "f.filename" => "filename",
            "f.duration" => "duration",
            "f.id" => "row_id",
            "soundbot_parent(f.canonical_path)" => "folder_key",
            _ => "rank",
        };
        let last = &files[files.len() - 1];
        Some(json!([&last[field], &last["row_id"]]))
    } else {
        None
    };
    Ok(json!({"files":files,"total":total,"next_cursor":next_cursor}))
}

fn rows(raw: Vec<String>) -> Result<Vec<Value>> {
    Ok(raw
        .iter()
        .map(|row| serde_json::from_str(row))
        .collect::<serde_json::Result<_>>()?)
}

pub(crate) fn folder_bounds(path: &str) -> (String, String) {
    let canonical = canonical_folder_filter(path);
    let root = canonical.trim_end_matches('/');
    (format!("{root}/"), format!("{root}0"))
}

fn canonical_folder_filter(path: &str) -> String {
    let candidate = Path::new(path);
    if candidate.is_absolute()
        && let Ok(key) = crate::library::folder_key(candidate)
    {
        return key;
    }
    #[cfg(windows)]
    {
        path.to_lowercase().replace('\\', "/")
    }
    #[cfg(not(windows))]
    {
        let normalized = path.replace('\\', "/");
        if matches!(
            normalized.as_bytes(),
            [b'A'..=b'Z' | b'a'..=b'z', b':', ..]
        ) {
            normalized.to_lowercase()
        } else {
            normalized
        }
    }
}

fn keyword_expression(input: &str) -> String {
    let folded = normalize(input);
    let mut terms = Vec::new();
    for word in folded
        .split(|ch| !is_word(ch))
        .filter(|word| !word.is_empty())
    {
        if word.chars().all(is_cjk) {
            let characters: Vec<_> = word.chars().collect();
            if characters.len() <= 2 {
                terms.push(format!("\"{word}\""));
            } else {
                terms.extend(
                    characters
                        .windows(2)
                        .map(|pair| format!("\"{}{}\"", pair[0], pair[1])),
                );
            }
        } else {
            terms.push(format!("\"{word}\"*"));
        }
    }
    terms.join(" AND ")
}

#[cfg(test)]
mod tests {
    use super::folder_bounds;

    #[test]
    fn folder_bounds_normalizes_windows_drive_case_and_separators() {
        assert_eq!(
            folder_bounds(r"D:\Audio\Nested\"),
            ("d:/audio/nested/".to_owned(), "d:/audio/nested0".to_owned())
        );
        #[cfg(not(windows))]
        assert_eq!(
            folder_bounds("/opt/demo/SFX/"),
            ("/opt/demo/SFX/".to_owned(), "/opt/demo/SFX0".to_owned())
        );
    }
}
