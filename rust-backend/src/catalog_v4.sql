CREATE TABLE library_sources (
        id TEXT PRIMARY KEY, project_id TEXT NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
        path TEXT NOT NULL, canonical_path TEXT NOT NULL, recursive INTEGER NOT NULL DEFAULT 1,
        UNIQUE(project_id, canonical_path));

CREATE TABLE source_files (
        source_id TEXT NOT NULL REFERENCES library_sources(id) ON DELETE CASCADE,
        file_id INTEGER NOT NULL REFERENCES files(id) ON DELETE CASCADE,
        scan_id TEXT NOT NULL, PRIMARY KEY(source_id, file_id));

CREATE INDEX idx_source_files_file ON source_files(file_id);

CREATE TABLE library_exclusions (
        project_id TEXT NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
        canonical_path TEXT NOT NULL, PRIMARY KEY(project_id, canonical_path));

CREATE TABLE library_group_files (
        folder_id TEXT NOT NULL REFERENCES user_folders(id) ON DELETE CASCADE,
        file_id INTEGER NOT NULL REFERENCES files(id) ON DELETE CASCADE,
        PRIMARY KEY(folder_id, file_id));

CREATE TABLE catalog_imports (
        job_id TEXT PRIMARY KEY REFERENCES jobs(id) ON DELETE CASCADE,
        source_id TEXT REFERENCES library_sources(id) ON DELETE CASCADE,
        files_json TEXT NOT NULL DEFAULT '[]', discovered INTEGER NOT NULL DEFAULT 0,
        imported INTEGER NOT NULL DEFAULT 0, unchanged INTEGER NOT NULL DEFAULT 0,
        failures INTEGER NOT NULL DEFAULT 0, incomplete INTEGER NOT NULL DEFAULT 0);

CREATE TABLE import_directories (
        id INTEGER PRIMARY KEY, job_id TEXT NOT NULL REFERENCES jobs(id) ON DELETE CASCADE,
        path TEXT NOT NULL, UNIQUE(job_id, path));

CREATE INDEX idx_import_directories_job ON import_directories(job_id, id);

CREATE TABLE import_failures (
        job_id TEXT NOT NULL REFERENCES jobs(id) ON DELETE CASCADE,
        path TEXT NOT NULL, message TEXT NOT NULL, PRIMARY KEY(job_id, path));

CREATE VIRTUAL TABLE library_search USING fts5(
        name, description, keywords, tags, ucs, library, path, prefix='2 3');

CREATE INDEX idx_files_library_name ON files(project_id, filename COLLATE NOCASE, id);

CREATE INDEX idx_files_library_duration ON files(project_id, duration, id);

CREATE INDEX idx_files_library_parent ON files(project_id, soundbot_parent(canonical_path), id);

CREATE INDEX idx_files_library_ucs ON files(project_id, ucs);

CREATE INDEX idx_files_library_favorite ON files(project_id, favorite, id);

CREATE TRIGGER library_search_insert AFTER INSERT ON files BEGIN
        INSERT INTO library_search(rowid, name, description, keywords, tags, ucs, library, path) VALUES (new.id, soundbot_terms(new.filename || ' ' || COALESCE(new.user_title, new.title)), soundbot_terms(COALESCE(new.user_description, new.description)), soundbot_terms(new.keywords), soundbot_terms(new.tags), soundbot_terms(new.ucs), soundbot_terms(new.library_name), soundbot_terms(new.path));
        END;

CREATE TRIGGER library_search_update
        AFTER UPDATE OF filename, path, tags, title, description, user_title, user_description, keywords, ucs, library_name ON files
        WHEN old.filename IS NOT new.filename OR old.path IS NOT new.path
          OR old.tags IS NOT new.tags OR old.title IS NOT new.title
          OR old.description IS NOT new.description OR old.keywords IS NOT new.keywords
          OR old.user_title IS NOT new.user_title OR old.user_description IS NOT new.user_description
          OR old.ucs IS NOT new.ucs OR old.library_name IS NOT new.library_name
        BEGIN
        DELETE FROM library_search WHERE rowid=old.id;
        INSERT INTO library_search(rowid, name, description, keywords, tags, ucs, library, path) VALUES (new.id, soundbot_terms(new.filename || ' ' || COALESCE(new.user_title, new.title)), soundbot_terms(COALESCE(new.user_description, new.description)), soundbot_terms(new.keywords), soundbot_terms(new.tags), soundbot_terms(new.ucs), soundbot_terms(new.library_name), soundbot_terms(new.path));
        END;

CREATE TRIGGER library_search_delete AFTER DELETE ON files BEGIN
        DELETE FROM library_search WHERE rowid=old.id;
        END;
