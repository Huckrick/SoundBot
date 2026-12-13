-- SPDX-License-Identifier: GPL-3.0-or-later

CREATE TABLE schema_meta (
    key TEXT PRIMARY KEY,
    value TEXT NOT NULL,
    updated_at TEXT DEFAULT CURRENT_TIMESTAMP
);

CREATE TABLE projects (
    id TEXT PRIMARY KEY,
    name TEXT NOT NULL,
    description TEXT,
    temp_dir TEXT,  -- 工程特定的临时文件目录
    created_at TEXT DEFAULT CURRENT_TIMESTAMP,
    updated_at TEXT DEFAULT CURRENT_TIMESTAMP,
    settings_json TEXT DEFAULT '{}'  -- 工程特定配置（JSON格式）
);

CREATE TABLE files (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    file_uuid TEXT NOT NULL,
    path TEXT NOT NULL,
    canonical_path TEXT NOT NULL,
    project_id TEXT DEFAULT 'default',
    filename TEXT NOT NULL,
    duration REAL DEFAULT 0,
    sample_rate INTEGER DEFAULT 0,
    channels INTEGER DEFAULT 0,
    file_size INTEGER DEFAULT 0,
    source_fingerprint TEXT,
    peaks_json TEXT,
    waveform_fingerprint TEXT,
    waveform_version INTEGER DEFAULT 0,
    tags TEXT DEFAULT '[]',
    created_at TEXT DEFAULT CURRENT_TIMESTAMP,
    updated_at TEXT DEFAULT CURRENT_TIMESTAMP, title TEXT NOT NULL DEFAULT '', description TEXT NOT NULL DEFAULT '', user_title TEXT, user_description TEXT, keywords TEXT NOT NULL DEFAULT '', library_name TEXT NOT NULL DEFAULT '', ucs TEXT NOT NULL DEFAULT '', format TEXT NOT NULL DEFAULT '', mtime_ns INTEGER, favorite INTEGER NOT NULL DEFAULT 0, missing INTEGER NOT NULL DEFAULT 0, probe_error TEXT, imported_individually INTEGER NOT NULL DEFAULT 1,
    UNIQUE(project_id, canonical_path),
    UNIQUE(file_uuid),
    FOREIGN KEY (project_id) REFERENCES projects(id) ON DELETE CASCADE
);

CREATE INDEX idx_files_project ON files(project_id);

CREATE INDEX idx_files_path ON files(path);

CREATE INDEX idx_files_canonical_path ON files(project_id, canonical_path);

CREATE INDEX idx_filename ON files(filename);

CREATE INDEX idx_created_at ON files(created_at);

CREATE INDEX idx_duration ON files(duration);

CREATE TABLE recent_projects (
    project_id TEXT PRIMARY KEY,
    opened_at TEXT DEFAULT CURRENT_TIMESTAMP,
    FOREIGN KEY (project_id) REFERENCES projects(id) ON DELETE CASCADE
);

CREATE TABLE user_folders (
    id TEXT PRIMARY KEY,
    project_id TEXT NOT NULL,
    name TEXT NOT NULL,
    description TEXT,
    color TEXT DEFAULT '#3b82f6',  -- 文件夹颜色（用于UI显示）
    sort_order INTEGER DEFAULT 0,   -- 排序顺序
    created_at TEXT DEFAULT CURRENT_TIMESTAMP,
    updated_at TEXT DEFAULT CURRENT_TIMESTAMP,
    FOREIGN KEY (project_id) REFERENCES projects(id) ON DELETE CASCADE
);

CREATE INDEX idx_user_folders_project ON user_folders(project_id);

CREATE INDEX idx_user_folders_order ON user_folders(sort_order);

CREATE TABLE imported_folder_mappings (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    project_id TEXT NOT NULL,
    folder_path TEXT NOT NULL,      -- 导入的文件夹路径
    user_folder_id TEXT,            -- 关联的用户自定义文件夹ID（可为空表示未分类）
    folder_name TEXT,               -- 文件夹显示名称
    file_count INTEGER DEFAULT 0,   -- 文件数量
    created_at TEXT DEFAULT CURRENT_TIMESTAMP,
    FOREIGN KEY (project_id) REFERENCES projects(id) ON DELETE CASCADE,
    FOREIGN KEY (user_folder_id) REFERENCES user_folders(id) ON DELETE SET NULL,
    UNIQUE(project_id, folder_path)
);

CREATE INDEX idx_imported_mappings_project ON imported_folder_mappings(project_id);

CREATE INDEX idx_imported_mappings_user_folder ON imported_folder_mappings(user_folder_id);

CREATE TABLE file_artifacts (
    project_id TEXT NOT NULL,
    file_uuid TEXT NOT NULL,
    kind TEXT NOT NULL CHECK(kind IN ('waveform', 'audio_vector', 'text_vector')),
    state TEXT NOT NULL DEFAULT 'pending'
        CHECK(state IN ('pending', 'processing', 'ready', 'failed', 'stale')),
    source_fingerprint TEXT,
    engine_fingerprint TEXT,
    error_code TEXT,
    error_message TEXT,
    updated_at TEXT DEFAULT CURRENT_TIMESTAMP,
    PRIMARY KEY (project_id, file_uuid, kind),
    FOREIGN KEY (project_id) REFERENCES projects(id) ON DELETE CASCADE,
    FOREIGN KEY (file_uuid) REFERENCES files(file_uuid) ON DELETE CASCADE
);

CREATE INDEX idx_file_artifacts_state
ON file_artifacts(project_id, kind, state);

CREATE TABLE index_manifests (
    project_id TEXT NOT NULL,
    kind TEXT NOT NULL CHECK(kind IN ('audio_vector', 'text_vector')),
    collection_name TEXT,
    engine_fingerprint TEXT,
    model_id TEXT,
    model_revision TEXT,
    dimensions INTEGER,
    preprocessing_version TEXT,
    metric TEXT NOT NULL DEFAULT 'cosine',
    revision INTEGER NOT NULL DEFAULT 0,
    state TEXT NOT NULL DEFAULT 'pending',
    updated_at TEXT DEFAULT CURRENT_TIMESTAMP,
    PRIMARY KEY (project_id, kind),
    FOREIGN KEY (project_id) REFERENCES projects(id) ON DELETE CASCADE
);

CREATE TABLE jobs (
    id TEXT PRIMARY KEY,
    project_id TEXT NOT NULL,
    kind TEXT NOT NULL,
    state TEXT NOT NULL DEFAULT 'pending',
    stage TEXT,
    processed INTEGER NOT NULL DEFAULT 0,
    total INTEGER NOT NULL DEFAULT 0,
    cancel_requested INTEGER NOT NULL DEFAULT 0,
    error_code TEXT,
    error_message TEXT,
    created_at TEXT DEFAULT CURRENT_TIMESTAMP,
    updated_at TEXT DEFAULT CURRENT_TIMESTAMP,
    FOREIGN KEY (project_id) REFERENCES projects(id) ON DELETE CASCADE
);

CREATE INDEX idx_jobs_project_state ON jobs(project_id, state);
