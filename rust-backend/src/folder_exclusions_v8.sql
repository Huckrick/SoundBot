CREATE TABLE library_excluded_folders (
        project_id TEXT NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
        canonical_path TEXT NOT NULL, PRIMARY KEY (project_id, canonical_path));
